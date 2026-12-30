# Moly OS `v1.6.1` Real-Silicon Evaluation & Benchmark Suite

All benchmark scripts, adversarial Wasm32 `.mapp` source crates, same-board MicroPython/ESP-IDF comparison baselines, and raw real-silicon measurement JSONs / Perfetto trace dumps are archived here for transparent academic review and third-party reproduction. Every number below matches its backing JSON file in `benchmarks/results/` verbatim.

## Hardware Testbed (2026-12-30)

| Board | Chip & CPU ISA | Clock / SRAM / Flash | Console & Interconnect |
| :--- | :--- | :--- | :--- |
| **Seeed Studio XIAO ESP32-C3** | Espressif ESP32-C3 · **RISC-V 32** (`riscv32imc`) | 160 MHz / 400 KiB / 4 MiB | On-chip USB-Serial/JTAG + `UART1` (`GPIO8/10`) physical `MolyLink` |
| **Raspberry Pi Pico WH** (`SC0919`) | RP2040 · **ARM Cortex-M0+** (`thumbv6m`) | 125 MHz / 264 KiB / 2 MiB | External 3.3V FT231XS `UART0` (`GP0/1`) + `UART1` (`GP4/5`) physical `MolyLink` |
| **Seeed Studio XIAO BLE nRF52840** (`102010448`) | Nordic nRF52840 · **ARM Cortex-M4F** (`thumbv7m`) | 64 MHz / 256 KiB / 1 MiB | Pure `no_std` Rust 0-dep USB 2.0 CDC-ACM (1200-baud auto-UF2 reboot) |

*(Plus automated QEMU regression on RV32 `virt`, ARM Cortex-M3 `mps2-an385`, and 64-bit RISC-V `sifive-u` — 4 CPU ISAs total.)*

---

## 1. Zero-Recompile Cross-ISA `.mapp` Portability (`results/three_board_same_mapp.json`)

The **exact same unmodified SHA-256 Wasm32 `.mapp` binaries** executed across all 3 physical chips (`Moly OS v1.6.1`) with 0-byte post-execution heap leak:

| Artifact | Size / SHA-256 (prefix) | ESP32-C3 (`riscv32imc`) | Pico WH (`thumbv6m`) | XIAO nRF52840 (`thumbv7m`) |
| :--- | :--- | :--- | :--- | :--- |
| `hello.mapp` | `4,911 B` · `b85e37117f04aac2` | `fib(10)=55 deg=118 exit=42` (`9216 B`) | `fib(10)=55 deg=118 exit=42` (`9216 B`) | `fib(10)=55 deg=118 exit=42` (`9216 B`) |
| `mesh.mapp` | `7,637 B` · `ca2afeaeed3013cd` | `caps=0xFFFF role=GATEWAY ipc=OK` | `caps=0x0005 role=WORKER ipc=OK` | `caps=0x0001 role=WORKER ipc=OK` |
| Post-Run `mem test` | Heap coalescing & leak check | **PASS (0 B leak)** | **PASS (0 B leak)** | **PASS (0 B leak)** |

---

## 2. Physical 3-Wire Full-Duplex Cross-ISA `MolyLink v1` (`results/physical_molylink.json`)

Wired directly with 3 copper jumpers (`ESP32-C3 GPIO8/10/GND <-> Pico WH GP4/5/GND`, 115200 baud, CRC16-CCITT framing, **both nodes running `link serve` simultaneously**, `all_checks_passed = true`, `TX=20/RX=22` & `TX=22/RX=20`, **`CRC_ERR = 0`**):
- **ESP32-C3 (RV32) → Pico WH (ARMv6-M) PING (5×)**: `17.7`, `23.8`, `23.7`, `22.7`, `24.2 ms` RTT
- **ESP32-C3 → Pico WH Remote Hardware RPC (`GP16`)**: `mode out → toggle (OK:1) → get (1) → toggle (OK:0) → get (0)` + remote `info`
- **Pico WH (ARMv6-M) → ESP32-C3 (RV32) Reverse PING & RPC (`GPIO4`)**: `12.1 ms` RTT + `toggle (OK:1) → get (1) → toggle (OK:0) → get (0)`
- **Cross-ISA Telemetry Fan-In → `MolyFS v2` Spool**: 2 telemetry frames persisted into ESP32-C3 SPI Flash `cluster.log`
- **Traced Full-Duplex PINGs with Non-Empty `INBOX` (3×)**: `12.4`, `12.2`, `12.3 ms` RTT (0 timeouts; verifies `take_matching_inbox` eliminates inbox livelock).

---

## 3. 6-Vector Adversarial `.mapp` Sandbox Containment (`results/adversarial_results.json`)

Built via `bash benchmarks/adversarial/build_all.sh` and executed via `python benchmarks/run_adversarial.py`:

| Vector | Binary | ESP32-C3 (`RV32`) | Pico WH (`ARMv6-M`) | XIAO nRF52840 (`ARMv7-M`) | Trap / Containment |
| :--- | :---: | :---: | :---: | :---: | :--- |
| **1. OOB Memory R/W** | `113 B` | Trapped `4.27 ms` | Trapped `28.25 ms` | Trapped `2.67 ms` | `memory access out of bounds (0x20000+4 > 0x10000)` |
| **2. Infinite-Loop CPU DoS** | `125 B` | Aborted `12.34 ms` (`kill 9.8 ms`) | Aborted `28.35 ms` | Aborted `18.17 ms` | 256-step cancel poll (`interrupted (Ctrl+C)` / `kill`) |
| **3. Deep Recursion** | `180 B` | Trapped `4.91 ms` | Trapped `19.35 ms` | Trapped `4.01 ms` | `call stack overflow` (`MAX_CALL_DEPTH=16`) |
| **4. Div-by-Zero / `panic!`** | `219 B` | Trapped `4.07 ms` | Trapped `22.96 ms` | Trapped `3.57 ms` | `unreachable (app panic)` |
| **5. Forged Hostcall Ptr** | `173 B` | Trapped `3.87 ms` | Trapped `32.39 ms` | Trapped `1.99 ms` | `memory access out of bounds (0x1fff0+256 > 0x10000)` |
| **6. 100× On-Chip Crash Loop** | 4 vectors | **100/100 (100%)** · med `8.17 ms` (`6.1–10.7 ms`) · **`leak = 0 B`** | `mem test PASS` | `mem test PASS` | Zero heap drift across 100 consecutive crashes |

---

## 4. `MolyTrace` 1000 Hz Real-Silicon Tick Jitter (`results/jitter_results.json` & `results/traces/`)

Executed via `python benchmarks/run_jitter.py` (`--features trace`; strictly 0 B Flash / 0 B RAM / 0 us overhead when omitted):

| Real-Silicon Board | A. Idle Baseline (P50 / P99 / Max) | B. Normal 50 Hz `.mapp` (P50 / P99 / Max) | C. Adversarial Infinite-Loop DoS (P50 / P99 / Max) |
| :--- | :--- | :--- | :--- |
| **ESP32-C3** (160 MHz) | `0 / 2 / 2 us` *(HW Max `6 us`)* | `0 / 26 / 34 us` *(826 us 1-time XIP Flash read on load)* | `0 / 2 / 3 us` *(HW Max `8 us`, 1,501 ticks)* |
| **Pico WH** (125 MHz) | `0 / 2 / 2 us` *(HW Max `27 us`)* | `0 / 71 / 84 us` *(HW Max `90 us`)* | `0 / 4 / 24 us` *(HW Max `57 us`, 1,286 ticks)* |
| **XIAO nRF52840** (64 MHz) | `1 / 1 / 1 us` *(HW Max `1 us`)* | `1 / 11 / 11 us` *(HW Max `12 us`)* | `0 / 1 / 10 us` *(HW Max `10 us`, 1,259 ticks)* |

All 9 Perfetto / Chrome Trace Event JSON dumps live in [`benchmarks/results/traces/`](results/traces/) and can be opened directly in `https://ui.perfetto.dev/`.

> **Real-Silicon Discoveries Surfaced During Bring-Up & Profiling**:
> 1. `MolyTrace` on real RP2040 caught a `6,031 us` tick jitter spike caused by `console::_print` holding `IrqSpinLock` across 115200-baud UART TX; replacing it with lock-free stack staging (`console.rs`) reduced worst-case idle jitter to **`27 us`** (P99 **`2 us`**).
> 2. Real nRF52840 silicon gates ARM `SysTick`'s `HCLK` during `WFI` (not modeled by QEMU `mps2-an385`), solved cleanly via hardware `TIMER1` (`COMPARE0_CLEAR` 1000 Hz) achieving **`1 us` idle max jitter**.
> 3. Real ARMv6-M Thumb-1 adversarial recursion testing revealed larger per-frame register spills (`~380 B/frame`), motivating tightening `MAX_CALL_DEPTH` from `32` to `16` for uniform stack safety across all 4 ISAs.

---

## 5. Same-Board ESP32-C3 Comparison (`compare_esp32c3/` & `results/compare_esp32c3_*.json`)

Workload: identical 50 Hz (`20,000 us`) GPIO3 ADC sampling + 1 Hz JSON telemetry + 1-line edit redeploy executed on the **exact same physical Seeed Studio XIAO ESP32-C3** for both **Moly OS `v1.6.1`** (`compare_esp32c3_moly.json`) and official **MicroPython `v1.29.0`** (`compare_esp32c3_micropython.json`), alongside the reference ESP-IDF FreeRTOS C baseline (`espidf_50hz_node.c`):

| Metric (Physical XIAO ESP32-C3, 160 MHz) | **Moly OS `v1.6.1` (Measured)** | **MicroPython `v1.29.0` (Measured)** | ESP-IDF / FreeRTOS *(Reference Spec)* |
| :--- | :--- | :--- | :--- |
| **Firmware Binary Size** | **`989,360 B` (`966.2 KiB`)** *(bare kernel `28.7 KiB`)* | `1,754,736 B` (`1,713.6 KiB`) | ~200–900 KiB monolithic image |
| **Free Dynamic Heap / RAM** | **`229,376 B` (`224.0 KiB`)** | `174,640 B` (`170.5 KiB` in bench; `177,776 B` idle) | ~220–280 KiB (varies with Wi-Fi/BLE) |
| **1-Line Edit → Deploy** | **`1,402.0 ms` cargo** (`7,458.8 ms` w/ WSL bridge) + **`1,169.5 ms` upload** (`4,769 B` `.mapp`) | `181.2 ms` Raw REPL upload + `Ctrl+D` soft-reboot | ~15–45 s `idf.py build flash` + chip reset |
| **OS Kernel Downtime on Redeploy** | **`0 ms`** *(background `beacon` task uninterrupted)* | Interpreter soft-reboot (terminates running loops) | Full hardware reset (~400 ms + reconnect) |
| **50 Hz Loop Jitter (100 cycles)** | **Mean `256 us` · Max `464 us`** (`20,221–20,464 us`) | Mean `495 us` · Max `980 us` (`19,020–19,982 us`) | ~50–1,000 us (100/1000 Hz `vTaskDelayUntil`) |
| **Faulty App Crash Isolation** | **100% trapped (`3.87–4.91 ms`), `0 B` leak** | `14.3 ms` uncaught `ZeroDivisionError` aborts thread | Chip-wide Guru Meditation panic/reboot |
| **Cross-ISA Binary Portability** | **4 CPU ISAs (`RV32/RV64/ARMv7-M/ARMv6-M`)** | Source-level Python only | Recompile per ISA / SDK |

---

## 6. Fault-Tolerance Evidence (`results/powercut_molyfs.json` & `results/ota_fault_tolerance.json`)

- **`MolyFS v2` + 6-Sector `MKV2` Real Mid-Write Physical Power-Cut Survival (`5/5 PASS`, `no_err=True`)**: An autorun `churn.moly` script continuously overwrote `churn.txt` and `kv::set("churn_seq", ...)` every 40 ms on ESP32-C3 SPI Flash across **3,662 total COW commits** interrupted by **5 physical USB Hub power-cuts** (`recovered_seq = 3314, 158, 61, 65, 62`, immediately resuming `+1s_seq = 11–12` on every reboot). Both `golden.txt` and `churn.txt` recovered 100% atomically without torn writes while `MKV2` rotated cleanly across all 6 sectors (`0x9000..0xe000`, `seq 3316 → 3662`).
- **Dual-Slot A/B Kernel OTA Corrupt-Image Auto-Fallback (`PASS`)**: Verified empty-slot switch rejection, `ota clone` (`2,052.0 ms`), live boot from `ota_1 @ 0x190000`, manual `ota rollback` to `ota_0`, and hardware 2nd-stage bootloader rejection of 4 KiB injected corruption @ `0x190000` with **automatic recovery to `ota_0 @ 0x020000`**.
