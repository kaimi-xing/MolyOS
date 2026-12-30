"""
Symmetric 50 Hz (20,000 us period) Realistic Light-Workload Sensor Telemetry Benchmark
for MicroPython on ESP32-C3 (1:1 apples-to-apples baseline against Moly OS `.mapp`).

Matches `benchmarks/compare_esp32c3/moly-50hz-node/src/lib.rs` 1:1:
  - 200 samples at 50 Hz (20,000 us period, 4.0 s total)
  - Exact period alignment: coarse `sleep_ms` down to <= 2 ms, then `sleep_us(rem)`
    (zero artificial 1 ms early-exit quantization!)
  - Realistic light per-tick IoT telemetry workload:
      1. Read GPIO3 ADC (11 dB attenuation, 0..3100 mV)
      2. Update 16-sample sliding window (avg, min, max)
      3. Format realistic JSON telemetry frame & compute FNV-1a 32-bit checksum
      4. Retain latest 8 formatted JSON frames in an in-memory batch ring
      5. Emit 1 Hz summary JSON line every 50 ticks
  - Reports full percentile jitter distribution: P50 / P95 / P99 / Max / Mean.
"""

import gc
import json
import time
from machine import ADC, Pin

PERIOD_US = 20_000
SAMPLES = 200


def fnv1a_32(data):
    h = 2166136261
    for b in data:
        h = ((h ^ b) * 16777619) & 0xFFFFFFFF
    return h


def run_benchmark():
    adc = ADC(Pin(3))
    adc.atten(ADC.ATTN_11DB)
    gc.collect()
    free_before = gc.mem_free()

    win = [0] * 16
    batch = [None] * 8
    jits = []
    min_dt = 10**9
    max_dt = 0
    sum_mv = 0
    chk_acc = 0

    prev = time.ticks_us()
    for i in range(SAMPLES):
        target = time.ticks_add(prev, PERIOD_US)
        rem = time.ticks_diff(target, time.ticks_us())
        if rem > 2500:
            time.sleep_ms((rem - 2000) // 1000)
        rem = time.ticks_diff(target, time.ticks_us())
        if rem > 0:
            time.sleep_us(rem)
        now = time.ticks_us()
        dt = time.ticks_diff(now, prev)
        prev = target

        if dt < min_dt:
            min_dt = dt
        if dt > max_dt:
            max_dt = dt
        jits.append(abs(dt - PERIOD_US))

        # Realistic light IoT telemetry workload (identical logic to Moly OS `.mapp`):
        mv = adc.read_uv() // 1000
        win[i & 15] = mv
        wlen = 16 if i >= 15 else (i + 1)
        wsum = 0
        wmin = 99999
        wmax = 0
        for k in range(wlen):
            v = win[k]
            wsum += v
            if v < wmin:
                wmin = v
            if v > wmax:
                wmax = v
        wavg = wsum // wlen
        sum_mv += mv

        # Idiomatic MicroPython telemetry JSON serialization + 8-frame batch ring
        rec = json.dumps({
            "seq": i,
            "ts": now,
            "mv": mv,
            "avg": wavg,
            "min": wmin,
            "max": wmax,
            "node": "esp32c3",
            "unit": "mV",
        })
        batch[i & 7] = rec
        chk_acc = (chk_acc ^ fnv1a_32(rec.encode("utf-8"))) & 0xFFFFFFFF

        if (i + 1) % 50 == 0:
            avg_mv = sum_mv // (i + 1)
            print('{"ts_us":%d,"topic":"bench_50hz","avg_mv":%d,"chk":"%08x"}' % (now, avg_mv, chk_acc))

    jits.sort()
    n = len(jits)
    p50 = jits[n // 2]
    p95 = jits[(n * 95) // 100]
    p99 = jits[(n * 99) // 100]
    jmax = jits[-1]
    jmean = sum(jits) // n
    free_after = gc.mem_free()

    print(
        "[micropython-50hz] n=%d | min_dt=%dus max_dt=%dus | p50=%dus p95=%dus p99=%dus max=%dus mean=%dus | avg_mv=%d | free_ram=%dB | free_after=%dB"
        % (n, min_dt, max_dt, p50, p95, p99, jmax, jmean, sum_mv // n, free_before, free_after)
    )


if __name__ == "__main__":
    run_benchmark()
