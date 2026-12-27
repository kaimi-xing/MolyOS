//! Periodic UART telemetry beacon demonstrating clean concurrent serial output.

use moly_core::app::AppDescriptor;
use moly_core::{gpio, mm, println, task, time};

pub static APP: AppDescriptor = AppDescriptor {
    name: "beacon",
    usage: "run beacon [ms=1000] [n=5]",
    description: "Emit periodic telemetry frames over UART concurrently",
    launch,
};

fn beacon_entry(packed: usize) {
    let count = (packed & 0xFF) as u32;
    let period_ms = ((packed >> 8) as u64).max(100);

    let mut seq = 1u32;
    loop {
        let heap = mm::stats();
        let sched = task::stats();
        let pins = gpio::active_pins();
        let toggles: u64 = pins.iter().map(|p| p.toggles).sum();

        println!(
            "\r\x1b[36m[beacon #{:02}]\x1b[0m up={}ms | tasks={} | sw={} | heap_used={}B | gpio_edges={}",
            seq,
            time::now_ms(),
            sched.active_tasks,
            sched.total_switches,
            heap.used_bytes,
            toggles
        );

        if count != 0 && seq >= count {
            break;
        }
        seq += 1;
        time::sleep_ms(period_ms);
    }
}

fn launch(args: &[&str]) -> Result<usize, &'static str> {
    let period_ms: u64 = match args.first() {
        Some(s) => s.parse().map_err(|_| "invalid interval_ms")?,
        None => 1000,
    };
    let count: u8 = match args.get(1) {
        Some(s) => s.parse().map_err(|_| "invalid count (0..255)")?,
        None => 5,
    };
    if period_ms < 100 || period_ms > 60_000 {
        return Err("period_ms must be between 100 and 60000");
    }
    let packed = (count as usize) | ((period_ms as usize) << 8);
    task::spawn("uart_beacon", task::PRIO_NORMAL, 4096, beacon_entry, packed)
}
