//! Pure `no_std` Rust TLS 1.3 transport for HTTPS and MQTTS (`embedded-tls`).
//!
//! Zero C libraries (no mbedTLS, no OpenSSL), zero external dependencies in `moly-core`,
//! and zero idle RAM overhead: TLS 1.3 record buffers (`16,640 B` RX + `4,096 B` TX) are
//! dynamically borrowed from the kernel heap only for the lifetime of an active HTTPS call
//! or MQTTS session and immediately returned on drop.

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::mem::ManuallyDrop;
use core::sync::atomic::{AtomicBool, Ordering};

use embedded_io::{ErrorKind, ErrorType, Read, Write};
use embedded_tls::blocking::{TlsConfig, TlsConnection, TlsContext};
use embedded_tls::{Aes128GcmSha256, TlsError, UnsecureProvider};
use rand_core::{CryptoRng, RngCore};

use moly_core::hal::{self, MqttStatus};
use moly_core::task;
use moly_core::uart;

use smoltcp::iface::SocketHandle;
use smoltcp::socket::tcp;
use smoltcp::wire::{IpAddress, Ipv4Address};

use crate::mqtt_codec::{self, MqttEvent};
use crate::{acquire_net, engine_mut, ephemeral_port};

/// Maximum TLS 1.3 encrypted record buffer size required by RFC 8446 / `embedded-tls`.
const TLS_READ_BUF_SIZE: usize = 16_640;
/// Outgoing TLS 1.3 record buffer (large writes split cleanly across records).
const TLS_WRITE_BUF_SIZE: usize = 4_096;
/// Maximum HTTP response payload accepted over HTTPS (`8 KiB` for JSON/OTA scripts).
const MAX_HTTPS_BYTES: usize = 8192;
const MAX_MQTTS_INBOX: usize = 16;

// ---------------------------------------------------------------------------
// 1. Hardware TRNG Adapter (`rand_core::RngCore + CryptoRng`)
// ---------------------------------------------------------------------------

struct HwRng;

impl RngCore for HwRng {
    fn next_u32(&mut self) -> u32 {
        hal::hw_rand_u32()
    }

    fn next_u64(&mut self) -> u64 {
        ((hal::hw_rand_u32() as u64) << 32) | (hal::hw_rand_u32() as u64)
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        let mut i = 0;
        while i < dest.len() {
            let r = hal::hw_rand_u32().to_le_bytes();
            let take = (dest.len() - i).min(4);
            dest[i..i + take].copy_from_slice(&r[..take]);
            i += take;
        }
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

impl CryptoRng for HwRng {}

// ---------------------------------------------------------------------------
// 2. Blocking `embedded-io` Adapter Over `smoltcp` TCP Socket
// ---------------------------------------------------------------------------

struct SmolTcpStream {
    handle: SocketHandle,
    first_byte_deadline_us: u64,
    record_deadline_us: u64,
    started_record: bool,
    check_ctrl_c: bool,
}

impl SmolTcpStream {
    fn new(handle: SocketHandle, deadline_us: u64, check_ctrl_c: bool) -> Self {
        Self {
            handle,
            first_byte_deadline_us: deadline_us,
            record_deadline_us: deadline_us,
            started_record: false,
            check_ctrl_c,
        }
    }
}

impl ErrorType for SmolTcpStream {
    type Error = ErrorKind;
}

impl Read for SmolTcpStream {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if self.check_ctrl_c && uart::take_ctrl_c() {
                return Err(ErrorKind::Interrupted);
            }
            let step = {
                let _g = acquire_net();
                if let Some(eng) = unsafe { engine_mut().as_mut() } {
                    eng.poll_once();
                    let sock = eng.sockets.get_mut::<tcp::Socket>(self.handle);
                    if sock.can_recv() {
                        match sock.recv_slice(buf) {
                            Ok(n) if n > 0 => {
                                eng.poll_once();
                                Some(Ok(n))
                            }
                            Ok(_) => None,
                            Err(_) => Some(Ok(0)),
                        }
                    } else if !sock.may_recv()
                        || sock.state() == tcp::State::Closed
                        || sock.state() == tcp::State::CloseWait
                    {
                        Some(Ok(0))
                    } else {
                        None
                    }
                } else {
                    Some(Err(ErrorKind::NotConnected))
                }
            };

            if let Some(res) = step {
                if let Ok(n) = res {
                    if n > 0 {
                        self.started_record = true;
                    }
                }
                return res;
            }

            let now = hal::now_us();
            let dl = if self.started_record {
                self.record_deadline_us
            } else {
                self.first_byte_deadline_us
            };
            if now >= dl {
                return Err(ErrorKind::TimedOut);
            }
            let wake = now.saturating_add(10_000).min(dl);
            task::sleep_until_us(wake);
        }
    }
}

impl Write for SmolTcpStream {
    fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if self.check_ctrl_c && uart::take_ctrl_c() {
                return Err(ErrorKind::Interrupted);
            }
            let step = {
                let _g = acquire_net();
                if let Some(eng) = unsafe { engine_mut().as_mut() } {
                    eng.poll_once();
                    let sock = eng.sockets.get_mut::<tcp::Socket>(self.handle);
                    if sock.can_send() {
                        match sock.send_slice(buf) {
                            Ok(n) if n > 0 => {
                                eng.poll_once();
                                Some(Ok(n))
                            }
                            Ok(_) => None,
                            Err(_) => Some(Err(ErrorKind::BrokenPipe)),
                        }
                    } else if !sock.may_send() || sock.state() == tcp::State::Closed {
                        Some(Err(ErrorKind::BrokenPipe))
                    } else {
                        None
                    }
                } else {
                    Some(Err(ErrorKind::NotConnected))
                }
            };

            if let Some(res) = step {
                return res;
            }

            let now = hal::now_us();
            if now >= self.record_deadline_us {
                return Err(ErrorKind::TimedOut);
            }
            let wake = now.saturating_add(10_000).min(self.record_deadline_us);
            task::sleep_until_us(wake);
        }
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        loop {
            if self.check_ctrl_c && uart::take_ctrl_c() {
                return Err(ErrorKind::Interrupted);
            }
            let done = {
                let _g = acquire_net();
                if let Some(eng) = unsafe { engine_mut().as_mut() } {
                    eng.poll_once();
                    let sock = eng.sockets.get_mut::<tcp::Socket>(self.handle);
                    if sock.send_queue() == 0 {
                        Some(Ok(()))
                    } else if sock.state() == tcp::State::Closed {
                        Some(Err(ErrorKind::BrokenPipe))
                    } else {
                        None
                    }
                } else {
                    Some(Err(ErrorKind::NotConnected))
                }
            };

            if let Some(res) = done {
                return res;
            }

            let now = hal::now_us();
            if now >= self.record_deadline_us {
                return Err(ErrorKind::TimedOut);
            }
            let wake = now.saturating_add(5_000).min(self.record_deadline_us);
            task::sleep_until_us(wake);
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Socket Helper & Error Mapping
// ---------------------------------------------------------------------------

struct SocketCleanupGuard {
    handle: Option<SocketHandle>,
}

impl SocketCleanupGuard {
    fn new(handle: SocketHandle) -> Self {
        Self {
            handle: Some(handle),
        }
    }

    fn disarm(&mut self) -> SocketHandle {
        self.handle.take().expect("socket already disarmed")
    }
}

impl Drop for SocketCleanupGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            abort_and_remove_socket(handle);
        }
    }
}

fn abort_and_remove_socket(handle: SocketHandle) {
    let _g = acquire_net();
    if let Some(eng) = unsafe { engine_mut().as_mut() } {
        let sock = eng.sockets.get_mut::<tcp::Socket>(handle);
        sock.abort();
        eng.poll_once();
        eng.sockets.remove(handle);
    }
}

fn open_tcp_socket(
    target_ip: Ipv4Address,
    port: u16,
    deadline_us: u64,
) -> Result<SocketHandle, &'static str> {
    let local_port = ephemeral_port();
    let handle = {
        let _g = acquire_net();
        let eng = unsafe { engine_mut().as_mut() }.ok_or("network stack not initialized")?;
        let rx_buf = tcp::SocketBuffer::new(vec![0u8; 4096]);
        let tx_buf = tcp::SocketBuffer::new(vec![0u8; 2048]);
        let mut sock = tcp::Socket::new(rx_buf, tx_buf);
        sock.connect(eng.iface.context(), (IpAddress::Ipv4(target_ip), port), local_port)
            .map_err(|_| "TLS TCP connect failed")?;
        let h = eng.sockets.add(sock);
        eng.poll_once();
        h
    };

    let mut guard = SocketCleanupGuard::new(handle);

    while hal::now_us() < deadline_us {
        if uart::take_ctrl_c() {
            return Err("interrupted (Ctrl+C)");
        }
        let state = {
            let _g = acquire_net();
            if let Some(eng) = unsafe { engine_mut().as_mut() } {
                eng.poll_once();
                let sock = eng.sockets.get::<tcp::Socket>(handle);
                match sock.state() {
                    tcp::State::Established => Some(Ok(())),
                    tcp::State::Closed => Some(Err("TLS TCP connection refused")),
                    _ => None,
                }
            } else {
                Some(Err("network stack not initialized"))
            }
        };
        if let Some(res) = state {
            res?;
            return Ok(guard.disarm());
        }
        task::sleep_until_us(hal::now_us().saturating_add(10_000).min(deadline_us));
    }

    Err("TLS TCP connect timeout")
}

fn map_tls_err(err: TlsError) -> &'static str {
    match err {
        TlsError::Io(ErrorKind::Interrupted) => "interrupted (Ctrl+C)",
        TlsError::Io(ErrorKind::TimedOut) => "TLS I/O timeout",
        TlsError::Io(ErrorKind::BrokenPipe) | TlsError::ConnectionClosed => {
            "TLS peer closed connection"
        }
        TlsError::InsufficientSpace => "TLS record buffer overflow",
        TlsError::InvalidHandshake | TlsError::Unimplemented => {
            "TLS 1.3 handshake rejected (server may require TLS 1.2 or unsupported cipher)"
        }
        TlsError::InvalidSignature | TlsError::InvalidCertificate => {
            "TLS certificate/signature error"
        }
        TlsError::OutOfMemory => "TLS out of heap memory",
        _ => "TLS 1.3 protocol error",
    }
}

/// Returns `true` if a complete HTTP/1.1 response with a `Content-Length` header has arrived.
fn is_http_complete(raw: &[u8]) -> bool {
    let Some(hdr_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let Ok(hdrs) = core::str::from_utf8(&raw[..hdr_end]) else {
        return false;
    };
    for line in hdrs.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                if let Ok(expected) = v.trim().parse::<usize>() {
                    return raw.len() >= hdr_end + 4 + expected;
                }
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------
// 4. HTTPS (HTTP/1.1 over TLS 1.3)
// ---------------------------------------------------------------------------

pub fn https_request(
    host: &str,
    target_ip: Ipv4Address,
    port: u16,
    req_bytes: &[u8],
    timeout_ms: u32,
) -> Result<Vec<u8>, &'static str> {
    let deadline = hal::now_us().saturating_add((timeout_ms.max(5000) as u64) * 1_000);
    let handle = open_tcp_socket(target_ip, port, deadline)?;
    let _sock_guard = SocketCleanupGuard::new(handle);

    let mut read_buf = vec![0u8; TLS_READ_BUF_SIZE];
    let mut write_buf = vec![0u8; TLS_WRITE_BUF_SIZE];

    let stream = SmolTcpStream::new(handle, deadline, true);
    let mut tls: Box<TlsConnection<'_, SmolTcpStream, Aes128GcmSha256>> =
        Box::new(TlsConnection::new(stream, &mut read_buf, &mut write_buf));

    let config = TlsConfig::new()
        .with_server_name(host)
        .enable_rsa_signatures();
    let provider = UnsecureProvider::new::<Aes128GcmSha256>(HwRng);

    tls.open(TlsContext::new(&config, provider))
        .map_err(map_tls_err)?;

    // Send HTTP/1.1 request over encrypted TLS 1.3 channel.
    let mut off = 0usize;
    while off < req_bytes.len() {
        let n = tls.write(&req_bytes[off..]).map_err(map_tls_err)?;
        if n == 0 {
            return Err("TLS write stalled");
        }
        off += n;
    }
    tls.flush().map_err(map_tls_err)?;

    // Receive decrypted response until peer closes, Content-Length satisfied, or cap reached.
    let mut raw: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 512];
    while raw.len() < MAX_HTTPS_BYTES {
        let want = (MAX_HTTPS_BYTES - raw.len()).min(tmp.len());
        match tls.read(&mut tmp[..want]) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&tmp[..n]);
                if is_http_complete(&raw) {
                    break;
                }
            }
            Err(TlsError::ConnectionClosed) => break,
            Err(TlsError::IoError) if !raw.is_empty() => break,
            Err(TlsError::Io(ErrorKind::TimedOut)) if !raw.is_empty() => break,
            Err(e) => return Err(map_tls_err(e)),
        }
    }

    let _ = tls.close();

    if raw.is_empty() {
        return Err("HTTPS request timed out (no response)");
    }
    Ok(raw)
}

/// Stream a large HTTPS (TLS 1.3) response body (e.g., 1 MiB kernel OTA image) chunk-by-chunk
/// without buffering the entire payload in SRAM.
pub fn https_download_stream(
    host: &str,
    target_ip: Ipv4Address,
    port: u16,
    req_bytes: &[u8],
    timeout_ms: u32,
    on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), &'static str>,
) -> Result<u32, &'static str> {
    let deadline = hal::now_us().saturating_add((timeout_ms.max(30_000) as u64) * 1_000);
    let handle = open_tcp_socket(target_ip, port, deadline)?;
    let _sock_guard = SocketCleanupGuard::new(handle);

    let mut read_buf = vec![0u8; TLS_READ_BUF_SIZE];
    let mut write_buf = vec![0u8; TLS_WRITE_BUF_SIZE];
    let stream = SmolTcpStream::new(handle, deadline, true);
    let mut tls: Box<TlsConnection<'_, SmolTcpStream, Aes128GcmSha256>> =
        Box::new(TlsConnection::new(stream, &mut read_buf, &mut write_buf));

    let config = TlsConfig::new()
        .with_server_name(host)
        .enable_rsa_signatures();
    let provider = UnsecureProvider::new::<Aes128GcmSha256>(HwRng);
    tls.open(TlsContext::new(&config, provider))
        .map_err(map_tls_err)?;

    let mut off = 0usize;
    while off < req_bytes.len() {
        let n = tls.write(&req_bytes[off..]).map_err(map_tls_err)?;
        if n == 0 {
            return Err("TLS write stalled");
        }
        off += n;
    }
    tls.flush().map_err(map_tls_err)?;

    let mut hdr_buf: Vec<u8> = Vec::with_capacity(512);
    let mut headers_done = false;
    let mut expected_len: Option<u32> = None;
    let mut total_body: u32 = 0;
    let mut tmp = [0u8; 512];

    loop {
        match tls.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                if !headers_done {
                    hdr_buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = hdr_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let hdr_str = core::str::from_utf8(&hdr_buf[..pos]).unwrap_or("");
                        let status: u16 = hdr_str
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .and_then(|c| c.parse().ok())
                            .unwrap_or(0);
                        if status != 200 {
                            return Err("HTTPS OTA returned non-200 status");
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
                            on_chunk(body_part)?;
                            total_body = total_body.saturating_add(body_part.len() as u32);
                        }
                        hdr_buf.clear();
                        hdr_buf.shrink_to_fit();
                    } else if hdr_buf.len() > 4096 {
                        return Err("HTTPS response headers too large");
                    }
                } else {
                    on_chunk(&tmp[..n])?;
                    total_body = total_body.saturating_add(n as u32);
                }
                if let Some(exp) = expected_len {
                    if total_body >= exp {
                        break;
                    }
                }
            }
            Err(TlsError::ConnectionClosed) => break,
            Err(TlsError::IoError) if total_body > 0 => break,
            Err(e) => return Err(map_tls_err(e)),
        }
    }

    let _ = tls.close();
    if !headers_done || total_body == 0 {
        return Err("HTTPS OTA stream returned empty payload");
    }
    Ok(total_body)
}

// ---------------------------------------------------------------------------
// 5. MQTTS (MQTT 3.1.1 over Persistent TLS 1.3 Session)
// ---------------------------------------------------------------------------

/// Shared deadline state for the active persistent MQTTS session (always accessed under `MQTTS_BUSY`).
struct MqttsDeadlines(UnsafeCell<(u64, u64)>);
unsafe impl Sync for MqttsDeadlines {}

static MQTTS_DL: MqttsDeadlines = MqttsDeadlines(UnsafeCell::new((0, 0)));
static MQTTS_IN_RECORD: AtomicBool = AtomicBool::new(false);

#[inline]
fn set_mqtts_deadlines(first_byte_us: u64, record_us: u64) {
    unsafe {
        *MQTTS_DL.0.get() = (first_byte_us, record_us);
    }
}

#[inline]
fn get_mqtts_deadlines() -> (u64, u64) {
    unsafe { *MQTTS_DL.0.get() }
}

struct MqttsTcpStream {
    handle: SocketHandle,
}

impl ErrorType for MqttsTcpStream {
    type Error = ErrorKind;
}

impl Read for MqttsTcpStream {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if uart::take_ctrl_c() {
                return Err(ErrorKind::Interrupted);
            }
            let step = {
                let _g = acquire_net();
                if let Some(eng) = unsafe { engine_mut().as_mut() } {
                    eng.poll_once();
                    let sock = eng.sockets.get_mut::<tcp::Socket>(self.handle);
                    if sock.can_recv() {
                        match sock.recv_slice(buf) {
                            Ok(n) if n > 0 => {
                                eng.poll_once();
                                Some(Ok(n))
                            }
                            Ok(_) => None,
                            Err(_) => Some(Ok(0)),
                        }
                    } else if !sock.may_recv()
                        || sock.state() == tcp::State::Closed
                        || sock.state() == tcp::State::CloseWait
                    {
                        Some(Ok(0))
                    } else {
                        None
                    }
                } else {
                    Some(Err(ErrorKind::NotConnected))
                }
            };

            if let Some(res) = step {
                if let Ok(n) = res {
                    if n > 0 {
                        MQTTS_IN_RECORD.store(true, Ordering::Release);
                    }
                }
                return res;
            }

            let now = hal::now_us();
            let (first_dl, rec_dl) = get_mqtts_deadlines();
            let dl = if MQTTS_IN_RECORD.load(Ordering::Acquire) {
                rec_dl
            } else {
                first_dl
            };
            if now >= dl {
                return Err(ErrorKind::TimedOut);
            }
            let wake = now.saturating_add(10_000).min(dl);
            task::sleep_until_us(wake);
        }
    }
}

impl Write for MqttsTcpStream {
    fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if uart::take_ctrl_c() {
                return Err(ErrorKind::Interrupted);
            }
            let step = {
                let _g = acquire_net();
                if let Some(eng) = unsafe { engine_mut().as_mut() } {
                    eng.poll_once();
                    let sock = eng.sockets.get_mut::<tcp::Socket>(self.handle);
                    if sock.can_send() {
                        match sock.send_slice(buf) {
                            Ok(n) if n > 0 => {
                                eng.poll_once();
                                Some(Ok(n))
                            }
                            Ok(_) => None,
                            Err(_) => Some(Err(ErrorKind::BrokenPipe)),
                        }
                    } else if !sock.may_send() || sock.state() == tcp::State::Closed {
                        Some(Err(ErrorKind::BrokenPipe))
                    } else {
                        None
                    }
                } else {
                    Some(Err(ErrorKind::NotConnected))
                }
            };

            if let Some(res) = step {
                return res;
            }

            let now = hal::now_us();
            let (_, dl) = get_mqtts_deadlines();
            if now >= dl {
                return Err(ErrorKind::TimedOut);
            }
            let wake = now.saturating_add(10_000).min(dl);
            task::sleep_until_us(wake);
        }
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        loop {
            if uart::take_ctrl_c() {
                return Err(ErrorKind::Interrupted);
            }
            let done = {
                let _g = acquire_net();
                if let Some(eng) = unsafe { engine_mut().as_mut() } {
                    eng.poll_once();
                    let sock = eng.sockets.get_mut::<tcp::Socket>(self.handle);
                    if sock.send_queue() == 0 {
                        Some(Ok(()))
                    } else if sock.state() == tcp::State::Closed {
                        Some(Err(ErrorKind::BrokenPipe))
                    } else {
                        None
                    }
                } else {
                    Some(Err(ErrorKind::NotConnected))
                }
            };
            if let Some(res) = done {
                return res;
            }
            let now = hal::now_us();
            let (_, dl) = get_mqtts_deadlines();
            if now >= dl {
                return Err(ErrorKind::TimedOut);
            }
            task::sleep_until_us(now.saturating_add(5_000).min(dl));
        }
    }
}

struct OwnedMqttsConn {
    conn: ManuallyDrop<Box<TlsConnection<'static, MqttsTcpStream, Aes128GcmSha256>>>,
    read_buf: *mut [u8],
    write_buf: *mut [u8],
    handle: SocketHandle,
}

impl OwnedMqttsConn {
    fn open(
        host: &str,
        target_ip: Ipv4Address,
        port: u16,
        deadline_us: u64,
    ) -> Result<Self, &'static str> {
        let handle = open_tcp_socket(target_ip, port, deadline_us)?;
        let mut sock_guard = SocketCleanupGuard::new(handle);

        set_mqtts_deadlines(deadline_us, deadline_us);
        MQTTS_IN_RECORD.store(false, Ordering::Release);

        let read_raw = Box::into_raw(vec![0u8; TLS_READ_BUF_SIZE].into_boxed_slice());
        let write_raw = Box::into_raw(vec![0u8; TLS_WRITE_BUF_SIZE].into_boxed_slice());
        let read_slice: &'static mut [u8] = unsafe { &mut *read_raw };
        let write_slice: &'static mut [u8] = unsafe { &mut *write_raw };

        let mut conn = Box::new(TlsConnection::new(
            MqttsTcpStream { handle },
            read_slice,
            write_slice,
        ));

        let config = TlsConfig::new()
            .with_server_name(host)
            .enable_rsa_signatures();
        let provider = UnsecureProvider::new::<Aes128GcmSha256>(HwRng);

        if let Err(e) = conn.open(TlsContext::new(&config, provider)) {
            drop(conn);
            unsafe {
                drop(Box::from_raw(read_raw));
                drop(Box::from_raw(write_raw));
            }
            return Err(map_tls_err(e));
        }

        let disarmed_handle = sock_guard.disarm();
        Ok(Self {
            conn: ManuallyDrop::new(conn),
            read_buf: read_raw,
            write_buf: write_raw,
            handle: disarmed_handle,
        })
    }

    fn write_all_flush(&mut self, data: &[u8], timeout_us: u64) -> Result<(), &'static str> {
        let dl = hal::now_us().saturating_add(timeout_us);
        set_mqtts_deadlines(dl, dl);
        MQTTS_IN_RECORD.store(false, Ordering::Release);
        let mut off = 0usize;
        while off < data.len() {
            let n = self.conn.write(&data[off..]).map_err(map_tls_err)?;
            if n == 0 {
                return Err("MQTTS write stalled");
            }
            off += n;
        }
        self.conn.flush().map_err(map_tls_err)
    }

    fn read_once(&mut self, buf: &mut [u8], first_byte_wait_us: u64) -> Result<usize, TlsError> {
        let now = hal::now_us();
        let first_dl = now.saturating_add(first_byte_wait_us);
        let rec_dl = first_dl.max(now.saturating_add(3_000_000));
        set_mqtts_deadlines(first_dl, rec_dl);
        MQTTS_IN_RECORD.store(false, Ordering::Release);
        self.conn.read(buf)
    }
}

impl Drop for OwnedMqttsConn {
    fn drop(&mut self) {
        unsafe {
            ManuallyDrop::drop(&mut self.conn);
            drop(Box::from_raw(self.read_buf));
            drop(Box::from_raw(self.write_buf));
        }
        abort_and_remove_socket(self.handle);
    }
}

struct TlsMqttSession {
    tls: OwnedMqttsConn,
    broker: String,
    port: u16,
    client_id: String,
    connected: bool,
    connack_rc: Option<u8>,
    last_suback: Option<(u16, u8)>,
    rx_stream: Vec<u8>,
    inbox: VecDeque<(String, String)>,
    last_activity_us: u64,
    keepalive_s: u16,
    next_pkt_id: u16,
}

impl TlsMqttSession {
    fn drain_events(&mut self) -> Result<(), &'static str> {
        let mut acks: Vec<[u8; 4]> = Vec::new();
        while let Some(ev) = mqtt_codec::try_decode_one(&mut self.rx_stream) {
            match ev {
                MqttEvent::ConnAck(rc) => {
                    self.connack_rc = Some(rc);
                    if rc == 0 {
                        self.connected = true;
                    }
                }
                MqttEvent::SubAck { pkt_id, code } => {
                    self.last_suback = Some((pkt_id, code));
                }
                MqttEvent::Publish {
                    topic,
                    payload,
                    qos,
                    pkt_id,
                } => {
                    if qos == 1 {
                        if let Some(pid) = pkt_id {
                            acks.push(mqtt_codec::encode_puback(pid));
                        }
                    }
                    if self.inbox.len() >= MAX_MQTTS_INBOX {
                        self.inbox.pop_front();
                    }
                    self.inbox.push_back((topic, payload));
                }
                MqttEvent::PingResp | MqttEvent::Other => {}
            }
        }
        for ack in acks {
            self.tls.write_all_flush(&ack, 3_000_000)?;
            self.last_activity_us = hal::now_us();
        }
        Ok(())
    }

    fn maybe_keepalive(&mut self) -> Result<(), &'static str> {
        if !self.connected {
            return Ok(());
        }
        let now = hal::now_us();
        let interval = ((self.keepalive_s as u64).max(10) / 2) * 1_000_000;
        if now.saturating_sub(self.last_activity_us) >= interval {
            let ping = mqtt_codec::encode_pingreq();
            self.tls.write_all_flush(&ping, 3_000_000)?;
            self.last_activity_us = now;
        }
        Ok(())
    }

    fn pump_read(&mut self, wait_us: u64) -> Result<(), &'static str> {
        let mut tmp = [0u8; 512];
        match self.tls.read_once(&mut tmp, wait_us) {
            Ok(0) | Err(TlsError::ConnectionClosed) | Err(TlsError::IoError) => {
                self.connected = false;
                Err("MQTTS connection closed by broker")
            }
            Ok(n) => {
                self.rx_stream.extend_from_slice(&tmp[..n]);
                self.drain_events()
            }
            Err(TlsError::Io(ErrorKind::TimedOut)) => Ok(()),
            Err(e) => {
                self.connected = false;
                Err(map_tls_err(e))
            }
        }
    }
}

struct MqttsCell(UnsafeCell<Option<TlsMqttSession>>);
unsafe impl Sync for MqttsCell {}

static MQTTS_BUSY: AtomicBool = AtomicBool::new(false);
static MQTTS_ACTIVE: AtomicBool = AtomicBool::new(false);
static MQTTS_SESSION: MqttsCell = MqttsCell(UnsafeCell::new(None));

struct MqttsGuard;

fn acquire_mqtts() -> MqttsGuard {
    let _ = task::wait_event_until(u64::MAX, || {
        if !MQTTS_BUSY.load(Ordering::Acquire) {
            MQTTS_BUSY.store(true, Ordering::Release);
            true
        } else {
            false
        }
    });
    MqttsGuard
}

impl Drop for MqttsGuard {
    fn drop(&mut self) {
        MQTTS_BUSY.store(false, Ordering::Release);
        task::notify_event();
    }
}

#[inline]
unsafe fn mqtts_mut() -> &'static mut Option<TlsMqttSession> {
    &mut *MQTTS_SESSION.0.get()
}

pub fn mqtts_is_active() -> bool {
    MQTTS_ACTIVE.load(Ordering::Acquire)
}

pub fn mqtts_connect(
    host: &str,
    target_ip: Ipv4Address,
    port: u16,
    client_id: &str,
    user: Option<&str>,
    pass: Option<&str>,
    timeout_ms: u32,
) -> Result<(), &'static str> {
    let _g = acquire_mqtts();
    unsafe {
        *mqtts_mut() = None;
    }
    MQTTS_ACTIVE.store(false, Ordering::Release);

    let deadline = hal::now_us().saturating_add((timeout_ms.max(5000) as u64) * 1_000);
    let mut tls = OwnedMqttsConn::open(host, target_ip, port, deadline)?;

    let cid = if client_id.is_empty() {
        "moly-node"
    } else {
        client_id
    };
    let keepalive_s = 30u16;
    let connect_pkt = mqtt_codec::encode_connect(cid, user, pass, keepalive_s);
    let remain = deadline.saturating_sub(hal::now_us()).max(2_000_000);
    tls.write_all_flush(&connect_pkt, remain)?;

    let mut session = TlsMqttSession {
        tls,
        broker: String::from(host),
        port,
        client_id: String::from(cid),
        connected: false,
        connack_rc: None,
        last_suback: None,
        rx_stream: Vec::new(),
        inbox: VecDeque::new(),
        last_activity_us: hal::now_us(),
        keepalive_s,
        next_pkt_id: 1,
    };

    while hal::now_us() < deadline {
        let wait = deadline.saturating_sub(hal::now_us()).min(250_000);
        session.pump_read(wait)?;
        if let Some(rc) = session.connack_rc {
            if rc == 0 {
                unsafe {
                    *mqtts_mut() = Some(session);
                }
                MQTTS_ACTIVE.store(true, Ordering::Release);
                return Ok(());
            } else {
                return Err("MQTTS broker rejected CONNECT (check credentials/client_id)");
            }
        }
    }

    Err("MQTTS CONNACK timeout")
}

pub fn mqtts_publish(topic: &str, payload: &[u8], retain: bool) -> Result<(), &'static str> {
    let _g = acquire_mqtts();
    let Some(s) = (unsafe { mqtts_mut().as_mut() }) else {
        return Err("MQTTS not connected");
    };
    if !s.connected {
        return Err("MQTTS not connected");
    }
    let pkt = mqtt_codec::encode_publish_qos0(topic, payload, retain);
    if let Err(e) = s.tls.write_all_flush(&pkt, 4_000_000) {
        s.connected = false;
        unsafe {
            *mqtts_mut() = None;
        }
        MQTTS_ACTIVE.store(false, Ordering::Release);
        return Err(e);
    }
    s.last_activity_us = hal::now_us();
    Ok(())
}

pub fn mqtts_subscribe(topic: &str) -> Result<(), &'static str> {
    let _g = acquire_mqtts();
    let Some(s) = (unsafe { mqtts_mut().as_mut() }) else {
        return Err("MQTTS not connected");
    };
    if !s.connected {
        return Err("MQTTS not connected");
    }
    let pid = s.next_pkt_id;
    s.next_pkt_id = s.next_pkt_id.wrapping_add(1).max(1);
    s.last_suback = None;
    let pkt = mqtt_codec::encode_subscribe(pid, topic);
    s.tls.write_all_flush(&pkt, 4_000_000)?;
    s.last_activity_us = hal::now_us();

    let deadline = hal::now_us().saturating_add(4_000_000);
    while hal::now_us() < deadline {
        let wait = deadline.saturating_sub(hal::now_us()).min(200_000);
        s.pump_read(wait)?;
        if let Some((ack_id, code)) = s.last_suback {
            if ack_id == pid {
                return if code == 0x80 {
                    Err("MQTTS broker rejected SUBSCRIBE")
                } else {
                    Ok(())
                };
            }
        }
    }
    Err("MQTTS SUBACK timeout")
}

pub fn mqtts_recv(timeout_ms: u32) -> Result<Option<(String, String)>, &'static str> {
    let _g = acquire_mqtts();
    let Some(s) = (unsafe { mqtts_mut().as_mut() }) else {
        return Err("MQTTS not connected");
    };
    if let Some(msg) = s.inbox.pop_front() {
        return Ok(Some(msg));
    }
    if !s.connected {
        return Err("MQTTS connection lost");
    }

    let deadline = hal::now_us().saturating_add((timeout_ms as u64) * 1_000);
    loop {
        if let Err(e) = s.maybe_keepalive() {
            unsafe {
                *mqtts_mut() = None;
            }
            MQTTS_ACTIVE.store(false, Ordering::Release);
            return Err(e);
        }
        let now = hal::now_us();
        let wait = if now >= deadline {
            0
        } else {
            deadline.saturating_sub(now).min(200_000)
        };
        if let Err(e) = s.pump_read(wait) {
            unsafe {
                *mqtts_mut() = None;
            }
            MQTTS_ACTIVE.store(false, Ordering::Release);
            return Err(e);
        }
        if let Some(msg) = s.inbox.pop_front() {
            return Ok(Some(msg));
        }
        if hal::now_us() >= deadline {
            return Ok(None);
        }
    }
}

pub fn mqtts_close() {
    let _g = acquire_mqtts();
    if let Some(mut s) = unsafe { mqtts_mut().take() } {
        if s.connected {
            let disc = mqtt_codec::encode_disconnect();
            let _ = s.tls.write_all_flush(&disc, 1_000_000);
        }
        drop(s);
    }
    MQTTS_ACTIVE.store(false, Ordering::Release);
}

pub fn mqtts_status() -> Option<MqttStatus> {
    if !mqtts_is_active() {
        return None;
    }
    let _g = acquire_mqtts();
    unsafe { mqtts_mut().as_ref() }.map(|s| MqttStatus {
        connected: s.connected,
        broker: s.broker.clone(),
        port: s.port,
        client_id: s.client_id.clone(),
        inbox_len: s.inbox.len(),
    })
}
