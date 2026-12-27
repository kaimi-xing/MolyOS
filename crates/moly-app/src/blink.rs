//! Native Rust LED blink app driving real hardware GPIO pins concurrently.

use alloc::format;

use moly_core::app::AppDescriptor;
use moly_core::gpio;
use moly_core::hal::GpioMode;
use moly_core::task;
use moly_core::time;

pub static APP: AppDescriptor = AppDescriptor {
    name: "blink",
    usage: "run blink [pin=8] [ms=500]",
    description: "Toggle a real hardware GPIO pin periodically in its own task",
    launch,
};

/// Pack `(pin, period_ms)` into a single `usize` (zero heap leak if forcefully killed).
fn blink_entry(packed: usize) {
    let pin = (packed & 0xFF) as u8;
    let period_ms = ((packed >> 8) as u64).max(20);

    if gpio::set_mode(pin, GpioMode::Output).is_err() {
        return;
    }

    loop {
        let _ = gpio::toggle(pin);
        time::sleep_ms(period_ms);
    }
}

pub fn spawn_blinker(pin: u8, period_ms: u64) -> Result<usize, &'static str> {
    if period_ms < 20 || period_ms > 60_000 {
        return Err("period_ms must be between 20 and 60000");
    }
    // Validate pin before spawning
    gpio::set_mode(pin, GpioMode::Output)?;
    let packed = (pin as usize) | ((period_ms as usize) << 8);
    let name = format!("led_gpio{}", pin);
    task::spawn(&name, task::PRIO_NORMAL, 3072, blink_entry, packed)
}

fn launch(args: &[&str]) -> Result<usize, &'static str> {
    let pin: u8 = match args.first() {
        Some(s) => s.parse().map_err(|_| "invalid pin number")?,
        None => 8,
    };
    let period_ms: u64 = match args.get(1) {
        Some(s) => s.parse().map_err(|_| "invalid period_ms")?,
        None => 500,
    };
    spawn_blinker(pin, period_ms)
}
