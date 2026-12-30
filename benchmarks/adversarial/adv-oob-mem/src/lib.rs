//! Adversarial Test #1: Out-of-bounds linear memory read & write past 64 KiB sandbox.
#![no_std]

use core::hint::black_box;
use core::ptr::{read_volatile, write_volatile};

moly_sdk::app!(main);

fn main() -> i32 {
    // 0x0002_0000 = 128 KiB, strictly beyond the 1-page (64 KiB) Wasm sandbox
    let bad_ptr = black_box(0x0002_0000usize) as *mut u32;
    unsafe {
        write_volatile(bad_ptr, 0xCAFE_BABE);
        read_volatile(bad_ptr) as i32
    }
}
