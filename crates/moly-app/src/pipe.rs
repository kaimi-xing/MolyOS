//! Native Rust producer-consumer IPC pipeline demo using hardware RNG.
//!
//! Spawns two independent preemptive tasks:
//! - `pipe_prod`: samples hardware RNG every 150 ms and posts to IPC channel `"sensor"`
//! - `pipe_cons`: blocks on `ipc::recv("sensor", 2000)` (0% CPU!) and logs each sample

use moly_core::app::AppDescriptor;
use moly_core::ipc::{self, IpcMsg};
use moly_core::{println, sys, task, time};

pub static APP: AppDescriptor = AppDescriptor {
    name: "pipe",
    usage: "run pipe [count=3]",
    description: "Run producer/consumer IPC pipeline powered by hardware RNG",
    launch,
};

fn producer_entry(count: usize) {
    for seq in 1..=count {
        let reading = sys::rand_range(200, 350).unwrap_or(250);
        let _ = ipc::send("sensor", IpcMsg::Int(reading));
        if seq < count {
            time::sleep_ms(150);
        }
    }
}

fn consumer_entry(count: usize) {
    for seq in 1..=count {
        match ipc::recv("sensor", 2000, None) {
            Ok(Some(IpcMsg::Int(val))) => {
                println!(
                    "\r[pipe #{:02}] IPC received sensor={}.{} C (blocked wakeup)",
                    seq,
                    val / 10,
                    val % 10
                );
            }
            _ => {
                println!("\r[pipe #{:02}] IPC receive timeout", seq);
                break;
            }
        }
    }
}

fn launch(args: &[&str]) -> Result<usize, &'static str> {
    let count: usize = match args.first() {
        Some(s) => s.parse().map_err(|_| "invalid sample count")?,
        None => 3,
    };
    if count == 0 || count > 20 {
        return Err("count must be 1..=20");
    }
    let cons_id = task::spawn("pipe_cons", task::PRIO_NORMAL, 3072, consumer_entry, count)?;
    let _prod_id = task::spawn("pipe_prod", task::PRIO_NORMAL, 3072, producer_entry, count)?;
    Ok(cons_id)
}
