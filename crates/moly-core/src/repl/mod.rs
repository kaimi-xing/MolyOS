//! Interactive Rust-Lite hardware streaming REPL (`repl>` / `...>`).
//!
//! Entered from `moly>` via `repl` (or `stream`) and exited via `exit`.
//! Session variables and any `spawn(...)` background tasks persist across visits.

pub mod ast;
pub mod eval;
pub mod lexer;
pub mod parser;

use alloc::string::String;
use alloc::vec::Vec;

use crate::console::Utf8Decoder;
use crate::repl::eval::{Env, Val};
use crate::sync::IrqSpinLock;
use crate::uart;
use crate::{print, println};

const REPL_PROMPT: &str = "\x1b[1;35mrepl>\x1b[0m ";
const CONT_PROMPT: &str = "\x1b[35m...>\x1b[0m  ";
const MAX_LINE_LEN: usize = 384;
const MAX_HISTORY: usize = 24;

static SESSION_ENV: IrqSpinLock<Option<Env>> = IrqSpinLock::new(None);

#[derive(Clone, Copy, PartialEq, Eq)]
enum EscState {
    Normal,
    Esc,
    Csi,
}

fn print_repl_help() {
    println!("\x1b[1;35mMoly OS v{} Rust-Lite Hardware REPL\x1b[0m", env!("CARGO_PKG_VERSION"));
    println!("  \x1b[33mSyntax\x1b[0m  : let [mut]; += -=; fn f(a){{return a}}; try{{}} catch e{{}}; import(\"f.moly\")");
    println!("  \x1b[33mOps\x1b[0m     : + - * / % | & ^ << >> ~ == != < <= > >= && || !  | str(v) | len(s)");
    println!("  \x1b[33mwifi\x1b[0m    : wifi::on/off/scan/connect([ssid,pass])/ensure([n])/disconnect/status/ip/rssi");
    println!("  \x1b[33mnet/ble\x1b[0m : net::udp_send/http_get/http_post (http+https) | ble::scan/adv_start/adv_stop");
    println!("  \x1b[33mpower\x1b[0m   : power::status() | power::reset_cause() | power::sleep(ms) | power::deep(ms)");
    println!("  \x1b[33mmqtt\x1b[0m    : mqtt::connect([mqtts://]host[,port,id,u,p]) | pub/sub/recv/last_topic/close");
    println!("  \x1b[33mjson\x1b[0m    : json::get(doc, \"a.b\") | json::has(doc, \"a.b\")");
    println!("  \x1b[33mgpio\x1b[0m    : gpio::mode/set/get/toggle | irq_on/irq_off/irq_count/wait_edge | status()");
    println!("  \x1b[33mpwm\x1b[0m     : pwm::setup(ch, pin, freq) | duty(ch, pct) | servo(ch, deg) | off(ch)");
    println!("  \x1b[33mi2c/spi\x1b[0m : i2c::on/scan/write/read | spi::on(sck,mosi,miso[,cs,hz,mode])/xfer/loopback");
    println!("  \x1b[33madc/evt\x1b[0m : adc::read_raw/read_mv(pin) | hex::byte(str, i) | evt::emit/kv(...)");
    println!("  \x1b[33muart1\x1b[0m   : uart1::on(baud[,tx,rx]) | send | send_hex | recv | recv_hex | off()");
    println!("  \x1b[33mlink\x1b[0m    : link::on/off/serve/ping/cmd/send/telemetry/recv (MolyLink CRC16)");
    println!("  \x1b[33mfs\x1b[0m      : fs::ls/exists/size/read/write/append/mv/cp/rm/auto/run/fetch");
    println!("  \x1b[33mlogbuf\x1b[0m  : logbuf::push(line[,file,cap]) | count/peek/pop/clear");
    println!("  \x1b[33mipc/kv\x1b[0m  : ipc::send/recv | kv::set/get/del | sys::rand/wdt_on/wdt_feed/wdt_off");
    println!("  \x1b[33mtime\x1b[0m    : time::sleep(ms) | now_ms/now_us | sync([ntp]) | epoch/epoch_ms");
    println!("  \x1b[33mtask\x1b[0m    : spawn(\"name\", {{ ... }}) | task::ps() | pause/resume/kill(id)");
    println!("  \x1b[33msession\x1b[0m : print/put(...) | vars | color on/off | clear | help | exit");
}

/// Compute net `{` minus `}` brace depth while ignoring strings and `//` / `#` comments.
fn brace_balance(src: &str) -> i32 {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut depth = 0i32;
    let mut in_str = false;

    while i < bytes.len() {
        let c = bytes[i];
        if in_str {
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == b'"' {
            in_str = true;
            i += 1;
            continue;
        }
        if (c == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/') || c == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'{' {
            depth += 1;
        } else if c == b'}' {
            depth -= 1;
        }
        i += 1;
    }
    depth
}

/// Run the interactive `repl>` sub-mode until the user types `exit` or `quit`.
pub fn run_interactive() {
    let mut env = {
        let mut guard = SESSION_ENV.lock();
        guard.take().unwrap_or_else(Env::new)
    };

    println!("\x1b[1;35mEntering Moly Rust-Lite Hardware REPL\x1b[0m (type \x1b[36mhelp\x1b[0m or \x1b[33mexit\x1b[0m)");

    let mut buffer = String::new();
    let mut line = String::new();
    let mut history: Vec<String> = Vec::new();
    let mut hist_cursor: Option<usize> = None;
    let mut esc_state = EscState::Normal;
    let mut utf8 = Utf8Decoder::new();

    print!("{}", REPL_PROMPT);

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
                let current_line = core::mem::take(&mut line);
                hist_cursor = None;

                if buffer.is_empty() {
                    let trimmed = current_line.trim();
                    match trimmed {
                        "" => {
                            print!("{}", REPL_PROMPT);
                            continue;
                        }
                        "exit" | "quit" => {
                            println!("\x1b[35mLeaving REPL -> back to moly> (background tasks keep running)\x1b[0m");
                            break;
                        }
                        "help" | "?" => {
                            print_repl_help();
                            print!("{}", REPL_PROMPT);
                            continue;
                        }
                        "clear" | "cls" => {
                            if crate::console::color_enabled() {
                                print!("\x1b[2J\x1b[H{}", REPL_PROMPT);
                            } else {
                                println!("----------------------------------------");
                                print!("{}", REPL_PROMPT);
                            }
                            continue;
                        }
                        "color on" => {
                            crate::console::set_color(true);
                            println!("\x1b[32m[console]\x1b[0m ANSI color enabled");
                            print!("{}", REPL_PROMPT);
                            continue;
                        }
                        "color off" => {
                            crate::console::set_color(false);
                            println!("[console] ANSI color disabled (plain-text mode)");
                            print!("{}", REPL_PROMPT);
                            continue;
                        }
                        "vars" => {
                            if env.vars().is_empty() {
                                println!("(no variables defined)");
                            } else {
                                for (k, v) in env.vars() {
                                    println!("  {} = {}", k, v);
                                }
                            }
                            print!("{}", REPL_PROMPT);
                            continue;
                        }
                        _ => {}
                    }
                }

                if !current_line.trim().is_empty()
                    && history.last().map(|s| s.as_str()) != Some(current_line.trim())
                {
                    if history.len() >= MAX_HISTORY {
                        history.remove(0);
                    }
                    history.push(String::from(current_line.trim()));
                }

                if !buffer.is_empty() {
                    buffer.push('\n');
                }
                buffer.push_str(&current_line);

                let balance = brace_balance(&buffer);
                if balance > 0 {
                    print!("{}", CONT_PROMPT);
                    continue;
                }

                let code = core::mem::take(&mut buffer);
                execute_source(&code, &mut env);
                print!("{}", REPL_PROMPT);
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
                buffer.clear();
                hist_cursor = None;
                print!("{}", REPL_PROMPT);
            }
            0x0c => {
                utf8.reset();
                let p = if buffer.is_empty() {
                    REPL_PROMPT
                } else {
                    CONT_PROMPT
                };
                if crate::console::color_enabled() {
                    print!("\x1b[2J\x1b[H{}{}", p, line);
                } else {
                    println!("\n----------------------------------------");
                    print!("{}{}", p, line);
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

    // Preserve session variables for next visit to `repl`
    *SESSION_ENV.lock() = Some(env);
}

fn execute_source(src: &str, env: &mut Env) {
    let tokens = match lexer::tokenize(src) {
        Ok(t) => t,
        Err(e) => {
            println!("\x1b[31m[syntax]\x1b[0m {}", e);
            return;
        }
    };
    let stmts = match parser::parse(&tokens) {
        Ok(s) => s,
        Err(e) => {
            println!("\x1b[31m[parse]\x1b[0m {}", e);
            return;
        }
    };

    uart::set_foreground_busy(true);
    let res = eval::eval_stmts(&stmts, env, Some(uart::foreground_cancel_flag()));
    uart::set_foreground_busy(false);

    match res {
        Ok(Val::Unit) => {}
        Ok(val) => println!("\x1b[36m=>\x1b[0m {}", val),
        Err(e) => println!("\x1b[31m[repl]\x1b[0m {}", e),
    }
}

/// Parse & launch a `.moly` script or `.mapp` Wasm32 binary stored in `MolyFS` as a background task.
pub fn run_file_bg(name: &str) -> Result<usize, &'static str> {
    let (entry, raw) = crate::fs::read(name)?;
    if entry.is_binary() || raw.starts_with(b"\0asm") {
        #[cfg(feature = "mapp")]
        return crate::mapp::run_bytes_bg(name, raw);
        #[cfg(not(feature = "mapp"))]
        return Err("binary .mapp execution requires `mapp` kernel feature");
    }
    let src = String::from_utf8(raw).map_err(|_| "file is binary (not valid UTF-8)")?;
    let tokens = lexer::tokenize(&src).map_err(|e| {
        println!("\x1b[31m[syntax '{}']\x1b[0m {}", name, e);
        e.msg
    })?;
    let stmts = parser::parse(&tokens).map_err(|e| {
        println!("\x1b[31m[parse '{}']\x1b[0m {}", name, e);
        e.msg
    })?;
    let task_name = String::from(name);

    let stack_bytes = if crate::hal::info().sram_total_kb >= 256 {
        10_240
    } else {
        6_144
    };
    crate::task::spawn_cancelable_fn(name, crate::task::PRIO_NORMAL, stack_bytes, move || {
        let mut env = Env::new();
        if let Err(err) = eval::eval_stmts(&stmts, &mut env, None) {
            if !crate::task::is_current_cancelled() {
                println!("\r\x1b[31m[molyfs '{}'] Error:\x1b[0m {}", task_name, err);
            }
        }
    })
}

/// Parse & run a `.moly` script or `.mapp` Wasm32 binary stored in `MolyFS` synchronously (`Ctrl+C` abortable).
pub fn run_file_fg(name: &str) -> Result<Val, &'static str> {
    let (entry, raw) = crate::fs::read(name)?;
    if entry.is_binary() || raw.starts_with(b"\0asm") {
        #[cfg(feature = "mapp")]
        return match crate::mapp::run_bytes_fg(name, &raw) {
            Ok((code, _ram)) => Ok(Val::Int(code as i64)),
            Err(e) => {
                println!("\x1b[31m[mapp '{}'] Trapped:\x1b[0m {}", name, e);
                Err("mapp execution trapped")
            }
        };
        #[cfg(not(feature = "mapp"))]
        return Err("binary .mapp execution requires `mapp` kernel feature");
    }
    let src = String::from_utf8(raw).map_err(|_| "file is binary (not valid UTF-8)")?;
    let tokens = lexer::tokenize(&src).map_err(|e| {
        println!("\x1b[31m[syntax '{}']\x1b[0m {}", name, e);
        e.msg
    })?;
    let stmts = parser::parse(&tokens).map_err(|e| {
        println!("\x1b[31m[parse '{}']\x1b[0m {}", name, e);
        e.msg
    })?;
    let mut env = Env::new();
    uart::set_foreground_busy(true);
    let res = eval::eval_stmts(&stmts, &mut env, Some(uart::foreground_cancel_flag()));
    uart::set_foreground_busy(false);
    res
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
