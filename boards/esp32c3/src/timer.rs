//! ESP32-C3 SYSTIMER hardware driver (16 MHz monotonic clock + 1 kHz OS tick).

pub const SYSTIMER_FREQ_HZ: u64 = 16_000_000;
pub const TICK_HZ: u32 = 1_000;
/// 16,000 ticks @ 16 MHz = exact 1 ms periodic preemptive interrupt.
const TICK_PERIOD_TICKS: u32 = (SYSTIMER_FREQ_HZ / (TICK_HZ as u64)) as u32;

pub fn init() {
    unsafe {
        let sys = esp32c3::SYSTEM::steal();
        sys.perip_clk_en0()
            .modify(|_, w| w.systimer_clk_en().set_bit());

        let st = esp32c3::SYSTIMER::steal();

        // Enable SYSTIMER clock and Unit 0 monotonic counter
        st.conf().modify(|_, w| {
            w.clk_en()
                .set_bit()
                .timer_unit0_work_en()
                .set_bit()
                .target0_work_en()
                .clear_bit()
        });

        // Reset Unit 0 counter to 0 at kernel boot
        st.unit0load().hi().write(|w| w.bits(0));
        st.unit0load().lo().write(|w| w.bits(0));
        st.unit0_load().write(|w| w.load().set_bit());

        // Configure Target 0 comparator in periodic mode on Unit 0 (1 ms period)
        st.target0_conf().write(|w| {
            w.timer_unit_sel()
                .clear_bit()
                .period_mode()
                .set_bit()
                .period()
                .bits(TICK_PERIOD_TICKS)
        });
        st.comp0_load().write(|w| w.load().set_bit());

        // Arm Target 0 comparator and interrupt
        st.conf().modify(|_, w| w.target0_work_en().set_bit());
        st.int_clr().write(|w| w.target0().clear_bit_by_one());
        st.int_ena().modify(|_, w| w.target0().set_bit());
    }
}

/// Read monotonic hardware microseconds since kernel boot (16 MHz -> /16).
pub fn now_us() -> u64 {
    let saved = moly_arch_riscv32::irq_save_disable();
    let ticks: u64 = unsafe {
        let st = esp32c3::SYSTIMER::steal();
        st.unit0_op().write(|w| w.update().set_bit());
        while !st.unit0_op().read().value_valid().bit_is_set() {
            core::hint::spin_loop();
        }
        let hi = st.unit0_value().hi().read().value_hi().bits() as u64;
        let lo = st.unit0_value().lo().read().value_lo().bits() as u64;
        (hi << 32) | lo
    };
    moly_arch_riscv32::irq_restore(saved);
    ticks / 16
}

pub fn clear_tick_irq() {
    unsafe {
        let st = esp32c3::SYSTIMER::steal();
        st.int_clr().write(|w| w.target0().clear_bit_by_one());
    }
    crate::usb_serial::poll_flush();
}
