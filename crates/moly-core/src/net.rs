//! Platform-independent Wireless & Network subsystem (`wifi`, `net`, `ble`).
//!
//! All chip-specific RF PHY / 802.11 / BTDM / TCP-IP drivers reside inside the target
//! board crate (`boards/<mcu>/src/radio/`); `moly-core` interacts solely through `hal::BoardOps`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

pub use crate::hal::{
    BleAdvStatus, BleDevice, BleGattStatus, HttpResponse, MqttStatus, WifiApInfo, WifiStatus,
};
use crate::{fs, hal, kv, task, uart};

pub fn format_mac(m: [u8; 6]) -> String {
    format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        m[0], m[1], m[2], m[3], m[4], m[5]
    )
}

pub fn format_ip(ip: [u8; 4]) -> String {
    format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3])
}

pub fn parse_ipv4(s: &str) -> Result<[u8; 4], &'static str> {
    let mut parts = s.trim().split('.');
    let mut out = [0u8; 4];
    for slot in &mut out {
        let seg = parts.next().ok_or("invalid IPv4 address (expected a.b.c.d)")?;
        *slot = seg
            .parse::<u8>()
            .map_err(|_| "invalid IPv4 octet (expected 0..255)")?;
    }
    if parts.next().is_some() {
        return Err("invalid IPv4 address (too many octets)");
    }
    Ok(out)
}

pub fn wifi_on() -> Result<[u8; 6], &'static str> {
    hal::wifi_on()
}

pub fn wifi_off() -> Result<(), &'static str> {
    hal::wifi_off()
}

pub fn wifi_scan() -> Result<Vec<WifiApInfo>, &'static str> {
    hal::wifi_scan()
}

pub fn wifi_connect(ssid: &str, password: &str, timeout_ms: u32) -> Result<WifiStatus, &'static str> {
    if ssid.is_empty() || ssid.len() > 32 {
        return Err("SSID must be 1..32 characters");
    }
    if password.len() > 63 {
        return Err("password must be 0..63 characters");
    }
    hal::wifi_connect(ssid, password, timeout_ms)
}

pub fn wifi_disconnect() -> Result<(), &'static str> {
    hal::wifi_disconnect()
}

pub fn wifi_status() -> WifiStatus {
    hal::wifi_status()
}

/// Field-resilience Wi-Fi guard: returns immediately if already connected with an IPv4
/// lease; otherwise loads `wifi_ssid`/`wifi_pass` from Flash KV and retries with backoff.
pub fn wifi_ensure(max_retries: u8) -> Result<WifiStatus, &'static str> {
    let st = hal::wifi_status();
    if st.connected && st.ip.is_some() {
        return Ok(st);
    }
    let ssid = kv::get("wifi_ssid")
        .filter(|s| !s.is_empty())
        .ok_or("no saved Wi-Fi in Flash KV (run 'wifi save <ssid> [pass]' first)")?;
    let pass = kv::get("wifi_pass").unwrap_or_default();

    let attempts = max_retries.clamp(1, 5);
    let mut last_err = "Wi-Fi reconnect failed";
    for attempt in 0..attempts {
        if uart::take_ctrl_c() || task::is_current_cancelled() {
            return Err("interrupted");
        }
        match wifi_connect(&ssid, &pass, 15_000) {
            Ok(connected) if connected.connected && connected.ip.is_some() => {
                return Ok(connected);
            }
            Ok(_) => {
                last_err = "Wi-Fi associated without IPv4 DHCP lease";
            }
            Err(e) => {
                last_err = e;
            }
        }
        if attempt + 1 < attempts {
            let backoff_us = ((attempt as u64) + 1) * 1_000_000;
            let deadline = hal::now_us().saturating_add(backoff_us);
            while hal::now_us() < deadline {
                if uart::take_ctrl_c() || task::is_current_cancelled() {
                    return Err("interrupted");
                }
                task::sleep_until_us(hal::now_us().saturating_add(50_000).min(deadline));
            }
        }
    }
    Err(last_err)
}

pub fn udp_send(ip_str: &str, port: u16, payload: &[u8]) -> Result<usize, &'static str> {
    if port == 0 {
        return Err("UDP port must be 1..65535");
    }
    if payload.len() > 1400 {
        return Err("UDP payload exceeds 1400 bytes");
    }
    let ip = parse_ipv4(ip_str)?;
    hal::net_udp_send(ip, port, payload)
}

pub fn http_get(url: &str, timeout_ms: u32) -> Result<HttpResponse, &'static str> {
    validate_http_url(url)?;
    hal::net_http_request("GET", url, None, timeout_ms)
}

pub fn http_post(url: &str, body: &str, timeout_ms: u32) -> Result<HttpResponse, &'static str> {
    validate_http_url(url)?;
    hal::net_http_request("POST", url, Some(body), timeout_ms)
}

fn validate_http_url(url: &str) -> Result<(), &'static str> {
    if let Some(rest) = url.strip_prefix("https://") {
        if rest.is_empty() {
            return Err("invalid URL (expected https://host[:port]/path)");
        }
        return Ok(());
    }
    if let Some(rest) = url.strip_prefix("http://") {
        if rest.is_empty() {
            return Err("invalid URL (expected http://host[:port]/path)");
        }
        return Ok(());
    }
    Err("invalid URL (expected http:// or https://host[:port]/path)")
}

pub fn ble_scan(duration_ms: u32) -> Result<Vec<BleDevice>, &'static str> {
    let clamped = duration_ms.clamp(500, 15_000);
    hal::ble_scan(clamped)
}

pub fn ble_adv_start(
    name: &str,
    interval_ms: u16,
    mfg_data: &[u8],
) -> Result<BleAdvStatus, &'static str> {
    let clean = name.trim();
    if clean.is_empty() && mfg_data.is_empty() {
        return Err("BLE beacon requires a non-empty name or manufacturer data");
    }
    if mfg_data.len() > 16 {
        return Err("BLE manufacturer payload exceeds 16 bytes");
    }
    hal::ble_adv_start(clean, interval_ms.clamp(20, 10_240), mfg_data)
}

pub fn ble_adv_stop() -> Result<(), &'static str> {
    hal::ble_adv_stop()
}

pub fn ble_adv_status() -> BleAdvStatus {
    hal::ble_adv_status()
}

pub fn ble_gatt_start(name: &str) -> Result<BleGattStatus, &'static str> {
    hal::ble_gatt_start(name)
}

pub fn ble_gatt_stop() -> Result<(), &'static str> {
    hal::ble_gatt_stop()
}

pub fn ble_gatt_send(data: &[u8]) -> Result<usize, &'static str> {
    hal::ble_gatt_send(data)
}

pub fn ble_gatt_status() -> BleGattStatus {
    hal::ble_gatt_status()
}

pub fn ntp_sync(server: &str, timeout_ms: u32) -> Result<u64, &'static str> {
    let host = if server.trim().is_empty() {
        "pool.ntp.org"
    } else {
        server.trim()
    };
    hal::net_ntp_sync(host, timeout_ms.clamp(2_000, 15_000))
}

pub fn mqtt_connect(
    host: &str,
    port: u16,
    client_id: &str,
    user: Option<&str>,
    pass: Option<&str>,
    timeout_ms: u32,
) -> Result<(), &'static str> {
    if host.is_empty() {
        return Err("MQTT broker host cannot be empty");
    }
    if port == 0 {
        return Err("MQTT port must be 1..65535");
    }
    hal::mqtt_connect(host, port, client_id, user, pass, timeout_ms.clamp(3_000, 20_000))
}

pub fn mqtt_publish(topic: &str, payload: &[u8], retain: bool) -> Result<(), &'static str> {
    if topic.is_empty() {
        return Err("MQTT topic cannot be empty");
    }
    if payload.len() > 1400 {
        return Err("MQTT payload exceeds 1400 bytes");
    }
    hal::mqtt_publish(topic, payload, retain)
}

pub fn mqtt_subscribe(topic: &str) -> Result<(), &'static str> {
    if topic.is_empty() {
        return Err("MQTT topic cannot be empty");
    }
    hal::mqtt_subscribe(topic)
}

pub fn mqtt_recv(timeout_ms: u32) -> Result<Option<(String, String)>, &'static str> {
    hal::mqtt_recv(timeout_ms.min(60_000))
}

pub fn mqtt_close() -> Result<(), &'static str> {
    hal::mqtt_close()
}

pub fn mqtt_status() -> MqttStatus {
    hal::mqtt_status()
}

/// Over-the-air script or binary `.mapp` pull: downloads `url` over HTTP and writes atomically to `MolyFS`.
///
/// Supports plain UTF-8 scripts as well as Base64-wrapped binary `.mapp` payloads prefixed with `"MAPP_B64:"`.
pub fn fetch_to_fs(url: &str, filename: &str) -> Result<fs::FileEntry, &'static str> {
    fs::validate_name(filename)?;
    let resp = http_get(url, 15_000)?;
    if resp.status != 200 {
        return Err("HTTP fetch returned non-200 status");
    }
    let mut decoded: Vec<u8> = Vec::new();
    let (payload, is_bin): (&[u8], bool) = if let Some(b64) = resp.body.strip_prefix("MAPP_B64:") {
        fs::b64_decode_into(b64, &mut decoded)?;
        (&decoded, true)
    } else {
        let raw = resp.body.as_bytes();
        let bin = raw.starts_with(b"\0asm")
            || filename.ends_with(".mapp")
            || filename.ends_with(".wasm");
        (raw, bin)
    };
    if payload.len() > fs::MAX_FILE_SIZE {
        return Err("downloaded file exceeds 65408 B MolyFS v2 limit");
    }
    let mut flags = fs::get_entry(filename).map(|e| e.flags).unwrap_or(0);
    if is_bin {
        flags |= fs::FLAG_BINARY;
    } else {
        flags &= !fs::FLAG_BINARY;
    }
    fs::write(filename, payload, flags)
}
