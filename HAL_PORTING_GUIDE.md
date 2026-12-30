# Moly OS HAL v1 Porting Guide (`v1.6.2`)

> **How to port Moly OS to a brand-new microcontroller or SoC in ~200–580 lines of Rust — without modifying a single line of `moly-core`.**

Moly OS `v1.6.2` targets **8 distinct boards across 4 CPU architectures** (32-bit RISC-V `RV32IMC`, 64-bit RISC-V `RV64IMAC`, 32-bit ARM Cortex-M3/M4/M4F/M33 `Thumb-2`, and 32-bit ARM Cortex-M0+ `ARMv6-M Thumb-1`) — including **3 heterogeneous real-silicon verified boards** (Seeed Studio XIAO ESP32-C3, Raspberry Pi Pico WH, and Seeed Studio XIAO BLE nRF52840) — sharing the exact same unmodified kernel crate (`crates/moly-core`).

---

## 1. Layered Architecture Overview

```text
┌─────────────────────────────────────────────────────────────────────────┐
│ Application Layer : Shell / Rust-Lite REPL / .moly / moly-app           │  100% chip-agnostic
├─────────────────────────────────────────────────────────────────────────┤
│ Core Kernel       : crates/moly-core (1000 Hz preemptive scheduler,     │  100% chip-agnostic
│                     heap, IPC, MolyFS, Flash KV, JSON, JSONL evt)       │  Zero PAC / MMIO deps
├─────────────────────────────────────────────────────────────────────────┤
│ Reusable Stacks   : crates/moly-net  (smoltcp TCP/IP/DHCP/DNS/HTTP/     │  100% chip-agnostic
│                                       SNTP/MQTT 3.1.1 via 4-fn LinkOps) │
│                     crates/moly-osal (C heap, semaphores, recursive     │  100% chip-agnostic
│                                       mutexes, queues, sw-timers, tasks)│
├────────────────────── Frozen HAL v1 (MOLY_HAL_ABI_V1) ──────────────────┤
│ CPU Arch Layer    : crates/moly-arch-riscv32 (RV32IMC M-mode trap/ecall)│  Per CPU ISA family
│                     crates/moly-arch-riscv64 (RV64 M-mode 64-bit trap)  │
│                     crates/moly-arch-arm-cm  (ARMv7-M SysTick + PendSV) │
├─────────────────────────────────────────────────────────────────────────┤
│ Board BSP Layer   : boards/esp32c3    | boards/qemu-virt                │  Per target board
│                     boards/mps2-an385 | boards/sifive-u                 │
│                     boards/stm32f4-nucleo | boards/rp2350-pico2         │
└─────────────────────────────────────────────────────────────────────────┘
```

---

## 2. The Frozen `HAL v1` Contract (`MOLY_HAL_ABI_V1`)

Every board registers a single `&'static BoardOps` struct via `moly_core::hal::register_board(&BOARD)` before calling `moly_core::start(moly_app::init)`.

`register_board()` asserts `ops.abi_version == MOLY_HAL_ABI_V1` (`0x0001_0000`).

### 2.1 Mandatory Core Hooks (13 functions)

A minimal bring-up board ONLY needs to implement these 13 core hooks:

| Group | Hooks | Notes |
| :--- | :--- | :--- |
| Metadata & Memory | `info`, `heap_region` | Return `BoardInfo` and `(heap_start, heap_len)` |
| CPU / Arch | `irq_save_disable`, `irq_restore`, `wait_for_event`, `trigger_yield`, `init_task_stack`, `start_first_task` | Reuse directly from `moly-arch-riscv32`, `moly-arch-riscv64`, or `moly-arch-arm-cm`! |
| Time & RNG | `now_us`, `hw_rand_u32` | Monotonic microsecond clock + hardware RNG or `xorshift32` PRNG |
| Primary Console | `uart_write_byte`, `uart_read_byte` | UART0 polled TX + IRQ-driven RX calling `moly_core::uart::on_rx_irq()` |
| Power | `reboot` | Hardware reset (`SYSRESETREQ`, WDT/PMIC reset, or safe halt) |

### 2.2 Optional Peripheral Sub-Tables (11 `Option<&'static ...Ops>`)

Every peripheral subsystem is an independent optional sub-table. Set any unavailable peripheral to `None` — `moly-core` automatically degrades cleanly with `"<subsystem> unsupported on this board"` and zero panics:

| Sub-table | Capability Flag | Reference Implementation |
| :--- | :--- | :--- |
| `gpio: Option<&'static GpioOps>` | `BoardCaps::GPIO` (+ `GPIO_EXTI`) | `boards/esp32c3/src/gpio.rs`, `boards/sifive-u/src/main.rs`, `boards/stm32f4-nucleo/src/main.rs`, `boards/rp2350-pico2/src/main.rs` |
| `uart1: Option<&'static Uart1Ops>` | `BoardCaps::UART1` | `boards/esp32c3/src/uart1.rs`, `boards/mps2-an385/src/main.rs`, `boards/sifive-u/src/main.rs` |
| `spi: Option<&'static SpiOps>` | `BoardCaps::SPI` | `boards/esp32c3/src/spi.rs` |
| `pwm: Option<&'static PwmOps>` | `BoardCaps::PWM` | `boards/esp32c3/src/pwm.rs` |
| `i2c: Option<&'static I2cOps>` | `BoardCaps::I2C` | `boards/esp32c3/src/i2c.rs` |
| `adc: Option<&'static AdcOps>` | `BoardCaps::ADC` | `boards/esp32c3/src/adc.rs` |
| `flash: Option<&'static FlashOps>` | `BoardCaps::FLASH_KV` / `FLASH_FS` | `boards/esp32c3/src/flash.rs` (declares `FlashGeometry`) |
| `wdt: Option<&'static WdtOps>` | `BoardCaps::WDT` | `boards/esp32c3/src/wdt.rs` |
| `wireless: Option<&'static WirelessOps>` | `WIFI` / `NET` / `MQTT` / `BLE` | `boards/esp32c3/src/radio/` + `crates/moly-net` |
| `power: Option<&'static PowerOps>` | `BoardCaps::POWER` | `boards/esp32c3/src/power.rs` |
| `ota: Option<&'static OtaOps>` | `BoardCaps::OTA` | `boards/esp32c3/src/ota.rs` |

---

## 3. Live Reference Blueprints

Pick the existing board closest to your target hardware and clone its structure:

1. **Minimal 32-bit RISC-V (NS16550A + CLINT + PLIC)**: [boards/qemu-virt/src/main.rs](boards/qemu-virt/src/main.rs)
2. **ARM Cortex-M3/M4 (Thumb-2 + NVIC + SysTick + PendSV + IRQ `UART1`)**: [boards/mps2-an385/src/main.rs](boards/mps2-an385/src/main.rs)
3. **Real-Silicon ARM Cortex-M4/M33 (`STM32 Nucleo-64` & `Raspberry Pi Pico 2`)**: [boards/stm32f4-nucleo/src/main.rs](boards/stm32f4-nucleo/src/main.rs), [boards/rp2350-pico2/src/main.rs](boards/rp2350-pico2/src/main.rs)
4. **64-bit Multi-Hart RISC-V + Hardware `GpioOps` & `Uart1Ops`**: [boards/sifive-u/src/main.rs](boards/sifive-u/src/main.rs)
5. **Full IoT MCU (All 11 Sub-Tables + 6-Sector COW KV + Dual-Slot A/B OTA + TLS 1.3 + BLE GATT)**: [boards/esp32c3/src/main.rs](boards/esp32c3/src/main.rs)

---

## 4. Adding Networking (`moly-net`) & Vendor C Radio Blobs (`moly-osal`)

### 4.1 Plugging in Ethernet or Wi-Fi via `moly-net` (4 functions!)

You NEVER need to rewrite TCP/IP, DHCPv4, DNS, UDP, HTTP/1.1, SNTP, or MQTT 3.1.1. Implement just 4 Ethernet L2 frame callbacks and hand them to `moly_net::ensure_started(&MY_LINK)`:

```rust
static MY_LINK: moly_net::LinkOps = moly_net::LinkOps {
    is_link_up: my_phy_link_up,
    pop_rx_frame: my_rx_pop,
    tx_frame: my_tx_send,
    mac_addr: my_mac_addr,
};
```

This works identically for SPI Ethernet (W5500/ENC28J60), external Wi-Fi co-processors (RP2040 Pico W / CYW43439), or on-chip Wi-Fi MACs (ESP32-C3 / ESP32-C6).

### 4.2 Integrating Vendor Closed-Source C Radio SDKs via `moly-osal`

If your chip ships a precompiled C radio library expecting FreeRTOS-style primitives (Espressif `esp-wifi-sys`, Bouffalo BL616, Realtek RTL8720, Nordic SoftDevice):
1. Add `moly-osal = { path = "../../crates/moly-osal" }` to your board's `Cargo.toml`.
2. Call `moly_osal::register_isr_yield_hook(my_board_isr_yield)` at boot.
3. Map the vendor's OSI function table directly onto `moly_osal::{malloc, free, semphr_*, mutex_*, queue_*, event_group_*, sw_timer_*, c_task_*}`. See [boards/esp32c3/src/radio/compat.rs](boards/esp32c3/src/radio/compat.rs) (only 109 lines!).

---

## 5. Mandatory Pre-Merge Verification Gate

Before opening a PR or releasing a new board, run the static architecture guard and your board's automated simulation/hardware test:

```bash
bash check-arch.sh       # 26-check guard: zero chip deps, HAL v1 ABI, pure English kernel, zero secrets
bash test.sh             # ESP32-C3 (RV32IMC, 60 tests)
bash test-virt.sh        # QEMU RISC-V 32 virt (RV32IMC, 28 tests)
bash test-arm-cm3.sh     # ARM Cortex-M3 MPS2-AN385 (Thumb-2, 28 tests)
bash test-sifive-u.sh    # SiFive Freedom U540 (RV64IMAC, 30 tests)
bash test-cluster.sh     # 3-ISA heterogeneous MolyLink cluster (8 tests)
```
