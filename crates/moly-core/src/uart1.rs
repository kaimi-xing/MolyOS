//! Auxiliary peripheral UART (`UART1`) high-level API for external IoT modules.
//!
//! Supports dynamic hardware module power/clock enable (`on`), disable/reset (`off`),
//! text & hex frame transmission (`send`, `send_hex`), and non-blocking / timeout
//! reception (`recv`, `recv_hex`) backed by an IRQ-driven ring buffer.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::hal::{self, UartExtStatus};
use crate::sync::{IrqSpinLock, RingBuffer, TaskMutex};
use crate::time;

static RX1_RING: IrqSpinLock<RingBuffer<256>> = IrqSpinLock::new(RingBuffer::new());
/// Serializes full frames on UART1 TX with Priority Inheritance so concurrent
/// tasks (e.g. `molylink` responder + foreground `link ping`) never interleave bytes.
static TX1_LOCK: TaskMutex<()> = TaskMutex::new(());

/// Called from the board's UART1 RX ISR to drain hardware RX FIFO into `RX1_RING`.
pub fn on_rx_irq() {
    let mut ring = RX1_RING.lock();
    while let Some(b) = hal::uart1_read_byte() {
        ring.push(b);
    }
}

pub fn on(baud: u32, tx_pin: Option<u8>, rx_pin: Option<u8>) -> Result<UartExtStatus, &'static str> {
    // Clear stale RX bytes before enabling
    {
        let mut ring = RX1_RING.lock();
        while ring.pop().is_some() {}
    }
    hal::uart1_on(baud, tx_pin, rx_pin)
}

pub fn off() {
    hal::uart1_off();
    let mut ring = RX1_RING.lock();
    while ring.pop().is_some() {}
}

pub fn set_loopback(enable: bool) -> Result<(), &'static str> {
    hal::uart1_set_loopback(enable)
}

pub fn status() -> UartExtStatus {
    hal::uart1_status()
}

pub fn send_bytes(data: &[u8]) -> Result<usize, &'static str> {
    let _tx = TX1_LOCK.lock();
    for &b in data {
        hal::uart1_write_byte(b)?;
    }
    Ok(data.len())
}

pub fn send_str(s: &str) -> Result<usize, &'static str> {
    send_bytes(s.as_bytes())
}

/// Parse a hex byte string like `"AA 55 01 0D"`, `"0xAA, 0x55"`, or `"aa5501"` and transmit.
pub fn send_hex(hex_str: &str) -> Result<usize, &'static str> {
    let bytes = parse_hex_bytes(hex_str)?;
    send_bytes(&bytes)
}

pub(crate) fn drain_to_vec(out: &mut Vec<u8>) -> usize {
    let mut ring = RX1_RING.lock();
    while let Some(b) = hal::uart1_read_byte() {
        ring.push(b);
    }
    let mut added = 0;
    while let Some(b) = ring.pop() {
        out.push(b);
        added += 1;
    }
    added
}

/// Receive available bytes up to `timeout_ms` (returns early once a frame finishes after a short idle gap).
pub fn recv_bytes(timeout_ms: u64, cancel: Option<&AtomicBool>) -> Result<Vec<u8>, &'static str> {
    if !hal::uart1_status().enabled {
        return Err("uart1 is off (call uart1::on(baud) first)");
    }

    let mut out = Vec::new();
    let deadline_us = time::now_us().saturating_add(timeout_ms.saturating_mul(1_000));
    let mut idle_polls = 0u32;

    loop {
        if let Some(flag) = cancel {
            if flag.load(Ordering::Acquire) {
                return Err("interrupted (Ctrl+C)");
            }
        }
        let added = drain_to_vec(&mut out);
        if added > 0 {
            idle_polls = 0;
        } else if !out.is_empty() {
            idle_polls += 1;
            // Frame settled after ~20ms of quiet time
            if idle_polls >= 2 {
                break;
            }
        }
        if time::now_us() >= deadline_us {
            break;
        }
        time::sleep_ms(10);
    }

    Ok(out)
}

pub fn recv_string(timeout_ms: u64, cancel: Option<&AtomicBool>) -> Result<String, &'static str> {
    let bytes = recv_bytes(timeout_ms, cancel)?;
    let mut s = String::new();
    for b in bytes {
        match b {
            b'\r' => s.push_str("\\r"),
            b'\n' => s.push_str("\\n"),
            b'\t' => s.push_str("\\t"),
            0x20..=0x7e => s.push(b as char),
            _ => {
                use core::fmt::Write;
                let _ = write!(s, "\\x{:02X}", b);
            }
        }
    }
    Ok(s)
}

pub fn recv_hex(timeout_ms: u64, cancel: Option<&AtomicBool>) -> Result<String, &'static str> {
    let bytes = recv_bytes(timeout_ms, cancel)?;
    let mut s = String::new();
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        use core::fmt::Write;
        let _ = write!(s, "{:02X}", b);
    }
    Ok(s)
}

pub fn parse_hex_bytes(input: &str) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_whitespace() || c == b',' || c == b':' || c == b'-' {
            i += 1;
            continue;
        }
        // Skip optional 0x / 0X prefix
        if c == b'0' && i + 1 < bytes.len() && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
            i += 2;
            continue;
        }
        if i + 1 >= bytes.len() {
            return Err("hex string must have even number of hex digits");
        }
        let hi = hex_nibble(bytes[i]).ok_or("invalid hex character")?;
        let lo = hex_nibble(bytes[i + 1]).ok_or("invalid hex character")?;
        out.push((hi << 4) | lo);
        i += 2;
    }

    Ok(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
