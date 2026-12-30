//! Symmetric 50 Hz (20,000 us period) Realistic Light-Workload Sensor Telemetry Benchmark (.mapp)
//!
//! Matches `benchmarks/compare_esp32c3/micropython_50hz_node.py` 1:1:
//! - 200 samples at 50 Hz (20,000 us period, 4.0 s total)
//! - Exact period alignment: coarse `time::sleep_ms` down to <= 2 ms, then sub-ms target wait
//! - Realistic light per-tick IoT workload:
//!     1. Read GPIO3 ADC (mV)
//!     2. Update 16-sample sliding window (avg, min, max)
//!     3. Format realistic JSON telemetry frame & compute FNV-1a 32-bit checksum
//!     4. Retain latest 8 formatted JSON frames in an in-memory batch ring
//!     5. Emit 1 Hz summary JSON line every 50 ticks
//! - Reports full percentile jitter distribution: P50 / P95 / P99 / Max / Mean.
#![no_std]
#![forbid(unsafe_code)]

use moly_sdk::{adc, board, evt, println, sys, time};

moly_sdk::app!(main);

const PERIOD_US: u64 = 20_000; // 50 Hz
const SAMPLES: usize = 200;    // 4.0 seconds

struct FrameBuf {
    buf: [u8; 128],
    len: usize,
}

impl FrameBuf {
    const fn new() -> Self {
        Self {
            buf: [0u8; 128],
            len: 0,
        }
    }

    fn clear(&mut self) {
        self.len = 0;
    }

    fn push_str(&mut self, s: &str) {
        let rem = self.buf.len().saturating_sub(self.len);
        let take = s.len().min(rem);
        self.buf[self.len..self.len + take].copy_from_slice(&s.as_bytes()[..take]);
        self.len += take;
    }

    fn push_u64(&mut self, mut v: u64) {
        let mut tmp = [0u8; 20];
        let mut n = 0;
        loop {
            tmp[n] = b'0' + (v % 10) as u8;
            v /= 10;
            n += 1;
            if v == 0 {
                break;
            }
        }
        while n > 0 && self.len < self.buf.len() {
            n -= 1;
            self.buf[self.len] = tmp[n];
            self.len += 1;
        }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

fn fnv1a_32(data: &[u8]) -> u32 {
    let mut h: u32 = 2_166_136_261;
    for &b in data {
        h ^= b as u32;
        h = h.wrapping_mul(16_777_619);
    }
    h
}

fn sort_u32(arr: &mut [u32]) {
    let n = arr.len();
    let mut i = 1;
    while i < n {
        let key = arr[i];
        let mut j = i;
        while j > 0 && arr[j - 1] > key {
            arr[j] = arr[j - 1];
            j -= 1;
        }
        arr[j] = key;
        i += 1;
    }
}

fn main() -> i32 {
    let has_adc = board::has_cap(board::caps::ADC);
    let mut win = [0u32; 16];
    let mut batch = [[0u8; 128]; 8];
    let mut jits = [0u32; SAMPLES];
    let mut frame = FrameBuf::new();

    let mut min_dt: u64 = u64::MAX;
    let mut max_dt: u64 = 0;
    let mut sum_mv: u64 = 0;
    let mut sum_jitter: u64 = 0;
    let mut chk_acc: u32 = 0;

    let mut prev_us = time::now_us();
    for i in 0..SAMPLES {
        let target_us = prev_us.saturating_add(PERIOD_US);
        let now0 = time::now_us();
        if target_us > now0.saturating_add(2_500) {
            let coarse_ms = ((target_us - now0 - 2_000) / 1_000) as u32;
            if coarse_ms > 0 && time::sleep_ms(coarse_ms) {
                return -1;
            }
        }
        while time::now_us() < target_us {
            // Final sub-millisecond alignment (identical to MicroPython `time.sleep_us(rem)`)
        }
        let now = time::now_us();
        let dt = now.saturating_sub(prev_us);
        prev_us = target_us;

        if dt < min_dt {
            min_dt = dt;
        }
        if dt > max_dt {
            max_dt = dt;
        }
        let jit = dt.abs_diff(PERIOD_US);
        jits[i] = jit.min(u32::MAX as u64) as u32;
        sum_jitter += jit;

        // Realistic light IoT telemetry workload (identical logic to MicroPython baseline)
        let mv = if has_adc {
            adc::read_mv(3).unwrap_or(0) as u32
        } else {
            sys::rand_u32() % 3300
        };
        win[i & 15] = mv;
        let wlen = if i >= 15 { 16 } else { i + 1 };
        let mut wsum: u32 = 0;
        let mut wmin: u32 = u32::MAX;
        let mut wmax: u32 = 0;
        for k in 0..wlen {
            let v = win[k];
            wsum += v;
            if v < wmin {
                wmin = v;
            }
            if v > wmax {
                wmax = v;
            }
        }
        let wavg = wsum / (wlen as u32);
        sum_mv += mv as u64;

        frame.clear();
        frame.push_str("{\"seq\":");
        frame.push_u64(i as u64);
        frame.push_str(",\"ts\":");
        frame.push_u64(now);
        frame.push_str(",\"mv\":");
        frame.push_u64(mv as u64);
        frame.push_str(",\"avg\":");
        frame.push_u64(wavg as u64);
        frame.push_str(",\"min\":");
        frame.push_u64(wmin as u64);
        frame.push_str(",\"max\":");
        frame.push_u64(wmax as u64);
        frame.push_str(",\"node\":\"esp32c3\",\"unit\":\"mV\"}");
        let fb = frame.as_bytes();
        batch[i & 7][..fb.len()].copy_from_slice(fb);
        chk_acc ^= fnv1a_32(fb);

        if (i + 1) % 50 == 0 {
            let avg_mv = (sum_mv / ((i + 1) as u64)) as i64;
            evt::kv_i64("bench_50hz", "avg_mv", avg_mv);
        }
    }

    sort_u32(&mut jits);
    let p50 = jits[SAMPLES / 2];
    let p95 = jits[(SAMPLES * 95) / 100];
    let p99 = jits[(SAMPLES * 99) / 100];
    let jmax = jits[SAMPLES - 1];
    let jmean = sum_jitter / (SAMPLES as u64);

    println!(
        "[bench-50hz] n={} | min_dt={}us max_dt={}us | p50={}us p95={}us p99={}us max={}us mean={}us | avg_mv={} | chk={:08x}",
        SAMPLES,
        min_dt,
        max_dt,
        p50,
        p95,
        p99,
        jmax,
        jmean,
        sum_mv / (SAMPLES as u64),
        chk_acc
    );
    0
}
