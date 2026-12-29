//! Wireless & networking shell commands (Wi-Fi STA, TCP/UDP/HTTP, BLE 5.0, MQTT 3.1.1).

use alloc::string::String;
use alloc::vec::Vec;

use super::parse_quoted_arg;
use crate::kv;
use crate::net;
use crate::uart1;
use crate::println;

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

pub(super) fn cmd_wifi(rest: &str) {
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
        "ensure" => {
            let retries: u8 = if arg.is_empty() {
                3
            } else {
                match arg.parse::<u8>() {
                    Ok(v) if (1..=5).contains(&v) => v,
                    _ => {
                        println!("Usage: wifi ensure [retries 1..5]");
                        return;
                    }
                }
            };
            match net::wifi_ensure(retries) {
                Ok(st) => {
                    println!("\x1b[32m[wifi]\x1b[0m Online!");
                    print_wifi_status(&st);
                }
                Err(e) => println!("\x1b[31m[wifi] Error:\x1b[0m {}", e),
            }
        }
        "disconnect" => match net::wifi_disconnect() {
            Ok(()) => println!("\x1b[33m[wifi]\x1b[0m Disconnected"),
            Err(e) => println!("\x1b[31m[wifi] Error:\x1b[0m {}", e),
        },
        _ => {
            println!("Usage: wifi on|off|scan|connect [ssid [pass]]|save <ssid> [pass]|ensure [retries]|disconnect|status");
        }
    }
}

pub(super) fn cmd_net(rest: &str) {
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
                        println!("Usage: net http get <http(s)://host[:port]/path>");
                        return;
                    }
                    let timeout_ms = if tail.starts_with("https://") { 15_000 } else { 10_000 };
                    match net::http_get(tail, timeout_ms) {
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
                        println!("Usage: net http post <http(s)://host[:port]/path> <body>");
                        return;
                    }
                    let timeout_ms = if url.starts_with("https://") { 15_000 } else { 10_000 };
                    match net::http_post(url, body, timeout_ms) {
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

pub(super) fn cmd_ble(rest: &str) {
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
        "gatt" => {
            let action = parts.next().unwrap_or("status");
            match action {
                "on" | "start" => {
                    let name = parts.next().unwrap_or("MolyOS-BLE");
                    match net::ble_gatt_start(name) {
                        Ok(st) => println!(
                            "\x1b[32m[ble-gatt]\x1b[0m NUS Server ON: '{}' (MAC {}, UUID 6E400001-... — connect via nRF Connect)",
                            st.name,
                            net::format_mac(st.mac)
                        ),
                        Err(e) => println!("\x1b[31m[ble-gatt] Error:\x1b[0m {}", e),
                    }
                }
                "off" | "stop" => match net::ble_gatt_stop() {
                    Ok(()) => println!("\x1b[33m[ble-gatt]\x1b[0m NUS Server OFF (2.4 GHz radio released)"),
                    Err(e) => println!("\x1b[31m[ble-gatt] Error:\x1b[0m {}", e),
                },
                "send" => {
                    let msg: Vec<&str> = parts.collect();
                    let payload = msg.join(" ");
                    if payload.is_empty() {
                        println!("Usage: ble gatt send <message>");
                        return;
                    }
                    match net::ble_gatt_send(payload.as_bytes()) {
                        Ok(n) => println!("\x1b[32m[ble-gatt]\x1b[0m Notified {} B to connected client", n),
                        Err(e) => println!("\x1b[31m[ble-gatt] Error:\x1b[0m {}", e),
                    }
                }
                "status" => {
                    let st = net::ble_gatt_status();
                    println!(
                        "[ble-gatt] {} | name='{}' | client={} | notify={} | RX={} TX={} | MAC={}",
                        if st.running { "ON (NUS)" } else { "OFF" },
                        st.name,
                        if st.connected { "CONNECTED" } else { "waiting" },
                        if st.notify_enabled { "ON" } else { "OFF" },
                        st.rx_count,
                        st.tx_count,
                        net::format_mac(st.mac)
                    );
                }
                _ => println!("Usage: ble gatt on [name] | off | send <msg> | status"),
            }
        }
        _ => println!("Usage: ble scan [ms] | ble adv start/stop | ble gatt on/off/send/status | ble status"),
    }
}


pub(super) fn cmd_mqtt(rest: &str) {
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
                println!("Usage: mqtt connect <[mqtts://]host> [port=1883|8883] [client_id] [user] [pass]");
                return;
            };
            let default_port: u16 = if host.starts_with("mqtts://") { 8883 } else { 1883 };
            let port: u16 = match it.next() {
                Some(p) => match p.parse() {
                    Ok(v) => v,
                    Err(_) => {
                        println!("\x1b[31m[mqtt] Error:\x1b[0m invalid port");
                        return;
                    }
                },
                None => default_port,
            };
            let client_id = it.next().unwrap_or("moly-esp32c3");
            let user = it.next();
            let pass = it.next();
            let is_tls = host.starts_with("mqtts://") || port == 8883;
            println!(
                "[mqtt] Connecting to {}:{} as '{}'{}...",
                host,
                port,
                client_id,
                if is_tls { " (TLS 1.3)" } else { "" }
            );
            let timeout = if is_tls { 15_000 } else { 10_000 };
            match net::mqtt_connect(host, port, client_id, user, pass, timeout) {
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
