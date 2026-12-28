//! Fault-isolation verification `.mapp`: intentionally panics inside the sandbox
//! to prove Moly OS catches the trap cleanly with 0-byte kernel leak and zero OS crash.

#![no_std]
#![forbid(unsafe_code)]

use moly_sdk::println;

moly_sdk::app!(main);

fn main() -> i32 {
    println!("[mapp-trap] Triggering deliberate Rust panic inside sandbox...");
    panic!("intentional sandbox fault test");
}
