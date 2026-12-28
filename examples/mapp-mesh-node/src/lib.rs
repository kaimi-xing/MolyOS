//! Cross-chip self-organizing `.mapp` example for Moly OS v1.3.0.
//!
//! Compile ONE binary (`wasm32-unknown-unknown`) and run it on ANY Moly OS board
//! (ESP32-C3, STM32 Nucleo-64, Raspberry Pi Pico 2, ARM Cortex-M3, RV32, RV64):
//! 1. Introspects `board::name`, `board::arch`, and `board::caps()` at runtime.
//! 2. Automatically chooses its cluster role: `GATEWAY` (if Wi-Fi capable) or `WORKER`.
//! 3. Exchanges an IPC heartbeat message on topic `"mesh"`.
//! 4. If hardware `UART1` is available, performs a peer ping-pong frame (`PING:MOLY\r\n`).

#![no_std]

use moly_sdk::{board, evt, ipc, println, uart1};

moly_sdk::app!(main);

fn main() -> i32 {
    let mut name_buf = [0u8; 48];
    let mut arch_buf = [0u8; 32];
    let bname = board::name(&mut name_buf);
    let barch = board::arch(&mut arch_buf);
    let caps = board::caps();

    let role = if board::has_cap(board::caps::WIFI) {
        "GATEWAY"
    } else {
        "WORKER"
    };

    println!("[mesh] board='{}' arch='{}' caps=0x{:04X} role={}", bname, barch, caps, role);
    evt::kv_str("mesh_node", "role", role);

    // Verify in-node blocking IPC channel round-trip
    let _ = ipc::send("mesh", role);
    let mut ipc_buf = [0u8; 32];
    let ipc_ok = match ipc::recv("mesh", &mut ipc_buf, 200) {
        Ok(Some(n)) => core::str::from_utf8(&ipc_buf[..n]).unwrap_or("") == role,
        _ => false,
    };
    println!("[mesh] ipc_roundtrip={}", if ipc_ok { "OK" } else { "FAIL" });

    // If board supports UART1, perform a direct inter-MCU peer ping-pong
    if board::has_cap(board::caps::UART1) {
        if uart1::on(115_200, None, None).is_ok() {
            let _ = uart1::send(b"PING:MOLY\r\n");
            let mut rx = [0u8; 64];
            match uart1::recv(&mut rx, 400) {
                Ok(n) if n > 0 => {
                    let s = core::str::from_utf8(&rx[..n]).unwrap_or("<bin>").trim();
                    println!("[mesh] uart1_peer='{}'", s);
                }
                _ => println!("[mesh] uart1_peer=(timeout)"),
            }
            uart1::off();
        }
    }

    if ipc_ok { 0 } else { 1 }
}
