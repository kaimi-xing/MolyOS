//! Built-in commands for the Moly OS interactive Shell (modularized by subsystem).

mod fs_cmd;
mod hw_cmd;
mod net_cmd;
mod sys_cmd;

use alloc::vec::Vec;

use crate::console;
use crate::hal;
use crate::{print, println};

#[cfg(feature = "repl")]
pub(crate) use net_cmd::{print_ble_devices, print_wifi_aps, print_wifi_status};

/// Split a Shell line by `;` outside double-quoted strings so users can chain
/// multiple commands even in single-line serial input boxes.
fn split_semicolon_commands(line: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = line.as_bytes();
    let mut start = 0usize;
    let mut in_str = false;
    let mut i = 0usize;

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
        } else if c == b'"' {
            in_str = true;
        } else if c == b';' {
            parts.push(&line[start..i]);
            start = i + 1;
        }
        i += 1;
    }
    if start <= line.len() {
        parts.push(&line[start..]);
    }
    parts
}

pub(super) fn parse_quoted_arg(s: &str) -> (&str, &str) {
    let t = s.trim_start();
    if let Some(rest) = t.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return (&rest[..end], rest[end + 1..].trim_start());
        }
    }
    let mut parts = t.splitn(2, char::is_whitespace);
    let first = parts.next().unwrap_or("");
    let tail = parts.next().unwrap_or("").trim_start();
    (first, tail)
}

pub fn dispatch(line: &str) {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
        return;
    }

    for seg in split_semicolon_commands(trimmed) {
        dispatch_single(seg);
    }
}

fn dispatch_single(line: &str) {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
        return;
    }

    if trimmed.starts_with("put(") && trimmed.ends_with(')') {
        sys_cmd::cmd_put(&trimmed[3..]);
        return;
    }

    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let cmd = parts.next().unwrap_or("");
    let rest = parts.next().unwrap_or("").trim();

    match cmd {
        "help" | "?" => cmd_help(),
        "repl" | "stream" => {
            #[cfg(feature = "repl")]
            crate::repl::run_interactive();
            #[cfg(not(feature = "repl"))]
            println!("\x1b[31m[repl]\x1b[0m Rust-Lite REPL disabled in this kernel build (`--features repl`)");
        }
        "info" => sys_cmd::cmd_info(),
        "uptime" => sys_cmd::cmd_uptime(),
        "time" => sys_cmd::cmd_time(rest),
        "wdt" => sys_cmd::cmd_wdt(rest),
        "power" => sys_cmd::cmd_power(rest),
        "ota" => sys_cmd::cmd_ota(rest),
        "trace" => sys_cmd::cmd_trace(rest),
        "mem" => sys_cmd::cmd_mem(rest),
        "ps" | "tasks" => sys_cmd::cmd_ps(),
        "apps" => sys_cmd::cmd_apps(),
        "run" => sys_cmd::cmd_run(rest),
        "ls" => fs_cmd::cmd_fs_ls(rest == "--raw"),
        "cat" => fs_cmd::cmd_fs_cat(rest),
        "rm" => fs_cmd::cmd_fs_rm(rest),
        "mv" => fs_cmd::cmd_fs_mv(rest),
        "cp" => fs_cmd::cmd_fs_cp(rest),
        "write" => fs_cmd::cmd_fs_write(rest, false),
        "append" => fs_cmd::cmd_fs_write(rest, true),
        "fs" => fs_cmd::cmd_fs(rest),
        "logbuf" => fs_cmd::cmd_logbuf(rest),
        "mapp" => fs_cmd::cmd_mapp(rest),
        "pause" => sys_cmd::cmd_pause(rest),
        "resume" => sys_cmd::cmd_resume(rest),
        "kill" => sys_cmd::cmd_kill(rest),
        "gpio" => hw_cmd::cmd_gpio(rest),
        "uart1" => hw_cmd::cmd_uart1_status(),
        "link" => hw_cmd::cmd_link(rest),
        "pwm" => hw_cmd::cmd_pwm(rest),
        "i2c" => hw_cmd::cmd_i2c(rest),
        "spi" => hw_cmd::cmd_spi(rest),
        "adc" => hw_cmd::cmd_adc(rest),
        "evt" => sys_cmd::cmd_evt(rest),
        "wifi" => net_cmd::cmd_wifi(rest),
        "net" => net_cmd::cmd_net(rest),
        "mqtt" => net_cmd::cmd_mqtt(rest),
        "ble" => net_cmd::cmd_ble(rest),
        "json" => sys_cmd::cmd_json(rest),
        "ipc" => hw_cmd::cmd_ipc(),
        "kv" => fs_cmd::cmd_kv(rest),
        "rand" => sys_cmd::cmd_rand(),
        "put" | "echo" => sys_cmd::cmd_put(rest),
        "calc" => sys_cmd::cmd_calc(rest),
        "color" => sys_cmd::cmd_color(rest),
        "clear" | "cls" => {
            if console::color_enabled() {
                print!("\x1b[2J\x1b[H");
            } else {
                println!("\n----------------------------------------");
            }
        }
        "abayo" => println!("\x1b[1;35m(≧▽≦)y\x1b[0m"),
        "reboot" => {
            println!("\x1b[33mMoly OS rebooting... (≧▽≦)y\x1b[0m");
            hal::reboot();
        }
        _ => {
            println!(
                "\x1b[31mUnknown command:\x1b[0m '{}'  (type \x1b[36mhelp\x1b[0m)",
                cmd
            );
        }
    }
}

fn cmd_help() {
    println!("\x1b[1;36mMoly OS v{} — Preemptive IoT Shell\x1b[0m", env!("CARGO_PKG_VERSION"));
    #[cfg(feature = "repl")]
    println!("  \x1b[35mrepl\x1b[0m                           Enter Rust-Lite live hardware stream mode (repl>)");
    #[cfg(feature = "mapp")]
    println!("  \x1b[33mmapp\x1b[0m run|exec|info|stream      Run sandboxed Wasm32 standard Rust apps (.mapp)");
    println!("  \x1b[33mls\x1b[0m / \x1b[33mcat\x1b[0m / \x1b[33mwrite\x1b[0m / \x1b[33mappend\x1b[0m      MolyFS files: list, print, create/overwrite, append");
    println!("  \x1b[33mmv\x1b[0m / \x1b[33mcp\x1b[0m / \x1b[33mrm\x1b[0m / \x1b[33mfs\x1b[0m fetch|auto   MolyFS files: rename, copy, delete, HTTP(S) OTA fetch");
    println!("  \x1b[33mlogbuf\x1b[0m status|push|peek|pop    Persistent MolyFS v2 offline ring-log spool");
    println!("  \x1b[33mhelp\x1b[0m / \x1b[33minfo\x1b[0m / \x1b[33mtime\x1b[0m / \x1b[33mmem\x1b[0m       System info, SNTP wall clock, uptime & kernel heap");
    println!("  \x1b[33mps\x1b[0m / \x1b[33mapps\x1b[0m / \x1b[33mrun\x1b[0m <file|app>     Manage tasks & launch MolyFS scripts or built-in apps");
    println!("  \x1b[33mpause\x1b[0m / \x1b[33mresume\x1b[0m / \x1b[33mkill\x1b[0m <id>     Control concurrent tasks without stalling others");
    println!("  \x1b[33mwifi\x1b[0m on|off|scan|connect|ensure Native 2.4 GHz Wi-Fi STA + Flash KV + auto-reconnect");
    println!("  \x1b[33mnet\x1b[0m  udp|http get|http post    TCP/UDP/DNS/HTTP(S) TLS 1.3 client over Wi-Fi");
    println!("  \x1b[33mmqtt\x1b[0m connect|pub|sub|recv|close Native MQTT(S) 3.1.1 over TCP or TLS 1.3");
    println!("  \x1b[33mble\x1b[0m  scan|adv|gatt on/off/send BLE 5.0 scanner, beacon & GATT NUS provisioning");
    println!("  \x1b[33mpower\x1b[0m status|sleep|deep        Hardware power, reset cause, light/deep sleep");
    println!("  \x1b[33mota\x1b[0m  status|clone|fetch|switch Dual-slot A/B kernel OTA & rollback");
    println!("  \x1b[33mwdt\x1b[0m  on <ms>|feed|off|status   Hardware watchdog timer (TIMG0 MWDT)");
    println!("  \x1b[33mjson\x1b[0m <dotted.key> <json>       Lightweight JSON path extractor");
    println!("  \x1b[33mgpio\x1b[0m mode|set|get|irq|wait     Real hardware GPIO & EXTI edge interrupts");
    println!("  \x1b[33mpwm\x1b[0m  setup|duty|servo|off      Hardware LEDC PWM & 50Hz RC servo control");
    println!("  \x1b[33mi2c\x1b[0m  on|scan|off|status        Hardware I2C0 master bus & 7-bit address scanner");
    println!("  \x1b[33mspi\x1b[0m  on|xfer|loopback|off      Hardware SPI2 master bus (Modes 0..3, full-duplex)");
    println!("  \x1b[33madc\x1b[0m  <pin> / \x1b[33mevt\x1b[0m <topic> <v>   12-bit calibrated ADC1 / structured JSONL telemetry");
    println!("  \x1b[33mkv\x1b[0m   list|get|set|del|clear    Persistent SPI Flash key-value store (survives reboot)");
    println!("  \x1b[33mipc\x1b[0m  / \x1b[33muart1\x1b[0m / \x1b[33mlink\x1b[0m / \x1b[33mrand\x1b[0m    IPC queues / UART1 / MolyLink CRC16 cluster / RNG");
    println!("  \x1b[33mput\x1b[0m / \x1b[33mcalc\x1b[0m / \x1b[33mcolor\x1b[0m / \x1b[33mabayo\x1b[0m     Text / fixed-point calc / ANSI toggle / greeting");
    println!("  \x1b[33mclear\x1b[0m / \x1b[33mreboot\x1b[0m                 Clear screen / hardware reset");
}
