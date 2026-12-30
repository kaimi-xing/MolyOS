//! Adversarial Test #4: Integer division-by-zero / Rust `panic!` abort inside sandbox.
#![no_std]
#![forbid(unsafe_code)]

use core::hint::black_box;

moly_sdk::app!(main);

fn main() -> i32 {
    let a: i32 = black_box(1337);
    let b: i32 = black_box(0);
    black_box(a / b)
}
