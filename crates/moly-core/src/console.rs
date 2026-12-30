//! Platform-independent formatted console output (`print!` / `println!`)
//! with toggleable ANSI color filtering and non-IRQ-masking line serialization.
//!
//! Formats and ANSI-filters into a local buffer before streaming bytes over
//! `hal::uart_write_byte()` with hardware interrupts ENABLED, preventing slow
//! serial/USB-CDC TX from inflating 1000 Hz `SysTick`/timer jitter or blocking
//! USB endpoint IRQs.

use alloc::vec::Vec;
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, Ordering};

use crate::hal;
use crate::sync::TaskMutex;

static ANSI_COLOR_ENABLED: AtomicBool = AtomicBool::new(false);

/// True-blocking line serialization lock with Priority Inheritance.
/// Keeps hardware interrupts ENABLED during multi-millisecond serial/USB-CDC TX
/// while guaranteeing concurrent `println!` calls never tear or interleave.
static TX_LOCK: TaskMutex<()> = TaskMutex::new(());

/// Set by board panic / fatal exception handlers so emergency diagnostics bypass
/// task-level blocking even if the crashed task held `TX_LOCK`.
static EMERGENCY_MODE: AtomicBool = AtomicBool::new(false);

pub fn enter_emergency_mode() {
    EMERGENCY_MODE.store(true, Ordering::Release);
}

pub fn set_color(enabled: bool) {
    ANSI_COLOR_ENABLED.store(enabled, Ordering::Release);
}

pub fn color_enabled() -> bool {
    ANSI_COLOR_ENABLED.load(Ordering::Acquire)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AnsiFilterState {
    Normal,
    SawEsc,
    InCsi,
}

/// Fast stack-backed staging buffer (`256 B` on stack, spills to heap only for
/// unusually long single `print!` calls). Zero locks held during formatting.
struct LineStage {
    inline: [u8; 256],
    inline_len: usize,
    heap: Option<Vec<u8>>,
    filter: AnsiFilterState,
    color: bool,
}

impl LineStage {
    fn new(color: bool) -> Self {
        Self {
            inline: [0u8; 256],
            inline_len: 0,
            heap: None,
            filter: AnsiFilterState::Normal,
            color,
        }
    }

    #[inline]
    fn push_raw(&mut self, b: u8) {
        if let Some(ref mut v) = self.heap {
            v.push(b);
            return;
        }
        if self.inline_len < self.inline.len() {
            self.inline[self.inline_len] = b;
            self.inline_len += 1;
        } else {
            let mut v = Vec::with_capacity(512);
            v.extend_from_slice(&self.inline[..self.inline_len]);
            v.push(b);
            self.heap = Some(v);
        }
    }

    #[inline]
    fn push_with_crlf(&mut self, b: u8) {
        if b == b'\n' {
            self.push_raw(b'\r');
        }
        self.push_raw(b);
    }

    #[inline]
    fn as_bytes(&self) -> &[u8] {
        match self.heap {
            Some(ref v) => v.as_slice(),
            None => &self.inline[..self.inline_len],
        }
    }
}

impl Write for LineStage {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if self.color {
            for &b in s.as_bytes() {
                self.push_with_crlf(b);
            }
            return Ok(());
        }

        // Plain-text mode: strip ANSI CSI escape sequences (`ESC [ ... <0x40..=0x7E>`)
        for &b in s.as_bytes() {
            match self.filter {
                AnsiFilterState::Normal => {
                    if b == 0x1b {
                        self.filter = AnsiFilterState::SawEsc;
                    } else {
                        self.push_with_crlf(b);
                    }
                }
                AnsiFilterState::SawEsc => {
                    if b == b'[' {
                        self.filter = AnsiFilterState::InCsi;
                    } else {
                        self.filter = AnsiFilterState::Normal;
                        self.push_with_crlf(b);
                    }
                }
                AnsiFilterState::InCsi => {
                    if (0x40..=0x7e).contains(&b) {
                        self.filter = AnsiFilterState::Normal;
                    }
                }
            }
        }
        Ok(())
    }
}

/// Streaming byte-by-byte UTF-8 decoder for interactive `moly>` and `repl>` console input.
/// Accepts 2..4 byte UTF-8 sequences cleanly without panicking on invalid or partial bytes.
pub struct Utf8Decoder {
    buf: [u8; 4],
    len: usize,
    expected: usize,
}

impl Utf8Decoder {
    pub const fn new() -> Self {
        Self {
            buf: [0; 4],
            len: 0,
            expected: 0,
        }
    }

    pub fn reset(&mut self) {
        self.len = 0;
        self.expected = 0;
    }

    /// Feed a non-ASCII byte (`>= 0x80`). Returns `Some(char)` once a complete valid UTF-8
    /// scalar value is assembled.
    pub fn push(&mut self, b: u8) -> Option<char> {
        if (b & 0xC0) != 0x80 {
            let exp = if (b & 0xE0) == 0xC0 {
                2
            } else if (b & 0xF0) == 0xE0 {
                3
            } else if (b & 0xF8) == 0xF0 {
                4
            } else {
                self.reset();
                return None;
            };
            self.buf[0] = b;
            self.len = 1;
            self.expected = exp;
            return None;
        }

        if self.expected == 0 || self.len >= self.buf.len() {
            self.reset();
            return None;
        }

        self.buf[self.len] = b;
        self.len += 1;
        if self.len == self.expected {
            let ch = core::str::from_utf8(&self.buf[..self.len])
                .ok()
                .and_then(|s| s.chars().next());
            self.reset();
            ch
        } else {
            None
        }
    }
}

pub fn write_raw_bytes(bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    if EMERGENCY_MODE.load(Ordering::Acquire) || TX_LOCK.is_held_by_current() {
        for &b in bytes {
            hal::uart_write_byte(b);
        }
        return;
    }
    let _guard = TX_LOCK.lock();
    for &b in bytes {
        hal::uart_write_byte(b);
    }
}

pub fn _print(args: fmt::Arguments) {
    let mut stage = LineStage::new(ANSI_COLOR_ENABLED.load(Ordering::Acquire));
    let _ = stage.write_fmt(args);
    let bytes = stage.as_bytes();
    if bytes.is_empty() {
        return;
    }

    if EMERGENCY_MODE.load(Ordering::Acquire) || TX_LOCK.is_held_by_current() {
        for &b in bytes {
            hal::uart_write_byte(b);
        }
        return;
    }

    let _guard = TX_LOCK.lock();
    for &b in bytes {
        hal::uart_write_byte(b);
    }
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => ($crate::console::_print(format_args!($($arg)*)));
}

#[macro_export]
macro_rules! println {
    () => ($crate::print!("\n"));
    ($($arg:tt)*) => ($crate::console::_print(format_args!("{}\n", format_args!($($arg)*))));
}
