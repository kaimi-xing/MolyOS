//! Platform-independent formatted console output (`print!` / `println!`)
//! with toggleable ANSI color filtering.
//!
//! Defaults to clean plain-text output (`color = off`) so Wokwi, Arduino Serial
//! Monitor, SSCOM, and standard Windows serial tools never display raw `[32m`
//! escape codes. Run `color on` inside `moly>` when using an ANSI-capable
//! terminal (WSL2, PuTTY, MobaXterm, picocom, etc.).

use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, Ordering};

use crate::hal;
use crate::sync::IrqSpinLock;

static ANSI_COLOR_ENABLED: AtomicBool = AtomicBool::new(false);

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

struct ConsoleWriter {
    filter: AnsiFilterState,
}

impl ConsoleWriter {
    const fn new() -> Self {
        Self {
            filter: AnsiFilterState::Normal,
        }
    }

    fn write_plain_byte(&mut self, b: u8) {
        if b == b'\n' {
            hal::uart_write_byte(b'\r');
        }
        hal::uart_write_byte(b);
    }
}

impl Write for ConsoleWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if ANSI_COLOR_ENABLED.load(Ordering::Acquire) {
            self.filter = AnsiFilterState::Normal;
            hal::uart_write_str(s);
            return Ok(());
        }

        // Plain-text mode: strip ANSI CSI escape sequences (`ESC [ ... <0x40..=0x7E>`)
        for &b in s.as_bytes() {
            match self.filter {
                AnsiFilterState::Normal => {
                    if b == 0x1b {
                        self.filter = AnsiFilterState::SawEsc;
                    } else {
                        self.write_plain_byte(b);
                    }
                }
                AnsiFilterState::SawEsc => {
                    if b == b'[' {
                        self.filter = AnsiFilterState::InCsi;
                    } else {
                        self.filter = AnsiFilterState::Normal;
                        self.write_plain_byte(b);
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

static CONSOLE: IrqSpinLock<ConsoleWriter> = IrqSpinLock::new(ConsoleWriter::new());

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

pub fn _print(args: fmt::Arguments) {
    let mut guard = CONSOLE.lock();
    let _ = guard.write_fmt(args);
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
