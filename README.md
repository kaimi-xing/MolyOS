<p align="center">
  <img src="assets/moly-logo.svg" width="96" height="96" alt="Moly OS Logo" />
</p>

<h1 align="center">Moly OS</h1>

> **A bare-metal, cross-architecture preemptive IoT operating system in pure `no_std` Rust — featuring a 1000 Hz scheduler (`28.7 KiB` bare microkernel), native single-chip Wi-Fi / HTTPS & MQTTS (pure-Rust TLS 1.3) / BLE 5.0 GATT NUS Wi-Fi provisioning (zero FreeRTOS / zero ESP-IDF), Dual-Slot A/B Kernel OTA & rollback, `MolyLink v1` CRC16 heterogeneous multi-MCU clustering, power-loss-safe `MolyFS v2` + `logbuf`, zero-dep Wasm32 `.mapp` sandbox + `moly-cli`, live Rust-Lite REPL, frozen `HAL v1` across 6 boards & 3 CPU ISAs, and the trilingual Moly Studio workbench.**

[![CI & Release](https://github.com/kaimi-xing/MolyOS/actions/workflows/release.yml/badge.svg)](https://github.com/kaimi-xing/MolyOS/actions/workflows/release.yml)
[![Version](https://img.shields.io/badge/version-v1.5.1-blue.svg)](https://github.com/kaimi-xing/MolyOS/releases)
[![DOI](https://zenodo.org/badge/DOI/10.5281/zenodo.25716295.svg)](https://doi.org/10.5281/zenodo.25716295)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-green.svg)](LICENSE-MIT)
[![HAL v1](https://img.shields.io/badge/HAL%20v1-RV32%20%7C%20ARM%20Cortex--M3%20%7C%20RV64-emerald.svg)](HAL_PORTING_GUIDE.md)
[![Moly Studio](https://img.shields.io/badge/Moly%20Studio-EN%20%7C%20中文%20%7C%20日本語-cyan.svg)](tools/moly-studio/)

**Documentation**: [How It Works (3-Min Story · EN)](docs/HOW_IT_WORKS_EN.md) · [3 分钟看懂核心原理 (中文)](docs/HOW_IT_WORKS_ZH.md) · [User Guide (EN)](docs/USER_GUIDE_EN.md) · [使用说明文档 (中文)](docs/USER_GUIDE_ZH.md) · [Developer & Porting Guide (EN)](docs/DEVELOPER_GUIDE_EN.md) · [开发与移植文档 (中文)](docs/DEVELOPER_GUIDE_ZH.md) · [Contributing](CONTRIBUTING.md)

---

## 90-Second Real-Silicon & Cross-Architecture Demo

*One-click ESP32-C3 flashing → 1000 Hz preemption → live Rust-Lite REPL servo/LED control → native Wi-Fi (zero FreeRTOS) + live ADC/DHT20 waveform chart → 204 ms cable-free LAN OTA → BLE 5.0 radar → ARM Cortex-M3 & 64-bit SiFive U540 hot-switch:*

https://github.com/user-attachments/assets/21610b41-a161-41ea-9694-bf820c041090

### Real-Silicon & 3-ISA Workbench Gallery (`v1.5.0`)

<p align="center">
  <img src="assets/showcase-studio-v15.png" width="100%" alt="Moly Studio v1.5.0 — Live ESP32-C3 Serial Console, 3-ISA MolyLink Virtual Bus (RV32 + ARM Cortex-M3 + RV64), and Standard Rust .mapp Editor" />
  <br />
  <em>Moly Studio v1.5.0 connected to real ESP32-C3 silicon (COM9) alongside the live 3-ISA MolyLink cluster (RV32 + ARM Cortex-M3 + 64-bit SiFive FU540) and standard <code>#![no_std]</code> Rust <code>.mapp</code> editor.</em>
</p>

<p align="center">
  <img src="assets/showcase-ble-gatt.png" width="72%" alt="iOS nRF Connect discovering MolyOS-BLE pure no_std Rust GATT Nordic UART Service" />
  <br />
  <em>Zero-NimBLE, zero-FreeRTOS pure <code>no_std</code> Rust BLE 5.0 ATT/GATT server (Nordic UART Service) discovered and provisioned live from iOS nRF Connect.</em>
</p>

---

## Why Moly OS?

IoT microcontroller development usually forces a frustrating trade-off:
- **Scripting runtimes (MicroPython / CircuitPython)** feel great for quick experiments, but suffer from single-threaded blocking, GC pauses, and weak hard-real-time concurrency.
- **Traditional bare-metal C / RTOS firmware** is fast and deterministic, but forces a slow edit → compile → flash → reboot cycle just to toggle a pin, tune a servo angle, or test an MQTT payload.

**Moly OS v1.5.1 aims to combine both worlds cleanly in `no_std` Rust:**

1. **Deterministic 1000 Hz Preemptive Microkernel (`28.7 KiB` Bare Footprint)**: 5 priority levels + 5 ms round-robin slicing, coalescing dynamic heap, zero GC pauses, verified **0-byte leak** teardown, and compile-time Cargo `[features]` (`shell` / `repl` / `mapp` / `tls`).
2. **Heterogeneous Multi-MCU Clustering (`MolyLink v1` CRC16) & Studio 3-ISA Virtual Bus**: Connect ESP32-C3 (RV32), ARM Cortex-M3/M4/M33 (STM32 Nucleo-64 / Raspberry Pi Pico 2 / MPS2-AN385), and 64-bit SiFive RV64 over 3-wire `UART1` (or Moly Studio's zero-wire Virtual Crossbar Bus) for peer discovery, remote hardware GPIO RPC, and telemetry fan-in straight to `MolyFS v2` `logbuf` — proven live with **3 simultaneous CPU ISAs** in [`test-cluster.sh`](test-cluster.sh)!
3. **Pure `no_std` Rust TLS 1.3 (`https://`/`mqtts://`), Dual-Slot A/B Kernel OTA & BLE GATT NUS**: Zero C crypto or BLE host stacks (no mbedTLS, no NimBLE, no FreeRTOS). Features 0 B idle TLS RAM overhead, brick-proof `ota_0`/`ota_1`/`otadata` streaming kernel upgrades + rollback, `wifi ensure` + `logbuf` offline ring spooling, and phone Wi-Fi provisioning over BLE Nordic UART Service (`ble gatt on`).
4. **Write Once, Self-Organize Everywhere — Wasm32 `.mapp` Sandbox + `moly-sdk` + `moly-cli`**: Compile standard multi-file `#![no_std] #![forbid(unsafe_code)]` Rust Cargo projects into compact `.mapp` binaries with full peripheral, IPC, `MolyLink`, HTTPS/MQTTS, `logbuf`, and runtime `board::caps()` introspection across all 6 target boards.

---

## Choose Your Workflow in 30 Seconds (L1 → L2 → L3)

New to Moly OS? Start at whichever tier matches your task — no lock-in:

| Tier | Best For | Language | Needs Rust Installed? | Deployment |
| :--- | :--- | :--- | :---: | :--- |
| **L1: Plug & Probe** | Instant pin toggling, I2C scanning, Wi-Fi/BLE/power checks | `moly>` / `repl>` | No | Type live over USB serial |
| **L2: Zero-Reflash Glue** | 10–100 line sensor loggers, autorun IoT loops, BLE→Wi-Fi batching | `.moly` *(lightweight Rust-Lite, like MCU `bash`)* | No | 76 ms serial upload or 200 ms LAN OTA |
| **L3: Native Rust Apps** | Heavy protocols, multi-file Cargo projects, `crates.io` `no_std` libraries, cross-chip self-organizing nodes | Standard `no_std` Rust (`moly-sdk`) | Yes (`cargo`) | **Studio 🦀 Build & Run** or **`moly-cli`** (`moly.py push . --port COM9 --run`, up to 64 KiB `.mapp` across all 4 chips!) |

---

## Verified Cross-Chip Matrix (`v1.5.1` — 6 Boards Across 3 CPU ISAs)

| Target Board | CPU ISA | Peripherals & Capabilities | Verification |
| :--- | :--- | :--- | :---: |
| **Espressif ESP32-C3** *(Real XIAO Silicon + QEMU)* | 32-bit RISC-V (`riscv32imc`, 160 MHz) | All 11 `HAL v1` sub-tables + TLS 1.3 + Dual-Slot A/B OTA + BLE GATT NUS + `MolyFS v2` + `MolyLink` `GATEWAY` | **60/60 QEMU + 8/8 Cluster + Real Silicon** |
| **QEMU RISC-V 32 `virt`** | 32-bit RISC-V (`riscv32imc`) | Core 13 hooks + Wasm32 `.mapp` RAM stream, trap isolation & `WORKER` role | **28/28 CI** |
| **ARM V2M-MPS2 AN385** | 32-bit ARM Cortex-M3 (`thumbv7m`, 25 MHz) | Core 13 hooks + IRQ `UART1` + `MolyLink` + Wasm32 `.mapp` `WORKER` | **28/28 CI + 8/8 Cluster** |
| **SiFive Freedom U540** | 64-bit RISC-V (`riscv64imac`, 1 GHz) | Core 13 hooks + 16-pin `GPIO0` + IRQ `UART1` + `MolyLink` remote GPIO RPC + `.mapp` `WORKER` | **30/30 CI + 8/8 Cluster** |
| **STM32 Nucleo-64** *(F401RE/F411RE/F446RE)* | 32-bit ARM Cortex-M4 (`thumbv7m`, 16 MHz HSI) | ST-LINK `USART2` console + `USART1` `MolyLink` + 48-pin `GPIOA/B/C` (`LD2=PA5`) | **CI `-D warnings` Build Verified** |
| **Raspberry Pi Pico 2** *(RP2350)* | 32-bit ARM Cortex-M33 (`thumbv7m`, 12 MHz XOSC) | Native `PICOBIN IMAGE_DEF` + PL011 `UART0/1` `MolyLink` + 30-pin SIO `GPIO0..29` (`GP25` LED) | **CI `-D warnings` Build Verified** |

### Modular Kernel Profiles (Measured on ARM Cortex-M3 `thumbv7m-none-eabi`)

`moly-core` exposes opt-in Cargo `[features]` (`default = ["shell", "repl", "mapp"]`, statically gated in CI):

| Build Profile | Cargo Flags | Flash `.text` | Use Case |
| :--- | :--- | ---: | :--- |
| **Bare Microkernel** | `--no-default-features` | **`28.7 KiB`** | Ultra-slim 1000 Hz RTOS + heap + IPC + HAL v1 + MolyFS v2 |
| **Headless `.mapp` Node** | `--no-default-features --features mapp` | **`88.5 KiB`** | Production / field sensor nodes auto-running sandboxed Rust `.mapp` |
| **Shell-Only Node** | `--no-default-features --features shell` | **`111.9 KiB`** | Interactive CLI diagnostics without script/Wasm runtimes |
| **Full Dev Edition** | *(default)* | **`218.2 KiB`** | Interactive Shell + Rust-Lite REPL + Wasm32 `.mapp` sandbox |

---

## Real-Silicon Benchmarks (Seeed Studio XIAO ESP32-C3)

- **Cold Wi-Fi RF Calibration + WPA2 + DHCPv4 Lease**: `4.76 s` (`wifi save` + 0-arg `wifi connect` reconnects straight from Flash KV)
- **SNTP Network Time Sync (`pool.ntp.org`)**: `0.24 s`
- **Public DNS + TCP + HTTP/1.1 GET**: `0.34 s – 0.76 s`
- **Cable-Free LAN HTTP OTA (`fs::fetch` + CRC32 Flash commit)**: `0.23 s – 1.2 s`
- **Bidirectional MQTT 3.1.1 Cloud Control** (cloud JSON → real LED + SG90 servo → ACK): `0.43 s`
- **Native BLE 5.0 Active Scan (2.5–3.0 s)**: 14–19 real devices discovered with automatic Wi-Fi ↔ BLE radio handoff
- **Heap After Full Wireless Cloud Loop**: `~221 KiB` free out of `249 KiB` (0-byte leak)

---

## Layered Architecture

> **Prefer a 3-minute intuitive walkthrough over raw code?** Read **[How Moly OS Works: The 5 Hearts Explained](docs/HOW_IT_WORKS_EN.md)** ([中文版](docs/HOW_IT_WORKS_ZH.md)) — covering the "Police Raid" ISR rule, the "Truman Show" Wi-Fi shim, the 4-label `LinkOps` machine, Copy-on-Write `MolyFS v2`, and the universal Wasm32 `.mapp` game cartridge.

```text
MolyOS/
├── crates/
│   ├── moly-core/           # 100% chip-agnostic kernel (1000 Hz scheduler, heap, IPC, MolyFS, KV, JSON, evt, Shell, Rust-Lite REPL)
│   ├── moly-net/            # 100% chip-agnostic network stack (smoltcp TCP/IP, DHCPv4, DNS, UDP, HTTP/HTTPS TLS 1.3, SNTP, MQTT/MQTTS via 4-fn LinkOps)
│   ├── moly-osal/           # 100% chip-agnostic C-RTOS OSAL (C heap, semaphores, recursive mutexes, queues, sw-timers, C tasks)
│   ├── moly-arch-riscv32/   # 32-bit RISC-V (RV32IMC) M-mode trap vector & context switch
│   ├── moly-arch-riscv64/   # 64-bit RISC-V (RV64IMAC) M-mode 64-bit trap vector & context switch
│   ├── moly-arch-arm-cm/    # ARM Cortex-M3/M4 (Thumb-2) MSP/PSP split, SysTick & PendSV context switch
│   ├── moly-app/            # Built-in diagnostic workloads (beacon, stress, pipe)
│   └── moly-sdk/            # Safe `#![no_std]` Rust SDK for zero-reflash cross-ISA `.mapp` apps
├── examples/
│   ├── mapp-hello/          # Standard safe Rust `.mapp` demo (4.8 KiB, runs on all 4 chips!)
│   ├── mapp-trap-test/      # Sandbox panic/fault-isolation verification app (2.6 KiB)
│   ├── mapp-mesh-node/      # Cross-chip self-organizing `.mapp` (board::caps + IPC + UART1 peer, 7.5 KiB)
│   └── mapp-field-node/     # Store-and-forward IoT field node (`logbuf` + `wifi_ensure` + HTTPS TLS 1.3, 9.0 KiB)
├── boards/
│   ├── esp32c3/             # Full IoT BSP (all 11 HAL v1 sub-tables, Dual-Slot A/B OTA, BLE GATT NUS, TLS 1.3)
│   ├── qemu-virt/           # Minimal 13-hook RISC-V 32 reference BSP (~315 lines)
│   ├── mps2-an385/          # ARM Cortex-M3 + IRQ UART1 MolyLink Worker BSP
│   ├── sifive-u/            # 64-bit RISC-V + 16-pin GPIO0 + IRQ UART1 MolyLink Worker BSP
│   ├── stm32f4-nucleo/      # STM32F4 Nucleo-64 bare-metal BSP (ST-LINK USART2, USART1 MolyLink, GPIOA/B/C)
│   └── rp2350-pico2/        # Raspberry Pi Pico 2 (RP2350 PICOBIN, PL011 UART0/1 MolyLink, SIO GPIO0..29)
├── tools/
│   ├── moly-studio/         # Zero-build trilingual (EN/中文/日本語) FastAPI + HTML5 Workbench + 3-ISA Virtual Bus
│   └── moly-cli/            # Standalone CLI (`moly.py new | build | push | info`) for multi-file Cargo `.mapp` projects
├── docs/                    # Complete bilingual User Guides & Developer/Porting Guides
├── check-arch.sh            # 26-check static architecture & hygiene guard
└── test*.sh                 # Automated single-board & 3-ISA cluster (`test-cluster.sh`) QEMU regression suites
```

---

## Quick Start

### Option A: Flash Pre-Built ESP32-C3 Firmware with Moly Studio (No Rust Required)

Requires **Python 3.10+**:

```bash
pip install -r tools/moly-studio/requirements.txt
python tools/moly-studio/server.py
# Open http://127.0.0.1:8765 (Windows users can also double-click moly-studio.bat)
```

1. Open **3. GitHub Updates** → click **Check** → **Download** the latest `moly-esp32c3-flash.bin` from [GitHub Releases](https://github.com/kaimi-xing/MolyOS/releases).
2. Plug in your ESP32-C3 over USB-C, pick the starred **`ESP32-C3 Native USB-JTAG`** COM port, and click **⚡ Flash to ESP32-C3**.
3. Explore **Files**, **Tasks**, **Wireless** (masked Wi-Fi provisioning + one-click **Use KV** + NTP + BLE 5.0 radar + MQTT 3.1.1), **📡 LAN OTA**, and the live HTML5 Canvas **Chart**!

### Option B: Build & Simulate All 4 Architectures from Source (Linux / macOS / WSL2)

```bash
# 1. Install cross-compilation targets
rustup target add riscv32imc-unknown-none-elf riscv64imac-unknown-none-elf thumbv7m-none-eabi wasm32-unknown-unknown

# 2. Run static architecture guard (26 checks)
bash check-arch.sh

# 3. Build cross-ISA Rust .mapp fixtures & run all 5 QEMU test suites (180/180)
(cd examples/mapp-hello && cargo build --release)
(cd examples/mapp-trap-test && cargo build --release)
(cd examples/mapp-mesh-node && cargo build --release)
(cd examples/mapp-field-node && cargo build --release)
bash test-virt.sh        # QEMU RISC-V 32 virt (28/28)
bash test-arm-cm3.sh     # ARM Cortex-M3 MPS2-AN385 (28/28)
bash test-sifive-u.sh    # 64-bit SiFive FU540 (30/30)
bash test.sh             # ESP32-C3 full suite (60/60, requires espflash + Espressif QEMU)
bash test-cluster.sh     # 3-ISA heterogeneous MolyLink cluster (8/8)

# 4. Scaffold, build, and push a multi-file Rust `.mapp` project from the terminal
python tools/moly-cli/moly.py new my-node
python tools/moly-cli/moly.py push my-node --port COM9 --run
```

---

## Live Taste: Standard Safe Rust `.mapp` (L3) & Lightweight `.moly` (L2)

**L3 — Standard Safe Rust (`examples/mapp-hello/src/lib.rs`, compiles to 4.8 KiB `.mapp` and runs identically across ESP32-C3, ARM Cortex-M3, and 64-bit RISC-V):**

```rust
#![no_std]
#![forbid(unsafe_code)]

use moly_sdk::{evt, println, sys, time};

moly_sdk::app!(main);

fn main() -> i32 {
    let raw: f64 = 2500.0;
    let deg = ((raw - 1340.0) * 180.0 / 1760.0) as i64;
    println!("[rust-mapp] deg={} rand=0x{:08x}", deg, sys::rand_u32());
    evt::kv_i64("rust_mapp", "deg", deg);
    time::sleep_ms(50);
    42
}
```

**L2 — Zero-Toolchain `.moly` Glue Script (runs live over serial or LAN OTA):**

```rust
// Auto-boot Wi-Fi + NTP + live JSONL telemetry (plotted automatically in Moly Studio)
wifi::connect()                      // 0-arg auto-loads saved Flash KV credentials!
time::sync()                         // Sync real Unix epoch via SNTP

i2c::on(6, 7, 100000)
loop {
    try {
        i2c::write(0x38, "AC 33 00")
        time::sleep(85)
        let raw = i2c::read(0x38, 7)
        let b1 = hex::byte(raw, 1); let b2 = hex::byte(raw, 2)
        let b3 = hex::byte(raw, 3); let b4 = hex::byte(raw, 4); let b5 = hex::byte(raw, 5)
        let rh10 = (((b1 << 12) | (b2 << 4) | (b3 >> 4)) * 1000) / 1048576
        let t10  = ((((b3 & 0x0F) << 16) | (b4 << 8) | b5) * 2000) / 1048576 - 500
        evt::kv("dht20", "temp_c", str(t10/10) + "." + str(t10%10), "rh_pct", str(rh10/10) + "." + str(rh10%10))
    } catch e {
        print("[dht20] retry:", e)
    }
    time::sleep(2000)
}
```

---

## Port Moly OS to Your Favorite Chip!

Porting Moly OS to a new MCU or SoC takes **~250–450 lines of Rust** without touching `crates/moly-core`. Check out:
- [Developer & Porting Guide (English)](docs/DEVELOPER_GUIDE_EN.md) / [开发与移植文档 (中文)](docs/DEVELOPER_GUIDE_ZH.md)
- [Quick HAL v1 Porting Blueprint](HAL_PORTING_GUIDE.md)
- [Contributing Guidelines](CONTRIBUTING.md)

Ideas for community board ports: **STM32F4 / STM32H7**, **RP2040 / RP2350 (Pico W)**, **ESP32-C6 / ESP32-S3**, **CH32V307**, **nRF52840**, **Kendryte K210 / Sophgo SG2000** — open a **[Board Port]** issue or PR anytime!

---

## License

Dual-licensed under either of:
- **MIT License** ([LICENSE-MIT](LICENSE-MIT))
- **Apache License, Version 2.0** ([LICENSE-APACHE](LICENSE-APACHE))

at your option.
