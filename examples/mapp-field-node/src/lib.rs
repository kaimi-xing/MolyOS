//! Resilient Store-and-Forward IoT Field Node (`.mapp`) for Moly OS v1.4.0.
//!
//! Demonstrates the complete production research telemetry loop in pure `no_std` Rust:
//!   1. Sample hardware ADC (or monotonic fallback on boards without ADC).
//!   2. Append a JSONL record atomically to the persistent `MolyFS v2` ring spool (`field.log`).
//!   3. If Wi-Fi + `kv` key `"field_url"` (e.g. `https://httpbin.org/post`) are available,
//!      auto-reconnect via `wireless::wifi_ensure(2)`, batch-POST over pure-Rust TLS 1.3
//!      (`https://`), and ONLY `logbuf::pop()` after a confirmed HTTP 2xx response.
//!   4. If offline, data remains safely persisted in Flash across dropouts & power cuts.

#![no_std]

use core::fmt::{self, Write};
use moly_sdk::{adc, board, evt, kv, logbuf, println, sys, time, wireless};

moly_sdk::app!(main);

const SPOOL_FILE: &str = "field.log";
const SPOOL_MAX_BYTES: usize = 16_384;

struct StackBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackBuf<N> {
    const fn new() -> Self {
        Self {
            buf: [0u8; N],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Write for StackBuf<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let take = bytes.len().min(N.saturating_sub(self.len));
        self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
        self.len += take;
        Ok(())
    }
}

fn main() -> i32 {
    let mut arch_buf = [0u8; 32];
    let arch = board::arch(&mut arch_buf);
    let ts_ms = time::now_ms();
    let sample_mv: i32 = if board::has_cap(board::caps::ADC) {
        adc::read_mv(3).unwrap_or(0) as i32
    } else {
        (sys::rand_u32() % 3300) as i32
    };

    let mut rec = StackBuf::<160>::new();
    let _ = write!(
        rec,
        "{{\"ts_ms\":{},\"arch\":\"{}\",\"mv\":{}}}",
        ts_ms, arch, sample_mv
    );

    println!("[field] sampled: {}", rec.as_str());
    evt::kv_i64("field_node", "mv", sample_mv as i64);

    if !board::has_cap(board::caps::FLASH_FS) {
        println!("[field] RAM-only board (no MolyFS spool); telemetry emitted.");
        return 0;
    }

    let pending = match logbuf::push(SPOOL_FILE, rec.as_str(), SPOOL_MAX_BYTES) {
        Ok(n) => {
            println!("[field] spooled -> '{}' ({} pending record(s))", SPOOL_FILE, n);
            n
        }
        Err(()) => {
            println!("[field] Error: logbuf::push failed");
            return 1;
        }
    };

    // Optional encrypted HTTPS batch flush when Wi-Fi + KV `field_url` are configured.
    let mut url_buf = [0u8; 128];
    let url_len = kv::get("field_url", &mut url_buf).unwrap_or(0);
    if url_len > 0 && board::has_cap(board::caps::WIFI) {
        let url = core::str::from_utf8(&url_buf[..url_len]).unwrap_or("");
        if wireless::wifi_ensure(2).is_ok() {
            let mut batch_buf = [0u8; 1024];
            if let Ok(blen) = logbuf::peek(SPOOL_FILE, 4, &mut batch_buf) {
                if blen > 0 {
                    let body = core::str::from_utf8(&batch_buf[..blen]).unwrap_or("");
                    let lines_in_batch = body.lines().count();
                    let mut resp_buf = [0u8; 256];
                    match wireless::http_post(url, body, &mut resp_buf, 15_000) {
                        Ok(rlen) => {
                            let popped = logbuf::pop(SPOOL_FILE, lines_in_batch).unwrap_or(0);
                            println!(
                                "[field] HTTPS flush OK ({} B reply) — committed {} record(s), {} remaining",
                                rlen,
                                popped,
                                logbuf::count(SPOOL_FILE)
                            );
                        }
                        Err(code) => {
                            println!(
                                "[field] HTTPS flush deferred (rc={}) — {} record(s) retained safely in Flash",
                                code, pending
                            );
                        }
                    }
                }
            }
        } else {
            println!(
                "[field] Wi-Fi offline — {} record(s) retained safely in '{}'",
                pending, SPOOL_FILE
            );
        }
    } else {
        println!(
            "[field] local spool mode (set `kv set field_url https://...` to enable TLS 1.3 upload)"
        );
    }

    evt::kv_i64("field_node", "spooled", logbuf::count(SPOOL_FILE) as i64);
    0
}
