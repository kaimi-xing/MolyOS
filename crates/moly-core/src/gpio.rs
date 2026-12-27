//! Platform-independent GPIO API with live pin telemetry & hardware EXTI interrupts.
//!
//! Every write/read/toggle/IRQ config goes directly to the real board hardware via `hal`.
//! Tasks calling `wait_edge(...)` enter `BlockedIpc` (0% CPU usage) and wake immediately
//! inside the hardware GPIO ISR when the configured rising/falling/any edge fires.

use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::hal::{self, GpioEdge, GpioMode};
use crate::sync::IrqSpinLock;
use crate::task;
use crate::time;

const MAX_TRACKED_PINS: usize = 64;

#[derive(Debug, Clone, Copy)]
pub struct PinStatus {
    pub pin: u8,
    pub mode: Option<GpioMode>,
    pub level: bool,
    pub toggles: u64,
    pub irq_edge: GpioEdge,
    pub irqs: u64,
}

#[derive(Clone, Copy)]
struct PinTrack {
    mode: Option<GpioMode>,
    toggles: u64,
    irq_edge: GpioEdge,
    irqs: u64,
    last_edge_us: u64,
}

impl PinTrack {
    const fn empty() -> Self {
        Self {
            mode: None,
            toggles: 0,
            irq_edge: GpioEdge::Off,
            irqs: 0,
            last_edge_us: 0,
        }
    }
}

static PIN_TRACK: IrqSpinLock<[PinTrack; MAX_TRACKED_PINS]> =
    IrqSpinLock::new([PinTrack::empty(); MAX_TRACKED_PINS]);

pub fn set_mode(pin: u8, mode: GpioMode) -> Result<(), &'static str> {
    hal::gpio_set_mode(pin, mode)?;
    if (pin as usize) < MAX_TRACKED_PINS {
        let mut tbl = PIN_TRACK.lock();
        tbl[pin as usize].mode = Some(mode);
    }
    Ok(())
}

fn edge_matches(edge: GpioEdge, prev: bool, next: bool) -> bool {
    match edge {
        GpioEdge::Off => false,
        GpioEdge::Rising => !prev && next,
        GpioEdge::Falling => prev && !next,
        GpioEdge::Any => prev != next,
    }
}

pub fn write(pin: u8, high: bool) -> Result<(), &'static str> {
    let prev = hal::gpio_read(pin).unwrap_or(false);
    hal::gpio_write(pin, high)?;
    let mut soft_wake = false;
    if (pin as usize) < MAX_TRACKED_PINS {
        let mut tbl = PIN_TRACK.lock();
        if tbl[pin as usize].mode.is_none() {
            tbl[pin as usize].mode = Some(GpioMode::Output);
        }
        if prev != high {
            tbl[pin as usize].toggles += 1;
            // Software edge mirror when an output pin itself is armed (also enables QEMU EXTI tests)
            if edge_matches(tbl[pin as usize].irq_edge, prev, high) {
                tbl[pin as usize].irqs += 1;
                tbl[pin as usize].last_edge_us = time::now_us();
                soft_wake = true;
            }
        }
    }
    if soft_wake {
        task::wake_ipc_waiters();
    }
    Ok(())
}

pub fn read(pin: u8) -> Result<bool, &'static str> {
    hal::gpio_read(pin)
}

pub fn toggle(pin: u8) -> Result<bool, &'static str> {
    let prev = hal::gpio_read(pin).unwrap_or(false);
    let new_level = hal::gpio_toggle(pin)?;
    let mut soft_wake = false;
    if (pin as usize) < MAX_TRACKED_PINS {
        let mut tbl = PIN_TRACK.lock();
        if tbl[pin as usize].mode.is_none() {
            tbl[pin as usize].mode = Some(GpioMode::Output);
        }
        tbl[pin as usize].toggles += 1;
        if edge_matches(tbl[pin as usize].irq_edge, prev, new_level) {
            tbl[pin as usize].irqs += 1;
            tbl[pin as usize].last_edge_us = time::now_us();
            soft_wake = true;
        }
    }
    if soft_wake {
        task::wake_ipc_waiters();
    }
    Ok(new_level)
}

/// Enable or disable a hardware external edge interrupt on `pin`.
pub fn set_irq(pin: u8, edge: GpioEdge) -> Result<(), &'static str> {
    hal::gpio_set_irq(pin, edge)?;
    if (pin as usize) < MAX_TRACKED_PINS {
        let mut tbl = PIN_TRACK.lock();
        tbl[pin as usize].irq_edge = edge;
    }
    Ok(())
}

/// Total hardware (or armed self-toggle) edge interrupt count observed on `pin`.
pub fn irq_count(pin: u8) -> u64 {
    if (pin as usize) >= MAX_TRACKED_PINS {
        return 0;
    }
    let tbl = PIN_TRACK.lock();
    tbl[pin as usize].irqs
}

/// Timestamp (`us` since boot) of the most recent edge interrupt on `pin`.
pub fn last_edge_us(pin: u8) -> u64 {
    if (pin as usize) >= MAX_TRACKED_PINS {
        return 0;
    }
    let tbl = PIN_TRACK.lock();
    tbl[pin as usize].last_edge_us
}

/// Reset the edge interrupt counter for `pin`.
pub fn clear_irq_count(pin: u8) {
    if (pin as usize) < MAX_TRACKED_PINS {
        let mut tbl = PIN_TRACK.lock();
        tbl[pin as usize].irqs = 0;
    }
}

/// Called directly from the board's GPIO hardware interrupt handler (IRQs masked).
/// Returns `true` if any blocked task should be rescheduled immediately.
pub fn on_irq_mask(mut pin_mask: u32) -> bool {
    if pin_mask == 0 {
        return false;
    }
    let now = hal::now_us();
    let mut fired = false;
    {
        let mut tbl = PIN_TRACK.lock();
        while pin_mask != 0 {
            let pin = pin_mask.trailing_zeros() as usize;
            pin_mask &= pin_mask - 1;
            if pin < MAX_TRACKED_PINS && tbl[pin].irq_edge != GpioEdge::Off {
                // 3 ms hardware glitch/bounce suppression on mechanical switches
                if now.saturating_sub(tbl[pin].last_edge_us) >= 3_000 || tbl[pin].irqs == 0 {
                    tbl[pin].irqs = tbl[pin].irqs.wrapping_add(1);
                    tbl[pin].last_edge_us = now;
                    fired = true;
                }
            }
        }
    }
    if fired {
        task::wake_ipc_waiters_from_irq();
    }
    fired
}

/// Block the calling task (0% CPU) until `pin` fires a hardware `edge` interrupt,
/// `timeout_ms` expires (returns `Ok(false)`), or `Ctrl+C` / `task::kill` cancels it.
pub fn wait_edge(
    pin: u8,
    edge: GpioEdge,
    timeout_ms: u64,
    cancel: Option<&AtomicBool>,
) -> Result<bool, &'static str> {
    if edge == GpioEdge::Off {
        return Err("wait_edge requires rising, falling, or any");
    }
    set_irq(pin, edge)?;

    let start_cnt = irq_count(pin);
    let deadline_us = if timeout_ms == 0 {
        u64::MAX
    } else {
        time::now_us().saturating_add(timeout_ms.saturating_mul(1_000))
    };

    loop {
        if let Some(flag) = cancel {
            if flag.load(Ordering::Acquire) {
                return Err("interrupted (Ctrl+C)");
            }
        }
        if task::is_current_cancelled() {
            return Err("task cancelled");
        }

        let saved = hal::irq_save_disable();
        if irq_count(pin) != start_cnt {
            hal::irq_restore(saved);
            return Ok(true);
        }

        let now = time::now_us();
        if now >= deadline_us {
            hal::irq_restore(saved);
            return Ok(false);
        }

        let wake_us = if cancel.is_some() {
            deadline_us.min(now.saturating_add(20_000))
        } else {
            deadline_us.min(now.saturating_add(200_000))
        };

        task::block_current_ipc_locked(wake_us);
        hal::trigger_yield();
        hal::irq_restore(saved);
    }
}

/// Snapshot of all configured GPIO pins with their live hardware levels & IRQ telemetry.
pub fn active_pins() -> Vec<PinStatus> {
    let count = (hal::info().gpio_count as usize).min(MAX_TRACKED_PINS);
    let mut out = Vec::new();
    for pin in 0..count {
        let (mode, toggles, irq_edge, irqs) = {
            let tbl = PIN_TRACK.lock();
            (
                tbl[pin].mode,
                tbl[pin].toggles,
                tbl[pin].irq_edge,
                tbl[pin].irqs,
            )
        };
        if mode.is_some() || irq_edge != GpioEdge::Off || irqs > 0 {
            let level = hal::gpio_read(pin as u8).unwrap_or(false);
            out.push(PinStatus {
                pin: pin as u8,
                mode,
                level,
                toggles,
                irq_edge,
                irqs,
            });
        }
    }
    out
}
