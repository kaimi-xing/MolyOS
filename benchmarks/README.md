# Moly OS `v1.6.0` Real-Silicon Evaluation & Benchmark Suite

All benchmark scripts, adversarial Wasm32 `.mapp` source crates, comparison baselines, and raw real-silicon measurement JSONs / Perfetto trace dumps are archived here for transparent academic review and third-party reproduction.

## Hardware Testbed (2026-12-30)

| Board | Chip & CPU ISA | Clock / SRAM / Flash | Console & Interconnect |
| :--- | :--- | :--- | :--- |
| **Seeed Studio XIAO ESP32-C3** | Espressif ESP32-C3 · **RISC-V 32** (`riscv32imc`) | 160 MHz / 400 KiB / 4 MiB | On-chip USB-Serial/JTAG + `UART1` (`GPIO8/10`) physical `MolyLink` |
| **Raspberry Pi Pico WH** (`SC0919`) | RP2040 · **ARM Cortex-M0+** (`thumbv6m`) | 125 MHz / 264 KiB / 2 MiB | External 3.3V FT231XS `UART0` (`GP0/1`) + `UART1` (`GP4/5`) physical `MolyLink` |
| **Seeed Studio XIAO BLE nRF52840** (`102010448`) | Nordic nRF52840 · **ARM Cortex-M4F** (`thumbv7m`) | 64 MHz / 256 KiB / 1 MiB | Pure `no_std` Rust 0-dep USB 2.0 CDC-ACM (1200-baud auto-UF2 reboot) |

*(Plus QEMU automated regression on RV32 `virt`, ARM Cortex-M3 `mps2-an385`, and 64-bit RISC-V `sifive-u` — 4 CPU ISAs total.)*

---

## 1. Zero-Recompile Cross-ISA `.mapp` Portability (`results/three_board_same_mapp.json`)

The **exact same unmodified SHA-256 Wasm32 `.mapp` binaries** executed across all 3 physical chips with 0-byte post-execution heap leak:

| Artifact | Size / SHA-256 (prefix) | ESP32-C3 (`riscv32imc`) | Pico WH (`thumbv6m`) | XIAO nRF52840 (`thumbv7m`) |
| :--- | :--- | :--- | :--- | :--- |
| `hello.mapp` | `4,911 B` · `b85e37117f04aac2` | `fib(10)=55 deg=118 exit=42` (`9216 B`) | `fib(10)=55 deg=118 exit=42` (`9216 B`) | `fib(10)=55 deg=118 exit=42` (`9216 B`) |
| `mesh.mapp` | `7,637 B` · `ca2afeaeed3013cd` | `caps=0xFFFF role=GATEWAY ipc=OK` | `caps=0x0005 role=WORKER ipc=OK` | `caps=0x0001 role=WORKER ipc=OK` |
| Post-Run `mem test` | Heap coalescing & leak check | **PASS (0 B leak)** | **PASS (0 B leak)** | **PASS (0 B leak)** |

---

## 2. Physical 3-Wire Cross-ISA `MolyLink v1` (`results/physical_molylink.json`)

Wired directly with 3 copper jumpers (`ESP32-C3 GPIO8/10/GND <-> Pico WH GP4/5/GND`, 115200 baud, CRC16-CCITT framing):
- **ESP32-C3 (RV32) → Pico WH (ARMv6-M) PING (5×)**: `21.4`, `22.2`, `22.3`, `22.1`, `22.5 ms` RTT (`CRC_ERR = 0`)
- **Pico WH (ARMv6-M) → ESP32-C3 (RV32) Reverse PING**: `22.4 ms` RTT (`CRC_ERR = 0`)
- **Cross-ISA Remote RPC (`link cmd pico-wh info`)**: `Raspberry Pi Pico WH (RP2040)|thumbv6m (ARM Cortex-M0+)|125MHz|caps=0x0005`
- **Cross-ISA Telemetry Fan-In → `MolyFS v2` Spool**: 2 telemetry frames transmitted by Pico WH verified and persisted into ESP32-C3 SPI Flash `cluster.log`.

---

## 3. 6-Vector Adversarial `.mapp` Sandbox Containment (`results/adversarial_results.json`)

Built via `bash benchmarks/adversarial/build_all.sh` and executed via `python benchmarks/run_adversarial.py`:

| Vector | Binary | ESP32-C3 (`RV32`) | Pico WH (`ARMv6-M`) | XIAO nRF52840 (`ARMv7-M`) | Trap / Containment |
| :--- | :---: | :---: | :---: | :---: | :--- |
| **1. OOB Memory R/W** | `113 B` | Trapped `3.7 ms` | Trapped `28.7 ms` | Trapped `2.5 ms` | `memory access out of bounds (0x20000+4 > 0x10000)` |
| **2. Infinite-Loop CPU DoS** | `125 B` | Aborted `11.9 ms` (`kill 9.0 ms`) | Aborted `10.4 ms` | Aborted `22.4 ms` | 256-step cancel poll (`interrupted (Ctrl+C)` / `kill`) |
| **3. Deep Recursion** | `180 B` | Trapped `6.5 ms` | Trapped `21.1 ms` | Trapped `5.2 ms` | `call stack overflow` (`MAX_CALL_DEPTH=16`) |
| **4. Div-by-Zero / `panic!`** | `219 B` | Trapped `4.2 ms` | Trapped `26.5 ms` | Trapped `3.8 ms` | `unreachable (app panic)` |
| **5. Forged Hostcall Ptr** | `173 B` | Trapped `4.2 ms` | Trapped `27.1 ms` | Trapped `2.2 ms` | `memory access out of bounds (0x1fff0+256 > 0x10000)` |
| **6. 100× On-Chip Crash Loop** | 4 vectors | **100/100 (100%)** · med `8.3 ms` (`5.5–10.5 ms`) · **`leak = 0 B`** | `mem test PASS` | `mem test PASS` | Zero heap drift across 100 consecutive crashes |

---

## 4. `MolyTrace` 1000 Hz Real-Silicon Tick Jitter (`results/jitter_results.json` & `results/traces/`)

Executed via `python benchmarks/run_jitter.py` (`--features trace`; strictly 0 B Flash / 0 B RAM / 0 us overhead when omitted):

| Real-Silicon Board | A. Idle Baseline (P50 / P99 / Max) | B. Normal 50 Hz `.mapp` (P50 / P99 / Max) | C. Adversarial Infinite-Loop DoS (P50 / P99 / Max) |
| :--- | :--- | :--- | :--- |
| **ESP32-C3** (160 MHz) | `0 / 2 / 2 us` (2,002 ticks) | `0 / 21 / 33 us` *(741 us 1-time XIP Flash read on load)* | `0 / 2 / 2 us` *(HW Max `13 us`, 1,502 ticks)* |
| **Pico WH** (125 MHz) | `0 / 2 / 2 us` *(HW Max `34 us`, 2,022 ticks)* | `0 / 41 / 51 us` (3,339 ticks) | `2 / 7 / 23 us` *(HW Max `60 us`, 1,286 ticks)* |
| **XIAO nRF52840** (64 MHz) | `1 / 1 / 1 us` (2,003 ticks) | `1 / 10 / 10 us` *(HW Max `12 us`, 3,175 ticks)* | `1 / 1 / 9 us` *(HW Max `10 us`, 1,249 ticks)* |

All 9 Perfetto / Chrome Trace Event JSON dumps live in [`benchmarks/results/traces/`](results/traces/) and can be opened directly in `https://ui.perfetto.dev/`.

> **Real-Silicon Discoveries Surfaced During Bring-Up & Profiling**:
> 1. `MolyTrace` on real RP2040 caught a `6,031 us` tick jitter spike caused by `console::_print` holding `IrqSpinLock` across 115200-baud UART TX; replacing it with lock-free stack staging (`console.rs`) reduced worst-case jitter by **131×** (`6,031 us → 34–46 us`).
> 2. Real nRF52840 silicon gates ARM `SysTick`'s `HCLK` during `WFI` (not modeled by QEMU `mps2-an385`), solved cleanly via hardware `TIMER1` (`COMPARE0_CLEAR` 1000 Hz) achieving **`1 us` idle max jitter**.
> 3. Real ARMv6-M Thumb-1 adversarial recursion testing revealed larger per-frame register spills (`~380 B/frame`), motivating tightening `MAX_CALL_DEPTH` from `32` to `16` for uniform stack safety across all 4 ISAs.

---

## 5. Same-Board ESP32-C3 Comparison (`compare_esp32c3/` & `results/compare_esp32c3_moly.json`)

Workload: 50 Hz (`20,000 us`) ADC sampling + 1 Hz JSON telemetry + 1-line constant edit & redeploy (`moly-50hz-node/src/lib.rs`, `espidf_50hz_node.c`, `micropython_50hz_node.py`):

| Metric (ESP32-C3 160 MHz) | **Moly OS `v1.6.0` (Measured)** | ESP-IDF / FreeRTOS (Reference C) | MicroPython (Reference Py) |
| :--- | :--- | :--- | :--- |
| **Firmware App Footprint** | `964.6 KiB` full (`28.7 KiB` bare kernel) | ~200–900 KiB monolithic | ~1.5 MiB interpreter image |
| **Free Dynamic Heap** | **`224.0 KiB`** (`229,376 B` / `240 KiB`) | ~220–280 KiB | ~120–160 KiB (GC-managed) |
| **1-Line Edit → Redeploy** | **`1.01 s` compile + `1.16 s` upload** (`4,769 B` `.mapp`) | ~15–45 s `idf.py build flash` + reboot | ~0.5–1.5 s file copy + soft-reset |
| **OS Kernel Downtime on Redeploy** | **`0 ms`** *(bg tasks uninterrupted)* | Full chip reset (~400 ms + reconnect) | Interpreter soft-reset |
| **50 Hz Loop Jitter (100 cycles)** | **Mean `399–483 us` / Max `553–639 us`** | ~50–1,000 us (100/1000 Hz tick) | ~500–5,000+ us (GC pause tail) |
| **Faulty App Crash Isolation** | **100% trapped (`3.7–6.5 ms`), `0 B` leak** | Chip-wide Guru Meditation panic/reboot | Single-thread uncaught exception |
| **Cross-ISA Binary Portability** | **4 CPU ISAs (`RV32/RV64/ARMv7-M/ARMv6-M`)** | Recompile per ISA/SDK | Source-level only (no native perf) |

---

## 6. Fault-Tolerance Evidence (`results/powercut_molyfs.json` & `results/ota_fault_tolerance.json`)

- **`MolyFS v2` + 6-Sector `MKV2` Physical Power-Cut Survival (`5/5 PASS`)**: Verified across 5 consecutive physical USB Hub power-cuts on ESP32-C3; `golden.txt` and `churn.txt` remained 100% atomic and CRC32-valid while `MKV2` completed a full 6-sector wraparound (`slot 2 → 3 → 4 → 5 → 0 → 1`, `seq 3 → 8`).
- **Dual-Slot A/B Kernel OTA Corrupt-Image Auto-Fallback (`PASS`)**: Verified empty-slot switch rejection, `ota clone` (`2.01 s`), live boot from `ota_1 @ 0x190000`, manual `ota rollback` to `ota_0`, and hardware 2nd-stage bootloader rejection of 4 KiB injected corruption @ `0x190000` with **automatic recovery to `ota_0 @ 0x020000` in `323 ms`**.
