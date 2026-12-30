//! `MolyLink v1` — Framed, CRC16-CCITT verified inter-MCU protocol over 3-wire `UART1`.
//!
//! Enables zero-dependency, endian-safe peer discovery, sensor telemetry fan-in, and
//! remote hardware RPC across heterogeneous CPU architectures (ESP32-C3 RV32, ARM
//! Cortex-M3/M4/M33, 64-bit SiFive RV64, STM32 Nucleo, Raspberry Pi Pico 2).
//!
//! Wire format:
//! ```text
//! [0xAA][0x55][ver:1][kind:1][seq:1][topic_len:1][payload_len:2 BE][topic...][payload...][crc16:2 BE]
//! ```

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::adc;
use crate::evt;
use crate::gpio;
use crate::hal::{self, BoardCaps, GpioMode, UartExtStatus};
use crate::kv;
use crate::logbuf;
use crate::mm;
use crate::println;
use crate::sync::{IrqSpinLock, TaskMutex};
use crate::task;
use crate::time;
use crate::uart1;

pub const SYNC0: u8 = 0xAA;
pub const SYNC1: u8 = 0x55;
pub const PROTO_VER: u8 = 1;
pub const MAX_TOPIC_LEN: usize = 32;
pub const MAX_PAYLOAD_LEN: usize = 200;

pub const KIND_PING: u8 = 0x01;
pub const KIND_PONG: u8 = 0x02;
pub const KIND_DATA: u8 = 0x03;
pub const KIND_TELEMETRY: u8 = 0x04;
pub const KIND_CMD: u8 = 0x05;
pub const KIND_RESP: u8 = 0x06;

#[derive(Debug, Clone)]
pub struct LinkFrame {
    pub kind: u8,
    pub seq: u8,
    pub topic: String,
    pub payload: String,
}

#[derive(Debug, Clone)]
pub struct LinkStatus {
    pub enabled: bool,
    pub serving: bool,
    pub auto_spool: bool,
    pub node_id: String,
    pub tx_frames: u32,
    pub rx_frames: u32,
    pub crc_errors: u32,
    pub inbox_len: usize,
}

struct LinkCounters {
    next_seq: u8,
    tx_frames: u32,
    rx_frames: u32,
    crc_errors: u32,
}

static COUNTERS: IrqSpinLock<LinkCounters> = IrqSpinLock::new(LinkCounters {
    next_seq: 1,
    tx_frames: 0,
    rx_frames: 0,
    crc_errors: 0,
});
static SERVE_TASK_ID: AtomicUsize = AtomicUsize::new(0);
static AUTO_SPOOL: AtomicBool = AtomicBool::new(false);

static RX_ACCUM: TaskMutex<Vec<u8>> = TaskMutex::new(Vec::new());
static INBOX: IrqSpinLock<VecDeque<LinkFrame>> = IrqSpinLock::new(VecDeque::new());

const MAX_INBOX: usize = 16;

/// Compute standard CRC16-CCITT (poly `0x1021`, init `0xFFFF`).
pub fn crc16_ccitt(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

/// Derive this board's concise `MolyLink` node identifier (overridable via `kv set node_id <name>`).
pub fn node_id() -> String {
    if let Some(id) = kv::get("node_id") {
        let t = id.trim();
        if !t.is_empty() && t.len() <= MAX_TOPIC_LEN {
            return String::from(t);
        }
    }
    let name = hal::info().board_name;
    if name.contains("ESP32-C3") {
        String::from("esp32c3")
    } else if name.contains("MPS2") || name.contains("Cortex-M3") {
        String::from("arm-cm3")
    } else if name.contains("SiFive") || name.contains("U540") {
        String::from("sifive-u")
    } else if name.contains("STM32") || name.contains("Nucleo") {
        String::from("stm32f4")
    } else if name.contains("RP2040") || name.contains("Pico WH") {
        String::from("pico-wh")
    } else if name.contains("nRF52840") {
        String::from("nrf52840")
    } else if name.contains("RP2350") || name.contains("Pico 2") {
        String::from("pico2")
    } else if name.contains("virt") {
        String::from("qemu-virt")
    } else {
        String::from("moly-node")
    }
}

pub fn set_auto_spool(enable: bool) {
    AUTO_SPOOL.store(enable, Ordering::Release);
}

pub fn on(baud: u32) -> Result<UartExtStatus, &'static str> {
    on_pins(baud, None, None)
}

pub fn on_pins(
    baud: u32,
    tx_pin: Option<u8>,
    rx_pin: Option<u8>,
) -> Result<UartExtStatus, &'static str> {
    RX_ACCUM.lock().clear();
    INBOX.lock().clear();
    uart1::on(baud, tx_pin, rx_pin)
}

pub fn off() {
    stop_serve();
    uart1::off();
    RX_ACCUM.lock().clear();
    INBOX.lock().clear();
}

pub fn status() -> LinkStatus {
    let st = uart1::status();
    let tid = SERVE_TASK_ID.load(Ordering::Acquire);
    let serving = tid != 0 && task::snapshot().iter().any(|t| t.id == tid);
    if !serving && tid != 0 {
        SERVE_TASK_ID.store(0, Ordering::Release);
    }
    let c = COUNTERS.lock();
    LinkStatus {
        enabled: st.enabled,
        serving,
        auto_spool: AUTO_SPOOL.load(Ordering::Acquire),
        node_id: node_id(),
        tx_frames: c.tx_frames,
        rx_frames: c.rx_frames,
        crc_errors: c.crc_errors,
        inbox_len: INBOX.lock().len(),
    }
}

pub fn encode_frame(
    kind: u8,
    seq: u8,
    topic: &str,
    payload: &str,
) -> Result<Vec<u8>, &'static str> {
    let tb = topic.as_bytes();
    let pb = payload.as_bytes();
    if tb.len() > MAX_TOPIC_LEN {
        return Err("MolyLink topic exceeds 32 bytes");
    }
    if pb.len() > MAX_PAYLOAD_LEN {
        return Err("MolyLink payload exceeds 200 bytes");
    }
    let total = 2 + 6 + tb.len() + pb.len() + 2;
    let mut out = Vec::with_capacity(total);
    out.push(SYNC0);
    out.push(SYNC1);
    out.push(PROTO_VER);
    out.push(kind);
    out.push(seq);
    out.push(tb.len() as u8);
    out.extend_from_slice(&(pb.len() as u16).to_be_bytes());
    out.extend_from_slice(tb);
    out.extend_from_slice(pb);
    let crc = crc16_ccitt(&out[2..]);
    out.extend_from_slice(&crc.to_be_bytes());
    Ok(out)
}

/// Try to decode one CRC16-verified `MolyLink` frame from `buf`, resyncing past any noise.
pub fn decode_one(buf: &mut Vec<u8>) -> Option<LinkFrame> {
    loop {
        if buf.len() < 2 {
            return None;
        }
        // Locate 0xAA 0x55 sync prefix
        let mut sync_idx = None;
        for i in 0..buf.len() - 1 {
            if buf[i] == SYNC0 && buf[i + 1] == SYNC1 {
                sync_idx = Some(i);
                break;
            }
        }
        let Some(pos) = sync_idx else {
            // Keep trailing 0xAA in case next chunk begins with 0x55
            if buf.last().copied() == Some(SYNC0) {
                buf.drain(..buf.len() - 1);
            } else {
                buf.clear();
            }
            return None;
        };
        if pos > 0 {
            buf.drain(..pos);
        }
        if buf.len() < 10 {
            return None;
        }
        let ver = buf[2];
        let kind = buf[3];
        let seq = buf[4];
        let tlen = buf[5] as usize;
        let plen = u16::from_be_bytes([buf[6], buf[7]]) as usize;
        if ver != PROTO_VER || tlen > MAX_TOPIC_LEN || plen > MAX_PAYLOAD_LEN {
            // False sync marker — advance past it and keep scanning
            buf.drain(..2);
            continue;
        }
        let frame_len = 8 + tlen + plen + 2;
        if buf.len() < frame_len {
            return None;
        }
        let expected_crc = u16::from_be_bytes([buf[frame_len - 2], buf[frame_len - 1]]);
        let actual_crc = crc16_ccitt(&buf[2..frame_len - 2]);
        if actual_crc != expected_crc {
            {
                let mut c = COUNTERS.lock();
                c.crc_errors = c.crc_errors.wrapping_add(1);
            }
            buf.drain(..2);
            continue;
        }
        let topic = String::from_utf8_lossy(&buf[8..8 + tlen]).into_owned();
        let payload = String::from_utf8_lossy(&buf[8 + tlen..8 + tlen + plen]).into_owned();
        buf.drain(..frame_len);
        {
            let mut c = COUNTERS.lock();
            c.rx_frames = c.rx_frames.wrapping_add(1);
        }
        crate::trace::record_link_rx(kind, plen, seq);
        return Some(LinkFrame {
            kind,
            seq,
            topic,
            payload,
        });
    }
}

pub fn send_frame(kind: u8, topic: &str, payload: &str) -> Result<u8, &'static str> {
    if !uart1::status().enabled {
        return Err("MolyLink UART1 is off (run 'link on' first)");
    }
    let seq = {
        let mut c = COUNTERS.lock();
        let s = c.next_seq;
        c.next_seq = c.next_seq.wrapping_add(1).max(1);
        s
    };
    let raw = encode_frame(kind, seq, topic, payload)?;
    uart1::send_bytes(&raw)?;
    {
        let mut c = COUNTERS.lock();
        c.tx_frames = c.tx_frames.wrapping_add(1);
    }
    crate::trace::record_link_tx(kind, payload.len(), seq);
    Ok(seq)
}

fn send_frame_with_seq(kind: u8, seq: u8, topic: &str, payload: &str) -> Result<(), &'static str> {
    let raw = encode_frame(kind, seq, topic, payload)?;
    uart1::send_bytes(&raw)?;
    {
        let mut c = COUNTERS.lock();
        c.tx_frames = c.tx_frames.wrapping_add(1);
    }
    crate::trace::record_link_tx(kind, payload.len(), seq);
    Ok(())
}

fn pump_uart1_into_accum() -> Option<LinkFrame> {
    // Hold RX_ACCUM across BOTH hardware ring drain and frame decoding so two
    // concurrent tasks can never extract adjacent chunks out of order.
    let mut acc = RX_ACCUM.lock();
    if uart1::status().enabled {
        let before = acc.len();
        let added = uart1::drain_to_vec(&mut acc);
        if added > 0 && acc.len() > 1024 {
            let keep = acc.len().saturating_sub(before).min(512);
            let drain_n = acc.len().saturating_sub(keep);
            acc.drain(..drain_n);
        }
    }
    decode_one(&mut acc)
}

/// Wait up to `timeout_ms` for the next incoming `MolyLink` frame (from inbox or UART1).
pub fn recv_frame(
    timeout_ms: u64,
    cancel: Option<&AtomicBool>,
) -> Result<Option<LinkFrame>, &'static str> {
    if !uart1::status().enabled {
        return Err("MolyLink UART1 is off (run 'link on' first)");
    }
    if let Some(f) = INBOX.lock().pop_front() {
        return Ok(Some(f));
    }

    let deadline = time::now_us().saturating_add(timeout_ms.saturating_mul(1_000));
    loop {
        if let Some(flag) = cancel {
            if flag.load(Ordering::Acquire) {
                return Err("interrupted (Ctrl+C)");
            }
        }
        if task::is_current_cancelled() {
            return Err("cancelled");
        }
        if let Some(f) = INBOX.lock().pop_front() {
            return Ok(Some(f));
        }
        if let Some(f) = pump_uart1_into_accum() {
            return Ok(Some(f));
        }
        if time::now_us() >= deadline {
            return Ok(None);
        }
        task::sleep_until_us(time::now_us().saturating_add(10_000).min(deadline));
    }
}

/// Extract the first queued inbox frame matching `(kind, seq)` without disturbing
/// unrelated telemetry/data frames (prevents INBOX livelock when `link serve` is active).
fn take_matching_inbox(kind: u8, seq: u8) -> Option<LinkFrame> {
    let mut q = INBOX.lock();
    let idx = q.iter().position(|f| f.kind == kind && f.seq == seq)?;
    q.remove(idx)
}

fn wait_for_reply(
    expected_kind: u8,
    expected_seq: u8,
    deadline: u64,
    cancel: Option<&AtomicBool>,
) -> Result<Option<LinkFrame>, &'static str> {
    if !uart1::status().enabled {
        return Err("MolyLink UART1 is off (run 'link on' first)");
    }
    loop {
        if let Some(flag) = cancel {
            if flag.load(Ordering::Acquire) {
                return Err("interrupted (Ctrl+C)");
            }
        }
        if task::is_current_cancelled() {
            return Err("cancelled");
        }
        if let Some(f) = take_matching_inbox(expected_kind, expected_seq) {
            return Ok(Some(f));
        }
        while let Some(f) = pump_uart1_into_accum() {
            if f.kind == expected_kind && f.seq == expected_seq {
                return Ok(Some(f));
            }
            if f.kind == KIND_PING || f.kind == KIND_CMD || f.kind == KIND_TELEMETRY {
                handle_served_frame(f);
            } else {
                push_inbox(f);
            }
        }
        if time::now_us() >= deadline {
            return Ok(None);
        }
        task::sleep_until_us(time::now_us().saturating_add(5_000).min(deadline));
    }
}

/// Ping a peer node (`target = "*"` for any single peer, or specific node id like `"arm-cm3"`).
pub fn ping(
    target: &str,
    timeout_ms: u64,
    cancel: Option<&AtomicBool>,
) -> Result<(LinkFrame, u64), &'static str> {
    let tgt = if target.trim().is_empty() {
        "*"
    } else {
        target.trim()
    };
    let t0 = time::now_us();
    let seq = send_frame(KIND_PING, tgt, &node_id())?;
    let deadline = t0.saturating_add(timeout_ms.max(200).saturating_mul(1_000));

    if let Some(f) = wait_for_reply(KIND_PONG, seq, deadline, cancel)? {
        let rtt_us = time::now_us().saturating_sub(t0);
        return Ok((f, rtt_us));
    }
    Err("MolyLink PING timeout (no PONG received)")
}

/// Send a remote RPC command to a peer node and wait for its CRC16-verified `RESP` frame.
pub fn send_cmd(
    target: &str,
    cmd_str: &str,
    timeout_ms: u64,
    cancel: Option<&AtomicBool>,
) -> Result<LinkFrame, &'static str> {
    let tgt = if target.trim().is_empty() {
        "*"
    } else {
        target.trim()
    };
    if cmd_str.trim().is_empty() {
        return Err("MolyLink command cannot be empty");
    }
    let seq = send_frame(KIND_CMD, tgt, cmd_str.trim())?;
    let deadline = time::now_us().saturating_add(timeout_ms.max(300).saturating_mul(1_000));

    if let Some(f) = wait_for_reply(KIND_RESP, seq, deadline, cancel)? {
        return Ok(f);
    }
    Err("MolyLink CMD timeout (no RESP received)")
}

pub fn send_data(topic: &str, payload: &str) -> Result<u8, &'static str> {
    send_frame(KIND_DATA, topic, payload)
}

pub fn send_telemetry(topic: &str, payload: &str) -> Result<u8, &'static str> {
    send_frame(KIND_TELEMETRY, topic, payload)
}

fn push_inbox(f: LinkFrame) {
    let mut q = INBOX.lock();
    if q.len() >= MAX_INBOX {
        q.pop_front();
    }
    q.push_back(f);
}

fn matches_target(target: &str, my_id: &str) -> bool {
    let t = target.trim();
    t.is_empty() || t == "*" || t.eq_ignore_ascii_case(my_id)
}

/// Execute a deterministic, safe remote RPC command received via `MolyLink` `CMD`.
fn execute_remote_cmd(cmd_str: &str) -> String {
    let mut parts = cmd_str.split_whitespace();
    let op = parts.next().unwrap_or("");
    match op {
        "ping" => format!("pong:{}", node_id()),
        "info" => {
            let b = hal::info();
            format!(
                "{}|{}|{}MHz|caps=0x{:04X}",
                b.board_name,
                b.arch_name,
                b.cpu_freq_mhz,
                hal::caps().0
            )
        }
        "uptime" => format!("{}ms", time::now_ms()),
        "mem" => {
            let s = mm::stats();
            format!("used={}B free={}B", s.used_bytes, s.free_bytes)
        }
        "adc" => match parts.next().and_then(|s| s.parse::<u8>().ok()) {
            Some(pin) => match adc::read_mv(pin) {
                Ok(mv) => format!("{}mV", mv),
                Err(e) => format!("ERR:{}", e),
            },
            None => String::from("ERR:usage adc <pin>"),
        },
        "kv" => match (parts.next(), parts.next()) {
            (Some("get"), Some(k)) => kv::get(k).unwrap_or_else(|| String::from("(none)")),
            _ => String::from("ERR:usage kv get <key>"),
        },
        "gpio" => {
            let sub = parts.next().unwrap_or("");
            let pin = match parts.next().and_then(|s| s.parse::<u8>().ok()) {
                Some(p) => p,
                None => return String::from("ERR:missing gpio pin"),
            };
            match sub {
                "mode" => {
                    let mode = match parts.next().unwrap_or("") {
                        "out" => GpioMode::Output,
                        "in" => GpioMode::Input,
                        "pu" => GpioMode::InputPullUp,
                        "pd" => GpioMode::InputPullDown,
                        _ => return String::from("ERR:mode out|in|pu|pd"),
                    };
                    match gpio::set_mode(pin, mode) {
                        Ok(()) => String::from("OK"),
                        Err(e) => format!("ERR:{}", e),
                    }
                }
                "set" => {
                    let high = matches!(parts.next(), Some("1" | "high" | "true"));
                    match gpio::write(pin, high) {
                        Ok(()) => format!("OK:{}", if high { 1 } else { 0 }),
                        Err(e) => format!("ERR:{}", e),
                    }
                }
                "get" => match gpio::read(pin) {
                    Ok(v) => format!("{}", if v { 1 } else { 0 }),
                    Err(e) => format!("ERR:{}", e),
                },
                "toggle" => match gpio::toggle(pin) {
                    Ok(v) => format!("OK:{}", if v { 1 } else { 0 }),
                    Err(e) => format!("ERR:{}", e),
                },
                _ => String::from("ERR:gpio mode|set|get|toggle"),
            }
        }
        _ => format!("ERR:unsupported remote cmd '{}'", op),
    }
}

fn handle_served_frame(f: LinkFrame) {
    let my_id = node_id();
    match f.kind {
        KIND_PING => {
            if matches_target(&f.topic, &my_id) {
                let b = hal::info();
                let body = format!(
                    "{}|{}|caps=0x{:04X}",
                    b.board_name,
                    b.arch_name,
                    hal::caps().0
                );
                let _ = send_frame_with_seq(KIND_PONG, f.seq, &my_id, &body);
            }
        }
        KIND_CMD => {
            if matches_target(&f.topic, &my_id) {
                let reply = execute_remote_cmd(&f.payload);
                let _ = send_frame_with_seq(KIND_RESP, f.seq, &my_id, &reply);
            }
        }
        KIND_TELEMETRY => {
            let q = evt::json_string(&f.payload);
            let line = evt::format_kv("molylink", &[("src", &evt::json_string(&f.topic)), ("data", &q)]);
            evt::emit_line(&line);
            if AUTO_SPOOL.load(Ordering::Acquire) && hal::caps().contains(BoardCaps::FLASH_FS) {
                let _ = logbuf::push("cluster.log", &line, logbuf::DEFAULT_MAX_BYTES);
            }
            push_inbox(f);
        }
        KIND_DATA => {
            println!("\r\x1b[36m[link data]\x1b[0m {} => {}", f.topic, f.payload);
            push_inbox(f);
        }
        _ => {
            push_inbox(f);
        }
    }
}

/// Spawn the background `molylink` responder task (answers PING/CMD, forwards TELEMETRY).
pub fn serve_bg() -> Result<usize, &'static str> {
    if !uart1::status().enabled {
        uart1::on(115_200, None, None)?;
    }
    let existing = SERVE_TASK_ID.load(Ordering::Acquire);
    if existing != 0 && task::snapshot().iter().any(|t| t.id == existing) {
        return Ok(existing);
    }
    let tid = task::spawn_cancelable_fn("molylink", task::PRIO_NORMAL, 6144, || {
        while !task::is_current_cancelled() {
            if let Some(f) = pump_uart1_into_accum() {
                handle_served_frame(f);
            } else {
                task::sleep_until_us(time::now_us().saturating_add(10_000));
            }
        }
    })?;
    SERVE_TASK_ID.store(tid, Ordering::Release);
    Ok(tid)
}

pub fn stop_serve() {
    let saved = hal::irq_save_disable();
    let tid = SERVE_TASK_ID.load(Ordering::Acquire);
    SERVE_TASK_ID.store(0, Ordering::Release);
    hal::irq_restore(saved);
    if tid != 0 {
        let _ = task::kill(tid);
    }
}
