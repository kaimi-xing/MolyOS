//! `moly-core` — Zero-dependency preemptive IoT OS kernel for Moly OS v1.6.3.
//!
//! Completely decoupled from specific chips or CPU ISAs:
//! - Hardware BSPs register a `hal::BoardOps` table and call `moly_core::start()`.
//! - Native Rust apps (`moly-app`) and on-chip `MolyFS` user scripts share the exact
//!   same API surface: `gpio`, `uart1`, `pwm`, `i2c`, `adc`, `ipc`, `kv`, `fs`, `sys`, `time`, `task`.

#![no_std]

extern crate alloc;

pub mod adc;
pub mod app;
pub mod console;
pub mod evt;
pub mod fs;
pub mod gpio;
pub mod hal;
pub mod i2c;
pub mod ipc;
pub mod json;
pub mod kv;
pub mod link;
pub mod logbuf;
#[cfg(feature = "mapp")]
pub mod mapp;
pub mod mm;
pub mod net;
pub mod pwm;
#[cfg(feature = "repl")]
pub mod repl;
#[cfg(feature = "shell")]
pub mod shell;
pub mod spi;
pub mod sync;
pub mod sys;
pub mod task;
pub mod time;
pub mod trace;
pub mod uart;
pub mod uart1;

/// Idle task: lowest priority (`PRIO_IDLE = 0`), reaps terminated stacks and sleeps via `wfi`.
fn idle_task_entry(_arg: usize) {
    loop {
        task::reap_terminated();
        hal::wait_for_event();
    }
}

fn print_banner(kv_loaded: usize, fs_stats: fs::FsStats, autorun_count: usize) {
    let b = hal::info();
    let h = mm::stats();
    let (kv_base, kv_size) = hal::flash_kv_region();

    print!("\x1b[1;36m");
    println!(r#"  __  __       _          ___  ____  "#);
    println!(r#" |  \/  | ___ | |_   _   / _ \/ ___| "#);
    println!(r#" | |\/| |/ _ \| | | | | | | | \___ \ "#);
    println!(r#" | |  | | (_) | | |_| | | |_| |___) |"#);
    println!(r#" |_|  |_|\___/|_|\__, |  \___/|____/ "#);
    println!(r#"                 |___/               "#);
    print!("\x1b[0m");
    println!(
        "\x1b[1mMoly OS v{}\x1b[0m — Preemptive IoT Kernel on \x1b[33m{}\x1b[0m ({})",
        env!("CARGO_PKG_VERSION"),
        b.board_name,
        b.arch_name
    );
    let caps_str = hal::caps().format_summary();
    if b.gpio_count > 0 {
        println!(
            "\x1b[32m[hw]   \x1b[0m CPU {} MHz | SRAM {} KiB | GPIO 0..{} | {}",
            b.cpu_freq_mhz,
            b.sram_total_kb,
            b.gpio_count - 1,
            caps_str,
        );
    } else {
        println!(
            "\x1b[32m[hw]   \x1b[0m CPU {} MHz | SRAM {} KiB | {}",
            b.cpu_freq_mhz,
            b.sram_total_kb,
            caps_str,
        );
    }
    if kv_size > 0 {
        println!(
            "\x1b[32m[mm]   \x1b[0m Kernel heap: {} KiB @ 0x{:08x} | Flash KV: {} keys @ 0x{:04x} ({} KiB)",
            h.total_bytes / 1024,
            h.start,
            kv_loaded,
            kv_base,
            kv_size / 1024
        );
    } else {
        println!(
            "\x1b[32m[mm]   \x1b[0m Kernel heap: {} KiB @ 0x{:08x} | Flash KV: none (RAM-only board)",
            h.total_bytes / 1024,
            h.start,
        );
    }
    if fs_stats.max_slots > 0 {
        println!(
            "\x1b[32m[fs]   \x1b[0m MolyFS: {} file(s) ({}/{} slots) @ 0x{:06x} ({} KiB) | Autorun: {} task(s)",
            fs_stats.file_count,
            fs_stats.used_slots,
            fs_stats.max_slots,
            fs_stats.base,
            fs_stats.total_bytes / 1024,
            autorun_count
        );
    } else {
        println!("\x1b[32m[fs]   \x1b[0m MolyFS: disabled (no Flash FS partition on this board)");
    }
    println!(
        "\x1b[32m[sched]\x1b[0m Preemptive priority + RR ({} Hz) | Blocking IPC channels online",
        b.tick_hz
    );
    #[cfg(feature = "shell")]
    println!(
        "Type \x1b[36mhelp\x1b[0m, \x1b[36mls\x1b[0m (MolyFS), \x1b[35mrepl\x1b[0m (Rust-Lite), or \x1b[36mps\x1b[0m.\n"
    );
    #[cfg(not(feature = "shell"))]
    println!("Headless microkernel build (interactive shell disabled).\n");
}

/// Boot the Moly OS kernel core, mount Flash KV & MolyFS, launch autorun user files,
/// and enter preemptive multitasking. Never returns.
pub fn start(init_apps: fn()) -> ! {
    // 1. Initialize global dynamic kernel heap (`alloc`)
    mm::init();

    // 2. Load persisted Flash Key-Value store (NVS partition) & mount MolyFS
    let kv_loaded = kv::init();
    let fs_stats = fs::init();

    // 3. Initialize scheduler structures
    task::init();

    // 4. Spawn protected kernel tasks: idle (prio 0) and optional interactive Shell (prio 3)
    task::spawn_protected("idle", task::PRIO_IDLE, 2048, idle_task_entry, 0)
        .expect("failed to spawn idle task");
    #[cfg(feature = "shell")]
    task::spawn_protected("shell", task::PRIO_HIGH, 12288, shell::shell_task_entry, 0)
        .expect("failed to spawn shell task");

    // 5. Register core diagnostic apps (pure OS — no hardcoded pin blinkers)
    init_apps();

    // 6. Auto-start all user programs in MolyFS marked AUTORUN (.moly scripts & .mapp Wasm32 apps)
    let mut autorun_count = 0usize;
    for entry in fs::list() {
        if entry.is_autorun() {
            let launch: Result<usize, &'static str> = if entry.is_binary() {
                #[cfg(feature = "mapp")]
                {
                    mapp::run_file_bg(&entry.name)
                }
                #[cfg(not(feature = "mapp"))]
                {
                    Err("binary .mapp requires `mapp` kernel feature")
                }
            } else {
                #[cfg(feature = "repl")]
                {
                    repl::run_file_bg(&entry.name)
                }
                #[cfg(not(feature = "repl"))]
                {
                    Err("script .moly requires `repl` kernel feature")
                }
            };
            match launch {
                Ok(_) => autorun_count += 1,
                Err(e) => println!("[fs] autorun '{}' failed: {}", entry.name, e),
            }
        }
    }

    // 7. Print boot banner and launch the first task (enables interrupts via mret!)
    print_banner(kv_loaded, fs_stats, autorun_count);
    task::start_scheduler()
}
