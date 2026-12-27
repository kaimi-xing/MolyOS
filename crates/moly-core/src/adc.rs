//! Platform-independent 12-bit ADC analog sampling API.

use crate::hal;

/// Read raw 12-bit ADC sample (`0..=4095`).
pub fn read_raw(pin: u8) -> Result<u16, &'static str> {
    hal::adc_read_raw(pin)
}

/// Read calibrated approximate voltage in millivolts (`mV`).
pub fn read_mv(pin: u8) -> Result<u32, &'static str> {
    hal::adc_read_mv(pin)
}
