//! Adversarial Test #5: Illegal hostcall pointer & length crossing sandbox boundary.
//! Attempts to trick `env::moly_print` into reading host kernel SRAM (`0x3FC9_0000` / OOB).
#![no_std]

use core::hint::black_box;

moly_sdk::app!(main);

fn main() -> i32 {
    // Pass a forged pointer outside linear memory (0x0001_FFF0) with 256-byte length
    let forged_ptr = black_box(0x0001_FFF0usize) as *const u8;
    let forged_len = black_box(256i32);
    unsafe {
        moly_sdk::raw::moly_print(forged_ptr, forged_len);
    }
    0
}
