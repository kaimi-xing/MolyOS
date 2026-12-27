//! Platform-independent PWM & RC Servo API (LED dimming, motor speed, servos).

use alloc::vec::Vec;

use crate::hal::{self, PwmStatus};

pub const MAX_CHANNELS: u8 = 6;

pub fn setup(ch: u8, pin: u8, freq_hz: u32) -> Result<PwmStatus, &'static str> {
    hal::pwm_setup(ch, pin, freq_hz)
}

/// Set duty cycle as an integer percentage (`0..=100`).
pub fn duty_percent(ch: u8, percent: u8) -> Result<(), &'static str> {
    if percent > 100 {
        return Err("duty percent must be 0..=100");
    }
    hal::pwm_set_duty_pm(ch, (percent as u16) * 10)
}

/// Set high-resolution duty cycle in permille (`0..=1000`, i.e. 0.1% steps).
pub fn duty_permille(ch: u8, permille: u16) -> Result<(), &'static str> {
    if permille > 1000 {
        return Err("duty permille must be 0..=1000");
    }
    hal::pwm_set_duty_pm(ch, permille)
}

/// Drive a standard 50 Hz RC servo (`0..=180` degrees -> 0.5ms..2.5ms pulse = 25..125 permille).
/// Channel must be initialized at 50 Hz via `pwm::setup(ch, pin, 50)`.
pub fn servo_angle(ch: u8, angle_deg: u16) -> Result<u16, &'static str> {
    if angle_deg > 180 {
        return Err("servo angle must be 0..=180 degrees");
    }
    let st = hal::pwm_status(ch).ok_or("PWM channel not initialized (call pwm::setup(ch, pin, 50))")?;
    if !st.enabled {
        return Err("PWM channel is off (call pwm::setup(ch, pin, 50))");
    }
    // At 50 Hz (20 ms period): 0 deg = 0.5 ms (25/1000), 180 deg = 2.5 ms (125/1000)
    let permille = 25 + ((angle_deg as u32 * 100) / 180) as u16;
    hal::pwm_set_duty_pm(ch, permille)?;
    Ok(permille)
}

pub fn off(ch: u8) -> Result<(), &'static str> {
    hal::pwm_off(ch)
}

pub fn active_channels() -> Vec<PwmStatus> {
    let mut out = Vec::new();
    for ch in 0..MAX_CHANNELS {
        if let Some(st) = hal::pwm_status(ch) {
            if st.enabled {
                out.push(st);
            }
        }
    }
    out
}
