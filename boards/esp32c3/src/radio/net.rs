//! Thin ESP32-C3 Wi-Fi link adapter plugging `wifi_ll` into chip-agnostic `moly-net`.
//!
//! All TCP/IP, DHCPv4, DNS, UDP, HTTP/1.1, SNTP, and MQTT 3.1.1 protocol logic lives
//! inside `crates/moly-net` and is shared across every networked Moly OS target board.

use alloc::string::String;
use alloc::vec::Vec;

use moly_core::hal::{HttpResponse, MqttStatus, WifiApInfo, WifiStatus};
use moly_core::task;
use moly_net::LinkOps;

use crate::radio::{self, wifi_ll, RadioMode};
use crate::timer;

fn is_wifi_up() -> bool {
    wifi_ll::link_state() == wifi_ll::LinkState::Connected
}

fn sta_mac() -> [u8; 6] {
    radio::read_mac(0)
}

static ESP32C3_LINK: LinkOps = LinkOps {
    is_link_up: is_wifi_up,
    pop_rx_frame: wifi_ll::pop_rx_frame,
    tx_frame: wifi_ll::tx_frame,
    mac_addr: sta_mac,
};

fn guard_qemu() -> Result<(), &'static str> {
    if radio::is_qemu_env() {
        Err("2.4 GHz radio PHY not emulated in QEMU (run on real ESP32-C3 hardware)")
    } else {
        Ok(())
    }
}

pub fn wifi_on() -> Result<[u8; 6], &'static str> {
    let mac = wifi_ll::wifi_on()?;
    moly_net::ensure_started(&ESP32C3_LINK);
    Ok(mac)
}

pub fn wifi_off() -> Result<(), &'static str> {
    moly_net::reset_ip();
    wifi_ll::wifi_off()
}

pub fn wifi_scan() -> Result<Vec<WifiApInfo>, &'static str> {
    let aps = wifi_ll::wifi_scan()?;
    Ok(aps
        .into_iter()
        .map(|a| WifiApInfo {
            ssid: a.ssid,
            bssid: a.bssid,
            channel: a.channel,
            rssi: a.rssi,
            auth: a.auth_name,
        })
        .collect())
}

pub fn wifi_connect(ssid: &str, password: &str, timeout_ms: u32) -> Result<WifiStatus, &'static str> {
    let _ap = wifi_ll::wifi_connect(ssid, password, timeout_ms)?;
    moly_net::ensure_started(&ESP32C3_LINK);
    // Wait 250 ms after L2 STA_CONNECTED so WPA2 GTK/PTK TX keys are armed before DHCPDISCOVER
    task::sleep_until_us(timer::now_us().saturating_add(250_000));
    let _ = moly_net::acquire_dhcp(10_000);
    Ok(wifi_status())
}

pub fn wifi_disconnect() -> Result<(), &'static str> {
    moly_net::reset_ip();
    wifi_ll::wifi_disconnect()
}

pub fn wifi_status() -> WifiStatus {
    let on = radio::mode() == RadioMode::Wifi;
    let connected = is_wifi_up();
    let ap = wifi_ll::connected_info();
    let cfg = moly_net::ip_config();
    WifiStatus {
        radio_on: on,
        connected,
        mac: sta_mac(),
        ssid: ap.ssid,
        bssid: ap.bssid,
        channel: ap.channel,
        rssi: ap.rssi,
        ip: cfg.ip,
        prefix_len: cfg.prefix_len,
        gateway: cfg.gateway,
        dns: cfg.dns,
    }
}

pub fn net_udp_send(ip: [u8; 4], port: u16, payload: &[u8]) -> Result<usize, &'static str> {
    guard_qemu()?;
    moly_net::udp_send(ip, port, payload)
}

pub fn net_http_request(
    method: &str,
    url: &str,
    body: Option<&str>,
    timeout_ms: u32,
) -> Result<HttpResponse, &'static str> {
    guard_qemu()?;
    moly_net::http_request(method, url, body, timeout_ms)
}

pub fn net_ntp_sync(server: &str, timeout_ms: u32) -> Result<u64, &'static str> {
    guard_qemu()?;
    moly_net::ntp_sync(server, timeout_ms)
}

pub fn mqtt_connect(
    host: &str,
    port: u16,
    client_id: &str,
    user: Option<&str>,
    pass: Option<&str>,
    timeout_ms: u32,
) -> Result<(), &'static str> {
    guard_qemu()?;
    moly_net::mqtt_connect(host, port, client_id, user, pass, timeout_ms)
}

pub fn mqtt_publish(topic: &str, payload: &[u8], retain: bool) -> Result<(), &'static str> {
    guard_qemu()?;
    moly_net::mqtt_publish(topic, payload, retain)
}

pub fn mqtt_subscribe(topic: &str) -> Result<(), &'static str> {
    guard_qemu()?;
    moly_net::mqtt_subscribe(topic)
}

pub fn mqtt_recv(timeout_ms: u32) -> Result<Option<(String, String)>, &'static str> {
    guard_qemu()?;
    moly_net::mqtt_recv(timeout_ms)
}

pub fn mqtt_close() -> Result<(), &'static str> {
    moly_net::mqtt_close()
}

pub fn mqtt_status() -> MqttStatus {
    moly_net::mqtt_status()
}
