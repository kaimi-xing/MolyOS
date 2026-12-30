//! Pure `no_std` Rust BLE 5.0 GATT Server implementing Nordic UART Service (NUS).
//!
//! Zero external BLE host stack (no NimBLE, no Bluedroid): directly speaks HCI ACL +
//! L2CAP (`CID 0x0004`) + ATT over Espressif's VHCI controller on Moly OS's scheduler.
//!
//! Compatible with **nRF Connect** (iOS/Android) and standard BLE UART apps:
//! - Service UUID : `6E400001-B5A3-F393-E0A9-E50E24DCCA9E` (Nordic UART Service)
//! - RX Char (Write / WriteNoRsp): `6E400002-B5A3-F393-E0A9-E50E24DCCA9E` (Handle `0x0008`)
//! - TX Char (Notify)            : `6E400003-B5A3-F393-E0A9-E50E24DCCA9E` (Handle `0x000A`, CCCD `0x000B`)
//!
//! Built-in wireless provisioning commands written to NUS RX:
//! - `wifi:<ssid>:<pass>` — Saves Wi-Fi credentials straight to Flash KV (`wifi_ssid`/`wifi_pass`)!
//! - `ping`               — Replies `PONG:MolyOS-<ver>\n` via TX Notify
//! - `info`               — Replies compact board/heap/KV summary via TX Notify
//! - Any other text       — Logs to console and replies `ACK:<len>B\n`

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};

use moly_core::hal::{self, BleGattStatus};
use moly_core::{kv, mm, println, task};

use crate::radio::{self, ble, RadioMode};
use crate::timer;

// Nordic UART Service 128-bit UUIDs in BLE little-endian wire order
const UUID_NUS_SVC: [u8; 16] = [
    0x9E, 0xCA, 0xDC, 0x24, 0x0E, 0xE5, 0xA9, 0xE0, 0x93, 0xF3, 0xA3, 0xB5, 0x01, 0x00, 0x40, 0x6E,
];
const UUID_NUS_RX: [u8; 16] = [
    0x9E, 0xCA, 0xDC, 0x24, 0x0E, 0xE5, 0xA9, 0xE0, 0x93, 0xF3, 0xA3, 0xB5, 0x02, 0x00, 0x40, 0x6E,
];
const UUID_NUS_TX: [u8; 16] = [
    0x9E, 0xCA, 0xDC, 0x24, 0x0E, 0xE5, 0xA9, 0xE0, 0x93, 0xF3, 0xA3, 0xB5, 0x03, 0x00, 0x40, 0x6E,
];

// Fixed ATT attribute handle layout
const H_GAP_SVC: u16 = 0x0001;
const H_GAP_NAME_DECL: u16 = 0x0002;
const H_GAP_NAME_VAL: u16 = 0x0003;
const H_GATT_SVC: u16 = 0x0004;
const H_NUS_SVC: u16 = 0x0006;
const H_NUS_RX_DECL: u16 = 0x0007;
const H_NUS_RX_VAL: u16 = 0x0008;
const H_NUS_TX_DECL: u16 = 0x0009;
const H_NUS_TX_VAL: u16 = 0x000A;
const H_NUS_TX_CCCD: u16 = 0x000B;

static GATT_RUNNING: AtomicBool = AtomicBool::new(false);
static GATT_CONN_HANDLE: AtomicU16 = AtomicU16::new(0xFFFF);
static GATT_NOTIFY_EN: AtomicBool = AtomicBool::new(false);
static GATT_TASK_ID: AtomicUsize = AtomicUsize::new(0);
static GATT_COUNTERS: moly_core::sync::IrqSpinLock<(u32, u32)> =
    moly_core::sync::IrqSpinLock::new((0, 0));

static GATT_NAME: moly_core::sync::IrqSpinLock<String> =
    moly_core::sync::IrqSpinLock::new(String::new());
static HCI_INBOX: moly_core::sync::IrqSpinLock<VecDeque<Vec<u8>>> =
    moly_core::sync::IrqSpinLock::new(VecDeque::new());

const MAX_HCI_INBOX: usize = 16;

/// Called from `ble::vhci_notify_recv` (ISR/BTDM callback context — zero blocking, zero Flash!).
pub fn on_hci_packet_from_vhci(pkt: &[u8]) {
    if !GATT_RUNNING.load(Ordering::Acquire) || pkt.is_empty() {
        return;
    }
    let relevant = match pkt[0] {
        0x02 => true, // HCI ACL Data (L2CAP / ATT)
        0x04 => {
            // Disconnection Complete (0x05) or LE Meta Connection Complete (0x3E / 0x01 or 0x0A)
            pkt.len() >= 4
                && (pkt[1] == 0x05 || (pkt[1] == 0x3E && (pkt[3] == 0x01 || pkt[3] == 0x0A)))
        }
        _ => false,
    };
    if !relevant {
        return;
    }
    let mut q = HCI_INBOX.lock();
    if q.len() < MAX_HCI_INBOX {
        q.push_back(Vec::from(pkt));
    }
    let _ = task::notify_event_from_irq();
}

fn send_att_pdu(conn_handle: u16, att: &[u8]) -> Result<(), &'static str> {
    let l2cap_len = att.len() as u16;
    let acl_len = (l2cap_len + 4) as u16;
    let mut pkt = Vec::with_capacity(1 + 4 + 4 + att.len());
    pkt.push(0x02); // HCI ACL indicator
    // Handle (12-bit) | PB=0b00 (First Non-Auto-Flushable) | BC=0b00
    let h_flags = conn_handle & 0x0FFF;
    pkt.extend_from_slice(&h_flags.to_le_bytes());
    pkt.extend_from_slice(&acl_len.to_le_bytes());
    pkt.extend_from_slice(&l2cap_len.to_le_bytes());
    pkt.extend_from_slice(&0x0004u16.to_le_bytes()); // L2CAP ATT CID
    pkt.extend_from_slice(att);
    ble::send_raw_hci_packet(&pkt)
}

fn send_att_error(conn: u16, req_op: u8, handle: u16, code: u8) {
    let [h_lo, h_hi] = handle.to_le_bytes();
    let _ = send_att_pdu(conn, &[0x01, req_op, h_lo, h_hi, code]);
}

fn send_nus_notify(text: &str) -> Result<usize, &'static str> {
    let conn = GATT_CONN_HANDLE.load(Ordering::Acquire);
    if conn == 0xFFFF {
        return Err("no BLE GATT client connected");
    }
    if !GATT_NOTIFY_EN.load(Ordering::Acquire) {
        return Err("BLE client has not enabled NUS TX notifications (CCCD)");
    }
    let bytes = text.as_bytes();
    let mut sent = 0usize;
    for chunk in bytes.chunks(20) {
        let mut att = Vec::with_capacity(3 + chunk.len());
        att.push(0x1B); // ATT Handle Value Notification
        att.extend_from_slice(&H_NUS_TX_VAL.to_le_bytes());
        att.extend_from_slice(chunk);
        send_att_pdu(conn, &att)?;
        sent += chunk.len();
        {
            let mut c = GATT_COUNTERS.lock();
            c.1 = c.1.wrapping_add(1);
        }
    }
    Ok(sent)
}

fn handle_nus_rx_payload(raw: &[u8]) {
    {
        let mut c = GATT_COUNTERS.lock();
        c.0 = c.0.wrapping_add(1);
    }
    let text = core::str::from_utf8(raw).unwrap_or("").trim();
    if text.is_empty() {
        return;
    }
    if let Some(rest) = text.strip_prefix("wifi:") {
        let ssid_preview = rest.splitn(2, ':').next().unwrap_or("").trim();
        println!("\r\x1b[35m[ble-gatt rx]\x1b[0m wifi:{}:<redacted>", ssid_preview);
    } else {
        println!("\r\x1b[35m[ble-gatt rx]\x1b[0m {}", text);
    }

    let reply = if let Some(rest) = text.strip_prefix("wifi:") {
        let mut it = rest.splitn(2, ':');
        let ssid = it.next().unwrap_or("").trim();
        let pass = it.next().unwrap_or("");
        if ssid.is_empty() || ssid.len() > 32 {
            String::from("ERR:BAD_SSID\n")
        } else {
            let r1 = kv::set("wifi_ssid", ssid);
            let r2 = if pass.is_empty() {
                let _ = kv::del("wifi_pass");
                Ok(())
            } else {
                kv::set("wifi_pass", pass)
            };
            match (r1, r2) {
                (Ok(()), Ok(())) => {
                    println!(
                        "\r\x1b[32m[ble-gatt]\x1b[0m Provisioned Wi-Fi '{}' to Flash KV!",
                        ssid
                    );
                    format!("OK:SAVED_WIFI:{}\n", ssid)
                }
                _ => String::from("ERR:KV_WRITE\n"),
            }
        }
    } else if text.eq_ignore_ascii_case("ping") {
        format!("PONG:MolyOS-{}\n", env!("CARGO_PKG_VERSION"))
    } else if text.eq_ignore_ascii_case("info") {
        let b = hal::info();
        let h = mm::stats();
        format!(
            "INFO:{}|{}MHz|free={}KiB|kv={}\n",
            b.board_name,
            b.cpu_freq_mhz,
            h.free_bytes / 1024,
            kv::list().len()
        )
    } else {
        format!("ACK:{}B\n", text.len())
    };

    if GATT_NOTIFY_EN.load(Ordering::Acquire) {
        let _ = send_nus_notify(&reply);
    }
}

fn handle_att_request(conn: u16, att: &[u8]) {
    if att.is_empty() {
        return;
    }
    let op = att[0];
    match op {
        // Exchange MTU Request (0x02) -> Reply 0x03 (MTU = 128)
        0x02 if att.len() >= 3 => {
            let _ = send_att_pdu(conn, &[0x03, 128, 0]);
        }
        // Find Information Request (0x04): [op, start_lo, start_hi, end_lo, end_hi]
        0x04 if att.len() >= 5 => {
            let start = u16::from_le_bytes([att[1], att[2]]);
            let end = u16::from_le_bytes([att[3], att[4]]);
            if start <= H_NUS_TX_CCCD && H_NUS_TX_CCCD <= end {
                let [h_lo, h_hi] = H_NUS_TX_CCCD.to_le_bytes();
                let _ = send_att_pdu(conn, &[0x05, 0x01, h_lo, h_hi, 0x02, 0x29]);
            } else {
                send_att_error(conn, op, start, 0x0A); // Attribute Not Found
            }
        }
        // Read By Group Type Request (0x10) — Primary Service Discovery (0x2800)
        0x10 if att.len() >= 7 => {
            let start = u16::from_le_bytes([att[1], att[2]]);
            let end = u16::from_le_bytes([att[3], att[4]]);
            let uuid16 = u16::from_le_bytes([att[5], att[6]]);
            if uuid16 != 0x2800 {
                send_att_error(conn, op, start, 0x0A);
                return;
            }
            if start <= H_GAP_SVC && end >= H_GAP_SVC {
                // Return 16-bit GAP (0x1800) and GATT (0x1801) services together (len=6 each)
                let mut rsp = Vec::with_capacity(14);
                rsp.push(0x11);
                rsp.push(6);
                rsp.extend_from_slice(&H_GAP_SVC.to_le_bytes());
                rsp.extend_from_slice(&H_GAP_NAME_VAL.to_le_bytes());
                rsp.extend_from_slice(&0x1800u16.to_le_bytes());
                if end >= H_GATT_SVC {
                    rsp.extend_from_slice(&H_GATT_SVC.to_le_bytes());
                    rsp.extend_from_slice(&H_GATT_SVC.to_le_bytes());
                    rsp.extend_from_slice(&0x1801u16.to_le_bytes());
                }
                let _ = send_att_pdu(conn, &rsp);
            } else if start <= H_NUS_SVC && end >= H_NUS_SVC {
                // Return 128-bit Nordic UART Service (len=20)
                let mut rsp = Vec::with_capacity(22);
                rsp.push(0x11);
                rsp.push(20);
                rsp.extend_from_slice(&H_NUS_SVC.to_le_bytes());
                rsp.extend_from_slice(&H_NUS_TX_CCCD.to_le_bytes());
                rsp.extend_from_slice(&UUID_NUS_SVC);
                let _ = send_att_pdu(conn, &rsp);
            } else {
                send_att_error(conn, op, start, 0x0A);
            }
        }
        // Read By Type Request (0x08) — Characteristic Discovery (0x2803) or Device Name (0x2A00)
        0x08 if att.len() >= 7 => {
            let start = u16::from_le_bytes([att[1], att[2]]);
            let end = u16::from_le_bytes([att[3], att[4]]);
            let uuid16 = u16::from_le_bytes([att[5], att[6]]);
            if uuid16 == 0x2803 {
                if start <= H_GAP_NAME_DECL && end >= H_GAP_NAME_DECL {
                    let mut rsp = Vec::with_capacity(9);
                    rsp.push(0x09);
                    rsp.push(7); // 2B decl_h + 1B props + 2B val_h + 2B uuid16
                    rsp.extend_from_slice(&H_GAP_NAME_DECL.to_le_bytes());
                    rsp.push(0x02); // Read
                    rsp.extend_from_slice(&H_GAP_NAME_VAL.to_le_bytes());
                    rsp.extend_from_slice(&0x2A00u16.to_le_bytes());
                    let _ = send_att_pdu(conn, &rsp);
                } else if start <= H_NUS_RX_DECL && end >= H_NUS_RX_DECL {
                    let mut rsp = Vec::with_capacity(23);
                    rsp.push(0x09);
                    rsp.push(21); // 2B decl_h + 1B props + 2B val_h + 16B uuid128
                    rsp.extend_from_slice(&H_NUS_RX_DECL.to_le_bytes());
                    rsp.push(0x0C); // Write (0x08) | Write Without Response (0x04)
                    rsp.extend_from_slice(&H_NUS_RX_VAL.to_le_bytes());
                    rsp.extend_from_slice(&UUID_NUS_RX);
                    let _ = send_att_pdu(conn, &rsp);
                } else if start <= H_NUS_TX_DECL && end >= H_NUS_TX_DECL {
                    let mut rsp = Vec::with_capacity(23);
                    rsp.push(0x09);
                    rsp.push(21);
                    rsp.extend_from_slice(&H_NUS_TX_DECL.to_le_bytes());
                    rsp.push(0x10); // Notify
                    rsp.extend_from_slice(&H_NUS_TX_VAL.to_le_bytes());
                    rsp.extend_from_slice(&UUID_NUS_TX);
                    let _ = send_att_pdu(conn, &rsp);
                } else {
                    send_att_error(conn, op, start, 0x0A);
                }
            } else if uuid16 == 0x2A00 && start <= H_GAP_NAME_VAL && end >= H_GAP_NAME_VAL {
                let name = GATT_NAME.lock().clone();
                let nb = name.as_bytes();
                let mut rsp = Vec::with_capacity(4 + nb.len());
                rsp.push(0x09);
                rsp.push((2 + nb.len()) as u8);
                rsp.extend_from_slice(&H_GAP_NAME_VAL.to_le_bytes());
                rsp.extend_from_slice(nb);
                let _ = send_att_pdu(conn, &rsp);
            } else {
                send_att_error(conn, op, start, 0x0A);
            }
        }
        // Read Request (0x0A)
        0x0A if att.len() >= 3 => {
            let h = u16::from_le_bytes([att[1], att[2]]);
            if h == H_GAP_NAME_VAL {
                let name = GATT_NAME.lock().clone();
                let mut rsp = Vec::with_capacity(1 + name.len());
                rsp.push(0x0B);
                rsp.extend_from_slice(name.as_bytes());
                let _ = send_att_pdu(conn, &rsp);
            } else if h == H_NUS_TX_CCCD {
                let v = if GATT_NOTIFY_EN.load(Ordering::Acquire) { 1u8 } else { 0u8 };
                let _ = send_att_pdu(conn, &[0x0B, v, 0x00]);
            } else {
                send_att_error(conn, op, h, 0x02); // Read Not Permitted
            }
        }
        // Write Request (0x12) or Write Command (0x52)
        0x12 | 0x52 if att.len() >= 3 => {
            let h = u16::from_le_bytes([att[1], att[2]]);
            let val = &att[3..];
            if h == H_NUS_TX_CCCD && val.len() >= 2 {
                let en = (u16::from_le_bytes([val[0], val[1]]) & 0x0001) != 0;
                GATT_NOTIFY_EN.store(en, Ordering::Release);
                if op == 0x12 {
                    let _ = send_att_pdu(conn, &[0x13]); // Write Response
                }
                if en {
                    let _ = send_nus_notify(&format!(
                        "MolyOS v{} BLE NUS ready (send wifi:<ssid>:<pass> | ping | info)\n",
                        env!("CARGO_PKG_VERSION")
                    ));
                }
            } else if h == H_NUS_RX_VAL {
                if op == 0x12 {
                    let _ = send_att_pdu(conn, &[0x13]);
                }
                handle_nus_rx_payload(val);
            } else if op == 0x12 {
                send_att_error(conn, op, h, 0x03); // Write Not Permitted
            }
        }
        _ => {
            send_att_error(conn, op, 0x0000, 0x06); // Request Not Supported
        }
    }
}

fn start_connectable_nus_adv(name: &str) -> Result<(), &'static str> {
    // 100 ms interval (0x00A0 units of 0.625 ms), ADV_IND connectable undirected
    let params = [
        0x01, 0x06, 0x20, 0x0F, 0xA0, 0x00, 0xA0, 0x00, 0x00, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0x07,
        0x00,
    ];
    ble::send_hci_cmd(&params)?;

    // ADV Data: Flags + Complete Local Name
    let mut ad = [0u8; 31];
    ad[0] = 0x02;
    ad[1] = 0x01;
    ad[2] = 0x06;
    let nb = name.as_bytes();
    let take = nb.len().min(26);
    ad[3] = (1 + take) as u8;
    ad[4] = 0x09;
    ad[5..5 + take].copy_from_slice(&nb[..take]);
    let mut data_cmd = [0u8; 36];
    data_cmd[0] = 0x01;
    data_cmd[1] = 0x08;
    data_cmd[2] = 0x20;
    data_cmd[3] = 0x20;
    data_cmd[4] = (5 + take) as u8;
    data_cmd[5..36].copy_from_slice(&ad);
    ble::send_hci_cmd(&data_cmd)?;

    // Scan Response Data: Complete 128-bit Nordic UART Service UUID (`0x07`)
    let mut rsp_ad = [0u8; 31];
    rsp_ad[0] = 17;
    rsp_ad[1] = 0x07;
    rsp_ad[2..18].copy_from_slice(&UUID_NUS_SVC);
    let mut rsp_cmd = [0u8; 36];
    rsp_cmd[0] = 0x01;
    rsp_cmd[1] = 0x09;
    rsp_cmd[2] = 0x20;
    rsp_cmd[3] = 0x20;
    rsp_cmd[4] = 18;
    rsp_cmd[5..36].copy_from_slice(&rsp_ad);
    ble::send_hci_cmd(&rsp_cmd)?;

    // Enable Advertising
    ble::send_hci_cmd(&[0x01, 0x0A, 0x20, 0x01, 0x01])
}

fn process_hci_packet(pkt: &[u8]) {
    if pkt.is_empty() {
        return;
    }
    match pkt[0] {
        // HCI Event
        0x04 if pkt.len() >= 4 => {
            if pkt[1] == 0x3E && (pkt[3] == 0x01 || pkt[3] == 0x0A) && pkt.len() >= 7 {
                // LE Connection Complete / LE Enhanced Connection Complete
                let status = pkt[4];
                if status == 0 {
                    let handle = u16::from_le_bytes([pkt[5], pkt[6]]) & 0x0FFF;
                    GATT_CONN_HANDLE.store(handle, Ordering::Release);
                    GATT_NOTIFY_EN.store(false, Ordering::Release);
                    println!("\r\x1b[32m[ble-gatt]\x1b[0m Client connected (handle=0x{:04X})", handle);
                }
            } else if pkt[1] == 0x05 && pkt.len() >= 6 {
                // Disconnection Complete
                let handle = u16::from_le_bytes([pkt[4], pkt[5]]) & 0x0FFF;
                GATT_CONN_HANDLE.store(0xFFFF, Ordering::Release);
                GATT_NOTIFY_EN.store(false, Ordering::Release);
                println!("\r\x1b[33m[ble-gatt]\x1b[0m Client disconnected (handle=0x{:04X}), re-advertising...", handle);
                if GATT_RUNNING.load(Ordering::Acquire) {
                    let name = GATT_NAME.lock().clone();
                    let _ = start_connectable_nus_adv(&name);
                }
            }
        }
        // HCI ACL Data: [0x02, h_lo, h_hi, acl_len_lo, acl_len_hi, l2_len_lo, l2_len_hi, cid_lo, cid_hi, att...]
        0x02 if pkt.len() >= 9 => {
            let conn = u16::from_le_bytes([pkt[1], pkt[2]]) & 0x0FFF;
            let l2_len = u16::from_le_bytes([pkt[5], pkt[6]]) as usize;
            let cid = u16::from_le_bytes([pkt[7], pkt[8]]);
            if cid == 0x0004 && pkt.len() >= 9 + l2_len {
                handle_att_request(conn, &pkt[9..9 + l2_len]);
            }
        }
        _ => {}
    }
}

pub fn ble_gatt_start(name: &str) -> Result<BleGattStatus, &'static str> {
    if radio::is_qemu_env() {
        return Err("2.4 GHz BLE radio PHY not emulated in QEMU (run on real ESP32-C3 hardware)");
    }
    if radio::mode() == RadioMode::Wifi {
        return Err("Wi-Fi is active; run 'wifi off' before BLE GATT (shared 2.4 GHz radio)");
    }
    let clean = name.trim();
    let final_name = if clean.is_empty() { "MolyOS-BLE" } else { clean };

    ble::ensure_btdm_up()?;
    *GATT_NAME.lock() = String::from(final_name);
    GATT_CONN_HANDLE.store(0xFFFF, Ordering::Release);
    GATT_NOTIFY_EN.store(false, Ordering::Release);
    HCI_INBOX.lock().clear();
    GATT_RUNNING.store(true, Ordering::Release);

    if let Err(e) = start_connectable_nus_adv(final_name) {
        GATT_RUNNING.store(false, Ordering::Release);
        ble::teardown_btdm();
        return Err(e);
    }

    let existing = GATT_TASK_ID.load(Ordering::Acquire);
    if existing == 0 || !task::snapshot().iter().any(|t| t.id == existing) {
        let tid = task::spawn_cancelable_fn("ble_gatt", task::PRIO_NORMAL, 6144, || {
            while GATT_RUNNING.load(Ordering::Acquire) && !task::is_current_cancelled() {
                let pkt = HCI_INBOX.lock().pop_front();
                if let Some(p) = pkt {
                    process_hci_packet(&p);
                } else {
                    let wake = timer::now_us().saturating_add(50_000);
                    let _ = task::wait_event_until(wake, || !HCI_INBOX.lock().is_empty());
                }
            }
        })?;
        GATT_TASK_ID.store(tid, Ordering::Release);
    }

    Ok(ble_gatt_status())
}

pub fn ble_gatt_stop() -> Result<(), &'static str> {
    GATT_RUNNING.store(false, Ordering::Release);
    GATT_CONN_HANDLE.store(0xFFFF, Ordering::Release);
    GATT_NOTIFY_EN.store(false, Ordering::Release);
    let saved = moly_arch_riscv32::irq_save_disable();
    let tid = GATT_TASK_ID.load(Ordering::Acquire);
    GATT_TASK_ID.store(0, Ordering::Release);
    moly_arch_riscv32::irq_restore(saved);
    if tid != 0 {
        let _ = task::kill(tid);
    }
    HCI_INBOX.lock().clear();
    let _ = ble::ble_adv_stop();
    Ok(())
}

pub fn ble_gatt_send(data: &[u8]) -> Result<usize, &'static str> {
    if !GATT_RUNNING.load(Ordering::Acquire) {
        return Err("BLE GATT server is not running (run 'ble gatt on' first)");
    }
    let s = core::str::from_utf8(data).map_err(|_| "BLE GATT send requires UTF-8 text")?;
    send_nus_notify(s)
}

pub fn ble_gatt_status() -> BleGattStatus {
    let (rx_count, tx_count) = *GATT_COUNTERS.lock();
    BleGattStatus {
        running: GATT_RUNNING.load(Ordering::Acquire),
        connected: GATT_CONN_HANDLE.load(Ordering::Acquire) != 0xFFFF,
        notify_enabled: GATT_NOTIFY_EN.load(Ordering::Acquire),
        name: GATT_NAME.lock().clone(),
        mac: radio::read_mac(2),
        rx_count,
        tx_count,
    }
}
