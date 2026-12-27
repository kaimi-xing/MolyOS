//! Concurrent interactive Moly Shell running as a high-priority OS task.
//!
//! Supports both single-line interactive typing and multi-line paste bursts
//! (each `\r`, `\n`, or `\r\n` cleanly dispatches its command in order).

pub mod calc;
pub mod commands;

use alloc::string::String;
use alloc::vec::Vec;

use crate::console::Utf8Decoder;
use crate::uart;
use crate::{print, println};

const PROMPT: &str = "\x1b[1;36mmoly>\x1b[0m ";
const MAX_LINE_LEN: usize = 384;
const MAX_HISTORY: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq)]
enum EscState {
    Normal,
    Esc,
    Csi,
}

pub fn shell_task_entry(_arg: usize) {
    let mut line = String::new();
    let mut history: Vec<String> = Vec::new();
    let mut hist_cursor: Option<usize> = None;
    let mut esc_state = EscState::Normal;
    let mut utf8 = Utf8Decoder::new();

    print!("{}", PROMPT);

    loop {
        let byte = uart::read_console_byte();

        match esc_state {
            EscState::Esc => {
                esc_state = if byte == b'[' {
                    EscState::Csi
                } else {
                    EscState::Normal
                };
                continue;
            }
            EscState::Csi => {
                esc_state = EscState::Normal;
                match byte {
                    b'A' => {
                        if !history.is_empty() {
                            let next = match hist_cursor {
                                None => history.len() - 1,
                                Some(0) => 0,
                                Some(i) => i - 1,
                            };
                            hist_cursor = Some(next);
                            replace_line(&mut line, &history[next]);
                        }
                    }
                    b'B' => {
                        if let Some(curr) = hist_cursor {
                            if curr + 1 < history.len() {
                                let next = curr + 1;
                                hist_cursor = Some(next);
                                replace_line(&mut line, &history[next]);
                            } else {
                                hist_cursor = None;
                                replace_line(&mut line, "");
                            }
                        }
                    }
                    _ => {}
                }
                continue;
            }
            EscState::Normal => {}
        }

        match byte {
            0x1b => {
                utf8.reset();
                esc_state = EscState::Esc;
            }
            b'\n' => {
                utf8.reset();
                println!();
                let cmd = core::mem::take(&mut line);
                let trimmed = cmd.trim();
                if !trimmed.is_empty() && history.last().map(|s| s.as_str()) != Some(trimmed) {
                    if history.len() >= MAX_HISTORY {
                        history.remove(0);
                    }
                    history.push(String::from(trimmed));
                }
                hist_cursor = None;
                commands::dispatch(&cmd);
                print!("{}", PROMPT);
            }
            0x7f | 0x08 => {
                utf8.reset();
                if let Some(removed) = line.pop() {
                    if removed.is_ascii() {
                        print!("\x08 \x08");
                    } else {
                        print!("\x08\x08  \x08\x08");
                    }
                }
            }
            0x03 => {
                utf8.reset();
                uart::clear_rx_buffer();
                println!("^C");
                line.clear();
                hist_cursor = None;
                print!("{}", PROMPT);
            }
            0x0c => {
                utf8.reset();
                if crate::console::color_enabled() {
                    print!("\x1b[2J\x1b[H{}{}", PROMPT, line);
                } else {
                    println!("\n----------------------------------------");
                    print!("{}{}", PROMPT, line);
                }
            }
            b'\t' => {
                utf8.reset();
                if line.len() < MAX_LINE_LEN {
                    line.push(' ');
                    uart::write_byte(b' ');
                }
            }
            0x20..=0x7e => {
                utf8.reset();
                if line.len() < MAX_LINE_LEN {
                    line.push(byte as char);
                    uart::write_byte(byte);
                }
            }
            0x80..=0xff => {
                if let Some(ch) = utf8.push(byte) {
                    if line.len() + ch.len_utf8() <= MAX_LINE_LEN {
                        line.push(ch);
                        let mut enc = [0u8; 4];
                        let s = ch.encode_utf8(&mut enc);
                        for &b in s.as_bytes() {
                            uart::write_byte(b);
                        }
                    }
                }
            }
            _ => utf8.reset(),
        }
    }
}

fn replace_line(line: &mut String, new_text: &str) {
    let cols: usize = line.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
    for _ in 0..cols {
        print!("\x08 \x08");
    }
    line.clear();
    line.push_str(new_text);
    print!("{}", line);
}
