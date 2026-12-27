//! `moly-app` — Pure, board-agnostic core diagnostic Rust apps bundled with Moly OS.
//!
//! User programs live cleanly in on-chip `MolyFS` (uploaded/downloaded over serial
//! without re-flashing the OS), keeping the base firmware minimal and hardware-neutral.

#![no_std]

extern crate alloc;

pub mod beacon;
pub mod blink;
pub mod pipe;
pub mod stress;

use moly_core::app;

/// Register core diagnostic Rust apps with `moly-core`.
/// No GPIO pin is driven automatically at boot — user auto-start apps are managed
/// dynamically via `MolyFS` (`fs auto <file> on`).
pub fn init() {
    app::register(&blink::APP);
    app::register(&stress::APP);
    app::register(&beacon::APP);
    app::register(&pipe::APP);
}
