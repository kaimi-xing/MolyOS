//! Platform-independent hardware RNG, hardware watchdog (WDT), & system utilities.

use crate::hal::{self, WdtStatus};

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
