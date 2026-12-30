//! Adversarial Test #2: Uncooperative infinite-loop CPU DoS (0 sleeps, 0 hostcalls).
//! Must be preempted cleanly by 1000 Hz OS tick and aborted via 256-step cancel poll.
#![no_std]
#![forbid(unsafe_code)]

use core::hint::black_box;

moly_sdk::app!(main);

fn main() -> i32 {
    let mut state: u32 = 0x1234_5678;
    loop {
        state = black_box(state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223));
    }
}
