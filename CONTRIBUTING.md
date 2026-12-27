# Contributing to Moly OS

Thank you for your interest in contributing to **Moly OS**! Whether you want to port a new microcontroller/SoC via `HAL v1`, add a peripheral driver, improve the Rust-Lite REPL, enhance Moly Studio, or fix a kernel bug, contributions and architecture discussions are warmly welcome.

---

## Ways to Contribute

- **Port a New Board or CPU Architecture**: Bring up STM32, RP2040/RP2350, ESP32-C6, CH32V307, nRF52, Kendryte K210, or your favorite board using our frozen `HAL v1` contract! Start with [docs/DEVELOPER_GUIDE_EN.md](docs/DEVELOPER_GUIDE_EN.md) or [HAL_PORTING_GUIDE.md](HAL_PORTING_GUIDE.md).
- **Kernel & Protocol Stack Improvements**: Scheduler optimizations, additional `moly-net` protocols, `MolyFS` features, or Rust-Lite REPL enhancements.
- **Moly Studio Workbench**: UI/UX polish, additional `.moly` templates, telemetry visualization, or cross-platform serial/QEMU ergonomics.
- **Bug Reports, Benchmarks & Hardware Tests**: Test Moly OS on real silicon and share results or issues.

---

## Architecture & Coding Rules (Enforced by CI)

1. **Zero Chip Leakage**: `crates/moly-core`, `crates/moly-net`, `crates/moly-osal`, and `crates/moly-app` MUST NOT depend on any chip PAC/HAL crate or contain raw chip MMIO addresses.
2. **Frozen `HAL v1` Boundary**: Every board registers a `&'static BoardOps` stamped with `MOLY_HAL_ABI_V1`. Missing peripherals must be `None` and degrade cleanly without panicking.
3. **Critical-Section Safety Across All ISAs**: Never call `hal::irq_restore()` while an `IrqSpinLockGuard` is still in scope, and never put `options(nomem)` on interrupt enable/disable inline assembly.
4. **Pure English Kernel / BSP Logs**: All native kernel and BSP messages must remain in pure English (user `.moly` scripts and Moly Studio UI support full UTF-8).
5. **Zero Secrets**: Never commit Wi-Fi passwords, MQTT credentials, private server IPs, or personal local paths.

---

## Running the Verification Suite Locally

Install the required Rust targets (Linux / macOS / WSL2):

```bash
rustup target add riscv32imc-unknown-none-elf riscv64imac-unknown-none-elf thumbv7m-none-eabi
```

Run the static architecture guard and automated QEMU test suites before opening a PR:

```bash
bash check-arch.sh       # 20 static checks (chip isolation, HAL v1, pure English kernel, zero secrets)
bash test-virt.sh        # QEMU RISC-V 32 virt (23 tests)
bash test-arm-cm3.sh     # ARM Cortex-M3 MPS2-AN385 (23 tests)
bash test-sifive-u.sh    # 64-bit SiFive Freedom U540 (25 tests)
bash test.sh             # ESP32-C3 full suite (47 tests, requires Espressif QEMU & espflash)
```

For Moly Studio changes:

```bash
python3 -m py_compile tools/moly-studio/server.py
```

---

## Licensing

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Moly OS shall be dual-licensed under **MIT OR Apache-2.0** (see [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE)), without any additional terms or conditions.
