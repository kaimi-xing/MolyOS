//! Monotonic hardware time, SNTP wall-clock epoch, and preemptive task sleep API.

use core::sync::atomic::{AtomicBool, Ordering};

use crate::hal;
use crate::sync::IrqSpinLock;
use crate::task;

static EPOCH_OFFSET_US: IrqSpinLock<Option<i64>> = IrqSpinLock::new(None);

#[inline]
pub fn now_us() -> u64 {
    hal::now_us()
}

#[inline]
pub fn now_ms() -> u64 {
    hal::now_us() / 1_000
}

#[inline]
pub fn ticks() -> u64 {
    task::ticks()
}

/// Record real-world Unix wall-clock timestamp (in microseconds) calibrated via SNTP.
pub fn set_epoch_us(unix_us: u64) {
    let mono = now_us() as i64;
    let offset = (unix_us as i64).wrapping_sub(mono);
    *EPOCH_OFFSET_US.lock() = Some(offset);
}

/// Returns `true` if wall-clock Unix time has been calibrated via SNTP.
pub fn is_synced() -> bool {
    EPOCH_OFFSET_US.lock().is_some()
}

/// Current real-world Unix timestamp in milliseconds (`0` before SNTP sync).
pub fn epoch_ms() -> u64 {
    let off = *EPOCH_OFFSET_US.lock();
    match off {
        Some(delta) => ((now_us() as i64).wrapping_add(delta)).max(0) as u64 / 1_000,
        None => 0,
    }
}

/// Current real-world Unix timestamp in seconds (`0` before SNTP sync).
pub fn epoch_s() -> u64 {
    epoch_ms() / 1_000
}

/// Put the calling task to sleep for at least `ms` milliseconds, yielding the CPU
/// immediately to other ready tasks (0% busy-wait overhead).
pub fn sleep_ms(ms: u64) {
    if ms == 0 {
        task::yield_now();
        return;
    }
    let wake_us = now_us().saturating_add(ms.saturating_mul(1_000));
    task::sleep_until_us(wake_us);
}

/// Sleep up to `ms` milliseconds, waking early (within ~20ms) if `cancel` or task `kill()` fires.
/// Returns `true` if interrupted by cancellation, `false` if full sleep elapsed.
pub fn sleep_ms_cancelable(ms: u64, cancel: &AtomicBool) -> bool {
    let deadline_us = now_us().saturating_add(ms.saturating_mul(1_000));
    loop {
        if cancel.load(Ordering::Acquire) || task::is_current_cancelled() {
            return true;
        }
        let now = now_us();
        if now >= deadline_us {
            return false;
        }
        let rem_us = deadline_us - now;
        let step_us = rem_us.min(20_000);
        task::sleep_until_us(now.saturating_add(step_us));
    }
}

/// Sleep up to `ms` milliseconds with 0% CPU polling; wakes instantly if `task::kill()` cancels this task.
pub fn sleep_ms_or_cancelled(ms: u64) -> bool {
    if task::is_current_cancelled() {
        return true;
    }
    if ms == 0 {
        task::yield_now();
        return task::is_current_cancelled();
    }
    let deadline_us = now_us().saturating_add(ms.saturating_mul(1_000));
    task::sleep_until_us(deadline_us);
    task::is_current_cancelled()
}
