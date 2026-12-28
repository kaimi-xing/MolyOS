//! Standard `no_std` safe Rust `.mapp` demo for Moly OS v1.2.0.
//!
//! Compile ONCE with `cargo build --release` and execute unmodified across
//! ESP32-C3 (RV32), QEMU virt (RV32), ARM Cortex-M3 (Thumb-2), and SiFive U540 (RV64)!

#![no_std]
#![forbid(unsafe_code)]

use moly_sdk::{evt, println, sys, time};

moly_sdk::app!(main);

fn fib(n: u32) -> u32 {
    let (mut a, mut b) = (0u32, 1u32);
    for _ in 0..n {
        let next = a.wrapping_add(b);
        a = b;
        b = next;
    }
    a
}

fn main() -> i32 {
    let t0 = time::now_ms();
    let f10 = fib(10); // 55
    // Verify IEEE-754 floating-point math inside the sandbox (e.g. sensor filtering)
    let raw: f64 = 2500.0;
    let deg = ((raw - 1340.0) * 180.0 / 1760.0) as i64; // 118
    let r = sys::rand_u32();

    println!(
        "[mapp-hello] Rust Wasm32 live! fib(10)={} deg={} rand=0x{:08x} t={}ms",
        f10, deg, r, t0
    );
    evt::kv_i64("mapp", "fib10", f10 as i64);
    time::sleep_ms(30);
    42
}
