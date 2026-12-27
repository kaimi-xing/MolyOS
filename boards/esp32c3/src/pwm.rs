//! ESP32-C3 6-channel hardware LEDC PWM driver (`esp32c3::LEDC`, `0x6001_9000`).
//!
//! Supports arbitrary frequencies (`1 Hz .. 40 kHz`) including 50 Hz RC servos,
//! 1 kHz LED dimming, and 20 kHz motor drive, routed to any safe GPIO pin via
//! GPIO Matrix signals `LEDC_LS_SIG_OUT0..5` (indices `45..=50`).

use moly_core::hal::{GpioMode, PwmStatus};
use moly_core::sync::IrqSpinLock;

use crate::gpio;

const LEDC_CHANNELS: usize = 6;
const LEDC_SIG_OUT_BASE: u8 = 45;
const APB_CLK_HZ: u64 = 80_000_000;

#[derive(Clone, Copy)]
struct ChState {
    enabled: bool,
    pin: u8,
    freq_hz: u32,
    duty_res: u8,
    duty_permille: u16,
}

impl ChState {
    const fn empty() -> Self {
        Self {
            enabled: false,
            pin: 0,
            freq_hz: 0,
            duty_res: 10,
            duty_permille: 0,
        }
    }
}

static CHANNELS: IrqSpinLock<[ChState; LEDC_CHANNELS]> =
    IrqSpinLock::new([ChState::empty(); LEDC_CHANNELS]);

fn validate_pin(pin: u8) -> Result<(), &'static str> {
    if pin >= gpio::GPIO_COUNT {
        return Err("ESP32-C3 pin out of range (0..21)");
    }
    if (12..=17).contains(&pin) {
        return Err("GPIO12..17 are reserved for internal SPI Flash");
    }
    if pin == 18 || pin == 19 {
        return Err("GPIO18/19 are reserved for native USB-Serial/JTAG console");
    }
    if pin == 20 || pin == 21 {
        return Err("GPIO20/21 are reserved for UART0 console");
    }
    Ok(())
}

/// Choose highest duty bit resolution (14 down to 8) whose 10.8 fixed-point
/// clock divider fits in `[256, 262_143]`.
fn compute_timer_params(freq_hz: u32) -> Result<(u8, u32), &'static str> {
    if !(1..=40_000).contains(&freq_hz) {
        return Err("PWM frequency must be 1..=40000 Hz");
    }
    for res in [14u8, 13, 12, 11, 10, 9, 8] {
        let denom = (freq_hz as u64) * (1u64 << res);
        let div_q8 = (APB_CLK_HZ * 256) / denom;
        if (256..=0x3_FFFF).contains(&div_q8) {
            return Ok((res, div_q8 as u32));
        }
    }
    Err("requested PWM frequency cannot be synthesized by LEDC")
}

pub fn setup(ch: u8, pin: u8, freq_hz: u32) -> Result<PwmStatus, &'static str> {
    if (ch as usize) >= LEDC_CHANNELS {
        return Err("ESP32-C3 LEDC channel must be 0..=5");
    }
    validate_pin(pin)?;
    let (res, div_q8) = compute_timer_params(freq_hz)?;
    let timer_idx = (ch as usize) % 4;
    let ch_idx = ch as usize;

    {
        let mut table = CHANNELS.lock();
        unsafe {
            let sys = esp32c3::SYSTEM::steal();
            sys.perip_clk_en0().modify(|_, w| w.ledc_clk_en().set_bit());

            let ledc = esp32c3::LEDC::steal();
            // Select 80 MHz APB clock for LEDC
            ledc.conf()
                .modify(|_, w| w.apb_clk_sel().bits(1).clk_en().set_bit());

            // Configure dedicated LEDC timer
            let t = ledc.timer(timer_idx);
            t.conf().modify(|_, w| w.rst().set_bit());
            t.conf().write(|w| {
                w.duty_res()
                    .bits(res)
                    .clk_div()
                    .bits(div_q8)
                    .pause()
                    .clear_bit()
                    .rst()
                    .clear_bit()
                    .tick_sel()
                    .clear_bit()
            });
            t.conf().modify(|_, w| w.para_up().set_bit());

            // Configure LEDC channel bound to timer_idx with initial 0% duty
            let c = ledc.ch(ch_idx);
            c.hpoint().write(|w| w.hpoint().bits(0));
            c.duty().write(|w| w.duty().bits(0));
            c.conf0().write(|w| {
                w.timer_sel()
                    .bits(timer_idx as u8)
                    .sig_out_en()
                    .set_bit()
                    .idle_lv()
                    .clear_bit()
                    .para_up()
                    .set_bit()
            });
            c.conf1().write(|w| {
                w.duty_scale()
                    .bits(0)
                    .duty_cycle()
                    .bits(1)
                    .duty_num()
                    .bits(1)
                    .duty_inc()
                    .set_bit()
                    .duty_start()
                    .set_bit()
            });

            // Route LEDC_LS_SIG_OUT{ch} to physical GPIO pin via IO_MUX + GPIO Matrix
            let io_mux = esp32c3::IO_MUX::steal();
            let gpio_reg = esp32c3::GPIO::steal();
            io_mux
                .gpio(pin as usize)
                .modify(|_, w| w.mcu_sel().bits(1).fun_ie().set_bit().fun_drv().bits(2));
            gpio_reg
                .func_out_sel_cfg(pin as usize)
                .write(|w| w.out_sel().bits(LEDC_SIG_OUT_BASE + ch).oen_sel().clear_bit());
            gpio_reg.enable_w1ts().write(|w| w.bits(1u32 << pin));
        }

        table[ch_idx] = ChState {
            enabled: true,
            pin,
            freq_hz,
            duty_res: res,
            duty_permille: 0,
        };
    }

    Ok(status(ch).unwrap())
}

pub fn set_duty_pm(ch: u8, permille: u16) -> Result<(), &'static str> {
    if (ch as usize) >= LEDC_CHANNELS {
        return Err("ESP32-C3 LEDC channel must be 0..=5");
    }
    if permille > 1000 {
        return Err("duty permille must be 0..=1000");
    }

    let mut table = CHANNELS.lock();
    let st = &mut table[ch as usize];
    if !st.enabled {
        return Err("PWM channel not initialized (call pwm::setup first)");
    }

    let max_ticks = 1u32 << st.duty_res;
    let ticks = ((max_ticks as u64 * permille as u64) / 1000) as u32;
    // ESP32-C3 LEDC duty register holds integer duty in bits [24:4] (<< 4)
    let duty_reg = (ticks << 4).min(0x01FF_FFFF);

    unsafe {
        let ledc = esp32c3::LEDC::steal();
        let c = ledc.ch(ch as usize);
        c.duty().write(|w| w.duty().bits(duty_reg));
        c.conf1().write(|w| {
            w.duty_scale()
                .bits(0)
                .duty_cycle()
                .bits(1)
                .duty_num()
                .bits(1)
                .duty_inc()
                .set_bit()
                .duty_start()
                .set_bit()
        });
        c.conf0().modify(|_, w| w.para_up().set_bit());
    }

    st.duty_permille = permille;
    Ok(())
}

pub fn off(ch: u8) -> Result<(), &'static str> {
    if (ch as usize) >= LEDC_CHANNELS {
        return Err("ESP32-C3 LEDC channel must be 0..=5");
    }
    let pin = {
        let mut table = CHANNELS.lock();
        let st = &mut table[ch as usize];
        let p = st.pin;
        let was_en = st.enabled;
        st.enabled = false;
        st.duty_permille = 0;

        unsafe {
            let ledc = esp32c3::LEDC::steal();
            let c = ledc.ch(ch as usize);
            c.conf0()
                .modify(|_, w| w.sig_out_en().clear_bit().idle_lv().clear_bit().para_up().set_bit());
        }
        if was_en { Some(p) } else { None }
    };

    if let Some(p) = pin {
        let _ = gpio::set_mode(p, GpioMode::Input);
    }
    Ok(())
}

pub fn status(ch: u8) -> Option<PwmStatus> {
    if (ch as usize) >= LEDC_CHANNELS {
        return None;
    }
    let table = CHANNELS.lock();
    let st = table[ch as usize];
    Some(PwmStatus {
        channel: ch,
        enabled: st.enabled,
        pin: st.pin,
        freq_hz: st.freq_hz,
        duty_permille: st.duty_permille,
    })
}
