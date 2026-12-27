//! Intentional CPU-bound tight loop stress test.
//!
//! Never calls `sleep_ms()` or `yield_now()`! Proves Moly OS's hardware timer
//! preemption keeps LED blinking and interactive UART Shell silky-smooth even
//! under 100% CPU contention.

use core::hint::black_box;

use moly_core::app::AppDescriptor;
use moly_core::sync::IrqSpinLock;
use moly_core::{println, task, time};

static STRESS_ITERS: IrqSpinLock<u64> = IrqSpinLock::new(0);

pub static APP: AppDescriptor = AppDescriptor {
    name: "stress",
    usage: "run stress [secs=0]",
    description: "Busy-loop CPU stress task (no yield!) to prove real preemption",
    launch,
};

fn stress_entry(duration_secs: usize) {
    let deadline_us = if duration_secs == 0 {
        u64::MAX
    } else {
        time::now_us().saturating_add((duration_secs as u64) * 1_000_000)
    };

    let mut acc: u32 = 0x1234_5678;
    let mut local_count: u64 = 0;

    while time::now_us() < deadline_us {
        // Pure CPU math with zero yield / zero sleep
        for _ in 0..256 {
            acc = acc.wrapping_mul(1664525).wrapping_add(1013904223);
            black_box(acc);
        }
        local_count += 256;
        if (local_count & 0xFFFF) == 0 {
            let mut g = STRESS_ITERS.lock();
            *g = g.wrapping_add(0x1_0000);
        }
    }

    let total = *STRESS_ITERS.lock();
    println!(
        "\n\x1b[32m[stress]\x1b[0m Finished {}s CPU stress ({} iters, total={})",
        duration_secs,
        local_count,
        total
    );
}

fn launch(args: &[&str]) -> Result<usize, &'static str> {
    let secs: usize = match args.first() {
        Some(s) => s.parse().map_err(|_| "invalid seconds")?,
        None => 0,
    };
    task::spawn("cpu_stress", task::PRIO_LOW, 3072, stress_entry, secs)
}
