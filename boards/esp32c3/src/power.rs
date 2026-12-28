//! ESP32-C3 Hardware Power Management Driver (`HAL v1` 10th optional slot `PowerOps`).
//!
//! Provides:
//! - Hardware reset reason inspection from `RTC_CNTL.reset_state`
//! - Glitch-free clock-scaled WFI light sleep (`160 MHz -> 80 MHz` + CPU WFI clock gating)
//!   that keeps APB = 80 MHz, SYSTIMER, and native USB-Serial/JTAG alive without dropping COM
//! - True `RTC_CNTL` timer-wakeup Deep Sleep on real ESP32-C3 silicon (powers down digital
//!   core domains and wakes cleanly via 48-bit RTC timer with reset cause `deep-sleep`)

use moly_core::hal::PowerStatus;
use moly_core::sync::IrqSpinLock;
use moly_core::task;
use moly_core::uart;

use crate::{radio, timer, usb_serial, wdt};

// ESP32-C3 RTC internal 150 kHz RC slow clock nominal rate (~150 ticks/ms)
const RTC_SLOW_TICKS_PER_MS: u64 = 150;
// RTC_CNTL_WAKEUP_ENA bit 3 = RTC Timer wakeup source
const RTC_TIMER_WAKEUP_BIT: u32 = 1 << 3;

static LIGHT_SLEEP_STATS: IrqSpinLock<(u32, u64)> = IrqSpinLock::new((0, 0));

fn decode_reset_cause(code: u8) -> &'static str {
    match code {
        0x01 => "power-on",
        0x03 => "sw-reset",
        0x05 => "deep-sleep",
        0x07 => "timg0-wdt",
        0x08 => "timg1-wdt",
        0x09 => "rtc-wdt",
        0x0F => "brownout",
        0x10 => "rtc-wdt-full",
        0x12 => "super-wdt",
        0x13 => "glitch",
        0x14 => "efuse",
        0x15 => "usb-uart",
        0x16 => "usb-jtag",
        _ => "unknown",
    }
}

fn read_reset_cause_code() -> u8 {
    unsafe {
        esp32c3::RTC_CNTL::steal()
            .reset_state()
            .read()
            .reset_cause_procpu()
            .bits()
    }
}

fn read_cpu_freq_mhz() -> u32 {
    let sel = unsafe {
        esp32c3::SYSTEM::steal()
            .cpu_per_conf()
            .read()
            .cpuperiod_sel()
            .bits()
    };
    match sel {
        0 => 80,
        1 => 160,
        _ => 160,
    }
}

/// Keep CPU clock forced on during normal active execution so native USB-Serial/JTAG
/// and high-rate peripherals never experience WFI clock-gating glitches.
/// Hardware WFI clock gating is enabled strictly inside `light_sleep_ms()` and restored on wake.
pub fn init() {
    unsafe {
        let sys = esp32c3::SYSTEM::steal();
        sys.cpu_per_conf()
            .modify(|_, w| w.cpu_wait_mode_force_on().set_bit());
    }
}

pub fn status() -> PowerStatus {
    let code = read_reset_cause_code();
    let (count, total_ms) = *LIGHT_SLEEP_STATS.lock();
    PowerStatus {
        cpu_freq_mhz: read_cpu_freq_mhz(),
        reset_cause_code: code,
        reset_cause: decode_reset_cause(code),
        light_sleep_supported: true,
        deep_sleep_supported: !radio::is_qemu_env(),
        light_sleep_count: count,
        light_sleep_total_ms: total_ms,
    }
}

/// Enter clock-scaled WFI light sleep (`160 MHz -> 80 MHz`, APB stays 80 MHz, USB stays alive).
/// Returns actual elapsed milliseconds; can be woken early by `Ctrl+C` or cooperative cancel.
pub fn light_sleep_ms(duration_ms: u32) -> Result<u64, &'static str> {
    let start_us = timer::now_us();
    let deadline_us = start_us.saturating_add((duration_ms as u64).saturating_mul(1_000));

    // Step CPU PLL divider from 160 MHz -> 80 MHz and gate CPU clock during WFI
    // (APB remains constant 80 MHz so SYSTIMER & USB stay alive)
    let (prev_sel, prev_force_on) = unsafe {
        let sys = esp32c3::SYSTEM::steal();
        let reg = sys.cpu_per_conf().read();
        let prev = reg.cpuperiod_sel().bits();
        let force_on = reg.cpu_wait_mode_force_on().bit_is_set();
        sys.cpu_per_conf().modify(|_, w| {
            w.cpuperiod_sel()
                .bits(0)
                .cpu_wait_mode_force_on()
                .clear_bit()
        });
        (prev, force_on)
    };

    // Sleep cooperatively in 50 ms slices so the idle task parks in hardware-clock-gated `wfi`
    while timer::now_us() < deadline_us {
        if task::is_current_cancelled() || uart::take_ctrl_c() {
            break;
        }
        let now = timer::now_us();
        let chunk_end = now.saturating_add(50_000).min(deadline_us);
        task::sleep_until_us(chunk_end);
    }

    // Restore prior CPU clock divider (typically 160 MHz) and active force-on policy
    unsafe {
        let sys = esp32c3::SYSTEM::steal();
        sys.cpu_per_conf().modify(|_, w| {
            w.cpuperiod_sel()
                .bits(prev_sel)
                .cpu_wait_mode_force_on()
                .bit(prev_force_on)
        });
    }

    let elapsed_ms = timer::now_us().saturating_sub(start_us) / 1_000;
    {
        let mut st = LIGHT_SLEEP_STATS.lock();
        st.0 = st.0.saturating_add(1);
        st.1 = st.1.saturating_add(elapsed_ms);
    }
    Ok(elapsed_ms)
}

/// Arm ESP32-C3 48-bit RTC sleep timer and power down digital domains for true Deep Sleep.
/// Wakes after ~`duration_ms` via ROM boot with `reset_cause = deep-sleep (0x05)`.
pub fn deep_sleep_ms(duration_ms: u32) -> Result<(), &'static str> {
    if radio::is_qemu_env() {
        return Err("RTC deep sleep requires real ESP32-C3 silicon (not emulated in QEMU)");
    }

    // 1. Cleanly power down active 2.4 GHz radio & watchdog before cutting digital power
    let _ = radio::net::wifi_off();
    let _ = radio::ble::ble_adv_stop();
    wdt::disable();

    // 2. Flush console output so final log line reaches USB host cleanly
    usb_serial::poll_flush();
    task::sleep_until_us(timer::now_us().saturating_add(30_000));
    usb_serial::poll_flush();

    let _saved = moly_arch_riscv32::irq_save_disable();
    unsafe {
        let rtc = esp32c3::RTC_CNTL::steal();

        // 3. Latch current 48-bit RTC timer counter
        rtc.time_update().write(|w| w.time_update().set_bit());
        for _ in 0..2000 {
            core::hint::spin_loop();
        }
        let lo = rtc.time_low0().read().timer_value0_low().bits() as u64;
        let hi = rtc.time_high0().read().timer_value0_high().bits() as u64;
        let now_rtc = (hi << 32) | lo;

        // 4. Arm RTC sleep timer alarm target
        let delta = (duration_ms as u64).saturating_mul(RTC_SLOW_TICKS_PER_MS);
        let target = now_rtc.wrapping_add(delta.max(150));
        rtc.slp_timer0()
            .write(|w| w.slp_val_lo().bits(target as u32));
        rtc.slp_timer1().write(|w| {
            w.slp_val_hi()
                .bits(((target >> 32) & 0xFFFF) as u16)
                .main_timer_alarm_en()
                .set_bit()
        });

        // 5. Clear sleep reject/interrupt flags and enable RTC Timer wakeup source
        rtc.slp_reject_conf().write(|w| w.bits(0));
        rtc.int_clr().write(|w| w.bits(0xFFFF_FFFF));
        rtc.wakeup_state()
            .modify(|_, w| w.wakeup_ena().bits(RTC_TIMER_WAKEUP_BIT));

        // 6. Enable power-down of digital core, CPU top, peripherals, Wi-Fi, and BT domains
        rtc.dig_pwc().modify(|_, w| {
            w.dg_wrap_force_pu()
                .clear_bit()
                .wifi_force_pu()
                .clear_bit()
                .bt_force_pu()
                .clear_bit()
                .cpu_top_force_pu()
                .clear_bit()
                .dg_peri_force_pu()
                .clear_bit()
                .dg_wrap_pd_en()
                .set_bit()
                .wifi_pd_en()
                .set_bit()
                .bt_pd_en()
                .set_bit()
                .cpu_top_pd_en()
                .set_bit()
                .dg_peri_pd_en()
                .set_bit()
        });

        // 7. Trigger hardware Deep Sleep transition (chip resets on RTC timer wakeup)
        rtc.state0().modify(|_, w| w.sleep_en().set_bit());
    }

    loop {
        moly_arch_riscv32::wait_for_event();
    }
}
