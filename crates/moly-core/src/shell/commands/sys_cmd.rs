//! System, scheduler, heap, clock, power, watchdog, JSON, and telemetry shell commands.

use alloc::string::String;
use alloc::vec::Vec;

use crate::app;
use crate::console;
use crate::evt;
use crate::fs;
use crate::hal;
use crate::json;
use crate::mm;
use crate::net;
use crate::shell::calc;
use crate::sys;
use crate::task::{self, TaskState};
use crate::time;
use crate::uart;
use crate::println;

pub(super) fn cmd_info() {
    let b = hal::info();
    let h = mm::stats();
    let s = task::stats();
    let f = fs::stats();
    let (rx_queued, rx_dropped) = uart::rx_stats();

    let abi = hal::abi_version();
    println!("\x1b[1;36m=== Moly OS System Information ===\x1b[0m");
    println!("  OS          : Moly OS v{} (by kaimi-xing)", env!("CARGO_PKG_VERSION"));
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
            "  MolyFS      : 0x{:06x} ({} files, {}/{} slots, {} B / {} KiB)",
            f.base,
            f.file_count,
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

pub(super) fn cmd_uptime() {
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

pub(super) fn cmd_mem(arg: &str) {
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

pub(super) fn cmd_ps() {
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
            TaskState::BlockedMutex(_) => "\x1b[35mWAIT_MTX \x1b[0m",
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

pub(super) fn cmd_apps() {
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

pub(super) fn cmd_run(rest: &str) {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.is_empty() {
        println!("Usage: run <file.moly | app> [args...]   (type 'ls' or 'apps')");
        return;
    }
    let name = tokens[0];
    let args = &tokens[1..];

    // 1. Prefer user program in MolyFS if present (or explicit .moly / .mapp filename)
    let fs_entry = fs::get_entry(name);
    if fs_entry.is_some() || name.ends_with(".moly") || name.ends_with(".mapp") || name.ends_with(".wasm") {
        let is_bin = fs_entry.as_ref().is_some_and(|e| e.is_binary())
            || name.ends_with(".mapp")
            || name.ends_with(".wasm");
        let launch: Result<usize, &'static str> = if is_bin {
            #[cfg(feature = "mapp")]
            {
                crate::mapp::run_file_bg(name)
            }
            #[cfg(not(feature = "mapp"))]
            {
                Err("binary .mapp execution requires `mapp` kernel feature")
            }
        } else {
            #[cfg(feature = "repl")]
            {
                crate::repl::run_file_bg(name)
            }
            #[cfg(not(feature = "repl"))]
            {
                Err("script .moly execution requires `repl` kernel feature")
            }
        };
        match launch {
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

pub(super) fn cmd_pause(rest: &str) {
    match rest.parse::<usize>() {
        Ok(id) => match task::pause(id) {
            Ok(()) => println!("\x1b[33m[task]\x1b[0m Paused task #{}", id),
            Err(e) => println!("\x1b[31m[task] Error:\x1b[0m {}", e),
        },
        Err(_) => println!("Usage: pause <task_id>"),
    }
}

pub(super) fn cmd_resume(rest: &str) {
    match rest.parse::<usize>() {
        Ok(id) => match task::resume(id) {
            Ok(()) => println!("\x1b[32m[task]\x1b[0m Resumed task #{}", id),
            Err(e) => println!("\x1b[31m[task] Error:\x1b[0m {}", e),
        },
        Err(_) => println!("Usage: resume <task_id>"),
    }
}

pub(super) fn cmd_kill(rest: &str) {
    match rest.parse::<usize>() {
        Ok(id) => match task::kill(id) {
            Ok(()) => println!("\x1b[32m[task]\x1b[0m Killed task #{} & reclaimed its stack", id),
            Err(e) => println!("\x1b[31m[task] Error:\x1b[0m {}", e),
        },
        Err(_) => println!("Usage: kill <task_id>"),
    }
}


pub(super) fn cmd_evt(rest: &str) {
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


pub(super) fn cmd_rand() {
    let r = sys::rand_u32();
    println!("[rng] 0x{:08X} ({})", r, r);
}

pub(super) fn cmd_color(arg: &str) {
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

pub(super) fn cmd_put(rest: &str) {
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

pub(super) fn cmd_calc(rest: &str) {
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


pub(super) fn cmd_power(rest: &str) {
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

pub(super) fn cmd_time(rest: &str) {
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

pub(super) fn cmd_wdt(rest: &str) {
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

pub(super) fn cmd_json(rest: &str) {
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

pub(super) fn cmd_ota(rest: &str) {
    let mut parts = rest.splitn(2, char::is_whitespace);
    let sub = parts.next().unwrap_or("status");
    let arg = parts.next().unwrap_or("").trim();

    match sub {
        "" | "status" => match hal::ota_status() {
            Some(st) => {
                println!("\x1b[1;36m=== Dual-Slot A/B Kernel OTA ===\x1b[0m");
                println!(
                    "  Active Slot   : ota_{} @ 0x{:06x} ({} KiB)",
                    st.active_slot,
                    st.active_offset,
                    st.slot_size / 1024
                );
                println!(
                    "  Inactive Slot : ota_{} @ 0x{:06x} ({})",
                    st.inactive_slot,
                    st.inactive_offset,
                    if st.inactive_valid {
                        "VALID image ready"
                    } else {
                        "empty / uninitialized"
                    }
                );
                println!("  OTA Seq/State : seq={} ({})", st.ota_seq, st.state);
            }
            None => println!("\x1b[33m[ota]\x1b[0m Dual-slot kernel OTA unsupported on this board"),
        },
        "clone" => {
            println!("[ota] Cloning active kernel image into inactive slot...");
            match hal::ota_clone_to_inactive() {
                Ok(bytes) => println!(
                    "\x1b[32m[ota]\x1b[0m Cloned & verified {} B into inactive slot (ready for `ota switch`)",
                    bytes
                ),
                Err(e) => println!("\x1b[31m[ota] Error:\x1b[0m {}", e),
            }
        }
        "fetch" => {
            if arg.is_empty() {
                println!("Usage: ota fetch <http(s)://host/moly-esp32c3-app.bin>");
                return;
            }
            match hal::ota_stage_from_url(arg) {
                Ok(bytes) => println!(
                    "\x1b[32m[ota]\x1b[0m Staged {} B into inactive slot & armed otadata — run `reboot` to activate!",
                    bytes
                ),
                Err(e) => println!("\x1b[31m[ota] Error:\x1b[0m {}", e),
            }
        }
        "switch" => match hal::ota_switch_slot() {
            Ok(slot) => println!(
                "\x1b[32m[ota]\x1b[0m Next boot switched to ota_{} — run `reboot` to activate!",
                slot
            ),
            Err(e) => println!("\x1b[31m[ota] Error:\x1b[0m {}", e),
        },
        "confirm" => match hal::ota_confirm() {
            Ok(slot) => println!("\x1b[32m[ota]\x1b[0m Confirmed active slot ota_{} as VALID", slot),
            Err(e) => println!("\x1b[31m[ota] Error:\x1b[0m {}", e),
        },
        "rollback" => match hal::ota_rollback() {
            Ok(slot) => println!(
                "\x1b[33m[ota]\x1b[0m Rolled back boot target to ota_{} — run `reboot`!",
                slot
            ),
            Err(e) => println!("\x1b[31m[ota] Error:\x1b[0m {}", e),
        },
        _ => println!("Usage: ota status | clone | fetch <http(s)://...> | switch | confirm | rollback"),
    }
}

pub(super) fn cmd_trace(rest: &str) {
    if !crate::trace::is_compiled() {
        println!(
            "\x1b[33m[trace]\x1b[0m MolyTrace disabled (0 B overhead; rebuild with `--features trace`)"
        );
        return;
    }
    let sub = rest.split_whitespace().next().unwrap_or("status");
    match sub {
        "start" => {
            crate::trace::start();
            println!("\x1b[32m[trace]\x1b[0m MolyTrace recording started (512-event ring)");
        }
        "stop" => {
            crate::trace::stop();
            let st = crate::trace::status();
            println!(
                "\x1b[33m[trace]\x1b[0m Stopped ({} events captured, {} dropped, max_jitter={} us)",
                st.count, st.dropped_events, st.max_jitter_us
            );
        }
        "clear" => {
            crate::trace::clear();
            println!("[trace] Buffer cleared");
        }
        "dump" => crate::trace::dump_chrome_json(),
        "" | "status" => {
            let st = crate::trace::status();
            println!("\x1b[1;36m=== MolyTrace Microsecond Profiler ===\x1b[0m");
            println!(
                "  State       : {}",
                if st.recording { "RECORDING" } else { "STOPPED" }
            );
            println!(
                "  Buffer      : {}/{} events (total {}, dropped {})",
                st.count, st.capacity, st.total_events, st.dropped_events
            );
            println!(
                "  1000 Hz Tick: {} samples | min={} us | max={} us | max_jitter={} us",
                st.tick_samples, st.min_tick_us, st.max_tick_us, st.max_jitter_us
            );
        }
        _ => println!("Usage: trace [start | stop | status | dump | clear]"),
    }
}

