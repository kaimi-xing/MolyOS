---
name: New Board / Chip Port Proposal
about: Propose or discuss porting Moly OS HAL v1 to a new MCU or SoC
title: "[Board Port] "
labels: enhancement, board-port
---

## Target Chip / Board
- **MCU / SoC**: (e.g. STM32F411 / RP2040 / ESP32-C6 / CH32V307 / nRF52840)
- **CPU ISA**: (e.g. ARM Cortex-M4 `thumbv7em` / RV32IMAC / RV64GC)
- **Can reuse existing `moly-arch-*` crate?**: Yes (`moly-arch-arm-cm` / `moly-arch-riscv32` / `moly-arch-riscv64`) / No (new ISA)

## Target Peripherals
- [ ] Core 13 hooks (UART0 + 1000 Hz Timer + Heap + Reboot)
- [ ] GPIO / EXTI
- [ ] I2C / SPI / PWM / ADC / UART1
- [ ] On-chip Flash (`MolyFS` + Flash KV)
- [ ] Watchdog (`WDT`)
- [ ] Networking (`moly-net` via 4-fn `LinkOps`) / Wireless (`moly-osal`)

## Emulation / Hardware Verification Plan
How can maintainers or CI test this target (QEMU machine or real hardware)?
