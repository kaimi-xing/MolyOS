# Moly OS `v1.6.3` Real-Silicon Evaluation & Benchmark Suite

All benchmark scripts, adversarial Wasm32 `.mapp` source crates, same-board MicroPython/ESP-IDF comparison baselines, and raw real-silicon measurement JSONs / Perfetto trace dumps are archived here for transparent academic review and third-party reproduction. Every number below matches its backing JSON file in `benchmarks/results/` verbatim.

## Hardware Testbed (`2026-12-30`)

| Board | Chip & CPU ISA | Clock / SRAM / Flash | Console & Interconnect |
| :--- | :--- | :--- | :--- |
| **Seeed Studio XIAO ESP32-C3** | Espressif ESP32-C3 · **RISC-V 32** (`riscv32imc`) | 160 MHz / 400 KiB / 4 MiB | On-chip USB-Serial/JTAG + `UART1` (`GPIO8/10`) physical `MolyLink` |
| **Raspberry Pi Pico WH** (`SC0919`) | RP2040 · **ARM Cortex-M0+** (`thumbv6m`) | 125 MHz / 264 KiB / 2 MiB | External 3.3V FT231XS `UART0` (`GP0/1`) + `UART1` (`GP4/5`) physical `MolyLink` |
| **Seeed Studio XIAO BLE nRF52840** (`102010448`) | Nordic nRF52840 · **ARM Cortex-M4F** (`thumbv7m`) | 64 MHz / 256 KiB / 1 MiB | Pure `no_std` Rust 0-dep USB 2.0 CDC-ACM (1200-baud auto-UF2 reboot) |

*(Plus automated QEMU CI regression on RV32 `virt`, ARM Cortex-M3 `mps2-an385`, 64-bit RISC-V `sifive-u`, ESP32-C3, and 3-ISA virtual cluster — 154/154 across 5 suites and 4 CPU ISAs.)*

---

## 1. Zero-Recompile Cross-ISA `.mapp` Portability (`results/three_board_same_mapp.json`)

The **exact same unmodified SHA-256 Wasm32 `.mapp` binaries** executed across all 3 physical chips (`Moly OS v1.6.3`) with `mem test PASS` and zero heap leaks:

| Artifact | Size / SHA-256 (prefix) | ESP32-C3 (`riscv32imc`) | Pico WH (`thumbv6m`) | XIAO nRF52840 (`thumbv7m`) |
| :--- | :--- | :--- | :--- | :--- |
| `hello.mapp` | `4,911 B` · `857956a9b455ba79` | `fib(10)=55 deg=118 exit=42` (`9216 B`) | `fib(10)=55 deg=118 exit=42` (`9216 B`) | `fib(10)=55 deg=118 exit=42` (`9216 B`) |
| `mesh.mapp` | `7,637 B` · `ca2afeaeed3013cd` | `caps=0xFFFF role=GATEWAY ipc=OK` | `caps=0x0005 role=WORKER ipc=OK` | `caps=0x0001 role=WORKER ipc=OK` |
| Post-Run `mem test` | Heap coalescing & leak check | **PASS** | **PASS** | **PASS** |

---

## 2. Physical 3-Wire Full-Duplex Cross-ISA `MolyLink v1` (`results/physical_molylink.json`)

Wired directly with 3 copper jumpers (`ESP32-C3 GPIO8/10/GND <-> Pico WH GP4/5/GND`, 115200 baud, CRC16-CCITT framing, `TaskMutex`-serialized `UART1` TX/RX, **both nodes running `link serve` simultaneously**, `all_checks_passed = true`, `ESP32 TX=20/RX=22` & `Pico TX=30/RX=20`, **`CRC_ERR = 0`**):
- **ESP32-C3 (RV32) → Pico WH (ARMv6-M) PING (5×)**: `23.4`, `24.0`, `11.8`, `18.1`, `23.9 ms` RTT
- **ESP32-C3 → Pico WH Remote Hardware RPC (`GP16`)**: `mode out → toggle (OK:1) → get (1) → toggle (OK:0) → get (0)` + remote `info`
- **Pico WH (ARMv6-M) → ESP32-C3 (RV32) Reverse PING & RPC (`GPIO4`)**: `12.7 ms` RTT + `toggle (OK:1) → get (1) → toggle (OK:0) → get (0)`
- **Cross-ISA Telemetry Fan-In → `MolyFS v2` Spool**: 2 telemetry frames persisted into ESP32-C3 SPI Flash `cluster.log`
- **Traced Full-Duplex PINGs with Non-Empty `INBOX` (3×)**: `18.5`, `24.0`, `23.8 ms` RTT (0 timeouts; verifies `TaskMutex`-guarded RX + `take_matching_inbox` eliminates inbox livelock and frame tearing).

---

## 3. 7-Vector Adversarial `.mapp` Sandbox Containment (`results/adversarial_results.json`)

Built via `bash benchmarks/adversarial/build_all.sh` and executed via `python benchmarks/run_adversarial.py` on `Moly OS v1.6.3` (including `v1.6.3` malformed Wasm32 header OOM bomb rejection with fallible `try_reserve_exact` + strict section ceilings, and Shell-history-balanced exact `0 B` heap leak verification across all 3 boards):

| Vector | Binary | ESP32-C3 (`RV32`) | Pico WH (`ARMv6-M`) | XIAO nRF52840 (`ARMv7-M`) | Trap / Containment |
| :--- | :---: | :---: | :---: | :---: | :--- |
| **1. OOB Memory R/W** | `113 B` | Trapped `3.68 ms` | Trapped `28.56 ms` | Trapped `2.83 ms` | `memory access out of bounds (0x20000+4 > 0x10000)` |
| **2. Infinite-Loop CPU DoS** | `125 B` | Aborted `13.42 ms` (`kill 10.92 ms`) | Aborted `9.78 ms` | Aborted `16.95 ms` | 256-step cancel poll (`interrupted (Ctrl+C)` / `kill`) |
| **3. Deep Recursion** | `180 B` | Trapped `5.13 ms` | Trapped `14.53 ms` | Trapped `5.31 ms` | `call stack overflow` (`MAX_CALL_DEPTH=16`) |
| **4. Div-by-Zero / `panic!`** | `219 B` | Trapped `4.87 ms` | Trapped `21.90 ms` | Trapped `3.46 ms` | `unreachable (app panic)` |
| **5. Forged Hostcall Ptr** | `173 B` | Trapped `5.23 ms` | Trapped `27.56 ms` | Trapped `2.32 ms` | `memory access out of bounds (0x1fff0+256 > 0x10000)` |
| **6. Malformed `n_params` OOM Bomb** | `17 B` | Rejected `1.57 ms` | Rejected `25.94 ms` | Rejected `3.25 ms` | `wasm param count exceeds section bytes` |
| **7. Malformed `table_min` OOM Bomb** | `16 B` | Rejected `1.72 ms` | Rejected `26.32 ms` | Rejected `2.97 ms` | `wasm table size exceeds sandbox limit` |
| **All-Vector Heap Delta** | 7 vectors | **`0 B` leak** (`17576 -> 17576 B`) | **`0 B` leak** (`17288 -> 17288 B`) | **`0 B` leak** (`21392 -> 21392 B`) | `mem test PASS` across all 3 chips |
| **100× On-Chip Crash Loop** | 4 vectors | **100/100 (100%)** · med `8.49 ms` (`5.82–10.30 ms`) · **`leak = 0 B`** | — *(RAM-only)* | — *(RAM-only)* | Zero heap drift across 100 consecutive crashes |

---

## 4. `MolyTrace` 1000 Hz Real-Silicon Tick Jitter (`results/jitter_results.json` & `results/traces/`)

Executed via `python benchmarks/run_jitter.py` (`--features trace`; strictly 0 B Flash / 0 B RAM / 0 us overhead when omitted). Every one of the **9 Perfetto JSON dumps** passes strict `B`/`E` stack schema validation (`orphan_E = 0`, `open_B = 0` across all 9 files):

| Real-Silicon Board | A. Idle Baseline (P50 / P99 / Max) | B. Normal 50 Hz `.mapp` (P50 / P99 / Max) | C. Adversarial Infinite-Loop DoS (P50 / P99 / Max) |
| :--- | :--- | :--- | :--- |
| **ESP32-C3** (160 MHz) | `0 / 1 / 1 us` *(HW Max `4 us`, 2,000 ticks)* | `0 / 8 / 13 us` *(HW Max `91 us`, 4,914 ticks)* | `0 / 2 / 2 us` *(HW Max `6 us`, 1,502 ticks)* |
| **Pico WH** (125 MHz) | `0 / 2 / 2 us` *(HW Max `17 us`, 2,022 ticks)* | `11 / 62 / 76 us` *(HW Max `89 us`, 6,055 ticks)* | `0 / 4 / 34 us` *(HW Max `59 us`, 1,286 ticks)* |
| **XIAO nRF52840** (64 MHz) | `1 / 1 / 1 us` *(HW Max `1 us`, 2,003 ticks)* | `1 / 3 / 11 us` *(HW Max `11 us`, 6,697 ticks)* | `0 / 0 / 11 us` *(HW Max `11 us`, 1,258 ticks)* |

All 9 schema-verified Perfetto / Chrome Trace Event JSON dumps live in [`benchmarks/results/traces/`](results/traces/) and can be opened directly in `https://ui.perfetto.dev/`.

> **Real-Silicon Engineering Insights**:
> 1. `MolyTrace` on real RP2040 caught a `6,031 us` tick jitter spike caused by `console::_print` holding `IrqSpinLock` across 115200-baud UART TX; switching to lock-free stack staging + true-blocking `TaskMutex` serialization (`v1.6.3`) eliminated both tick starvation (**`17 us` idle HW max**, P99 **`2 us`**) and concurrent console line tearing (**0 torn lines**).
> 2. Real nRF52840 silicon gates ARM `SysTick`'s `HCLK` during `WFI` (not modeled by QEMU `mps2-an385`), solved via hardware `TIMER1` (`COMPARE0_CLEAR` 1000 Hz) achieving **`1 us` idle max jitter**.
> 3. Real ARMv6-M Thumb-1 adversarial recursion testing revealed larger per-frame register spills (`~380 B/frame`), motivating tightening `MAX_CALL_DEPTH` from `32` to `16` for uniform stack safety across all 4 ISAs.

---

## 5. Fair Same-Board ESP32-C3 Comparison (`compare_esp32c3/` & `results/compare_esp32c3_*.json`)

**Symmetric Realistic Light IoT Telemetry Workload** (1:1 identical logic on the **exact same physical Seeed Studio XIAO ESP32-C3**, 0 background tasks during timing):
- 200 samples at 50 Hz (`20,000 us` exact period alignment: coarse `sleep_ms` down to `<= 2 ms`, then sub-ms target alignment — zero artificial quantization on either side)
- Per tick: GPIO3 ADC read (mV) + 16-sample sliding window (`avg/min/max`) + 96-byte JSON telemetry frame serialization + FNV-1a 32-bit checksum + 8-frame in-memory batch ring + 1 Hz summary output
- Both **full merged Flash image** (bootloader + partition table + firmware) and **app-only partition** sizes are reported transparently for apples-to-apples comparison:

| Metric (Physical XIAO ESP32-C3, 160 MHz) | **Moly OS `v1.6.3` (Measured)** | **MicroPython `v1.29.0` (Measured)** | ESP-IDF / FreeRTOS *(Reference Spec)* |
| :--- | :--- | :--- | :--- |
| **Full Merged Flash Image** *(bootloader + pt + app)* | **`1,114,720 B` (`1,088.6 KiB`, `-36.5%`)** release · `1,130,784 B` (`1,104.3 KiB`) trace | `1,754,736 B` (`1,713.6 KiB`) | ~250–950 KiB merged image |
| **App-Only Partition Image** | **`983,648 B` (`960.6 KiB`)** release · `999,712 B` trace *(bare microkernel `.text` `32.6 KiB`)* | N/A *(distributed as merged `.bin`)* | ~200–900 KiB monolithic app |
| **Free Dynamic Heap / RAM** | **`227,992 B` (`222.6 KiB`, `+28.7%` idle)** · **`0 B` churn** over 200 ticks | `177,200 B` (`173.0 KiB`) idle · **`171,360 → 115,104 B`** (`-54.9 KiB` GC churn in 4 s) | ~220–280 KiB (varies with Wi-Fi/BLE) |
| **1-Line Edit → Deploy** | **`704.0 ms` cargo** (`872.4 ms` w/ WSL2) + **`1,539.9 ms` upload** (`6,235 B` `.mapp`) = **`2.24 s`** | `349.2 ms` Raw REPL upload + **`15.9 ms` `Ctrl+D` soft-reset** | ~15–45 s `idf.py build flash` + chip reset |
| **OS Kernel Downtime & Background Continuity** | **`0 ms` downtime** · background `beacon` task **survives uninterrupted** (0 console tearing) | `15.9 ms` soft-reboot · **destroys running loops & RAM state** | Full hardware reset (~400 ms + reconnect) |
| **50 Hz Light-Workload Jitter (200 ticks, P50 / P95 / P99 / Max / Mean)** | **`40 / 52 / 53 / 59 / 40 us`** *(software-interpreted Wasm32 sandbox; `20,027–20,059 us`)* | **`6 / 6 / 8 / 10 / 6 us`** *(native-C `sleep_us`, single loop, prior to GC trigger)* | ~50–1,000 us (100/1000 Hz `vTaskDelayUntil`) |
| **Faulty App Crash Isolation** | **100% trapped (`1.57–5.23 ms`), `0 B` leak** (all 7 vectors + 100× loop) | `13.8 ms` uncaught `ZeroDivisionError` aborts interpreter thread | Chip-wide Guru Meditation panic/reboot |
| **Cross-ISA Binary Portability** | **4 CPU ISAs (`RV32/RV64/ARMv7-M/ARMv6-M`)**, identical SHA-256 `.mapp` | Source-level Python only | Recompile per ISA / SDK |

> **Honest Trade-Off Analysis**: On a single cooperative loop before garbage collection fires, MicroPython's native-C `time.sleep_us()` achieves `6–10 us` timing accuracy — faster than Moly OS's software-interpreted Wasm32 polling loop (`40–59 us`), while consuming `54.9 KiB` of GC heap in 4 seconds (`~13.7 KiB/s`) and requiring a `15.9 ms` soft-reset that destroys background state on every edit. Moly OS trades ~34 us of app-level Wasm32 interpretation latency for **36.5% smaller Flash**, **+49.6 KiB more idle RAM with 0 B runtime heap churn**, **`0 ms` hot-redeploy OS downtime with surviving preemptive background tasks**, **`0–6 us` 1000 Hz kernel preemption even under malicious 100% CPU DoS**, and **4-ISA unmodified binary portability**.

---

## 6. Fault-Tolerance Evidence (`results/powercut_molyfs.json` & `results/ota_fault_tolerance.json`)

- **`MolyFS v2` + 6-Sector `MKV2` Real Mid-Write Physical Power-Cut Survival (`5/5 PASS`, `no_err=True`)**: An autorun `churn.moly` script continuously overwrote `churn.txt` and `kv::set("churn_seq", ...)` every 40 ms on ESP32-C3 SPI Flash across **3,662 total COW commits** interrupted by **5 physical USB Hub power-cuts** (`recovered_seq = 3314, 158, 61, 65, 62`, immediately resuming `+1s_seq = 11–12` on every reboot). Both `golden.txt` and `churn.txt` recovered 100% atomically without torn writes while `MKV2` rotated cleanly across all 6 sectors (`0x9000..0xe000`, `seq 3316 → 3662`). In `v1.6.3`, all Flash FS/KV mutations are additionally serialized under true-blocking priority-inheriting `TaskMutex`.
- **Dual-Slot A/B Kernel OTA Full-Image SHA-256 + `NEW → confirm → VALID` + Corrupt Auto-Fallback (`v1.6.3 PASS`)**: Verified on physical ESP32-C3 silicon: empty-slot switch rejection, full-image streaming **XOR + FIPS 180-4 SHA-256** `ota clone` (`999,712 B` in `4,965.0 ms`), `ota switch` booting `ota_1 @ 0x190000` in **`seq=2 (NEW)`** trial state, explicit **`ota confirm`** promoting to **`seq=4 (VALID)`**, manual `ota rollback` to `ota_0`, and hardware 2nd-stage bootloader rejection of 4 KiB injected corruption @ `0x190000` with **automatic recovery to `ota_0 @ 0x020000`**.
