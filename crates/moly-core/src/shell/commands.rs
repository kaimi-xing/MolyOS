//! Built-in commands for the Moly OS interactive Shell.

use alloc::string::String;
use alloc::vec::Vec;

use crate::adc;
use crate::app;
use crate::console;
use crate::evt;
use crate::fs;
use crate::gpio;
use crate::hal::{self, GpioEdge, GpioMode};
use crate::i2c;
use crate::ipc;
use crate::json;
use crate::kv;
use crate::mapp;
use crate::mm;
use crate::net;
use crate::pwm;
use crate::repl;
use crate::shell::calc;
use crate::spi;
use crate::sys;
use crate::task::{self, TaskState};
use crate::time;
use crate::uart;
use crate::uart1;
use crate::{print, println};

/// Split a Shell line by `;` outside double-quoted strings so users can chain
/// multiple commands even in single-line serial input boxes (e.g. Wokwi web input).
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
        cmd_put(&trimmed[3..]);
        return;
    }

    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let cmd = parts.next().unwrap_or("");
    let rest = parts.next().unwrap_or("").trim();

    match cmd {
        "help" | "?" => cmd_help(),
        "repl" | "stream" => repl::run_interactive(),
        "info" => cmd_info(),
        "uptime" => cmd_uptime(),
        "time" => cmd_time(rest),
        "wdt" => cmd_wdt(rest),
        "power" => cmd_power(rest),
        "mem" => cmd_mem(rest),
        "ps" | "tasks" => cmd_ps(),
        "apps" => cmd_apps(),
        "run" => cmd_run(rest),
        "ls" => cmd_fs_ls(rest == "--raw"),
        "cat" => cmd_fs_cat(rest),
        "rm" => cmd_fs_rm(rest),
        "mv" => cmd_fs_mv(rest),
        "cp" => cmd_fs_cp(rest),
        "write" => cmd_fs_write(rest, false),
        "append" => cmd_fs_write(rest, true),
        "fs" => cmd_fs(rest),
        "mapp" => cmd_mapp(rest),
        "pause" => cmd_pause(rest),
        "resume" => cmd_resume(rest),
        "kill" => cmd_kill(rest),
        "gpio" => cmd_gpio(rest),
        "uart1" => cmd_uart1_status(),
        "pwm" => cmd_pwm(rest),
        "i2c" => cmd_i2c(rest),
        "spi" => cmd_spi(rest),
        "adc" => cmd_adc(rest),
        "evt" => cmd_evt(rest),
        "wifi" => cmd_wifi(rest),
        "net" => cmd_net(rest),
        "mqtt" => cmd_mqtt(rest),
        "ble" => cmd_ble(rest),
        "json" => cmd_json(rest),
        "ipc" => cmd_ipc(),
        "kv" => cmd_kv(rest),
        "rand" => cmd_rand(),
        "put" | "echo" => cmd_put(rest),
        "calc" => cmd_calc(rest),
        "color" => cmd_color(rest),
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
    println!("\x1b[1;36mMoly OS v1.2.0 — Preemptive IoT Shell\x1b[0m");
    println!("  \x1b[35mrepl\x1b[0m                           Enter Rust-Lite live hardware stream mode (repl>)");
    println!("  \x1b[33mmapp\x1b[0m run|exec|info|stream      Run sandboxed Wasm32 standard Rust apps (.mapp)");
    println!("  \x1b[33mls\x1b[0m / \x1b[33mcat\x1b[0m / \x1b[33mwrite\x1b[0m / \x1b[33mappend\x1b[0m      MolyFS files: list, print, create/overwrite, append");
    println!("  \x1b[33mmv\x1b[0m / \x1b[33mcp\x1b[0m / \x1b[33mrm\x1b[0m / \x1b[33mfs\x1b[0m fetch|auto   MolyFS files: rename, copy, delete, HTTP OTA fetch");
    println!("  \x1b[33mhelp\x1b[0m / \x1b[33minfo\x1b[0m / \x1b[33mtime\x1b[0m / \x1b[33mmem\x1b[0m       System info, SNTP wall clock, uptime & kernel heap");
    println!("  \x1b[33mps\x1b[0m / \x1b[33mapps\x1b[0m / \x1b[33mrun\x1b[0m <file|app>     Manage tasks & launch MolyFS scripts or built-in apps");
    println!("  \x1b[33mpause\x1b[0m / \x1b[33mresume\x1b[0m / \x1b[33mkill\x1b[0m <id>     Control concurrent tasks without stalling others");
    println!("  \x1b[33mwifi\x1b[0m on|off|scan|connect|save  Native 2.4 GHz Wi-Fi STA + Flash KV + DHCPv4");
    println!("  \x1b[33mnet\x1b[0m  udp|http get|http post    TCP/UDP/DNS/HTTP/1.1 client over Wi-Fi");
    println!("  \x1b[33mmqtt\x1b[0m connect|pub|sub|recv|close Native MQTT 3.1.1 bidirectional IoT client");
    println!("  \x1b[33mble\x1b[0m  scan|adv start|adv stop   BLE 5.0 scanner & beacon advertiser");
    println!("  \x1b[33mpower\x1b[0m status|sleep|deep        Hardware power, reset cause, light/deep sleep");
    println!("  \x1b[33mwdt\x1b[0m  on <ms>|feed|off|status   Hardware watchdog timer (TIMG0 MWDT)");
    println!("  \x1b[33mjson\x1b[0m <dotted.key> <json>       Lightweight JSON path extractor");
    println!("  \x1b[33mgpio\x1b[0m mode|set|get|irq|wait     Real hardware GPIO & EXTI edge interrupts");
    println!("  \x1b[33mpwm\x1b[0m  setup|duty|servo|off      Hardware LEDC PWM & 50Hz RC servo control");
    println!("  \x1b[33mi2c\x1b[0m  on|scan|off|status        Hardware I2C0 master bus & 7-bit address scanner");
    println!("  \x1b[33mspi\x1b[0m  on|xfer|loopback|off      Hardware SPI2 master bus (Modes 0..3, full-duplex)");
    println!("  \x1b[33madc\x1b[0m  <pin> / \x1b[33mevt\x1b[0m <topic> <v>   12-bit calibrated ADC1 / structured JSONL telemetry");
    println!("  \x1b[33mkv\x1b[0m   list|get|set|del|clear    Persistent SPI Flash key-value store (survives reboot)");
    println!("  \x1b[33mipc\x1b[0m  / \x1b[33muart1\x1b[0m / \x1b[33mrand\x1b[0m            IPC queues / UART1 status / hardware RNG");
    println!("  \x1b[33mput\x1b[0m / \x1b[33mcalc\x1b[0m / \x1b[33mcolor\x1b[0m / \x1b[33mabayo\x1b[0m     Text / fixed-point calc / ANSI toggle / greeting");
    println!("  \x1b[33mclear\x1b[0m / \x1b[33mreboot\x1b[0m                 Clear screen / hardware reset");
}

fn cmd_info() {
    let b = hal::info();
    let h = mm::stats();
    let s = task::stats();
    let f = fs::stats();
    let (rx_queued, rx_dropped) = uart::rx_stats();

    let abi = hal::abi_version();
    println!("\x1b[1;36m=== Moly OS System Information ===\x1b[0m");
    println!("  OS          : Moly OS v1.2.0 (by kaimi-xing)");
    println!("  HAL ABI     : v{}.{} | Caps: {}", abi >> 16, abi & 0xFFFF, hal::caps().format_summary());
    println!("  Board       : {}", b.board_name);
    println!("  Arch        : {} @ {} MHz", b.arch_name, b.cpu_freq_mhz);
    if b.gpio_count > 0 {
        println!("  SRAM Total  : {} KiB | GPIOs: 0..{}", b.sram_total_kb, b.gpio_count - 1);
    } else {
        println!("  SRAM Total  : {} KiB | GPIOs: none", b.sram_total_kb);
    }
    println!(
        "  Scheduler   : Preemptive Priority + RR ({} Hz tick, {} ctx switches)",
        b.tick_hz, s.total_switches
    );
    println!(
        "  Kernel Heap : 0x{:08x} ({} KiB total, {} B used, {} free blocks)",
        h.start,
        h.total_bytes / 1024,
        h.used_bytes,
        h.free_blocks
    );
    if f.max_slots > 0 {
        println!(
            "  MolyFS      : 0x{:06x} ({}/{} files, {} B / {} KiB)",
            f.base,
            f.used_slots,
            f.max_slots,
            f.used_bytes,
            f.total_bytes / 1024
        );
    } else {
        println!("  MolyFS      : disabled (no Flash FS partition)");
    }
    println!(
        "  Console RX  : {} B buffered, {} B dropped (IRQ-driven)",
        rx_queued, rx_dropped
    );
}

fn cmd_uptime() {
    let us = time::now_us();
    let ms = us / 1_000;
    let secs = ms / 1_000;
    let rem_ms = ms % 1_000;
    let mins = secs / 60;
    let rem_secs = secs % 60;
    let s = task::stats();

    println!(
        "Uptime: {}m {:02}.{:03}s  ({} us | {} ticks | {} preemptive switches)",
        mins, rem_secs, rem_ms, us, s.ticks, s.total_switches
    );
}

fn cmd_mem(arg: &str) {
    if arg == "test" {
        let before = mm::stats();
        println!("[mem] Running heap allocation & coalescing self-test...");
        {
            let mut bufs: Vec<Vec<u8>> = Vec::new();
            for i in 0..8usize {
                let mut v = Vec::with_capacity((i + 1) * 512);
                for b in 0..((i + 1) * 512) {
                    v.push(((i + b) & 0xff) as u8);
                }
                bufs.push(v);
            }
            let mid = mm::stats();
            println!(
                "  Allocated 8 buffers (~18 KiB) -> used: {} B, free blocks: {}",
                mid.used_bytes, mid.free_blocks
            );
            let mut idx = 0usize;
            bufs.retain(|_| {
                let keep = idx % 2 == 0;
                idx += 1;
                keep
            });
            let half = mm::stats();
            println!(
                "  Freed half (fragmented)       -> used: {} B, free blocks: {}",
                half.used_bytes, half.free_blocks
            );
        }
        let after = mm::stats();
        println!(
            "  Freed all  (coalesced)        -> used: {} B, free blocks: {} (before: {} B, {} blocks)",
            after.used_bytes, after.free_blocks, before.used_bytes, before.free_blocks
        );
        if after.used_bytes == before.used_bytes && after.free_blocks == before.free_blocks {
            println!("\x1b[32m[mem] PASS: zero leak & complete coalescing!\x1b[0m");
        }
        return;
    }

    let s = mm::stats();
    println!("\x1b[1;36m=== Kernel Heap ===\x1b[0m");
    println!("  Start       : 0x{:08x}", s.start);
    println!("  Total       : {} KiB ({} B)", s.total_bytes / 1024, s.total_bytes);
    println!("  Used        : {} B", s.used_bytes);
    println!("  Free        : {} KiB ({} B)", s.free_bytes / 1024, s.free_bytes);
    println!("  Free Blocks : {}", s.free_blocks);
    println!("  Allocs/Free : {} / {}", s.alloc_count, s.free_count);
}

fn cmd_ps() {
    let stats = task::stats();
    let list = task::snapshot();
    println!("\x1b[1;36mID   NAME              PRI  STATE       CPU(ms)  SWITCHES  STACK(used/max)\x1b[0m");
    println!("----------------------------------------------------------------------------");
    for t in list {
        let tag = if t.protected { "*" } else { " " };
        let state_str = match t.state {
            TaskState::Running => "\x1b[32mRUNNING  \x1b[0m",
            TaskState::Ready => "\x1b[36mREADY    \x1b[0m",
            TaskState::Sleeping(_) => "\x1b[34mSLEEPING \x1b[0m",
            TaskState::BlockedUartRx => "\x1b[35mWAIT_UART\x1b[0m",
            TaskState::BlockedIpc(_) => "\x1b[35mWAIT_IPC \x1b[0m",
            TaskState::Paused => "\x1b[33mPAUSED   \x1b[0m",
            TaskState::Terminated => "\x1b[31mDEAD     \x1b[0m",
        };
        println!(
            "{:<3}{} {:<17} {:<4} {}   {:<8} {:<9} {}/{} B",
            t.id, tag, t.name, t.priority, state_str, t.cpu_ticks, t.switches_in, t.stack_used, t.stack_size
        );
    }
    println!(
        "Total: {} ticks | {} preemptive context switches  (* = protected kernel task)",
        stats.ticks, stats.total_switches
    );
}

fn cmd_apps() {
    let apps = app::list();
    if apps.is_empty() {
        println!("No native Rust apps registered.");
        return;
    }
    println!("\x1b[1;36m=== Registered Native Rust Apps ===\x1b[0m");
    for a in apps {
        println!("  \x1b[33m{:<12}\x1b[0m {:<26} {}", a.name, a.usage, a.description);
    }
}

fn cmd_run(rest: &str) {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.is_empty() {
        println!("Usage: run <file.moly | app> [args...]   (type 'ls' or 'apps')");
        return;
    }
    let name = tokens[0];
    let args = &tokens[1..];

    // 1. Prefer user program in MolyFS if present (or explicit .moly filename)
    if fs::get_entry(name).is_some() || name.ends_with(".moly") {
        match repl::run_file_bg(name) {
            Ok(id) => println!(
                "\x1b[32m[run]\x1b[0m Spawned MolyFS program #{} ('{}') concurrently!",
                id, name
            ),
            Err(e) => println!("\x1b[31m[run] Error:\x1b[0m {}", e),
        }
        return;
    }

    // 2. Fall back to core built-in diagnostic Rust apps
    match app::launch(name, args) {
        Ok(id) => println!(
            "\x1b[32m[run]\x1b[0m Spawned native Rust task #{} ('{}') concurrently!",
            id, name
        ),
        Err(e) => println!("\x1b[31m[run] Error:\x1b[0m {}", e),
    }
}

fn cmd_pause(rest: &str) {
    match rest.parse::<usize>() {
        Ok(id) => match task::pause(id) {
            Ok(()) => println!("\x1b[33m[task]\x1b[0m Paused task #{}", id),
            Err(e) => println!("\x1b[31m[task] Error:\x1b[0m {}", e),
        },
        Err(_) => println!("Usage: pause <task_id>"),
    }
}

fn cmd_resume(rest: &str) {
    match rest.parse::<usize>() {
        Ok(id) => match task::resume(id) {
            Ok(()) => println!("\x1b[32m[task]\x1b[0m Resumed task #{}", id),
            Err(e) => println!("\x1b[31m[task] Error:\x1b[0m {}", e),
        },
        Err(_) => println!("Usage: resume <task_id>"),
    }
}

fn cmd_kill(rest: &str) {
    match rest.parse::<usize>() {
        Ok(id) => match task::kill(id) {
            Ok(()) => println!("\x1b[32m[task]\x1b[0m Killed task #{} & reclaimed its stack", id),
            Err(e) => println!("\x1b[31m[task] Error:\x1b[0m {}", e),
        },
        Err(_) => println!("Usage: kill <task_id>"),
    }
}

fn cmd_gpio(rest: &str) {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.is_empty() || tokens[0] == "status" {
        let pins = gpio::active_pins();
        if pins.is_empty() {
            println!("No GPIO pins configured yet. Try: gpio mode 8 out  or  run blink 8 250");
            return;
        }
        println!("\x1b[1;36mPIN     MODE           LEVEL         TOGGLES   IRQ       IRQS\x1b[0m");
        println!("------------------------------------------------------------------");
        for p in pins {
            let mode_str = match p.mode {
                Some(GpioMode::Output) => "OUTPUT       ",
                Some(GpioMode::Input) => "INPUT        ",
                Some(GpioMode::InputPullUp) => "INPUT_PULLUP ",
                Some(GpioMode::InputPullDown) => "INPUT_PULLDN ",
                None => "UNCONFIGURED ",
            };
            let lvl_str = if p.level {
                "\x1b[1;32mHIGH (1) [*]\x1b[0m"
            } else {
                "\x1b[90mLOW  (0) [ ]\x1b[0m"
            };
            let irq_str = match p.irq_edge {
                GpioEdge::Off => "OFF    ",
                GpioEdge::Rising => "RISING ",
                GpioEdge::Falling => "FALLING",
                GpioEdge::Any => "ANY    ",
            };
            println!(
                "GPIO{:<3} {}  {}  {:<9} {}  {}",
                p.pin, mode_str, lvl_str, p.toggles, irq_str, p.irqs
            );
        }
        return;
    }

    match tokens[0] {
        "mode" => {
            if tokens.len() < 3 {
                println!("Usage: gpio mode <pin> <in|out|pu|pd>");
                return;
            }
            let Ok(pin) = tokens[1].parse::<u8>() else {
                println!("Invalid pin number");
                return;
            };
            let mode = match tokens[2] {
                "out" | "output" => GpioMode::Output,
                "in" | "input" => GpioMode::Input,
                "pu" | "pullup" => GpioMode::InputPullUp,
                "pd" | "pulldown" => GpioMode::InputPullDown,
                _ => {
                    println!("Invalid mode: use in, out, pu, or pd");
                    return;
                }
            };
            match gpio::set_mode(pin, mode) {
                Ok(()) => println!("[gpio] GPIO{} configured as {:?}", pin, mode),
                Err(e) => println!("\x1b[31m[gpio] Error:\x1b[0m {}", e),
            }
        }
        "set" => {
            if tokens.len() < 3 {
                println!("Usage: gpio set <pin> <0|1>");
                return;
            }
            let Ok(pin) = tokens[1].parse::<u8>() else {
                println!("Invalid pin number");
                return;
            };
            let high = match tokens[2] {
                "1" | "high" | "on" => true,
                "0" | "low" | "off" => false,
                _ => {
                    println!("Invalid level: use 0 or 1");
                    return;
                }
            };
            match gpio::write(pin, high) {
                Ok(()) => println!("[gpio] GPIO{} <- {}", pin, if high { "HIGH (1)" } else { "LOW (0)" }),
                Err(e) => println!("\x1b[31m[gpio] Error:\x1b[0m {}", e),
            }
        }
        "get" => {
            let Some(Ok(pin)) = tokens.get(1).map(|s| s.parse::<u8>()) else {
                println!("Usage: gpio get <pin>");
                return;
            };
            match gpio::read(pin) {
                Ok(v) => println!("[gpio] GPIO{} == {}", pin, if v { "HIGH (1)" } else { "LOW (0)" }),
                Err(e) => println!("\x1b[31m[gpio] Error:\x1b[0m {}", e),
            }
        }
        "toggle" => {
            let Some(Ok(pin)) = tokens.get(1).map(|s| s.parse::<u8>()) else {
                println!("Usage: gpio toggle <pin>");
                return;
            };
            match gpio::toggle(pin) {
                Ok(v) => println!("[gpio] GPIO{} toggled -> {}", pin, if v { "HIGH (1)" } else { "LOW (0)" }),
                Err(e) => println!("\x1b[31m[gpio] Error:\x1b[0m {}", e),
            }
        }
        "irq" => {
            if tokens.len() < 3 {
                println!("Usage: gpio irq <pin> <rising|falling|any|off>");
                return;
            }
            let Ok(pin) = tokens[1].parse::<u8>() else {
                println!("Invalid pin number");
                return;
            };
            let edge = match tokens[2] {
                "rising" | "rise" | "pos" => GpioEdge::Rising,
                "falling" | "fall" | "neg" => GpioEdge::Falling,
                "any" | "both" => GpioEdge::Any,
                "off" | "none" | "0" => GpioEdge::Off,
                _ => {
                    println!("Invalid edge: use rising, falling, any, or off");
                    return;
                }
            };
            match gpio::set_irq(pin, edge) {
                Ok(()) => println!("[gpio] GPIO{} EXTI interrupt = {:?}", pin, edge),
                Err(e) => println!("\x1b[31m[gpio] Error:\x1b[0m {}", e),
            }
        }
        "wait" => {
            if tokens.len() < 3 {
                println!("Usage: gpio wait <pin> <rising|falling|any> [timeout_ms=5000]");
                return;
            }
            let Ok(pin) = tokens[1].parse::<u8>() else {
                println!("Invalid pin number");
                return;
            };
            let edge = match tokens[2] {
                "rising" | "rise" | "pos" => GpioEdge::Rising,
                "falling" | "fall" | "neg" => GpioEdge::Falling,
                "any" | "both" => GpioEdge::Any,
                _ => {
                    println!("Invalid edge: use rising, falling, or any");
                    return;
                }
            };
            let timeout_ms = tokens
                .get(3)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(5000);
            uart::set_foreground_busy(true);
            let res = gpio::wait_edge(pin, edge, timeout_ms, Some(uart::foreground_cancel_flag()));
            uart::set_foreground_busy(false);
            match res {
                Ok(true) => println!(
                    "\x1b[32m[gpio]\x1b[0m GPIO{} {:?} edge fired! (count={})",
                    pin,
                    edge,
                    gpio::irq_count(pin)
                ),
                Ok(false) => println!("[gpio] GPIO{} wait timed out ({} ms)", pin, timeout_ms),
                Err(e) => println!("\x1b[31m[gpio] Error:\x1b[0m {}", e),
            }
        }
        _ => println!("Usage: gpio [status | mode <p> <m> | set <p> <0|1> | get <p> | toggle <p> | irq <p> <edge> | wait <p> <edge> [ms]]"),
    }
}

fn cmd_spi(rest: &str) {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.is_empty() || tokens[0] == "status" {
        let st = spi::status();
        let cs_desc = match st.cs_pin {
            Some(c) => alloc::format!("GPIO{}", c),
            None => String::from("manual"),
        };
        println!(
            "[spi] state={} | SCK=GPIO{} MOSI=GPIO{} MISO=GPIO{} CS={} | {} Hz | mode={} | loopback={}",
            if st.enabled { "ON" } else { "OFF" },
            st.sck_pin,
            st.mosi_pin,
            st.miso_pin,
            cs_desc,
            st.freq_hz,
            st.mode,
            st.loopback
        );
        return;
    }

    match tokens[0] {
        "on" => {
            if tokens.len() < 4 {
                println!("Usage: spi on <sck> <mosi> <miso> [cs|-] [freq_hz=1000000] [mode=0]");
                return;
            }
            let (Ok(sck), Ok(mosi), Ok(miso)) = (
                tokens[1].parse::<u8>(),
                tokens[2].parse::<u8>(),
                tokens[3].parse::<u8>(),
            ) else {
                println!("Invalid SPI pin numbers");
                return;
            };
            let cs = match tokens.get(4).copied() {
                None | Some("-") | Some("none") => None,
                Some(s) => match s.parse::<u8>() {
                    Ok(p) => Some(p),
                    Err(_) => {
                        println!("Invalid CS pin (use pin number or '-')");
                        return;
                    }
                },
            };
            let freq = tokens
                .get(5)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(1_000_000);
            let mode = tokens
                .get(6)
                .and_then(|s| s.parse::<u8>().ok())
                .unwrap_or(0);
            match spi::on(sck, mosi, miso, cs, freq, mode) {
                Ok(st) => println!(
                    "\x1b[32m[spi]\x1b[0m ON  SCK=GPIO{} MOSI=GPIO{} MISO=GPIO{} CS={:?} @ {} Hz (mode {})",
                    st.sck_pin, st.mosi_pin, st.miso_pin, st.cs_pin, st.freq_hz, st.mode
                ),
                Err(e) => println!("\x1b[31m[spi] Error:\x1b[0m {}", e),
            }
        }
        "off" => {
            spi::off();
            println!("\x1b[33m[spi]\x1b[0m OFF");
        }
        "loopback" => {
            let en = match tokens.get(1).copied() {
                Some("on") | Some("1") | Some("true") => true,
                Some("off") | Some("0") | Some("false") => false,
                _ => {
                    println!("Usage: spi loopback <on|off>");
                    return;
                }
            };
            match spi::set_loopback(en) {
                Ok(()) => println!("[spi] Hardware loopback = {}", en),
                Err(e) => println!("\x1b[31m[spi] Error:\x1b[0m {}", e),
            }
        }
        "xfer" | "transfer" => {
            if tokens.len() < 2 {
                println!("Usage: spi xfer <hex bytes...>");
                return;
            }
            let hex_arg = tokens[1..].join(" ");
            match spi::transfer_hex(&hex_arg) {
                Ok(rx) => println!("[spi] RX: {}", rx),
                Err(e) => println!("\x1b[31m[spi] Error:\x1b[0m {}", e),
            }
        }
        _ => println!("Usage: spi [status | on <sck> <mosi> <miso> [cs] [freq] [mode] | loopback <on|off> | xfer <hex> | off]"),
    }
}

fn cmd_evt(rest: &str) {
    let mut parts = rest.splitn(2, char::is_whitespace);
    let topic = parts.next().unwrap_or("").trim();
    let val = parts.next().unwrap_or("").trim();
    if topic.is_empty() || val.is_empty() {
        println!("Usage: evt <topic> <value>");
        return;
    }
    let val_json = if val.parse::<i64>().is_ok() || val == "true" || val == "false" {
        String::from(val)
    } else {
        evt::json_string(val)
    };
    let line = evt::format_scalar(topic, &val_json);
    evt::emit_line(&line);
}

fn cmd_uart1_status() {
    let st = uart1::status();
    println!(
        "[uart1] state={} | baud={} | TX=GPIO{} RX=GPIO{} | loopback={}  (use 'repl' for uart1::on/send/recv/off)",
        if st.enabled { "ON" } else { "OFF" },
        st.baud,
        st.tx_pin,
        st.rx_pin,
        st.loopback
    );
}

fn cmd_pwm(rest: &str) {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.is_empty() || tokens[0] == "status" {
        let list = pwm::active_channels();
        if list.is_empty() {
            println!("No active PWM channels. Try: pwm setup 0 4 50  or  pwm servo 0 90");
            return;
        }
        println!("CH   PIN     FREQ(Hz)   DUTY");
        println!("-----------------------------------");
        for st in list {
            println!(
                "CH{:<2} GPIO{:<3} {:<10} {}.{}%",
                st.channel,
                st.pin,
                st.freq_hz,
                st.duty_permille / 10,
                st.duty_permille % 10
            );
        }
        return;
    }

    match tokens[0] {
        "setup" => {
            if tokens.len() < 4 {
                println!("Usage: pwm setup <ch 0..5> <pin> <freq_hz>");
                return;
            }
            let (Ok(ch), Ok(pin), Ok(freq)) = (
                tokens[1].parse::<u8>(),
                tokens[2].parse::<u8>(),
                tokens[3].parse::<u32>(),
            ) else {
                println!("Invalid numeric arguments");
                return;
            };
            match pwm::setup(ch, pin, freq) {
                Ok(st) => println!("[pwm] CH{} ready on GPIO{} @ {} Hz", st.channel, st.pin, st.freq_hz),
                Err(e) => println!("[pwm] Error: {}", e),
            }
        }
        "duty" => {
            if tokens.len() < 3 {
                println!("Usage: pwm duty <ch> <percent 0..100>");
                return;
            }
            let (Ok(ch), Ok(pct)) = (tokens[1].parse::<u8>(), tokens[2].parse::<u8>()) else {
                println!("Invalid numeric arguments");
                return;
            };
            match pwm::duty_percent(ch, pct) {
                Ok(()) => println!("[pwm] CH{} duty = {}%", ch, pct),
                Err(e) => println!("[pwm] Error: {}", e),
            }
        }
        "servo" => {
            if tokens.len() < 3 {
                println!("Usage: pwm servo <ch> <angle 0..180>");
                return;
            }
            let (Ok(ch), Ok(deg)) = (tokens[1].parse::<u8>(), tokens[2].parse::<u16>()) else {
                println!("Invalid numeric arguments");
                return;
            };
            match pwm::servo_angle(ch, deg) {
                Ok(pm) => println!("[pwm] CH{} servo -> {} deg ({}.{}% duty)", ch, deg, pm / 10, pm % 10),
                Err(e) => println!("[pwm] Error: {}", e),
            }
        }
        "off" => {
            let Some(Ok(ch)) = tokens.get(1).map(|s| s.parse::<u8>()) else {
                println!("Usage: pwm off <ch>");
                return;
            };
            match pwm::off(ch) {
                Ok(()) => println!("[pwm] CH{} disabled", ch),
                Err(e) => println!("[pwm] Error: {}", e),
            }
        }
        _ => println!("Usage: pwm [status | setup <ch> <pin> <freq> | duty <ch> <pct> | servo <ch> <deg> | off <ch>]"),
    }
}

fn cmd_i2c(rest: &str) {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.is_empty() || tokens[0] == "status" {
        let st = i2c::status();
        println!(
            "[i2c] state={} | SDA=GPIO{} SCL=GPIO{} | freq={} Hz",
            if st.enabled { "ON" } else { "OFF" },
            st.sda_pin,
            st.scl_pin,
            st.freq_hz
        );
        return;
    }

    match tokens[0] {
        "on" => {
            let sda = tokens.get(1).and_then(|s| s.parse::<u8>().ok()).unwrap_or(5);
            let scl = tokens.get(2).and_then(|s| s.parse::<u8>().ok()).unwrap_or(6);
            let freq = tokens
                .get(3)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(100_000);
            match i2c::on(sda, scl, freq) {
                Ok(st) => println!(
                    "[i2c] ON  SDA=GPIO{} SCL=GPIO{} @ {} Hz",
                    st.sda_pin, st.scl_pin, st.freq_hz
                ),
                Err(e) => println!("[i2c] Error: {}", e),
            }
        }
        "off" => {
            i2c::off();
            println!("[i2c] OFF");
        }
        "scan" => match i2c::scan() {
            Ok(devs) => {
                if devs.is_empty() {
                    println!("[i2c] Scan complete (0x08..0x77): no responding devices found");
                } else {
                    println!("[i2c] Found {} device(s):", devs.len());
                    for addr in devs {
                        println!("  0x{:02X}  ({})", addr, i2c::known_device_hint(addr));
                    }
                }
            }
            Err(e) => println!("[i2c] Error: {}", e),
        },
        _ => println!("Usage: i2c [status | on [sda=5] [scl=6] [freq=100000] | scan | off]"),
    }
}

fn cmd_adc(rest: &str) {
    let Some(Ok(pin)) = rest.split_whitespace().next().map(|s| s.parse::<u8>()) else {
        println!("Usage: adc <pin 0..4>");
        return;
    };
    match adc::read_raw(pin) {
        Ok(raw) => {
            let mv = ((raw as u32) * 3100) / 4095;
            println!("[adc] GPIO{} = {} / 4095 (~{} mV)", pin, raw, mv);
        }
        Err(e) => println!("[adc] Error: {}", e),
    }
}

fn cmd_ipc() {
    let list = ipc::status();
    if list.is_empty() {
        println!("[ipc] No active channels yet (try 'run pipe 3' or 'ipc::send(...)' in repl)");
        return;
    }
    println!("CHANNEL              QUEUED   SENT     DROPPED");
    println!("----------------------------------------------");
    for c in list {
        println!("{:<20} {:<8} {:<8} {}", c.name, c.queued, c.total_sent, c.dropped);
    }
}

fn cmd_kv(rest: &str) {
    let mut parts = rest.splitn(3, char::is_whitespace);
    let sub = parts.next().unwrap_or("");
    let a1 = parts.next().unwrap_or("").trim();
    let a2 = parts.next().unwrap_or("").trim();

    match sub {
        "" | "list" => {
            let items = kv::list();
            if items.is_empty() {
                println!("[kv] Store is empty (Flash NVS ready; try 'kv set node moly-01')");
            } else {
                println!("[kv] {} persisted key(s) in Flash:", items.len());
                for (k, v) in items {
                    println!("  {} = {}", k, v);
                }
            }
        }
        "get" => {
            if a1.is_empty() {
                println!("Usage: kv get <key>");
                return;
            }
            match kv::get(a1) {
                Some(v) => println!("{} = {}", a1, v),
                None => println!("[kv] Key '{}' not found", a1),
            }
        }
        "set" => {
            if a1.is_empty() || a2.is_empty() {
                println!("Usage: kv set <key> <value>");
                return;
            }
            match kv::set(a1, a2) {
                Ok(()) => println!("[kv] Saved to Flash: {} = {}", a1, a2),
                Err(e) => println!("[kv] Error: {}", e),
            }
        }
        "del" | "rm" => {
            if a1.is_empty() {
                println!("Usage: kv del <key>");
                return;
            }
            match kv::del(a1) {
                Ok(true) => println!("[kv] Deleted '{}' from Flash", a1),
                Ok(false) => println!("[kv] Key '{}' not found", a1),
                Err(e) => println!("[kv] Error: {}", e),
            }
        }
        "clear" => match kv::clear() {
            Ok(()) => println!("[kv] Cleared Flash KV store"),
            Err(e) => println!("[kv] Error: {}", e),
        },
        _ => println!("Usage: kv [list | get <k> | set <k> <v> | del <k> | clear]"),
    }
}

fn cmd_rand() {
    let r = sys::rand_u32();
    println!("[rng] 0x{:08X} ({})", r, r);
}

fn cmd_color(arg: &str) {
    match arg {
        "" | "status" => {
            println!(
                "[console] ANSI color is {} (use 'color on' or 'color off')",
                if console::color_enabled() { "ON" } else { "OFF" }
            );
        }
        "on" | "1" | "true" => {
            console::set_color(true);
            println!("\x1b[32m[console]\x1b[0m ANSI color enabled");
        }
        "off" | "0" | "false" => {
            console::set_color(false);
            println!("[console] ANSI color disabled (plain-text serial mode)");
        }
        _ => println!("Usage: color [on|off]"),
    }
}

fn cmd_put(rest: &str) {
    let cleaned = rest
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(rest)
        .trim();
    let unquoted = cleaned
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(cleaned);
    let mut out = String::new();
    let mut chars = unquoted.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    println!("{}", out);
}

fn cmd_calc(rest: &str) {
    if rest.is_empty() {
        println!("Usage: calc <expr>  (e.g. calc (0.1 + 0.2) * 100)");
        return;
    }
    match calc::eval(rest) {
        Ok(res) => println!("= \x1b[1;32m{}\x1b[0m", res),
        Err(e) => println!("\x1b[31m[calc] Error:\x1b[0m {}", e),
    }
}

// --- MolyFS on-chip Flash file system commands & Base64 transfer protocol ---

fn cmd_fs(rest: &str) {
    let mut parts = rest.splitn(2, char::is_whitespace);
    let sub = parts.next().unwrap_or("");
    let arg = parts.next().unwrap_or("").trim();

    match sub {
        "" | "ls" => cmd_fs_ls(arg == "--raw"),
        "cat" => cmd_fs_cat(arg),
        "rm" | "del" => cmd_fs_rm(arg),
        "mv" => cmd_fs_mv(arg),
        "cp" => cmd_fs_cp(arg),
        "write" => cmd_fs_write(arg, false),
        "append" => cmd_fs_write(arg, true),
        "run" => {
            if arg.is_empty() {
                println!("Usage: fs run <filename>");
                return;
            }
            match repl::run_file_bg(arg) {
                Ok(id) => println!(
                    "\x1b[32m[fs]\x1b[0m Spawned '{}' as background task #{}",
                    arg, id
                ),
                Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {}", e),
            }
        }
        "exec" => {
            if arg.is_empty() {
                println!("Usage: fs exec <filename>");
                return;
            }
            match repl::run_file_fg(arg) {
                Ok(val) => {
                    if !matches!(val, repl::eval::Val::Unit) {
                        println!("\x1b[36m=>\x1b[0m {}", val);
                    }
                }
                Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {}", e),
            }
        }
        "auto" => {
            let mut it = arg.split_whitespace();
            let Some(name) = it.next() else {
                println!("Usage: fs auto <filename> <on|off>");
                return;
            };
            let enable = match it.next() {
                Some("on" | "1" | "true") => true,
                Some("off" | "0" | "false") => false,
                _ => {
                    println!("Usage: fs auto <filename> <on|off>");
                    return;
                }
            };
            match fs::set_autorun(name, enable) {
                Ok(e) => println!(
                    "\x1b[32m[fs]\x1b[0m '{}' autorun = {} (MFS_AUTO_OK)",
                    e.name,
                    if e.is_autorun() { "ON" } else { "OFF" }
                ),
                Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {} (MFS_ERR)", e),
            }
        }
        "format" => match fs::format() {
            Ok(n) => println!("\x1b[33m[fs]\x1b[0m Formatted MolyFS ({} file(s) erased)", n),
            Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {}", e),
        },
        "upload" => cmd_fs_upload(arg),
        "download" => cmd_fs_download(arg),
        "fetch" => {
            let mut it = arg.split_whitespace();
            let (Some(url), Some(name)) = (it.next(), it.next()) else {
                println!("Usage: fs fetch <http://...> <filename>");
                return;
            };
            match net::fetch_to_fs(url, name) {
                Ok(e) => println!(
                    "\x1b[32m[fs]\x1b[0m Fetched '{}' ({} B, CRC32={:08X})",
                    e.name, e.size, e.crc32
                ),
                Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {}", e),
            }
        }
        _ => {
            println!("Usage: fs ls|cat|write|append|mv|cp|rm|run|exec|auto|fetch|format|upload|download");
        }
    }
}

fn cmd_fs_ls(raw: bool) {
    let st = fs::stats();
    let entries = fs::list();

    if raw {
        println!("MFS_LS_BEGIN");
        println!(
            "S {} {} {} {}",
            st.used_slots, st.max_slots, st.used_bytes, st.total_bytes
        );
        for e in &entries {
            println!("F {} {} {} {:08X}", e.name, e.size, e.flags, e.crc32);
        }
        println!("MFS_LS_END");
        return;
    }

    println!(
        "\x1b[1;36m=== MolyFS ({}/{} files | {} B / {} KiB @ 0x{:06x}) ===\x1b[0m",
        st.used_slots,
        st.max_slots,
        st.used_bytes,
        st.total_bytes / 1024,
        st.base
    );
    if entries.is_empty() {
        println!("  (empty — upload .moly files via Moly Studio or `fs upload`)");
        return;
    }
    println!("{:<28} {:<8} {:<6} {:<7} CRC32", "NAME", "SIZE", "TYPE", "AUTO");
    println!("-------------------------------------------------------------");
    for e in &entries {
        let ty = if e.is_binary() { "BIN" } else { "MOLY" };
        let auto = if e.is_autorun() { "YES" } else { "-" };
        println!(
            "{:<28} {:<8} {:<6} {:<7} {:08X}",
            e.name, e.size, ty, auto, e.crc32
        );
    }
}

fn cmd_fs_cat(name: &str) {
    if name.is_empty() {
        println!("Usage: cat <filename>");
        return;
    }
    match fs::read_text(name) {
        Ok((_, text)) => println!("{}", text),
        Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {}", e),
    }
}

fn cmd_fs_rm(name: &str) {
    if name.is_empty() {
        println!("Usage: rm <filename>");
        return;
    }
    match fs::delete(name) {
        Ok(()) => println!("\x1b[32m[fs]\x1b[0m Deleted '{}' (MFS_RM_OK)", name),
        Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {} (MFS_ERR)", e),
    }
}

fn cmd_fs_mv(arg: &str) {
    let mut it = arg.split_whitespace();
    let (Some(old), Some(new)) = (it.next(), it.next()) else {
        println!("Usage: mv <old_name> <new_name>");
        return;
    };
    match fs::rename(old, new) {
        Ok(e) => println!("\x1b[32m[fs]\x1b[0m Renamed '{}' -> '{}' ({} B)", old, e.name, e.size),
        Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {}", e),
    }
}

fn cmd_fs_cp(arg: &str) {
    let mut it = arg.split_whitespace();
    let (Some(src), Some(dst)) = (it.next(), it.next()) else {
        println!("Usage: cp <src_name> <dst_name>");
        return;
    };
    match fs::copy(src, dst) {
        Ok(e) => println!("\x1b[32m[fs]\x1b[0m Copied '{}' -> '{}' ({} B)", src, e.name, e.size),
        Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {}", e),
    }
}

fn cmd_fs_write(arg: &str, is_append: bool) {
    let mut parts = arg.splitn(2, char::is_whitespace);
    let name = parts.next().unwrap_or("").trim();
    let raw_text = parts.next().unwrap_or("");
    if name.is_empty() {
        println!("Usage: {} <filename> <text>", if is_append { "append" } else { "write" });
        return;
    }
    // Support basic \n and \t escapes in shell write/append for easy CLI logging
    let mut text = String::new();
    let mut chars = raw_text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => text.push('\n'),
                Some('t') => text.push('\t'),
                Some('\\') => text.push('\\'),
                Some(other) => {
                    text.push('\\');
                    text.push(other);
                }
                None => text.push('\\'),
            }
        } else {
            text.push(c);
        }
    }
    if is_append && !text.ends_with('\n') {
        text.push('\n');
    }
    let res = if is_append {
        fs::append(name, text.as_bytes())
    } else {
        let flags = fs::get_entry(name).map(|e| e.flags).unwrap_or(0);
        fs::write(name, text.as_bytes(), flags)
    };
    match res {
        Ok(e) => println!(
            "\x1b[32m[fs]\x1b[0m {} '{}' ({} B total)",
            if is_append { "Appended to" } else { "Wrote" },
            e.name,
            e.size
        ),
        Err(e) => println!("\x1b[31m[fs] Error:\x1b[0m {}", e),
    }
}

fn read_protocol_line() -> Result<String, &'static str> {
    let mut line = String::new();
    loop {
        let b = uart::read_console_byte();
        match b {
            0x03 => return Err("aborted (Ctrl+C)"),
            b'\n' => return Ok(line),
            0x20..=0x7E => {
                if line.len() < 256 {
                    line.push(b as char);
                }
            }
            _ => {}
        }
    }
}

fn cmd_fs_upload(arg: &str) {
    let mut it = arg.split_whitespace();
    let Some(name) = it.next() else {
        println!("MFS_ERR usage: fs upload <name> [flags]");
        return;
    };
    let flags: u16 = match it.next() {
        Some(s) => match s.parse() {
            Ok(v) => v,
            Err(_) => {
                println!("MFS_ERR invalid flags");
                return;
            }
        },
        None => 0,
    };
    if let Err(e) = fs::validate_name(name) {
        println!("MFS_ERR {}", e);
        return;
    }

    println!("MFS_UPLOAD_READY");
    let mut data: Vec<u8> = Vec::new();
    let expected_crc: u32;

    loop {
        let line = match read_protocol_line() {
            Ok(l) => l,
            Err(e) => {
                println!("MFS_ERR {}", e);
                return;
            }
        };
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t == "ABORT" {
            println!("MFS_ERR aborted");
            return;
        }
        if let Some(hex_crc) = t.strip_prefix("EOF ") {
            match u32::from_str_radix(hex_crc.trim(), 16) {
                Ok(v) => {
                    expected_crc = v;
                    break;
                }
                Err(_) => {
                    println!("MFS_ERR invalid EOF CRC32");
                    return;
                }
            }
        }
        if let Err(e) = fs::b64_decode_into(t, &mut data) {
            println!("MFS_ERR {}", e);
            return;
        }
        if data.len() > fs::MAX_FILE_SIZE {
            println!("MFS_ERR file exceeds 16256 B limit");
            return;
        }
    }

    let actual_crc = fs::crc32(&data);
    if actual_crc != expected_crc {
        println!(
            "MFS_ERR crc32 mismatch (got {:08X}, expected {:08X})",
            actual_crc, expected_crc
        );
        return;
    }

    let final_flags = if mapp::is_wasm_binary(&data) || name.ends_with(".mapp") || name.ends_with(".wasm") {
        flags | fs::FLAG_BINARY
    } else {
        flags
    };

    match fs::write(name, &data, final_flags) {
        Ok(entry) => println!(
            "MFS_UPLOAD_OK {} {} {} {:08X}",
            entry.name, entry.size, entry.flags, entry.crc32
        ),
        Err(e) => println!("MFS_ERR {}", e),
    }
}

fn cmd_mapp(rest: &str) {
    let mut parts = rest.split_whitespace();
    let sub = parts.next().unwrap_or("");
    match sub {
        "run" => {
            let Some(name) = parts.next() else {
                println!("Usage: mapp run <file.mapp>");
                return;
            };
            match mapp::run_file_bg(name) {
                Ok(id) => println!(
                    "\x1b[32m[mapp]\x1b[0m Spawned sandboxed Wasm32 app '{}' as task #{}",
                    name, id
                ),
                Err(e) => println!("\x1b[31m[mapp] Error:\x1b[0m {}", e),
            }
        }
        "exec" => {
            let Some(name) = parts.next() else {
                println!("Usage: mapp exec <file.mapp>");
                return;
            };
            match mapp::run_file_fg(name) {
                Ok((code, ram)) => println!(
                    "\x1b[32m[mapp]\x1b[0m '{}' exited cleanly (code={}, sandbox={} B)",
                    name, code, ram
                ),
                Err(e) => println!("\x1b[31m[mapp] Trapped:\x1b[0m {}", e),
            }
        }
        "info" => {
            let Some(name) = parts.next() else {
                println!("Usage: mapp info <file.mapp>");
                return;
            };
            match fs::read(name) {
                Ok((_, data)) => match mapp::inspect(&data) {
                    Ok(i) => {
                        println!("\x1b[1;36m=== MolyApp (Wasm32) Info: {} ===\x1b[0m", name);
                        println!("  Binary Size : {} B", i.size_bytes);
                        println!("  Entrypoint  : {}", i.entry_export.as_deref().unwrap_or("(none)"));
                        println!("  Functions   : {} local, {} host imports", i.functions, i.imports);
                        println!("  Linear Mem  : {} page(s) ({} KiB logical)", i.mem_pages, i.mem_pages * 64);
                    }
                    Err(e) => println!("\x1b[31m[mapp] Error:\x1b[0m {}", e),
                },
                Err(e) => println!("\x1b[31m[mapp] Error:\x1b[0m {}", e),
            }
        }
        "stream" => {
            // Cross-architecture RAM stream loader (works even on RAM-only boards without Flash!)
            let name = parts.next().unwrap_or("app.mapp");
            let bg = matches!(parts.next(), Some("bg" | "1" | "true"));

            println!("MAPP_STREAM_READY");
            let mut data: Vec<u8> = Vec::new();
            let expected_crc: u32;

            loop {
                let line = match read_protocol_line() {
                    Ok(l) => l,
                    Err(e) => {
                        println!("MAPP_ERR {}", e);
                        return;
                    }
                };
                let t = line.trim();
                if t.is_empty() {
                    continue;
                }
                if t == "ABORT" {
                    println!("MAPP_ERR aborted");
                    return;
                }
                if let Some(hex_crc) = t.strip_prefix("EOF ") {
                    match u32::from_str_radix(hex_crc.trim(), 16) {
                        Ok(v) => {
                            expected_crc = v;
                            break;
                        }
                        Err(_) => {
                            println!("MAPP_ERR invalid EOF CRC32");
                            return;
                        }
                    }
                }
                if let Err(e) = fs::b64_decode_into(t, &mut data) {
                    println!("MAPP_ERR {}", e);
                    return;
                }
                if data.len() > fs::MAX_FILE_SIZE {
                    println!("MAPP_ERR binary exceeds 16256 B limit");
                    return;
                }
            }

            let actual_crc = fs::crc32(&data);
            if actual_crc != expected_crc {
                println!(
                    "MAPP_ERR crc32 mismatch (got {:08X}, expected {:08X})",
                    actual_crc, expected_crc
                );
                return;
            }

            if bg {
                match mapp::run_bytes_bg(name, data) {
                    Ok(id) => println!("MAPP_OK bg task #{}", id),
                    Err(e) => println!("MAPP_ERR {}", e),
                }
            } else {
                match mapp::run_bytes_fg(name, &data) {
                    Ok((code, ram)) => println!("MAPP_OK exit={} sandbox={}B", code, ram),
                    Err(e) => println!("MAPP_TRAP {}", e),
                }
            }
        }
        _ => println!("Usage: mapp run <file> | mapp exec <file> | mapp info <file> | mapp stream <name> [bg]"),
    }
}

fn cmd_fs_download(name: &str) {
    if name.is_empty() {
        println!("MFS_ERR usage: fs download <name>");
        return;
    }
    match fs::read(name) {
        Ok((entry, data)) => {
            println!(
                "MFS_DL_BEGIN {} {} {} {:08X}",
                entry.name, entry.size, entry.flags, entry.crc32
            );
            let encoded = fs::b64_encode(&data);
            for chunk in encoded.as_bytes().chunks(76) {
                if let Ok(s) = core::str::from_utf8(chunk) {
                    println!("{}", s);
                }
            }
            println!("MFS_DL_END");
        }
        Err(e) => println!("MFS_ERR {}", e),
    }
}

// --- Native Wireless (Wi-Fi STA / smoltcp TCP-UDP-HTTP / BLE 5.0 Scan) ---

fn parse_quoted_arg(s: &str) -> (&str, &str) {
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

pub(crate) fn print_wifi_status(st: &net::WifiStatus) {
    println!("\x1b[1;36m=== Wi-Fi Status ===\x1b[0m");
    println!("  Radio   : {}", if st.radio_on { "ON (STA)" } else { "OFF" });
    println!("  MAC     : {}", net::format_mac(st.mac));
    if st.connected {
        println!(
            "  Link    : CONNECTED to '{}' (ch {}, {} dBm, BSSID {})",
            st.ssid,
            st.channel,
            st.rssi,
            net::format_mac(st.bssid)
        );
    } else {
        println!("  Link    : DISCONNECTED");
    }
    match st.ip {
        Some(ip) => println!("  IPv4    : {}/{}", net::format_ip(ip), st.prefix_len),
        None => println!("  IPv4    : (none)"),
    }
    if let Some(gw) = st.gateway {
        println!("  Gateway : {}", net::format_ip(gw));
    }
    if let Some(dns) = st.dns {
        println!("  DNS     : {}", net::format_ip(dns));
    }
}

pub(crate) fn print_wifi_aps(aps: &[net::WifiApInfo]) {
    if aps.is_empty() {
        println!("[wifi] No 2.4 GHz access points found.");
        return;
    }
    println!(
        "\x1b[1;36m{:<3} {:<6} {:<10} {:<18} SSID\x1b[0m",
        "CH", "RSSI", "AUTH", "BSSID"
    );
    println!("-------------------------------------------------------------");
    for ap in aps {
        println!(
            "{:<3} {:<6} {:<10} {:<18} {}",
            ap.channel,
            ap.rssi,
            ap.auth,
            net::format_mac(ap.bssid),
            ap.ssid
        );
    }
    println!("[wifi] Found {} AP(s)", aps.len());
}

pub(crate) fn print_ble_devices(devs: &[net::BleDevice]) {
    if devs.is_empty() {
        println!("[ble] No BLE advertising devices found.");
        return;
    }
    println!(
        "\x1b[1;35m{:<6} {:<6} {:<18} NAME\x1b[0m",
        "RSSI", "TYPE", "ADDR"
    );
    println!("-----------------------------------------------------");
    for d in devs {
        let ty = if d.addr_type == 0 { "PUB" } else { "RND" };
        let name = if d.name.is_empty() { "(unnamed)" } else { &d.name };
        println!(
            "{:<6} {:<6} {:<18} {}",
            d.rssi,
            ty,
            net::format_mac(d.addr),
            name
        );
    }
    println!("[ble] Found {} device(s)", devs.len());
}

fn cmd_wifi(rest: &str) {
    let mut parts = rest.splitn(2, char::is_whitespace);
    let sub = parts.next().unwrap_or("");
    let arg = parts.next().unwrap_or("").trim();

    match sub {
        "" | "status" => {
            let st = net::wifi_status();
            print_wifi_status(&st);
        }
        "on" => match net::wifi_on() {
            Ok(mac) => println!(
                "\x1b[32m[wifi]\x1b[0m Radio ON (STA mode, MAC {})",
                net::format_mac(mac)
            ),
            Err(e) => println!("\x1b[31m[wifi] Error:\x1b[0m {}", e),
        },
        "off" => match net::wifi_off() {
            Ok(()) => println!("\x1b[33m[wifi]\x1b[0m Radio OFF"),
            Err(e) => println!("\x1b[31m[wifi] Error:\x1b[0m {}", e),
        },
        "scan" => {
            println!("[wifi] Scanning 2.4 GHz channels...");
            match net::wifi_scan() {
                Ok(aps) => print_wifi_aps(&aps),
                Err(e) => println!("\x1b[31m[wifi] Error:\x1b[0m {}", e),
            }
        }
        "connect" => {
            let (raw_ssid, tail) = parse_quoted_arg(arg);
            let (raw_pass, _) = parse_quoted_arg(tail);
            let (ssid_owned, pass_owned) = if raw_ssid.is_empty() {
                match kv::get("wifi_ssid") {
                    Some(s) if !s.is_empty() => {
                        let p = kv::get("wifi_pass").unwrap_or_default();
                        println!("[wifi] Loaded credentials from Flash KV ('{}')", s);
                        (s, p)
                    }
                    _ => {
                        println!(
                            "Usage: wifi connect [<ssid> [password]]  (omit args to use KV wifi_ssid/wifi_pass)"
                        );
                        return;
                    }
                }
            } else {
                (String::from(raw_ssid), String::from(raw_pass))
            };
            println!("[wifi] Connecting to '{}'...", ssid_owned);
            match net::wifi_connect(&ssid_owned, &pass_owned, 15_000) {
                Ok(st) => {
                    println!("\x1b[32m[wifi]\x1b[0m Connected!");
                    print_wifi_status(&st);
                }
                Err(e) => println!("\x1b[31m[wifi] Error:\x1b[0m {}", e),
            }
        }
        "save" => {
            let (ssid, tail) = parse_quoted_arg(arg);
            let (pass, _) = parse_quoted_arg(tail);
            if ssid.is_empty() {
                println!("Usage: wifi save <ssid> [password]");
                return;
            }
            match kv::set("wifi_ssid", ssid) {
                Ok(()) => {
                    let pass_res = if pass.is_empty() {
                        let _ = kv::del("wifi_pass");
                        Ok(())
                    } else {
                        kv::set("wifi_pass", pass)
                    };
                    match pass_res {
                        Ok(()) => println!(
                            "\x1b[32m[wifi]\x1b[0m Saved '{}' to Flash KV (reconnect anytime with `wifi connect`)",
                            ssid
                        ),
                        Err(e) => println!("\x1b[31m[wifi] KV Error:\x1b[0m {}", e),
                    }
                }
                Err(e) => println!("\x1b[31m[wifi] KV Error:\x1b[0m {}", e),
            }
        }
        "disconnect" => match net::wifi_disconnect() {
            Ok(()) => println!("\x1b[33m[wifi]\x1b[0m Disconnected"),
            Err(e) => println!("\x1b[31m[wifi] Error:\x1b[0m {}", e),
        },
        _ => {
            println!("Usage: wifi on|off|scan|connect [ssid [pass]]|save <ssid> [pass]|disconnect|status");
        }
    }
}

fn cmd_net(rest: &str) {
    let mut parts = rest.splitn(2, char::is_whitespace);
    let sub = parts.next().unwrap_or("");
    let arg = parts.next().unwrap_or("").trim();

    match sub {
        "udp" => {
            let mut it = arg.splitn(3, char::is_whitespace);
            let (Some(ip_s), Some(port_s), Some(msg)) = (it.next(), it.next(), it.next()) else {
                println!("Usage: net udp <ip> <port> <message>");
                return;
            };
            let Ok(port) = port_s.parse::<u16>() else {
                println!("\x1b[31m[net] Error:\x1b[0m invalid UDP port");
                return;
            };
            match net::udp_send(ip_s, port, msg.as_bytes()) {
                Ok(n) => println!(
                    "\x1b[32m[net]\x1b[0m Sent {} B UDP datagram -> {}:{}",
                    n, ip_s, port
                ),
                Err(e) => println!("\x1b[31m[net] Error:\x1b[0m {}", e),
            }
        }
        "http" => {
            let mut it = arg.splitn(2, char::is_whitespace);
            let method = it.next().unwrap_or("");
            let tail = it.next().unwrap_or("").trim();
            match method {
                "get" | "GET" => {
                    if tail.is_empty() {
                        println!("Usage: net http get <http://host[:port]/path>");
                        return;
                    }
                    match net::http_get(tail, 10_000) {
                        Ok(resp) => {
                            println!(
                                "\x1b[32m[http]\x1b[0m Status {} ({} B)",
                                resp.status,
                                resp.body.len()
                            );
                            if !resp.body.is_empty() {
                                println!("{}", resp.body);
                            }
                        }
                        Err(e) => println!("\x1b[31m[http] Error:\x1b[0m {}", e),
                    }
                }
                "post" | "POST" => {
                    let mut p = tail.splitn(2, char::is_whitespace);
                    let url = p.next().unwrap_or("");
                    let body = p.next().unwrap_or("");
                    if url.is_empty() {
                        println!("Usage: net http post <http://host[:port]/path> <body>");
                        return;
                    }
                    match net::http_post(url, body, 10_000) {
                        Ok(resp) => {
                            println!(
                                "\x1b[32m[http]\x1b[0m Status {} ({} B)",
                                resp.status,
                                resp.body.len()
                            );
                            if !resp.body.is_empty() {
                                println!("{}", resp.body);
                            }
                        }
                        Err(e) => println!("\x1b[31m[http] Error:\x1b[0m {}", e),
                    }
                }
                _ => println!("Usage: net http get <url> | net http post <url> <body>"),
            }
        }
        _ => {
            println!("Usage: net udp <ip> <port> <msg> | net http get <url> | net http post <url> <body>");
        }
    }
}

fn cmd_ble(rest: &str) {
    let mut parts = rest.split_whitespace();
    let sub = parts.next().unwrap_or("status");
    match sub {
        "status" => {
            let st = net::ble_adv_status();
            if st.active {
                println!(
                    "[ble] ADV ON  name='{}' interval={} ms mfg={} B MAC={}",
                    st.name,
                    st.interval_ms,
                    st.mfg_len,
                    net::format_mac(st.mac)
                );
            } else {
                println!("[ble] IDLE (MAC={})", net::format_mac(st.mac));
            }
        }
        "scan" => {
            let ms: u32 = match parts.next() {
                Some(s) => match s.parse() {
                    Ok(v) => v,
                    Err(_) => {
                        println!("Usage: ble scan [duration_ms]");
                        return;
                    }
                },
                None => 3000,
            };
            println!("[ble] Scanning BLE 2.4 GHz advertisements for {} ms...", ms.clamp(500, 15_000));
            match net::ble_scan(ms) {
                Ok(devs) => print_ble_devices(&devs),
                Err(e) => println!("\x1b[31m[ble] Error:\x1b[0m {}", e),
            }
        }
        "adv" => {
            let action = parts.next().unwrap_or("status");
            match action {
                "start" | "on" => {
                    let Some(name) = parts.next() else {
                        println!("Usage: ble adv start <name> [interval_ms=200] [mfg_hex]");
                        return;
                    };
                    let interval_ms: u16 = match parts.next() {
                        Some(s) => match s.parse() {
                            Ok(v) => v,
                            Err(_) => {
                                println!("\x1b[31m[ble] Error:\x1b[0m invalid interval_ms (20..10240)");
                                return;
                            }
                        },
                        None => 200,
                    };
                    let mfg_bytes = match parts.next() {
                        Some(hex_s) => match uart1::parse_hex_bytes(hex_s) {
                            Ok(b) => b,
                            Err(e) => {
                                println!("\x1b[31m[ble] Error:\x1b[0m {}", e);
                                return;
                            }
                        },
                        None => Vec::new(),
                    };
                    match net::ble_adv_start(name, interval_ms, &mfg_bytes) {
                        Ok(st) => println!(
                            "\x1b[32m[ble]\x1b[0m Beacon ON: '{}' @ {} ms (MAC {}, mfg {} B)",
                            st.name,
                            st.interval_ms,
                            net::format_mac(st.mac),
                            st.mfg_len
                        ),
                        Err(e) => println!("\x1b[31m[ble] Error:\x1b[0m {}", e),
                    }
                }
                "stop" | "off" => match net::ble_adv_stop() {
                    Ok(()) => println!("\x1b[33m[ble]\x1b[0m Beacon OFF (2.4 GHz radio released)"),
                    Err(e) => println!("\x1b[31m[ble] Error:\x1b[0m {}", e),
                },
                "status" => cmd_ble("status"),
                _ => println!("Usage: ble adv start <name> [interval_ms] [mfg_hex] | ble adv stop"),
            }
        }
        _ => println!("Usage: ble scan [ms] | ble adv start <name> [interval_ms] [mfg_hex] | ble adv stop | ble status"),
    }
}

fn cmd_power(rest: &str) {
    let mut parts = rest.split_whitespace();
    let sub = parts.next().unwrap_or("status");
    match sub {
        "" | "status" => match sys::power_status() {
            Some(st) => {
                println!("\x1b[1;36m=== Power Management (HAL v1) ===\x1b[0m");
                println!("  CPU Clock   : {} MHz", st.cpu_freq_mhz);
                println!("  Reset Cause : {} (0x{:02x})", st.reset_cause, st.reset_cause_code);
                println!(
                    "  Light Sleep : {} ({} cycles, {} ms total)",
                    if st.light_sleep_supported { "supported (clock-scaled WFI)" } else { "unsupported" },
                    st.light_sleep_count,
                    st.light_sleep_total_ms
                );
                println!(
                    "  Deep Sleep  : {}",
                    if st.deep_sleep_supported { "supported (RTC timer wakeup)" } else { "real-silicon only" }
                );
            }
            None => println!("\x1b[31m[power] Error:\x1b[0m Hardware power management unsupported on this board"),
        },
        "sleep" | "light" => {
            let Some(ms_s) = parts.next() else {
                println!("Usage: power sleep <duration_ms (10..3600000)>");
                return;
            };
            let Ok(ms) = ms_s.parse::<u32>() else {
                println!("\x1b[31m[power] Error:\x1b[0m invalid duration_ms");
                return;
            };
            println!("[power] Entering light sleep for {} ms (Ctrl+C to wake early)...", ms);
            match sys::light_sleep_ms(ms) {
                Ok(elapsed) => println!("\x1b[32m[power]\x1b[0m Woke from light sleep after {} ms", elapsed),
                Err(e) => println!("\x1b[31m[power] Error:\x1b[0m {}", e),
            }
        }
        "deep" => {
            let Some(ms_s) = parts.next() else {
                println!("Usage: power deep <duration_ms (100..86400000)>");
                return;
            };
            let Ok(ms) = ms_s.parse::<u32>() else {
                println!("\x1b[31m[power] Error:\x1b[0m invalid duration_ms");
                return;
            };
            println!("[power] Entering RTC deep sleep for {} ms (will reboot on wakeup)...", ms);
            if let Err(e) = sys::deep_sleep_ms(ms) {
                println!("\x1b[31m[power] Error:\x1b[0m {}", e);
            }
        }
        _ => println!("Usage: power [status] | power sleep <ms> | power deep <ms>"),
    }
}

fn cmd_time(rest: &str) {
    let mut parts = rest.split_whitespace();
    let sub = parts.next().unwrap_or("");
    match sub {
        "" | "status" => {
            println!("  Uptime : {} ms ({} us)", time::now_ms(), time::now_us());
            if time::is_synced() {
                println!("  Epoch  : {} s ({} ms, SNTP synced)", time::epoch_s(), time::epoch_ms());
            } else {
                println!("  Epoch  : (unsynced — run `time sync [server]` after Wi-Fi connect)");
            }
        }
        "sync" => {
            let server = parts.next().unwrap_or("pool.ntp.org");
            println!("[time] Syncing via SNTP ({})...", server);
            match net::ntp_sync(server, 6_000) {
                Ok(sec) => println!("\x1b[32m[time]\x1b[0m Synced! Unix epoch = {} s", sec),
                Err(e) => println!("\x1b[31m[time] Error:\x1b[0m {}", e),
            }
        }
        _ => println!("Usage: time [sync [ntp_server]]"),
    }
}

fn cmd_wdt(rest: &str) {
    let mut parts = rest.split_whitespace();
    let sub = parts.next().unwrap_or("status");
    match sub {
        "" | "status" => {
            let st = sys::wdt_status();
            if st.enabled {
                println!("[wdt] ON  timeout={} ms", st.timeout_ms);
            } else {
                println!("[wdt] OFF");
            }
        }
        "on" => {
            let Some(ms_s) = parts.next() else {
                println!("Usage: wdt on <timeout_ms (1000..60000)>");
                return;
            };
            let Ok(ms) = ms_s.parse::<u32>() else {
                println!("\x1b[31m[wdt] Error:\x1b[0m invalid timeout_ms");
                return;
            };
            match sys::wdt_on(ms) {
                Ok(st) => println!("\x1b[32m[wdt]\x1b[0m Armed hardware WDT ({} ms)", st.timeout_ms),
                Err(e) => println!("\x1b[31m[wdt] Error:\x1b[0m {}", e),
            }
        }
        "feed" => {
            sys::wdt_feed();
            println!("[wdt] Fed");
        }
        "off" => {
            sys::wdt_off();
            println!("\x1b[33m[wdt]\x1b[0m Disarmed");
        }
        _ => println!("Usage: wdt on <ms>|feed|off|status"),
    }
}

fn cmd_json(rest: &str) {
    let mut parts = rest.splitn(2, char::is_whitespace);
    let key = parts.next().unwrap_or("").trim();
    let doc = parts.next().unwrap_or("").trim();
    if key.is_empty() || doc.is_empty() {
        println!("Usage: json <dotted.key> <json_string>");
        return;
    }
    match json::get_path(doc, key) {
        Ok(Some(json::JsonVal::Str(s))) => println!("{}", s),
        Ok(Some(json::JsonVal::Int(n))) => println!("{}", n),
        Ok(Some(json::JsonVal::NumStr(s))) => println!("{}", s),
        Ok(Some(json::JsonVal::Bool(b))) => println!("{}", b),
        Ok(Some(json::JsonVal::Null)) => println!("null"),
        Ok(Some(_)) => println!("(container)"),
        Ok(None) => println!("(not found)"),
        Err(e) => println!("\x1b[31m[json] Error:\x1b[0m {}", e),
    }
}

fn cmd_mqtt(rest: &str) {
    let mut parts = rest.splitn(2, char::is_whitespace);
    let sub = parts.next().unwrap_or("status");
    let arg = parts.next().unwrap_or("").trim();

    match sub {
        "" | "status" => {
            let st = net::mqtt_status();
            if st.connected {
                println!(
                    "[mqtt] CONNECTED -> {}:{} (id='{}', inbox={} msg)",
                    st.broker, st.port, st.client_id, st.inbox_len
                );
            } else {
                println!("[mqtt] DISCONNECTED");
            }
        }
        "connect" => {
            let mut it = arg.split_whitespace();
            let Some(host) = it.next() else {
                println!("Usage: mqtt connect <host> [port=1883] [client_id] [user] [pass]");
                return;
            };
            let port: u16 = match it.next() {
                Some(p) => match p.parse() {
                    Ok(v) => v,
                    Err(_) => {
                        println!("\x1b[31m[mqtt] Error:\x1b[0m invalid port");
                        return;
                    }
                },
                None => 1883,
            };
            let client_id = it.next().unwrap_or("moly-esp32c3");
            let user = it.next();
            let pass = it.next();
            println!("[mqtt] Connecting to {}:{} as '{}'...", host, port, client_id);
            match net::mqtt_connect(host, port, client_id, user, pass, 10_000) {
                Ok(()) => println!("\x1b[32m[mqtt]\x1b[0m Connected!"),
                Err(e) => println!("\x1b[31m[mqtt] Error:\x1b[0m {}", e),
            }
        }
        "pub" | "publish" => {
            let mut it = arg.splitn(2, char::is_whitespace);
            let topic = it.next().unwrap_or("").trim();
            let payload = it.next().unwrap_or("");
            if topic.is_empty() {
                println!("Usage: mqtt pub <topic> <payload>");
                return;
            }
            match net::mqtt_publish(topic, payload.as_bytes(), false) {
                Ok(()) => println!("\x1b[32m[mqtt]\x1b[0m Published {} B -> {}", payload.len(), topic),
                Err(e) => println!("\x1b[31m[mqtt] Error:\x1b[0m {}", e),
            }
        }
        "sub" | "subscribe" => {
            if arg.is_empty() {
                println!("Usage: mqtt sub <topic>");
                return;
            }
            match net::mqtt_subscribe(arg) {
                Ok(()) => println!("\x1b[32m[mqtt]\x1b[0m Subscribed -> {}", arg),
                Err(e) => println!("\x1b[31m[mqtt] Error:\x1b[0m {}", e),
            }
        }
        "recv" => {
            let timeout_ms: u32 = arg.parse().unwrap_or(5_000);
            match net::mqtt_recv(timeout_ms) {
                Ok(Some((topic, payload))) => println!("[mqtt] {} => {}", topic, payload),
                Ok(None) => println!("[mqtt] (timeout, no message)"),
                Err(e) => println!("\x1b[31m[mqtt] Error:\x1b[0m {}", e),
            }
        }
        "close" | "disconnect" => match net::mqtt_close() {
            Ok(()) => println!("\x1b[33m[mqtt]\x1b[0m Disconnected"),
            Err(e) => println!("\x1b[31m[mqtt] Error:\x1b[0m {}", e),
        },
        _ => println!("Usage: mqtt connect|pub|sub|recv|status|close"),
    }
}
