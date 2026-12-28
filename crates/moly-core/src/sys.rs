//! Platform-independent hardware RNG, watchdog (WDT), power management, & system utilities.

use crate::hal::{self, PowerStatus, WdtStatus};

/// Read a 32-bit hardware random number directly from the chip RNG peripheral.
#[inline]
pub fn rand_u32() -> u32 {
    hal::hw_rand_u32()
}

/// Return a random integer in `[min, max)` using hardware entropy.
pub fn rand_range(min: i64, max: i64) -> Result<i64, &'static str> {
    if max <= min {
        return Err("rand_range requires max > min");
    }
    let span = (max - min) as u64;
    let r = ((rand_u32() as u64) << 32) | (rand_u32() as u64);
    Ok(min + (r % span) as i64)
}

pub fn wdt_on(timeout_ms: u32) -> Result<WdtStatus, &'static str> {
    hal::wdt_enable(timeout_ms)
}

#[inline]
pub fn wdt_feed() {
    hal::wdt_feed();
}

#[inline]
pub fn wdt_off() {
    hal::wdt_disable();
}

#[inline]
pub fn wdt_status() -> WdtStatus {
    hal::wdt_status()
}

#[inline]
pub fn power_status() -> Option<PowerStatus> {
    hal::power_status()
}

pub fn light_sleep_ms(duration_ms: u32) -> Result<u64, &'static str> {
    if !(10..=3_600_000).contains(&duration_ms) {
        return Err("light sleep duration must be 10..=3600000 ms");
    }
    hal::power_light_sleep_ms(duration_ms)
}

pub fn deep_sleep_ms(duration_ms: u32) -> Result<(), &'static str> {
    if !(100..=86_400_000).contains(&duration_ms) {
        return Err("deep sleep duration must be 100..=86400000 ms");
    }
    hal::power_deep_sleep_ms(duration_ms)
}
