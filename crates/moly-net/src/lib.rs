//! `moly-net` — Chip-agnostic TCP/IP, DHCPv4, DNS, UDP, HTTP/1.1, SNTP, and MQTT 3.1.1 stack.
//!
//! Any target board (ESP32-C3, ESP32-C6, RP2040-W, STM32+Ethernet, etc.) only supplies a
//! 4-function Ethernet frame `LinkOps` table; the entire network protocol stack is shared
//! cleanly across every board with zero chip-specific dependencies.

#![no_std]

extern crate alloc;

pub mod mqtt_codec;
#[cfg(feature = "tls")]
pub mod tls;

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use moly_core::hal::{self, HttpResponse, MqttStatus};
use moly_core::net::parse_ipv4;
use moly_core::task;
use moly_core::time;
use moly_core::uart;

use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::{dhcpv4, dns, tcp, udp};
use smoltcp::time::Instant;
use smoltcp::wire::{
    DnsQueryType, EthernetAddress, HardwareAddress, IpAddress, IpCidr, IpEndpoint, Ipv4Address,
};

use crate::mqtt_codec::MqttEvent;

/// Minimal Ethernet L2 link driver implemented by a board's Wi-Fi or Ethernet BSP.
pub struct LinkOps {
    pub is_link_up: fn() -> bool,
    pub pop_rx_frame: fn() -> Option<Vec<u8>>,
    pub tx_frame: fn(&[u8]) -> Result<(), &'static str>,
    pub mac_addr: fn() -> [u8; 6],
}

/// Snapshot of acquired IPv4 DHCP lease configuration.
#[derive(Debug, Clone, Copy, Default)]
pub struct IpConfig {
    pub ip: Option<[u8; 4]>,
    pub prefix_len: u8,
    pub gateway: Option<[u8; 4]>,
    pub dns: Option<[u8; 4]>,
}

static LINK_OPS: AtomicPtr<LinkOps> = AtomicPtr::new(core::ptr::null_mut());

#[inline]
fn link() -> Option<&'static LinkOps> {
    let p = LINK_OPS.load(Ordering::Acquire);
    if p.is_null() {
        None
    } else {
        Some(unsafe { &*p })
    }
}

// ---------------------------------------------------------------------------
// 1. `smoltcp::phy::Device` Adapter Over Chip-Agnostic `LinkOps`
// ---------------------------------------------------------------------------

struct LinkDevice;

struct LinkRxToken {
    buf: Vec<u8>,
}

impl RxToken for LinkRxToken {
    fn consume<R, F>(mut self, f: F) -> R
    where
        F: FnOnce(&[u8]) -> R,
    {
        f(&mut self.buf)
    }
}

struct LinkTxToken;

impl TxToken for LinkTxToken {
    fn consume<R, F>(self, len: usize, f: F) -> R
    where
        F: FnOnce(&mut [u8]) -> R,
    {
        let mut buf = vec![0u8; len];
        let result = f(&mut buf);
        if let Some(l) = link() {
            let _ = (l.tx_frame)(&buf);
        }
        result
    }
}

impl Device for LinkDevice {
    type RxToken<'a> = LinkRxToken;
    type TxToken<'a> = LinkTxToken;

    fn receive(&mut self, _timestamp: Instant) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        let l = link()?;
        let buf = (l.pop_rx_frame)()?;
        Some((LinkRxToken { buf }, LinkTxToken))
    }

    fn transmit(&mut self, _timestamp: Instant) -> Option<Self::TxToken<'_>> {
        let l = link()?;
        if (l.is_link_up)() {
            Some(LinkTxToken)
        } else {
            None
        }
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = 1500;
        caps.max_burst_size = Some(4);
        caps
    }
}

// ---------------------------------------------------------------------------
// 2. Blocking-Mutex-Guarded `NetEngine` (Zero Priority Inversion)
// ---------------------------------------------------------------------------

struct MqttSession {
    handle: SocketHandle,
    broker: String,
    port: u16,
    client_id: String,
    connected: bool,
    connack_rc: Option<u8>,
    last_suback: Option<(u16, u8)>,
    tx_queue: VecDeque<u8>,
    rx_stream: Vec<u8>,
    inbox: VecDeque<(String, String)>,
    last_activity_us: u64,
    keepalive_s: u16,
    next_pkt_id: u16,
}

const MAX_MQTT_INBOX: usize = 16;

struct NetEngine {
    device: LinkDevice,
    iface: Interface,
    sockets: SocketSet<'static>,
    dhcp_handle: SocketHandle,
    dns_handle: SocketHandle,
    mqtt: Option<MqttSession>,
    cfg: IpConfig,
}

struct NetCell(UnsafeCell<Option<NetEngine>>);
unsafe impl Sync for NetCell {}

static NET_BUSY: AtomicBool = AtomicBool::new(false);
static NET_TASK_STARTED: AtomicBool = AtomicBool::new(false);
static NET_ENGINE: NetCell = NetCell(UnsafeCell::new(None));

#[inline]
unsafe fn engine_mut() -> &'static mut Option<NetEngine> {
    &mut *NET_ENGINE.0.get()
}

#[inline]
unsafe fn engine_ref() -> &'static Option<NetEngine> {
    &*NET_ENGINE.0.get()
}

struct NetGuard;

fn acquire_net() -> NetGuard {
    let _ = task::wait_event_until(u64::MAX, || {
        if !NET_BUSY.load(Ordering::Acquire) {
            NET_BUSY.store(true, Ordering::Release);
            true
        } else {
            false
        }
    });
    NetGuard
}

impl Drop for NetGuard {
    fn drop(&mut self) {
        NET_BUSY.store(false, Ordering::Release);
        task::notify_event();
    }
}

#[inline]
fn now_instant() -> Instant {
    Instant::from_micros(hal::now_us() as i64)
}

#[inline]
fn ephemeral_port() -> u16 {
    49152 + ((hal::hw_rand_u32() % 14000) as u16)
}

impl NetEngine {
    fn new(mac: [u8; 6]) -> Self {
        let mut device = LinkDevice;
        let mut cfg = Config::new(HardwareAddress::Ethernet(EthernetAddress(mac)));
        cfg.random_seed = ((hal::hw_rand_u32() as u64) << 32) | (hal::hw_rand_u32() as u64);
        let iface = Interface::new(cfg, &mut device, now_instant());

        let mut sockets = SocketSet::new(Vec::new());
        let dhcp_handle = sockets.add(dhcpv4::Socket::new());
        let default_dns = [IpAddress::v4(8, 8, 8, 8), IpAddress::v4(1, 1, 1, 1)];
        let dns_handle = sockets.add(dns::Socket::new(&default_dns, vec![None, None, None, None]));

        Self {
            device,
            iface,
            sockets,
            dhcp_handle,
            dns_handle,
            mqtt: None,
            cfg: IpConfig::default(),
        }
    }

    fn close_mqtt_socket(&mut self) {
        if let Some(m) = self.mqtt.take() {
            let sock = self.sockets.get_mut::<tcp::Socket>(m.handle);
            sock.abort();
            self.sockets.remove(m.handle);
        }
    }

    fn reset_ip(&mut self) {
        self.close_mqtt_socket();
        self.iface.update_ip_addrs(|addrs| addrs.clear());
        self.iface.routes_mut().remove_default_ipv4_route();
        self.sockets.get_mut::<dhcpv4::Socket>(self.dhcp_handle).reset();
        self.cfg = IpConfig::default();
    }

    fn pump_mqtt(&mut self) {
        let now = hal::now_us();
        let mut drop_session = false;

        if let Some(m) = self.mqtt.as_mut() {
            let sock = self.sockets.get_mut::<tcp::Socket>(m.handle);

            if !m.tx_queue.is_empty() && sock.can_send() {
                let mut chunk = [0u8; 256];
                let n = m.tx_queue.len().min(chunk.len());
                for i in 0..n {
                    chunk[i] = m.tx_queue[i];
                }
                if let Ok(sent) = sock.send_slice(&chunk[..n]) {
                    if sent > 0 {
                        m.tx_queue.drain(..sent);
                        m.last_activity_us = now;
                    }
                }
            }

            while sock.can_recv() && m.rx_stream.len() < 4096 {
                let mut tmp = [0u8; 256];
                match sock.recv_slice(&mut tmp) {
                    Ok(n) if n > 0 => m.rx_stream.extend_from_slice(&tmp[..n]),
                    _ => break,
                }
            }

            while let Some(ev) = mqtt_codec::try_decode_one(&mut m.rx_stream) {
                match ev {
                    MqttEvent::ConnAck(rc) => {
                        m.connack_rc = Some(rc);
                        if rc == 0 {
                            m.connected = true;
                        }
                        task::notify_event();
                    }
                    MqttEvent::SubAck { pkt_id, code } => {
                        m.last_suback = Some((pkt_id, code));
                        task::notify_event();
                    }
                    MqttEvent::Publish {
                        topic,
                        payload,
                        qos,
                        pkt_id,
                    } => {
                        if qos == 1 {
                            if let Some(pid) = pkt_id {
                                let ack = mqtt_codec::encode_puback(pid);
                                m.tx_queue.extend(ack.iter().copied());
                            }
                        }
                        if m.inbox.len() >= MAX_MQTT_INBOX {
                            m.inbox.pop_front();
                        }
                        m.inbox.push_back((topic, payload));
                        task::notify_event();
                    }
                    MqttEvent::PingResp | MqttEvent::Other => {}
                }
            }

            if m.connected {
                let ping_interval = ((m.keepalive_s as u64).max(10) / 2) * 1_000_000;
                if now.saturating_sub(m.last_activity_us) >= ping_interval && m.tx_queue.is_empty() {
                    let ping = mqtt_codec::encode_pingreq();
                    m.tx_queue.extend(ping.iter().copied());
                    m.last_activity_us = now;
                }
            }

            if sock.state() == tcp::State::Closed || sock.state() == tcp::State::CloseWait {
                m.connected = false;
                if m.connack_rc.is_some() {
                    drop_session = true;
                }
            }
        }

        if drop_session {
            self.close_mqtt_socket();
        }
    }

    fn poll_once(&mut self) {
        let ts = now_instant();
        let _ = self.iface.poll(ts, &mut self.device, &mut self.sockets);
        self.pump_mqtt();
        let _ = self.iface.poll(ts, &mut self.device, &mut self.sockets);

        let dhcp_event = self.sockets.get_mut::<dhcpv4::Socket>(self.dhcp_handle).poll();
        if let Some(ev) = dhcp_event {
            match ev {
                dhcpv4::Event::Configured(cfg) => {
                    let ip_octets = cfg.address.address().octets();
                    let prefix = cfg.address.prefix_len();
                    self.iface.update_ip_addrs(|addrs| {
                        addrs.clear();
                        let _ = addrs.push(IpCidr::Ipv4(cfg.address));
                    });
                    if let Some(router) = cfg.router {
                        let _ = self.iface.routes_mut().add_default_ipv4_route(router);
                        self.cfg.gateway = Some(router.octets());
                    } else {
                        self.iface.routes_mut().remove_default_ipv4_route();
                        self.cfg.gateway = None;
                    }

                    let mut servers: Vec<IpAddress> = Vec::new();
                    for s in cfg.dns_servers.iter() {
                        servers.push(IpAddress::Ipv4(*s));
                    }
                    if servers.is_empty() {
                        servers.push(IpAddress::v4(8, 8, 8, 8));
                        servers.push(IpAddress::v4(1, 1, 1, 1));
                    }
                    self.cfg.dns = match servers.first() {
                        Some(IpAddress::Ipv4(v4)) => Some(v4.octets()),
                        _ => None,
                    };
                    self.sockets
                        .get_mut::<dns::Socket>(self.dns_handle)
                        .update_servers(&servers);

                    self.cfg.ip = Some(ip_octets);
                    self.cfg.prefix_len = prefix;
                    task::notify_event();
                }
                dhcpv4::Event::Deconfigured => {
                    self.iface.update_ip_addrs(|addrs| addrs.clear());
                    self.iface.routes_mut().remove_default_ipv4_route();
                    self.cfg = IpConfig::default();
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Public Stack Lifecycle & Protocol Entry Points
// ---------------------------------------------------------------------------

/// Register the board's L2 Ethernet link driver and spawn the `net_stack` background task lazily.
pub fn ensure_started(ops: &'static LinkOps) {
    LINK_OPS.store(ops as *const LinkOps as *mut LinkOps, Ordering::Release);
    let mac = (ops.mac_addr)();
    {
        let _g = acquire_net();
        unsafe {
            if engine_ref().is_none() {
                *engine_mut() = Some(NetEngine::new(mac));
            }
        }
    }

    let saved = hal::irq_save_disable();
    let already = NET_TASK_STARTED.load(Ordering::Acquire);
    if !already {
        NET_TASK_STARTED.store(true, Ordering::Release);
    }
    hal::irq_restore(saved);

    if !already {
        let _ = task::spawn_fn("net_stack", task::PRIO_NORMAL, 6144, || loop {
            let up = link().map(|l| (l.is_link_up)()).unwrap_or(false);
            if up {
                {
                    let _g = acquire_net();
                    if let Some(eng) = unsafe { engine_mut().as_mut() } {
                        eng.poll_once();
                    }
                }
                let wake = hal::now_us().saturating_add(15_000);
                let _ = task::wait_event_until(wake, || false);
            } else {
                task::sleep_until_us(hal::now_us().saturating_add(100_000));
            }
        });
    }
}

pub fn reset_ip() {
    #[cfg(feature = "tls")]
    tls::mqtts_close();
    let _g = acquire_net();
    if let Some(eng) = unsafe { engine_mut().as_mut() } {
        eng.reset_ip();
    }
}

pub fn ip_config() -> IpConfig {
    let _g = acquire_net();
    if let Some(eng) = unsafe { engine_ref().as_ref() } {
        eng.cfg
    } else {
        IpConfig::default()
    }
}

/// Reset DHCPv4 and wait up to `timeout_ms` for an IPv4 lease (with fast 3 s retry).
pub fn acquire_dhcp(timeout_ms: u32) -> IpConfig {
    {
        let _g = acquire_net();
        if let Some(eng) = unsafe { engine_mut().as_mut() } {
            eng.reset_ip();
            eng.poll_once();
        }
    }

    let start_us = hal::now_us();
    let deadline = start_us.saturating_add((timeout_ms.max(2000) as u64) * 1_000);
    let mut retried = false;

    while hal::now_us() < deadline {
        if uart::take_ctrl_c() {
            break;
        }
        let now = hal::now_us();
        if !retried && now.saturating_sub(start_us) >= 3_000_000 {
            retried = true;
            let _g = acquire_net();
            if let Some(eng) = unsafe { engine_mut().as_mut() } {
                eng.sockets.get_mut::<dhcpv4::Socket>(eng.dhcp_handle).reset();
                eng.poll_once();
            }
        }
        let got_ip = {
            let _g = acquire_net();
            if let Some(eng) = unsafe { engine_mut().as_mut() } {
                eng.poll_once();
                eng.cfg.ip.is_some()
            } else {
                false
            }
        };
        if got_ip {
            break;
        }
        task::sleep_until_us(hal::now_us().saturating_add(20_000));
    }

    ip_config()
}

fn require_ready() -> Result<(), &'static str> {
    let up = link().map(|l| (l.is_link_up)()).unwrap_or(false);
    if !up || ip_config().ip.is_none() {
        return Err("Wi-Fi not connected with IPv4 address (run wifi connect first)");
    }
    Ok(())
}

pub fn udp_send(ip: [u8; 4], port: u16, payload: &[u8]) -> Result<usize, &'static str> {
    require_ready()?;
    let local_port = ephemeral_port();
    let remote = IpEndpoint::new(IpAddress::v4(ip[0], ip[1], ip[2], ip[3]), port);

    let handle = {
        let _g = acquire_net();
        let eng = unsafe { engine_mut().as_mut() }.ok_or("network stack not initialized")?;
        let rx_buf = udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 1], vec![0u8; 64]);
        let tx_buf = udp::PacketBuffer::new(
            vec![udp::PacketMetadata::EMPTY; 2],
            vec![0u8; payload.len().max(64) + 16],
        );
        let mut sock = udp::Socket::new(rx_buf, tx_buf);
        sock.bind(local_port).map_err(|_| "UDP bind failed")?;
        sock.send_slice(payload, remote)
            .map_err(|_| "UDP send_slice failed")?;
        let h = eng.sockets.add(sock);
        eng.poll_once();
        h
    };

    let deadline = hal::now_us().saturating_add(400_000);
    while hal::now_us() < deadline {
        let sent = {
            let _g = acquire_net();
            if let Some(eng) = unsafe { engine_mut().as_mut() } {
                eng.poll_once();
                eng.sockets.get::<udp::Socket>(handle).send_queue() == 0
            } else {
                true
            }
        };
        if sent {
            break;
        }
        task::sleep_until_us(hal::now_us().saturating_add(10_000));
    }

    {
        let _g = acquire_net();
        if let Some(eng) = unsafe { engine_mut().as_mut() } {
            eng.sockets.remove(handle);
        }
    }
    Ok(payload.len())
}

struct ParsedUrl<'a> {
    is_tls: bool,
    host: &'a str,
    port: u16,
    path: &'a str,
}

fn parse_http_url(url: &str) -> Result<ParsedUrl<'_>, &'static str> {
    let (is_tls, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("only http:// and https:// URLs are supported");
    };
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return Err("missing hostname in URL");
    }
    let default_port = if is_tls { 443 } else { 80 };
    let (host, port) = match authority.rfind(':') {
        Some(idx) => {
            let p: u16 = authority[idx + 1..]
                .parse()
                .map_err(|_| "invalid port number in URL")?;
            (&authority[..idx], p)
        }
        None => (authority, default_port),
    };
    if host.is_empty() {
        return Err("empty hostname in URL");
    }
    Ok(ParsedUrl {
        is_tls,
        host,
        port,
        path,
    })
}

pub fn resolve_host(host: &str, timeout_ms: u32) -> Result<Ipv4Address, &'static str> {
    if let Ok(octets) = parse_ipv4(host) {
        return Ok(Ipv4Address::new(octets[0], octets[1], octets[2], octets[3]));
    }

    let query = {
        let _g = acquire_net();
        let eng = unsafe { engine_mut().as_mut() }.ok_or("network stack not initialized")?;
        let cx = eng.iface.context();
        let dns_sock = eng.sockets.get_mut::<dns::Socket>(eng.dns_handle);
        let q = dns_sock
            .start_query(cx, host, DnsQueryType::A)
            .map_err(|_| "DNS query start failed")?;
        eng.poll_once();
        q
    };

    let deadline = hal::now_us().saturating_add((timeout_ms.max(2000) as u64) * 1_000);
    let mut resolved: Result<Ipv4Address, &'static str> = Err("DNS resolution timeout");

    while hal::now_us() < deadline {
        if uart::take_ctrl_c() {
            resolved = Err("interrupted (Ctrl+C)");
            break;
        }
        let step = {
            let _g = acquire_net();
            if let Some(eng) = unsafe { engine_mut().as_mut() } {
                eng.poll_once();
                let dns_sock = eng.sockets.get_mut::<dns::Socket>(eng.dns_handle);
                match dns_sock.get_query_result(query) {
                    Ok(addrs) => {
                        let v4 = addrs.iter().find_map(|a| match a {
                            IpAddress::Ipv4(v) => Some(*v),
                        });
                        Some(v4.ok_or("DNS returned no IPv4 A record"))
                    }
                    Err(dns::GetQueryResultError::Pending) => None,
                    Err(dns::GetQueryResultError::Failed) => Some(Err("DNS lookup failed")),
                }
            } else {
                Some(Err("network stack not initialized"))
            }
        };
        if let Some(res) = step {
            resolved = res;
            break;
        }
        task::sleep_until_us(hal::now_us().saturating_add(15_000));
    }

    if resolved.is_err() {
        let _g = acquire_net();
        if let Some(eng) = unsafe { engine_mut().as_mut() } {
            eng.sockets
                .get_mut::<dns::Socket>(eng.dns_handle)
                .cancel_query(query);
        }
    }

    resolved
}

pub fn http_request(
    method: &str,
    url: &str,
    body: Option<&str>,
    timeout_ms: u32,
) -> Result<HttpResponse, &'static str> {
    require_ready()?;
    let parsed = parse_http_url(url)?;
    let target_ip = resolve_host(parsed.host, timeout_ms.min(5000))?;

    let req_str = if let Some(b) = body {
        format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: MolyOS/{}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            method,
            parsed.path,
            parsed.host,
            env!("CARGO_PKG_VERSION"),
            b.len(),
            b
        )
    } else {
        format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: MolyOS/{}\r\nAccept: */*\r\nConnection: close\r\n\r\n",
            method,
            parsed.path,
            parsed.host,
            env!("CARGO_PKG_VERSION")
        )
    };
    let req_bytes = req_str.as_bytes();

    let raw: Vec<u8> = if parsed.is_tls {
        #[cfg(feature = "tls")]
        {
            tls::https_request(parsed.host, target_ip, parsed.port, req_bytes, timeout_ms)?
        }
        #[cfg(not(feature = "tls"))]
        {
            let _ = (target_ip, req_bytes);
            return Err("HTTPS/TLS disabled in this build (enable Cargo feature 'tls')");
        }
    } else {
        let local_port = ephemeral_port();
        let handle = {
            let _g = acquire_net();
            let eng = unsafe { engine_mut().as_mut() }.ok_or("network stack not initialized")?;
            let rx_buf = tcp::SocketBuffer::new(vec![0u8; 2048]);
            let tx_buf = tcp::SocketBuffer::new(vec![0u8; 1024]);
            let mut sock = tcp::Socket::new(rx_buf, tx_buf);
            sock.connect(
                eng.iface.context(),
                (IpAddress::Ipv4(target_ip), parsed.port),
                local_port,
            )
            .map_err(|_| "TCP connect failed")?;
            let h = eng.sockets.add(sock);
            eng.poll_once();
            h
        };

        const MAX_HTTP_BYTES: usize = 8192;
        let mut raw_plain: Vec<u8> = Vec::new();
        let mut sent_offset: usize = 0;
        let mut err_out: Option<&'static str> = None;
        let deadline = hal::now_us().saturating_add((timeout_ms.max(3000) as u64) * 1_000);

        while hal::now_us() < deadline {
            if uart::take_ctrl_c() {
                err_out = Some("interrupted (Ctrl+C)");
                break;
            }
            let done = {
                let _g = acquire_net();
                if let Some(eng) = unsafe { engine_mut().as_mut() } {
                    eng.poll_once();
                    let sock = eng.sockets.get_mut::<tcp::Socket>(handle);
                    if sent_offset < req_bytes.len() && sock.can_send() {
                        if let Ok(n) = sock.send_slice(&req_bytes[sent_offset..]) {
                            sent_offset += n;
                        }
                    }
                    while sock.can_recv() && raw_plain.len() < MAX_HTTP_BYTES {
                        let mut tmp = [0u8; 256];
                        let take = (MAX_HTTP_BYTES - raw_plain.len()).min(tmp.len());
                        match sock.recv_slice(&mut tmp[..take]) {
                            Ok(n) if n > 0 => raw_plain.extend_from_slice(&tmp[..n]),
                            _ => break,
                        }
                    }
                    let finished = raw_plain.len() >= MAX_HTTP_BYTES
                        || (!sock.may_recv() && sent_offset >= req_bytes.len())
                        || (sock.state() == tcp::State::Closed);
                    eng.poll_once();
                    finished
                } else {
                    true
                }
            };
            if done {
                break;
            }
            task::sleep_until_us(hal::now_us().saturating_add(10_000));
        }

        {
            let _g = acquire_net();
            if let Some(eng) = unsafe { engine_mut().as_mut() } {
                let sock = eng.sockets.get_mut::<tcp::Socket>(handle);
                sock.abort();
                eng.poll_once();
                eng.sockets.remove(handle);
            }
        }

        if let Some(e) = err_out {
            return Err(e);
        }
        if raw_plain.is_empty() {
            return Err("HTTP request timed out (no response)");
        }
        raw_plain
    };

    let (hdr_bytes, body_bytes) = match raw.windows(4).position(|w| w == b"\r\n\r\n") {
        Some(pos) => (&raw[..pos], &raw[pos + 4..]),
        None => (&raw[..], &[][..]),
    };
    let hdr_str = core::str::from_utf8(hdr_bytes).unwrap_or("");
    let status: u16 = hdr_str
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);

    Ok(HttpResponse {
        status,
        body: String::from_utf8_lossy(body_bytes).into_owned(),
    })
}

/// Stream a large HTTP or HTTPS (TLS 1.3) GET body directly into a callback (4 KiB SRAM budget).
pub fn http_download_stream(
    url: &str,
    timeout_ms: u32,
    on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), &'static str>,
) -> Result<u32, &'static str> {
    require_ready()?;
    let parsed = parse_http_url(url)?;
    let target_ip = resolve_host(parsed.host, 5000)?;
    let req_str = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: MolyOS/{}\r\nAccept: application/octet-stream\r\nConnection: close\r\n\r\n",
        parsed.path,
        parsed.host,
        env!("CARGO_PKG_VERSION")
    );
    let req_bytes = req_str.as_bytes();

    if parsed.is_tls {
        #[cfg(feature = "tls")]
        {
            return tls::https_download_stream(
                parsed.host,
                target_ip,
                parsed.port,
                req_bytes,
                timeout_ms,
                on_chunk,
            );
        }
        #[cfg(not(feature = "tls"))]
        {
            let _ = (target_ip, req_bytes, on_chunk);
            return Err("HTTPS/TLS disabled in this build (enable feature 'tls')");
        }
    }

    let local_port = ephemeral_port();
    let handle = {
        let _g = acquire_net();
        let eng = unsafe { engine_mut().as_mut() }.ok_or("network stack not initialized")?;
        let rx_buf = tcp::SocketBuffer::new(vec![0u8; 4096]);
        let tx_buf = tcp::SocketBuffer::new(vec![0u8; 1024]);
        let mut sock = tcp::Socket::new(rx_buf, tx_buf);
        sock.connect(
            eng.iface.context(),
            (IpAddress::Ipv4(target_ip), parsed.port),
            local_port,
        )
        .map_err(|_| "HTTP OTA TCP connect failed")?;
        let h = eng.sockets.add(sock);
        eng.poll_once();
        h
    };

    let deadline = hal::now_us().saturating_add((timeout_ms.max(30_000) as u64) * 1_000);
    let mut sent_offset = 0usize;
    let mut hdr_buf: Vec<u8> = Vec::with_capacity(512);
    let mut headers_done = false;
    let mut expected_len: Option<u32> = None;
    let mut total_body: u32 = 0;
    let mut err_out: Option<&'static str> = None;

    while hal::now_us() < deadline {
        if uart::take_ctrl_c() {
            err_out = Some("interrupted (Ctrl+C)");
            break;
        }
        let mut chunk_buf: Vec<u8> = Vec::new();
        let finished = {
            let _g = acquire_net();
            if let Some(eng) = unsafe { engine_mut().as_mut() } {
                eng.poll_once();
                let sock = eng.sockets.get_mut::<tcp::Socket>(handle);
                if sent_offset < req_bytes.len() && sock.can_send() {
                    if let Ok(n) = sock.send_slice(&req_bytes[sent_offset..]) {
                        sent_offset += n;
                    }
                }
                while sock.can_recv() && chunk_buf.len() < 1024 {
                    let mut tmp = [0u8; 256];
                    match sock.recv_slice(&mut tmp) {
                        Ok(n) if n > 0 => chunk_buf.extend_from_slice(&tmp[..n]),
                        _ => break,
                    }
                }
                let fin = (!sock.may_recv() && sent_offset >= req_bytes.len())
                    || sock.state() == tcp::State::Closed;
                eng.poll_once();
                fin
            } else {
                true
            }
        };

        if !chunk_buf.is_empty() {
            if !headers_done {
                hdr_buf.extend_from_slice(&chunk_buf);
                if let Some(pos) = hdr_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let hdr_str = core::str::from_utf8(&hdr_buf[..pos]).unwrap_or("");
                    let status: u16 = hdr_str
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .and_then(|c| c.parse().ok())
                        .unwrap_or(0);
                    if status != 200 {
                        err_out = Some("HTTP OTA returned non-200 status");
                        break;
                    }
                    for line in hdr_str.lines().skip(1) {
                        if let Some((k, v)) = line.split_once(':') {
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                expected_len = v.trim().parse::<u32>().ok();
                            }
                        }
                    }
                    headers_done = true;
                    let body_part = &hdr_buf[pos + 4..];
                    if !body_part.is_empty() {
                        if let Err(e) = on_chunk(body_part) {
                            err_out = Some(e);
                            break;
                        }
                        total_body = total_body.saturating_add(body_part.len() as u32);
                    }
                    hdr_buf.clear();
                    hdr_buf.shrink_to_fit();
                } else if hdr_buf.len() > 4096 {
                    err_out = Some("HTTP response headers too large");
                    break;
                }
            } else {
                if let Err(e) = on_chunk(&chunk_buf) {
                    err_out = Some(e);
                    break;
                }
                total_body = total_body.saturating_add(chunk_buf.len() as u32);
            }
        }

        if let Some(exp) = expected_len {
            if total_body >= exp {
                break;
            }
        }
        if finished {
            break;
        }
        if chunk_buf.is_empty() {
            task::sleep_until_us(hal::now_us().saturating_add(5_000));
        }
    }

    {
        let _g = acquire_net();
        if let Some(eng) = unsafe { engine_mut().as_mut() } {
            let sock = eng.sockets.get_mut::<tcp::Socket>(handle);
            sock.abort();
            eng.poll_once();
            eng.sockets.remove(handle);
        }
    }

    if let Some(e) = err_out {
        return Err(e);
    }
    if !headers_done || total_body == 0 {
        return Err("HTTP OTA stream returned empty payload");
    }
    Ok(total_body)
}

const NTP_UNIX_DELTA: u64 = 2_208_988_800;

pub fn ntp_sync(server: &str, timeout_ms: u32) -> Result<u64, &'static str> {
    require_ready()?;
    let host = if server.trim().is_empty() {
        "pool.ntp.org"
    } else {
        server.trim()
    };
    let target_ip = resolve_host(host, timeout_ms.min(5000))?;
    let local_port = ephemeral_port();
    let remote = IpEndpoint::new(IpAddress::Ipv4(target_ip), 123);

    let mut req = [0u8; 48];
    req[0] = 0x23;

    let handle = {
        let _g = acquire_net();
        let eng = unsafe { engine_mut().as_mut() }.ok_or("network stack not initialized")?;
        let rx_buf = udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 2], vec![0u8; 128]);
        let tx_buf = udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 2], vec![0u8; 96]);
        let mut sock = udp::Socket::new(rx_buf, tx_buf);
        sock.bind(local_port).map_err(|_| "NTP UDP bind failed")?;
        sock.send_slice(&req, remote)
            .map_err(|_| "NTP UDP send failed")?;
        let h = eng.sockets.add(sock);
        eng.poll_once();
        h
    };

    let start_us = hal::now_us();
    let deadline = start_us.saturating_add((timeout_ms.max(2000) as u64) * 1_000);
    let mut resent = false;
    let mut synced_secs: Result<u64, &'static str> = Err("NTP sync timeout");

    while hal::now_us() < deadline {
        if uart::take_ctrl_c() {
            synced_secs = Err("interrupted (Ctrl+C)");
            break;
        }
        let now = hal::now_us();
        let res = {
            let _g = acquire_net();
            if let Some(eng) = unsafe { engine_mut().as_mut() } {
                eng.poll_once();
                let sock = eng.sockets.get_mut::<udp::Socket>(handle);
                if !resent && now.saturating_sub(start_us) >= 1_200_000 && sock.can_send() {
                    resent = true;
                    let _ = sock.send_slice(&req, remote);
                }
                if sock.can_recv() {
                    let mut resp = [0u8; 64];
                    match sock.recv_slice(&mut resp) {
                        Ok((n, _)) if n >= 48 => {
                            let ntp_sec =
                                u32::from_be_bytes([resp[40], resp[41], resp[42], resp[43]]) as u64;
                            let ntp_frac =
                                u32::from_be_bytes([resp[44], resp[45], resp[46], resp[47]]) as u64;
                            if ntp_sec > NTP_UNIX_DELTA {
                                let unix_s = ntp_sec - NTP_UNIX_DELTA;
                                let frac_us = (ntp_frac * 1_000_000) >> 32;
                                Some(Ok((unix_s, frac_us)))
                            } else {
                                Some(Err("invalid NTP timestamp"))
                            }
                        }
                        _ => None,
                    }
                } else {
                    None
                }
            } else {
                Some(Err("network stack not initialized"))
            }
        };
        if let Some(outcome) = res {
            match outcome {
                Ok((unix_s, frac_us)) => {
                    time::set_epoch_us(unix_s * 1_000_000 + frac_us);
                    synced_secs = Ok(unix_s);
                }
                Err(e) => synced_secs = Err(e),
            }
            break;
        }
        task::sleep_until_us(hal::now_us().saturating_add(15_000));
    }

    {
        let _g = acquire_net();
        if let Some(eng) = unsafe { engine_mut().as_mut() } {
            eng.sockets.remove(handle);
        }
    }
    synced_secs
}

pub fn mqtt_connect(
    host: &str,
    port: u16,
    client_id: &str,
    user: Option<&str>,
    pass: Option<&str>,
    timeout_ms: u32,
) -> Result<(), &'static str> {
    require_ready()?;
    let (use_tls, clean_host) = if let Some(h) = host.strip_prefix("mqtts://") {
        (true, h)
    } else if let Some(h) = host.strip_prefix("mqtt://") {
        (false, h)
    } else {
        (port == 8883, host)
    };
    if clean_host.is_empty() || port == 0 {
        return Err("invalid MQTT broker host or port");
    }
    let target_ip = resolve_host(clean_host, timeout_ms.min(5000))?;

    // Always tear down any existing plaintext or TLS MQTT session first.
    {
        let _g = acquire_net();
        if let Some(eng) = unsafe { engine_mut().as_mut() } {
            eng.close_mqtt_socket();
        }
    }
    #[cfg(feature = "tls")]
    tls::mqtts_close();

    if use_tls {
        #[cfg(feature = "tls")]
        {
            return tls::mqtts_connect(
                clean_host, target_ip, port, client_id, user, pass, timeout_ms,
            );
        }
        #[cfg(not(feature = "tls"))]
        {
            let _ = (target_ip, client_id, user, pass, timeout_ms);
            return Err("MQTTS/TLS disabled in this build (enable Cargo feature 'tls')");
        }
    }

    let local_port = ephemeral_port();
    let cid = if client_id.is_empty() {
        "moly-node"
    } else {
        client_id
    };
    let keepalive_s = 30u16;
    let connect_pkt = mqtt_codec::encode_connect(cid, user, pass, keepalive_s);

    {
        let _g = acquire_net();
        let eng = unsafe { engine_mut().as_mut() }.ok_or("network stack not initialized")?;

        let rx_buf = tcp::SocketBuffer::new(vec![0u8; 2048]);
        let tx_buf = tcp::SocketBuffer::new(vec![0u8; 1024]);
        let mut sock = tcp::Socket::new(rx_buf, tx_buf);
        sock.connect(
            eng.iface.context(),
            (IpAddress::Ipv4(target_ip), port),
            local_port,
        )
        .map_err(|_| "MQTT TCP connect failed")?;
        let handle = eng.sockets.add(sock);

        let mut tx_q = VecDeque::with_capacity(connect_pkt.len());
        tx_q.extend(connect_pkt.iter().copied());

        eng.mqtt = Some(MqttSession {
            handle,
            broker: String::from(clean_host),
            port,
            client_id: String::from(cid),
            connected: false,
            connack_rc: None,
            last_suback: None,
            tx_queue: tx_q,
            rx_stream: Vec::new(),
            inbox: VecDeque::new(),
            last_activity_us: hal::now_us(),
            keepalive_s,
            next_pkt_id: 1,
        });
        eng.poll_once();
    }

    let deadline = hal::now_us().saturating_add((timeout_ms.max(3000) as u64) * 1_000);
    while hal::now_us() < deadline {
        if uart::take_ctrl_c() {
            let _ = mqtt_close();
            return Err("interrupted (Ctrl+C)");
        }
        let state = {
            let _g = acquire_net();
            if let Some(eng) = unsafe { engine_mut().as_mut() } {
                eng.poll_once();
                match eng.mqtt.as_ref() {
                    Some(m) => {
                        if let Some(rc) = m.connack_rc {
                            Some(if rc == 0 {
                                Ok(())
                            } else {
                                Err("MQTT broker rejected CONNECT (check credentials/client_id)")
                            })
                        } else if eng.sockets.get::<tcp::Socket>(m.handle).state()
                            == tcp::State::Closed
                        {
                            Some(Err("MQTT broker closed TCP connection"))
                        } else {
                            None
                        }
                    }
                    None => Some(Err("MQTT session closed")),
                }
            } else {
                Some(Err("network stack not initialized"))
            }
        };
        if let Some(res) = state {
            if res.is_err() {
                let _ = mqtt_close();
            }
            return res;
        }
        task::sleep_until_us(hal::now_us().saturating_add(15_000));
    }

    let _ = mqtt_close();
    Err("MQTT connect timeout")
}

pub fn mqtt_publish(topic: &str, payload: &[u8], retain: bool) -> Result<(), &'static str> {
    if topic.is_empty() {
        return Err("MQTT topic cannot be empty");
    }
    #[cfg(feature = "tls")]
    if tls::mqtts_is_active() {
        return tls::mqtts_publish(topic, payload, retain);
    }
    let pkt = mqtt_codec::encode_publish_qos0(topic, payload, retain);
    {
        let _g = acquire_net();
        let eng = unsafe { engine_mut().as_mut() }.ok_or("network stack not initialized")?;
        let m = eng.mqtt.as_mut().ok_or("MQTT not connected")?;
        if !m.connected {
            return Err("MQTT not connected");
        }
        m.tx_queue.extend(pkt.iter().copied());
        eng.poll_once();
    }
    let deadline = hal::now_us().saturating_add(400_000);
    while hal::now_us() < deadline {
        let flushed = {
            let _g = acquire_net();
            if let Some(eng) = unsafe { engine_mut().as_mut() } {
                eng.poll_once();
                eng.mqtt
                    .as_ref()
                    .map(|m| m.tx_queue.is_empty())
                    .unwrap_or(true)
            } else {
                true
            }
        };
        if flushed {
            break;
        }
        task::sleep_until_us(hal::now_us().saturating_add(10_000));
    }
    Ok(())
}

pub fn mqtt_subscribe(topic: &str) -> Result<(), &'static str> {
    if topic.is_empty() {
        return Err("MQTT topic cannot be empty");
    }
    #[cfg(feature = "tls")]
    if tls::mqtts_is_active() {
        return tls::mqtts_subscribe(topic);
    }
    let expected_id = {
        let _g = acquire_net();
        let eng = unsafe { engine_mut().as_mut() }.ok_or("network stack not initialized")?;
        let m = eng.mqtt.as_mut().ok_or("MQTT not connected")?;
        if !m.connected {
            return Err("MQTT not connected");
        }
        let pid = m.next_pkt_id;
        m.next_pkt_id = m.next_pkt_id.wrapping_add(1).max(1);
        m.last_suback = None;
        let pkt = mqtt_codec::encode_subscribe(pid, topic);
        m.tx_queue.extend(pkt.iter().copied());
        eng.poll_once();
        pid
    };

    let deadline = hal::now_us().saturating_add(4_000_000);
    while hal::now_us() < deadline {
        if uart::take_ctrl_c() {
            return Err("interrupted (Ctrl+C)");
        }
        let ack = {
            let _g = acquire_net();
            if let Some(eng) = unsafe { engine_mut().as_mut() } {
                eng.poll_once();
                eng.mqtt.as_ref().and_then(|m| m.last_suback)
            } else {
                return Err("network stack not initialized");
            }
        };
        if let Some((pid, code)) = ack {
            if pid == expected_id {
                return if code == 0x80 {
                    Err("MQTT broker rejected SUBSCRIBE")
                } else {
                    Ok(())
                };
            }
        }
        task::sleep_until_us(hal::now_us().saturating_add(15_000));
    }
    Err("MQTT SUBACK timeout")
}

pub fn mqtt_recv(timeout_ms: u32) -> Result<Option<(String, String)>, &'static str> {
    #[cfg(feature = "tls")]
    if tls::mqtts_is_active() {
        return tls::mqtts_recv(timeout_ms);
    }
    let deadline = hal::now_us().saturating_add((timeout_ms as u64) * 1_000);
    loop {
        if uart::take_ctrl_c() {
            return Err("interrupted (Ctrl+C)");
        }
        let item = {
            let _g = acquire_net();
            let eng = unsafe { engine_mut().as_mut() }.ok_or("network stack not initialized")?;
            eng.poll_once();
            let m = eng.mqtt.as_mut().ok_or("MQTT not connected")?;
            if let Some(msg) = m.inbox.pop_front() {
                Some(msg)
            } else if !m.connected {
                return Err("MQTT connection lost");
            } else {
                None
            }
        };
        if item.is_some() {
            return Ok(item);
        }
        if hal::now_us() >= deadline {
            return Ok(None);
        }
        let wake = hal::now_us().saturating_add(20_000).min(deadline);
        let _ = task::wait_event_until(wake, || false);
    }
}

pub fn mqtt_close() -> Result<(), &'static str> {
    #[cfg(feature = "tls")]
    tls::mqtts_close();
    let _g = acquire_net();
    if let Some(eng) = unsafe { engine_mut().as_mut() } {
        if let Some(m) = eng.mqtt.as_mut() {
            if m.connected {
                let disc = mqtt_codec::encode_disconnect();
                m.tx_queue.extend(disc.iter().copied());
                eng.poll_once();
            }
        }
        eng.close_mqtt_socket();
    }
    Ok(())
}

pub fn mqtt_status() -> MqttStatus {
    #[cfg(feature = "tls")]
    if let Some(st) = tls::mqtts_status() {
        return st;
    }
    let _g = acquire_net();
    if let Some(eng) = unsafe { engine_ref().as_ref() } {
        if let Some(m) = eng.mqtt.as_ref() {
            return MqttStatus {
                connected: m.connected,
                broker: m.broker.clone(),
                port: m.port,
                client_id: m.client_id.clone(),
                inbox_len: m.inbox.len(),
            };
        }
    }
    MqttStatus {
        connected: false,
        broker: String::new(),
        port: 0,
        client_id: String::new(),
        inbox_len: 0,
    }
}
