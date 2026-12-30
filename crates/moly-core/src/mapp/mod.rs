//! `mapp` — Zero-Dependency Cross-Architecture Sandboxed Native Rust App Loader (Wasm32).
//!
//! Executes standard `no_std` Rust programs compiled to `wasm32-unknown-unknown`
//! identically across ESP32-C3 (RV32), QEMU virt (RV32), ARM Cortex-M3 (Thumb-2),
//! and SiFive Freedom U540 (RV64) with strict memory isolation, trap containment,
//! and 0-byte-leak cooperative task cancellation.

pub mod host;
pub mod parser;
pub mod vm;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::fs;
use crate::mapp::parser::{parse_module, WasmVal, WASM_MAGIC};
use crate::mapp::vm::WasmVm;
use crate::println;
use crate::task;
use crate::uart;

#[derive(Debug, Clone)]
pub struct MappInfo {
    pub size_bytes: usize,
    pub imports: usize,
    pub functions: usize,
    pub mem_pages: u32,
    pub entry_export: Option<String>,
}

/// Returns `true` if `bytes` begins with the WebAssembly binary magic header (`\0asm`).
#[inline]
pub fn is_wasm_binary(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && bytes[0..4] == WASM_MAGIC
}

/// Inspect a `.mapp` binary without executing it.
pub fn inspect(bytes: &[u8]) -> Result<MappInfo, &'static str> {
    let module = parse_module(bytes)?;
    let entry_export = pick_entry_name(&module).map(String::from);
    Ok(MappInfo {
        size_bytes: bytes.len(),
        imports: module.imports.len(),
        functions: module.codes.len(),
        mem_pages: module.mem_min_pages,
        entry_export,
    })
}

fn pick_entry_name(module: &parser::WasmModule) -> Option<&'static str> {
    for candidate in ["moly_main", "main", "_start"] {
        if module.find_export_func(candidate).is_some() {
            return Some(candidate);
        }
    }
    None
}

/// Execute a `.mapp` Wasm32 binary synchronously in foreground (`Ctrl+C` abortable).
/// Returns `(exit_code, sandbox_ram_bytes)`.
pub fn run_bytes_fg(name: &str, bytes: &[u8]) -> Result<(i32, usize), String> {
    let module = parse_module(bytes).map_err(|e| format!("parse '{}': {}", name, e))?;
    let entry = pick_entry_name(&module)
        .ok_or_else(|| format!("'{}' exports none of moly_main / main / _start", name))?;
    let mut vm = WasmVm::instantiate(&module)?;

    let tid = task::current_task_id() as u8;
    let t0 = crate::hal::now_us();
    crate::trace::record_mapp_start(tid, bytes.len());
    uart::set_foreground_busy(true);
    let res = vm.call_export(entry, &[], Some(uart::foreground_cancel_flag()));
    uart::set_foreground_busy(false);
    let elapsed_us = crate::hal::now_us().saturating_sub(t0).min(u32::MAX as u64) as u32;

    let ram = vm.mem.physical_bytes();
    let vals = match res {
        Ok(v) => v,
        Err(e) => {
            crate::trace::record_mapp_trap(tid, elapsed_us);
            return Err(e);
        }
    };
    let code = match vals.first().copied() {
        Some(WasmVal::I32(n)) => n,
        Some(WasmVal::I64(n)) => n as i32,
        _ => 0,
    };
    crate::trace::record_mapp_exit(tid, code, elapsed_us);
    Ok((code, ram))
}

/// Spawn a `.mapp` Wasm32 binary as an isolated, cooperative-cancelable concurrent OS task.
pub fn run_bytes_bg(name: &str, bytes: Vec<u8>) -> Result<usize, &'static str> {
    let module = parse_module(&bytes)?;
    let entry = pick_entry_name(&module)
        .ok_or("missing exported entry function (moly_main / main / _start)")?;
    let task_name = String::from(name);

    let stack_bytes = if crate::hal::info().sram_total_kb >= 256 {
        10_240
    } else {
        6_144
    };
    let bin_len = bytes.len();
    task::spawn_cancelable_fn(name, task::PRIO_NORMAL, stack_bytes, move || {
        let tid = task::current_task_id() as u8;
        let t0 = crate::hal::now_us();
        crate::trace::record_mapp_start(tid, bin_len);
        match WasmVm::instantiate(&module) {
            Ok(mut vm) => match vm.call_export(entry, &[], None) {
                Ok(vals) => {
                    let elapsed_us =
                        crate::hal::now_us().saturating_sub(t0).min(u32::MAX as u64) as u32;
                    let code = match vals.first().copied() {
                        Some(WasmVal::I32(n)) => n,
                        Some(WasmVal::I64(n)) => n as i32,
                        _ => 0,
                    };
                    crate::trace::record_mapp_exit(tid, code, elapsed_us);
                    println!(
                        "\r\x1b[32m[mapp '{}']\x1b[0m Exited (code={}, sandbox={} B)",
                        task_name,
                        code,
                        vm.mem.physical_bytes()
                    );
                }
                Err(err) => {
                    let elapsed_us =
                        crate::hal::now_us().saturating_sub(t0).min(u32::MAX as u64) as u32;
                    crate::trace::record_mapp_trap(tid, elapsed_us);
                    if !task::is_current_cancelled() {
                        println!("\r\x1b[31m[mapp '{}'] Trapped:\x1b[0m {}", task_name, err);
                    }
                }
            },
            Err(err) => {
                let elapsed_us =
                    crate::hal::now_us().saturating_sub(t0).min(u32::MAX as u64) as u32;
                crate::trace::record_mapp_trap(tid, elapsed_us);
                println!("\r\x1b[31m[mapp '{}'] Init error:\x1b[0m {}", task_name, err);
            }
        }
    })
}

/// Load a `.mapp` file from on-chip `MolyFS` and spawn it as a background task.
pub fn run_file_bg(name: &str) -> Result<usize, &'static str> {
    let (_entry, data) = fs::read(name)?;
    run_bytes_bg(name, data)
}

/// Load a `.mapp` file from on-chip `MolyFS` and run it synchronously in foreground.
pub fn run_file_fg(name: &str) -> Result<(i32, usize), String> {
    let (_entry, data) = fs::read(name).map_err(String::from)?;
    run_bytes_fg(name, &data)
}
