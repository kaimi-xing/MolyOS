# Moly OS v1.5.0 Developer & Cross-Chip Porting Guide

> **Modular Microkernel Architecture · Frozen `HAL v1` ABI · `MolyFS v2` · `moly-net` / `moly-osal` / `moly-sdk` Layers · Wasm32 `.mapp` Sandbox · Board Porting Playbook**
>
> **Version**: `v1.5.0` | **Author**: `kaimi-xing` | **Language**: [中文](DEVELOPER_GUIDE_ZH.md) / English | **User Manual**: [User Guide (EN)](USER_GUIDE_EN.md) / [用户手册（中文）](USER_GUIDE_ZH.md)

---

## Table of Contents

1. [Layered Architecture & Crate Dependency Invariants](#1-layered-architecture--crate-dependency-invariants)
2. [Core Kernel Internals (`crates/moly-core`)](#2-core-kernel-internals-cratesmoly-core)
3. [Frozen `HAL v1` ABI Specification (`MOLY_HAL_ABI_V1`)](#3-frozen-hal-v1-abi-specification-moly_hal_abi_v1)
4. [CPU Architecture Layer (`moly-arch-*`)](#4-cpu-architecture-layer-moly-arch-)
5. [Chip-Agnostic Network Stack (`moly-net`) & C-RTOS OSAL (`moly-osal`)](#5-chip-agnostic-network-stack-moly-net--c-rtos-osal-moly-osal)
6. [Step-by-Step Porting Playbook: Adding a New Chip or ISA](#6-step-by-step-porting-playbook-adding-a-new-chip-or-isa)
7. [Moly Studio v1.0.0 Architecture & REST / WebSocket / RPC Protocol](#7-moly-studio-v100-architecture--rest--websocket--rpc-protocol)
8. [Build System, 5 Verification Gates & Release Hygiene](#8-build-system-5-verification-gates--release-hygiene)

---

## 1. Layered Architecture & Crate Dependency Invariants

Moly OS `v1.0.0` enforces a strict **5-layer separation** so silicon registers, peripheral quirks, and CPU ISAs never leak into shared kernel or networking code:

```mermaid
flowchart TD
    APP["Application & Interactive Layer<br/>Shell · Rust-Lite REPL · .moly · moly-app"]
    CORE["Core Kernel (100% Chip-Agnostic)<br/>crates/moly-core: 1000 Hz Scheduler · Heap · IPC · MolyFS · KV · JSON · evt"]
    STACK["Reusable Chip-Agnostic Stacks<br/>crates/moly-net (smoltcp/HTTP/SNTP/MQTT)<br/>crates/moly-osal (C heap/semaphores/mutexes/queues/sw-timers)"]
    HAL["Frozen HAL v1 ABI (MOLY_HAL_ABI_V1 = 0x0001_0000)<br/>13 Mandatory Core Hooks + 9 Optional Peripheral Sub-Tables"]
    ARCH["CPU Architecture Layer (Shared Per ISA Family)<br/>moly-arch-riscv32 | moly-arch-riscv64 | moly-arch-arm-cm"]
    BSP["Board Support Packages (Per Target Board)<br/>boards/esp32c3 | boards/qemu-virt | boards/mps2-an385 | boards/sifive-u"]

    APP --> CORE
    CORE --> HAL
    STACK --> CORE
    BSP --> HAL
    BSP --> ARCH
    BSP --> STACK
```

### Architectural Invariants (Enforced by `check-arch.sh`)

1. **`crates/moly-core`, `crates/moly-net`, `crates/moly-osal`, `crates/moly-app`** MUST have zero chip PAC/HAL crate dependencies and zero raw MMIO peripheral addresses.
2. **`boards/*`** is the sole layer permitted to access concrete chip registers, exposing hardware capabilities strictly through `moly_core::hal::register_board(&BOARD)`.
3. **All non-ESP32 boards** (`qemu-virt`, `mps2-an385`, `sifive-u`) MUST contain zero `esp*` dependencies.
4. **Native kernel & BSP logs are 100% pure English** (while user `.moly` programs and Moly Studio UI support full native UTF-8 across Chinese, Japanese, and English).

---

## 2. Core Kernel Internals (`crates/moly-core`)

### 2.1 Preemptive Scheduler (`crates/moly-core/src/task/mod.rs`)

- **Scheduling Policy**: 5 static priority levels (`0 = idle`, `1..4` user/real-time tasks) with 5 ms round-robin time-slicing driven by a 1000 Hz hardware tick.
- **Task State Machine (`TaskState`)**:
  - `Ready` / `Running`
  - `Sleeping(wake_us)` (0%-CPU monotonic microsecond sleep)
  - `BlockedUart` (0%-CPU sleep until UART0 RX ISR wakes waiters)
  - `BlockedIpc(wake_us)` (0%-CPU wait for named IPC, GPIO EXTI edge, or OSAL event with optional timeout)
  - `Paused` (externally suspended via `pause` / resumed via `resume`)
  - `Terminated` (deferred reaping via `reap_terminated()` — verified **0-byte leak** across 10 consecutive spawn/kill cycles)
- **Stack High-Water Mark**: Every task stack is 16-byte aligned and pre-filled with `STACK_CANARY (0xA5)` so `ps` computes live peak stack usage (`used/max B`).
- **Kernel Task Protection**: `idle` (#1) and `shell` (#2) are flagged `protected = true` and cannot be paused or killed.

### 2.2 Critical Sections & Multi-ISA Concurrency Invariants (`crates/moly-core/src/sync.rs`)

`IrqSpinLock<T>` protects shared state between preemptible tasks and hardware ISRs:
- On single-core MCUs without hardware atomic CAS (e.g., `riscv32imc`, where `target_has_atomic = "8"` is false), masking interrupts guarantees strict mutual exclusion.
- On ISAs with hardware CAS (e.g., **ARM Cortex-M3 `LDREXB/STREXB`**, **64-bit RISC-V `RV64IMAC`**, where `target_has_atomic = "8"` is true), `IrqSpinLock::lock()` performs real atomic `compare_exchange_weak` spinning.

> **Two Mandatory Concurrency Invariants (Battle-Tested on ARM Cortex-M3 & RV64)**:
> 1. **NEVER call an outer `hal::irq_restore(saved)` while an `IrqSpinLockGuard` is still in scope!** Always drop the lock guard in an inner block (clearing `locked = false`) BEFORE re-enabling interrupts. Otherwise, on any CPU with hardware CAS, a pending peripheral IRQ (such as an ARM CMSDK 1-byte UART0 RX burst) firing in the 2-instruction window between `cpsie i` and `drop(guard)` will spin-deadlock inside the ISR forever.
> 2. **NEVER attach `options(nomem)` to `irq_save_disable()` or `irq_restore()`** in any `moly-arch-*` crate, and always pair them with `core::sync::atomic::compiler_fence(Ordering::SeqCst)` so LLVM cannot hoist or sink critical-section memory operations across interrupt masking boundaries.

### 2.3 Dynamic Kernel Heap (`crates/moly-core/src/mm/heap.rs`)

- First-fit free-list allocator with immediate forward/backward coalescing wrapped in `IrqSpinLock` as `#[global_allocator]`.
- Memory range is supplied by each board's `BoardOps::heap_region()` (`249 KiB` on ESP32-C3, `256 KiB` on MPS2-AN385 and SiFive U540). Verified online via `mem test`.

### 2.4 Power-Loss-Safe Persistence (`kv.rs` & `fs.rs`)

1. **Flash KV (`crates/moly-core/src/kv.rs`)**:
   - Magic `0x4D4F_4C59 ("MOLY")`, version `1`, `4 KiB` sector + 16-byte header with CRC32; max key 64 B, max value 256 B.
2. **`MolyFS v2` (`crates/moly-core/src/fs.rs`)**:
   - Magic `0x4D46_5332 ("MFS2")`, version `2`, built on **`16 KiB` allocation units** (`4 × 4 KiB` Flash sectors) with **`1..=4` contiguous multi-slot extents** (up to **`65,408 B`** per file; `64` slots = `1,024 KiB` @ `0x300000` on ESP32-C3).
   - **Full Occupancy Bitmap + 4 KiB Streaming Copy-on-Write**: Allocates disjoint contiguous runs using a full multi-slot occupancy bitmap, streams writes in 4 KiB sector chunks (4 KiB peak scratch RAM even for 64 KiB files), commits the 128 B CRC32 header LAST, and invalidates all slots of the replaced extent. Boot uses a 3-pass descending-`seq` mount immune to power cuts and continuation-slot false headers.
   - **Modular Cargo `[features]`**: `moly-core` defines `default = ["shell", "repl", "mapp"]` (`repl` implies `shell`; `mapp` runs standalone headless). Measured on ARM Cortex-M3: `--no-default-features` bare microkernel `.text` is **`28.7 KiB`**, headless `--features mapp` is **`88.5 KiB`**.

### 2.5 Rust-Lite Engine (`crates/moly-core/src/repl/`)

- Compact 3-stage pipeline: `lexer.rs` (with line spans) → `parser.rs` (hybrid statement + flat Pratt precedence-climbing expression parser bounded to depth 32) → `eval.rs`.
- Loops, sleeps, and blocking I/O check `uart::foreground_cancel_flag()` (`Ctrl+C`) and `task::is_current_cancelled()` (`kill`), ensuring instant cooperative cancellation with full heap cleanup.

---

## 3. Frozen `HAL v1` ABI Specification (`MOLY_HAL_ABI_V1`)

Defined in `crates/moly-core/src/hal.rs`. Every BSP calls `moly_core::hal::register_board(&BOARD)` at boot, which asserts `abi_version == MOLY_HAL_ABI_V1 (0x0001_0000)`.

### 3.1 `BoardCaps` Bitmask

| Bit | Constant | Capability / Sub-Table |
| :---: | :--- | :--- |
| `0` | `BoardCaps::GPIO` | `GpioOps` basic digital I/O |
| `1` | `BoardCaps::GPIO_EXTI` | `GpioOps::set_irq` hardware edge interrupts |
| `2` | `BoardCaps::UART1` | `Uart1Ops` auxiliary UART |
| `3` | `BoardCaps::SPI` | `SpiOps` hardware SPI master |
| `4` | `BoardCaps::PWM` | `PwmOps` hardware PWM / servo |
| `5` | `BoardCaps::I2C` | `I2cOps` hardware I2C master |
| `6` | `BoardCaps::ADC` | `AdcOps` hardware ADC |
| `7` | `BoardCaps::FLASH_KV` | `FlashOps::kv_region` persistent KV partition |
| `8` | `BoardCaps::FLASH_FS` | `FlashOps::fs_region` `MolyFS` partition |
| `9` | `BoardCaps::WDT` | `WdtOps` hardware watchdog |
| `10` | `BoardCaps::WIFI` | `WirelessOps` Wi-Fi STA |
| `11` | `BoardCaps::NET` | `WirelessOps` UDP / HTTP / SNTP |
| `12` | `BoardCaps::MQTT` | `WirelessOps` MQTT 3.1.1 |
| `13` | `BoardCaps::BLE` | `WirelessOps` BLE scanner |

### 3.2 13 Mandatory Core Hooks (Minimal Bring-Up Set)

Implementing just these 13 function pointers brings up the full preemptive kernel, Shell, IPC, JSON, JSONL `evt`, and Rust-Lite REPL on any new chip:

| Group | Signature | Responsibility |
| :--- | :--- | :--- |
| Board & Heap | `info: fn() -> BoardInfo` | Static board name, ISA string, CPU MHz, SRAM KiB, tick Hz, GPIO count |
| | `heap_region: fn() -> (usize, usize)` | Physical `(heap_start, heap_len)` range |
| CPU Arch | `irq_save_disable: fn() -> usize` | Mask global interrupts, return prior state (**with memory barrier**) |
| | `irq_restore: fn(usize)` | Restore prior interrupt state (**with memory barrier**) |
| | `wait_for_event: fn()` | Low-power `wfi` |
| | `trigger_yield: fn()` | Request reschedule (`ecall` on RISC-V, `PendSV` on ARM) |
| | `init_task_stack: fn(usize, usize, usize) -> usize` | Craft initial exception frame (`entry`, `arg`, `exit_trampoline`) |
| | `start_first_task: fn(usize) -> !` | Load initial task context and enter thread execution |
| Clock & RNG | `now_us: fn() -> u64` | Monotonic microsecond timestamp (must never jump backward) |
| | `hw_rand_u32: fn() -> u32` | Hardware TRNG (or `xorshift32` PRNG fallback) |
| Console | `uart_write_byte: fn(u8)` | Polled TX byte on primary console |
| | `uart_read_byte: fn() -> Option<u8>` | Non-blocking RX byte read (RX ISR must invoke `moly_core::uart::on_rx_irq()`) |
| Reset | `reboot: fn() -> !` | Hardware reset (`SYSRESETREQ`, WDT, or safe halt) |

### 3.3 9 Optional Peripheral Sub-Tables

`BoardOps` carries 9 independent `Option<&'static ...Ops>` fields: `gpio`, `uart1`, `spi`, `pwm`, `i2c`, `adc`, `flash` (including `FlashGeometry { sector_size, write_align, erased_byte }`), `wdt`, and `wireless`. Any `None` entry automatically degrades cleanly with `"<subsystem> unsupported on this board"` and zero panics.

---

## 4. CPU Architecture Layer (`moly-arch-*`)

| Arch Crate | Target Triple | Context-Switch Mechanism | Key Design Points |
| :--- | :--- | :--- | :--- |
| **`moly-arch-riscv32`** | `riscv32imc-unknown-none-elf` | M-Mode trap vector + synchronous `ecall` yield | 32-bit `sw`/`lw` `TrapFrame` (32 GPRs + `mepc`/`mstatus`); `mscratch` isolates ISR stack |
| **`moly-arch-riscv64`** | `riscv64imac-unknown-none-elf` | M-Mode 64-bit trap vector + `sd`/`ld` frame | 272-byte 16-byte-aligned 64-bit `TrapFrame`; multi-hart SoCs boot on Hart 0 while parking secondary harts in `wfi` |
| **`moly-arch-arm-cm`** | `thumbv7m-none-eabi` | ARMv7-M `MSP`/`PSP` split + `SysTick` (`0x80`) + `PendSV` (`0xFF`) | Tasks run in Thread Mode on `PSP`; exceptions run on `MSP`; `PendSV_Handler` starts with `cpsid i`, saves/restores `r4-r11` on `PSP`, and returns via `bx 0xFFFFFFFD` |

---

## 5. Chip-Agnostic Network Stack (`moly-net`) & C-RTOS OSAL (`moly-osal`)

### 5.1 Plugging Any Ethernet / Wi-Fi PHY Into `crates/moly-net` (4 Functions)

Boards never rewrite TCP/IP, DHCPv4, DNS, UDP, HTTP/1.1, SNTP, or MQTT 3.1.1. Simply supply a 4-function L2 Ethernet frame `LinkOps` table and call `moly_net::ensure_started(&MY_LINK)`:

```rust
static MY_LINK: moly_net::LinkOps = moly_net::LinkOps {
    is_link_up: my_phy_link_up,     // fn() -> bool
    pop_rx_frame: my_rx_pop,        // fn() -> Option<Vec<u8>>
    tx_frame: my_tx_send,           // fn(&[u8]) -> Result<(), &'static str>
    mac_addr: my_mac_addr,          // fn() -> [u8; 6]
};
```

Works identically for on-chip Wi-Fi MACs (ESP32-C3/C6), external Wi-Fi co-processors (RP2040-W / CYW43439), or SPI Ethernet controllers (W5500/ENC28J60).

### 5.2 Integrating Vendor Closed-Source C Radio SDKs via `crates/moly-osal`

Vendor radio blobs (Espressif `esp-wifi-sys`, Bouffalo BL616, Realtek RTL8720, Nordic SoftDevice) typically expect FreeRTOS-style OS primitives. `moly-osal` implements those primitives once on top of `moly-core` with zero chip dependencies:
- C heap shims (`malloc`, `free`, `calloc`, `realloc`, `zalloc`) with 8-byte magic guard headers
- Standard C string/time shims (`strdup`, `strnlen`, `strrchr`, `atoi`, `strcasecmp`, `gettimeofday`, `sleep`, `usleep`)
- 0%-CPU blocking Counting Semaphores (+ `*_from_isr`), Recursive & Non-Recursive Mutexes, Byte Ring Queues (+ `*_from_isr`), Event Groups, Thread Semaphores, Software Timer Wheel (`sw_timer_*`), and C-ABI task spawn/delete.
- Bind the board ISR yield callback via `moly_osal::register_isr_yield_hook(board_isr_yield)` — shrinking ESP32-C3's entire radio compatibility glue (`boards/esp32c3/src/radio/compat.rs`) to just **109 lines**.

---

## 6. Step-by-Step Porting Playbook: Adding a New Chip or ISA

Validated across **ARM Cortex-M3** and **64-bit SiFive Freedom U540** (passed 25/25 on First-Shot blind simulation):

1. **Choose or Create CPU Arch Layer**:
   - Reuse `moly-arch-riscv32`, `moly-arch-riscv64`, or `moly-arch-arm-cm` directly if matching ISA; otherwise create `crates/moly-arch-<isa>/` obeying Section 2.2's critical-section invariants.
2. **Create `boards/<board-name>/`**:
   - Clone the closest blueprint:
     - 32-bit RISC-V minimal: `boards/qemu-virt/src/main.rs` (~318 lines)
     - ARM Cortex-M3 Thumb-2: `boards/mps2-an385/src/main.rs` (~293 lines)
     - 64-bit RISC-V + hardware `GpioOps`: `boards/sifive-u/src/main.rs` (~450 lines)
     - Full IoT MCU (all 9 sub-tables): `boards/esp32c3/src/main.rs`
   - For XIP Flash MCUs, ensure `Reset_Handler` copies `.data` (LMA→VMA) and zeros `.bss`, and `linker.ld` exports aligned `_boot_stack_top`, `_heap_start`, and `_heap_end`.
3. **Register `BoardOps` (`MOLY_HAL_ABI_V1`)** and call `moly_core::start(moly_app::init)`.
4. **Wire Tooling & Regression Gate**:
   - Add `--board <name>` to `run.sh`, register in `tools/moly-studio/server.py` and `index.html`, and add `test-<board>.sh` covering boot, `HAL v1`, heap zero-leak, 1000 Hz preemption, REPL, graceful degradation, AND **multi-byte TCP/UART burst stress**.

---

## 7. Moly Studio v1.0.0 Architecture & REST / WebSocket / RPC Protocol

### 7.1 Design Overview

- **Backend** ([tools/moly-studio/server.py](../tools/moly-studio/server.py)): Single-file Python FastAPI + `uvicorn` + `pyserial` + `esptool`, listening on `0.0.0.0:8765` (UI at `http://127.0.0.1:8765`, LAN OTA server at `http://<LAN-IP>:8765/ota/<file>`).
- **Frontend** (`tools/moly-studio/static/`): Zero-build, zero-CDN vanilla HTML/CSS/JS (`app.js` handles terminal, flashing, MolyFS, tasks, and ZH/JA/EN i18n; `iot_v1.js` handles HAL v1 capability probing, wireless UI, LAN OTA, and the HTML5 Canvas telemetry chart).

### 7.2 Silent Serial RPC & Credential Privacy

- `TerminalBridge` serializes RPC commands via `_rpc_lock` with `_rpc_suppress_ui = True` so machine framing never clutters the user's terminal.
- **Zero-Cleartext Credential Path**: Wi-Fi and MQTT passwords travel over local POST JSON → silent serial RPC and are never echoed to the terminal DOM, exported logs, or disk files.
- **`MolyFS` Wire Protocol**:
  - Directory listing: `fs ls --raw` → `MFS_LS_BEGIN` / `S <used> <max> <used_b> <total_b>` / `F <name> <size> <flags> <crc32>` / `MFS_LS_END`.
  - File upload: `fs upload <name> [auto]` → chunked Base64 lines → `EOF <CRC32_HEX>` → `MFS_UPLOAD_OK`.

### 7.3 REST & WebSocket Endpoint Reference

| Method / Protocol | Endpoint | Description |
| :--- | :--- | :--- |
| `GET` | `/api/info` | Studio version, local OS version, LAN IP, QEMU & terminal status |
| `GET` | `/api/board/info` | Auto-probed OS version, `HAL ABI`, and active `BoardCaps` |
| `GET` | `/api/ports` · `/api/firmware` | Enumerate serial ports and local/downloaded `.bin` firmware images |
| `GET` / `POST` | `/api/qemu/status` · `/start` · `/stop` | Control local WSL2 QEMU (supports automatic board hot-switching) |
| `GET` / `POST` | `/api/fs/list` · `/upload` · `/download` · `/delete` · `/autorun` · `/run` · `/stop` | Full `MolyFS` CRUD and task launch/stop |
| `GET` / `POST` | `/api/tasks` · `/api/tasks/action` · `/api/tasks/stop_all` | Live task telemetry and pause/resume/kill controls |
| `GET` / `POST` | `/api/wireless/status` · `/wifi/scan` · `/wifi/connect` · `/wifi/off` · `/ntp` · `/ble/scan` | Wireless control (`wifi/connect` supports `from_kv: true`; `ble/scan` auto-releases Wi-Fi) |
| `POST` | `/api/wireless/mqtt/connect` · `/pub` · `/sub` · `/recv` · `/close` | MQTT 3.1.1 client controls |
| `POST` / `GET` | `/api/ota/push` · `/ota/{filename}` | Stage file on LAN HTTP server and trigger wireless `fs fetch` |
| `POST` | `/api/github/check` · `/api/github/download` | Query GitHub Releases and download official `.bin` assets |
| `WebSocket` | `/ws/terminal` · `/ws/flash` · `/ws/build` | Bidirectional serial/TCP stream, flashing progress, and WSL2 build logs |

### 7.4 Live JSONL Telemetry Event Format (`evt`)

Any single-line JSON object emitted over serial containing `ts_us`, `ts_ms`, or `topic` is automatically parsed by `iot_v1.js` to plot numeric fields (or numeric strings) in real time:

```json
{"ts_us":48291000,"epoch_s":1798359947,"topic":"dht20","temp_c":"21.6","rh_pct":"42.8"}
```

---

## 8. Build System, 5 Verification Gates & Release Hygiene

### 8.1 Toolchain Requirements (WSL2 Ubuntu 22.04)

- Rust targets:
  ```bash
  rustup target add riscv32imc-unknown-none-elf riscv64imac-unknown-none-elf thumbv7m-none-eabi
  ```
- Tools: `espflash`, Espressif `qemu-system-riscv32`, upstream `qemu-system-riscv32`, `qemu-system-riscv64`, and `qemu-system-arm`.
- **WSL2 Stability Rule**: Always set `export CARGO_TARGET_DIR="$HOME/.cache/moly-os-target"` (native ext4) to avoid intermittent `build_script_build` SIGSEGVs on Windows 9P `/mnt/` mounts. All repository scripts set this automatically.

### 8.2 5 Mandatory Pre-Release Verification Gates

```bash
bash check-arch.sh       # Gate 1: 20 static checks (zero chip leakage, HAL v1, pure English kernel, zero secrets)
bash test.sh             # Gate 2: ESP32-C3 (RV32IMC) build + 47 automated QEMU tests
bash test-virt.sh        # Gate 3: QEMU RISC-V 32 virt — 23 cross-chip tests
bash test-arm-cm3.sh     # Gate 4: ARM Cortex-M3 (Thumb-2) — 23 cross-ISA tests
bash test-sifive-u.sh    # Gate 5: 64-bit SiFive FU540 (RV64IMAC) — 25 cross-width + real GPIO tests
```

### 8.3 Open-Source Licensing & GitHub Actions CI / Releases

- Moly OS is dual-licensed under **`MIT OR Apache-2.0`** (see `LICENSE-MIT` and `LICENSE-APACHE`).
- Every push and pull request runs `.github/workflows/release.yml`: executing `check-arch.sh` (20 architecture & hygiene checks), live multi-architecture QEMU regression suites (`test-virt.sh`, `test-arm-cm3.sh`, `test-sifive-u.sh`), `moly-board-esp32c3` release build & packaging, and Moly Studio syntax verification.
- Pushing any `v*` tag (e.g., `git tag v1.0.0 && git push origin v1.0.0`) automatically publishes a GitHub Release with pre-built `moly-esp32c3-flash.bin`, `moly-esp32c3.elf`, and `SHA256SUMS.txt` for one-click download in Moly Studio.
