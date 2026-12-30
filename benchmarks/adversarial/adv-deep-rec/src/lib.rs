//! Adversarial Test #3: Deep non-tail recursion stack overflow (exceeds MAX_CALL_DEPTH=16).
#![no_std]
#![forbid(unsafe_code)]

use core::hint::black_box;

moly_sdk::app!(main);

#[inline(never)]
fn dive(depth: u32) -> u32 {
    if black_box(depth) > 10_000 {
        return depth;
    }
    let sub = dive(depth + 1);
    black_box(sub.wrapping_add(depth ^ 0x5A))
}

fn main() -> i32 {
    dive(1) as i32
}
