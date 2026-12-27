//! ESP32-C3 hardware watchdog management (`TIMG0` MWDT) & software reset.
//!
//! ESP32-C3 boots with RTC WDT, Super WDT (SWD), and TIMG0 WDT armed by the ROM
//! bootloader. We disarm them during early kernel init, and expose safe runtime
//! `enable(timeout_ms)` / `feed()` / `disable()` controls on `TIMG0` MWDT (1 ms ticks
//! off the 40 MHz XTAL) for unattended IoT self-recovery.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use moly_core::hal::WdtStatus;

const WDT_UNLOCK_KEY: u32 = 0x50D8_3AA1;
const SWD_UNLOCK_KEY: u32 = 0x8F1D_312A;

static WDT_ENABLED: AtomicBool = AtomicBool::new(false);
static WDT_TIMEOUT_MS: AtomicU32 = AtomicU32::new(0);

pub fn disable_all() {
    unsafe {
        // 1. Disable RTC Watchdog & Super Watchdog (SWD)
        let rtc = esp32c3::RTC_CNTL::steal();
        rtc.wdtwprotect().write(|w| w.bits(WDT_UNLOCK_KEY));
        rtc.wdtconfig0().write(|w| w.bits(0));
        rtc.wdtwprotect().write(|w| w.bits(0));

        rtc.swd_wprotect().write(|w| w.bits(SWD_UNLOCK_KEY));
        rtc.swd_conf()
            .modify(|_, w| w.swd_auto_feed_en().set_bit().swd_disable().set_bit());
        rtc.swd_wprotect().write(|w| w.bits(0));

        // 2. Disable Timer Group 0 & 1 Watchdogs
        let timg0 = esp32c3::TIMG0::steal();
        timg0.wdtwprotect().write(|w| w.bits(WDT_UNLOCK_KEY));
        timg0.wdtconfig0().write(|w| w.bits(0));
        timg0.wdtwprotect().write(|w| w.bits(0));

        let timg1 = esp32c3::TIMG1::steal();
        timg1.wdtwprotect().write(|w| w.bits(WDT_UNLOCK_KEY));
        timg1.wdtconfig0().write(|w| w.bits(0));
        timg1.wdtwprotect().write(|w| w.bits(0));
    }
    WDT_ENABLED.store(false, Ordering::Release);
    WDT_TIMEOUT_MS.store(0, Ordering::Release);
}

/// Arm ESP32-C3 `TIMG0` MWDT to perform a full system reset if not fed within `timeout_ms`.
/// Enforces a `1000..=60000 ms` window to prevent accidental bootloops.
pub fn enable(timeout_ms: u32) -> Result<WdtStatus, &'static str> {
    if !(1_000..=60_000).contains(&timeout_ms) {
        return Err("WDT timeout must be 1000..=60000 ms");
    }
    let saved = moly_arch_riscv32::irq_save_disable();
    unsafe {
        let timg0 = esp32c3::TIMG0::steal();
        timg0.wdtwprotect().write(|w| w.bits(WDT_UNLOCK_KEY));

        // 1. Disarm and latch disabled state first
        timg0.wdtconfig0().write(|w| w.bits(0));
        timg0
            .wdtconfig0()
            .modify(|_, w| w.wdt_conf_update_en().set_bit());

        // 2. APB 80 MHz / 80 = exact 1 us/tick; stage-0 hold = timeout_ms * 1000 us
        timg0
            .wdtconfig1()
            .write(|w| w.wdt_clk_prescale().bits(80));
        timg0
            .wdtconfig2()
            .write(|w| w.bits(timeout_ms.saturating_mul(1_000)));
        timg0.wdtconfig3().write(|w| w.bits(0xFFFF_FFFF));
        timg0.wdtconfig4().write(|w| w.bits(0xFFFF_FFFF));
        timg0.wdtconfig5().write(|w| w.bits(0xFFFF_FFFF));
        timg0
            .wdtconfig0()
            .modify(|_, w| w.wdt_conf_update_en().set_bit());
        timg0.wdtfeed().write(|w| w.bits(1));

        // 3. Enable stage-0 system reset MWDT and latch config
        timg0.wdtconfig0().write(|w| {
            w.wdt_en()
                .set_bit()
                .wdt_stg0()
                .bits(3)
                .wdt_stg1()
                .bits(0)
                .wdt_stg2()
                .bits(0)
                .wdt_stg3()
                .bits(0)
                .wdt_cpu_reset_length()
                .bits(7)
                .wdt_sys_reset_length()
                .bits(7)
                .wdt_procpu_reset_en()
                .set_bit()
        });
        timg0
            .wdtconfig0()
            .modify(|_, w| w.wdt_conf_update_en().set_bit());
        timg0.wdtfeed().write(|w| w.bits(1));
        timg0.wdtwprotect().write(|w| w.bits(0));
    }
    WDT_TIMEOUT_MS.store(timeout_ms, Ordering::Release);
    WDT_ENABLED.store(true, Ordering::Release);
    moly_arch_riscv32::irq_restore(saved);
    Ok(status())
}

/// Reset the armed `TIMG0` MWDT countdown timer.
pub fn feed() {
    if !WDT_ENABLED.load(Ordering::Acquire) {
        return;
    }
    let saved = moly_arch_riscv32::irq_save_disable();
    unsafe {
        let timg0 = esp32c3::TIMG0::steal();
        timg0.wdtwprotect().write(|w| w.bits(WDT_UNLOCK_KEY));
        timg0.wdtfeed().write(|w| w.bits(1));
        timg0.wdtwprotect().write(|w| w.bits(0));
    }
    moly_arch_riscv32::irq_restore(saved);
}

/// Disarm the `TIMG0` MWDT cleanly.
pub fn disable() {
    let saved = moly_arch_riscv32::irq_save_disable();
    unsafe {
        let timg0 = esp32c3::TIMG0::steal();
        timg0.wdtwprotect().write(|w| w.bits(WDT_UNLOCK_KEY));
        timg0
            .wdtconfig0()
            .write(|w| w.wdt_en().clear_bit().wdt_conf_update_en().set_bit());
        timg0.wdtwprotect().write(|w| w.bits(0));
    }
    WDT_ENABLED.store(false, Ordering::Release);
    WDT_TIMEOUT_MS.store(0, Ordering::Release);
    moly_arch_riscv32::irq_restore(saved);
}

pub fn status() -> WdtStatus {
    WdtStatus {
        enabled: WDT_ENABLED.load(Ordering::Acquire),
        timeout_ms: WDT_TIMEOUT_MS.load(Ordering::Acquire),
    }
}

/// Trigger a clean full-chip software reset via `RTC_CNTL.options0.sw_sys_rst`.
pub fn software_reset() -> ! {
    unsafe {
        let rtc = esp32c3::RTC_CNTL::steal();
        rtc.options0().modify(|_, w| w.sw_sys_rst().set_bit());
    }
    loop {
        moly_arch_riscv32::wait_for_event();
    }
}
