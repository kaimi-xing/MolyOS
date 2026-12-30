//! Fair 50 Hz (20 ms period) Sensor Sampling & Telemetry Reporting Benchmark (.mapp)
//!
//! Runs unmodified across ESP32-C3 (RV32), Pico WH (ARMv6-M), and XIAO nRF52840 (ARMv7-M).
//! Measures exact microsecond loop period jitter across 100 consecutive 50 Hz cycles (2.0 s).
#![no_std]
#![forbid(unsafe_code)]

use moly_sdk::{adc, board, evt, println, sys, time};

moly_sdk::app!(main);

const PERIOD_US: u64 = 20_000; // 50 Hz
const SAMPLES: u32 = 100;      // 2.0 seconds

fn main() -> i32 {
    let has_adc = board::has_cap(board::caps::ADC);
    let mut prev_us = time::now_us();
    let mut min_dt: u64 = u64::MAX;
    let mut max_dt: u64 = 0;
    let mut max_jitter: u64 = 0;
    let mut sum_mv: u64 = 0;
    let mut sum_jitter: u64 = 0;

    for i in 0..SAMPLES {
        let target_us = prev_us.saturating_add(PERIOD_US);
        // Sleep in 1 ms steps up to target, avoiding busy-wait
        loop {
            let now = time::now_us();
            if now >= target_us {
                break;
            }
            let rem_ms = ((target_us - now) / 1000) as u32;
            if rem_ms > 0 {
                if time::sleep_ms(rem_ms) {
                    return -1;
                }
            } else {
                break;
            }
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
        if jit > max_jitter {
            max_jitter = jit;
        }
        sum_jitter += jit;

        let mv = if has_adc {
            adc::read_mv(3).unwrap_or(0) as u64
        } else {
            (sys::rand_u32() % 3300) as u64
        };
        sum_mv += mv;

        if (i + 1) % 50 == 0 {
            let avg_mv = (sum_mv / ((i + 1) as u64)) as i64;
            evt::kv_i64("bench_50hz", "avg_mv", avg_mv);
        }
    }

    let mean_jitter = sum_jitter / (SAMPLES as u64);
    println!(
        "[bench-50hz] n={} | min_dt={}us max_dt={}us | mean_jitter={}us max_jitter={}us | avg_mv={}",
        SAMPLES,
        min_dt,
        max_dt,
        mean_jitter,
        max_jitter,
        sum_mv / (SAMPLES as u64)
    );
    0
}
