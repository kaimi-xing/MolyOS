//! Interrupt-driven UART0 RX ring buffer (2048B for multi-line paste),
//! unified CRLF normalization, and foreground Ctrl+C cancellation hook.

use core::sync::atomic::{AtomicBool, Ordering};

use crate::hal;
use crate::sync::{IrqSpinLock, RingBuffer};
use crate::task;

/// 2 KiB RX buffer supports pasting dozens of lines at once without dropping bytes.
static RX_RING: IrqSpinLock<RingBuffer<2048>> = IrqSpinLock::new(RingBuffer::new());
static FOREGROUND_BUSY: AtomicBool = AtomicBool::new(false);
static FOREGROUND_CANCEL: AtomicBool = AtomicBool::new(false);
static LAST_WAS_CR: AtomicBool = AtomicBool::new(false);

/// Mark whether a foreground REPL script is currently running (enables instant Ctrl+C abort).
pub fn set_foreground_busy(busy: bool) {
    if busy {
        FOREGROUND_CANCEL.store(false, Ordering::Release);
    }
    FOREGROUND_BUSY.store(busy, Ordering::Release);
}

/// Access the foreground cancellation flag (polled by cancelable loops & sleeps).
pub fn foreground_cancel_flag() -> &'static AtomicBool {
    &FOREGROUND_CANCEL
}

/// Non-blocking check for Ctrl+C (`0x03`) during long-running foreground I/O (Wi-Fi/HTTP/BLE).
pub fn take_ctrl_c() -> bool {
    if FOREGROUND_CANCEL.load(Ordering::Acquire) {
        FOREGROUND_CANCEL.store(false, Ordering::Release);
        return true;
    }
    let mut ring = RX_RING.lock();
    while let Some(b) = hal::uart_read_byte() {
        ring.push(b);
    }
    if ring.peek() == Some(0x03) {
        let _ = ring.pop();
        return true;
    }
    false
}

/// Discard any queued unread RX bytes (used on Ctrl+C to cancel remaining pasted lines).
pub fn clear_rx_buffer() {
    let mut ring = RX_RING.lock();
    while hal::uart_read_byte().is_some() {}
    while ring.pop().is_some() {}
    LAST_WAS_CR.store(false, Ordering::Relaxed);
}

/// Called from the board's UART0 RX interrupt service routine.
pub fn on_rx_irq() -> bool {
    let mut received = false;
    {
        let mut ring = RX_RING.lock();
        while let Some(b) = hal::uart_read_byte() {
            if b == 0x03 && FOREGROUND_BUSY.load(Ordering::Acquire) {
                FOREGROUND_CANCEL.store(true, Ordering::Release);
                // Drop any trailing pasted lines queued behind the aborted foreground command
                while ring.pop().is_some() {}
                received = true;
                continue;
            }
            ring.push(b);
            received = true;
        }
    }
    if received {
        task::wake_uart_waiters_from_irq();
    }
    received
}

/// Non-blocking read of one raw byte (also drains any pending hardware FIFO bytes).
pub fn try_read_byte() -> Option<u8> {
    let mut ring = RX_RING.lock();
    while let Some(b) = hal::uart_read_byte() {
        ring.push(b);
    }
    ring.pop()
}

/// Blocking read of one raw byte — atomically blocks inside the preemptive scheduler
/// with 0% CPU usage until the UART RX interrupt delivers data.
pub fn read_byte_blocking() -> u8 {
    loop {
        let saved = hal::irq_save_disable();
        let popped = {
            let mut ring = RX_RING.lock();
            while let Some(b) = hal::uart_read_byte() {
                ring.push(b);
            }
            ring.pop()
        };
        if let Some(b) = popped {
            hal::irq_restore(saved);
            return b;
        }
        task::mark_current_blocked_uart_locked();
        hal::trigger_yield();
        hal::irq_restore(saved);
    }
}

/// Blocking read for interactive Shell & REPL with shared CRLF (`\r\n` / `\r` / `\n`)
/// normalization so multi-line pastes cleanly split into one `\n` per line even across
/// `moly>` <-> `repl>` mode transitions.
pub fn read_console_byte() -> u8 {
    loop {
        let b = read_byte_blocking();
        if b == b'\r' {
            LAST_WAS_CR.store(true, Ordering::Relaxed);
            return b'\n';
        }
        if b == b'\n' {
            if LAST_WAS_CR.load(Ordering::Relaxed) {
                LAST_WAS_CR.store(false, Ordering::Relaxed);
                // Swallow the LF half of a CRLF sequence
                continue;
            }
            return b'\n';
        }
        LAST_WAS_CR.store(false, Ordering::Relaxed);
        return b;
    }
}

pub fn write_byte(b: u8) {
    hal::uart_write_byte(b);
}

pub fn write_str(s: &str) {
    hal::uart_write_str(s);
}

pub fn rx_stats() -> (usize, usize) {
    let ring = RX_RING.lock();
    (ring.len(), ring.dropped())
}
