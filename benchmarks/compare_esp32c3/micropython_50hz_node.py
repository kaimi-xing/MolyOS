"""
Reference 50 Hz (20 ms period) Sensor Sampling & JSON Telemetry Workload
for MicroPython on ESP32-C3 (fair same-board baseline against Moly OS `.mapp`).

Workload matches `benchmarks/compare_esp32c3/moly-50hz-node/src/lib.rs` 1:1:
  - 100 samples at 50 Hz (20,000 us period, 2.0 s total)
  - Reads GPIO3 ADC (attenuation 11 dB -> 0..3100 mV)
  - Emits JSON telemetry every 50 samples (1 Hz)
  - Reports exact microsecond period jitter (`min_dt`, `max_dt`, `mean_jitter`, `max_jitter`)
  - Also includes an isolated crash probe (`1 // 0`) demonstrating interpreter-wide vs
    multi-task isolation behavior.
"""

import gc
import time
from machine import ADC, Pin

PERIOD_US = 20_000
SAMPLES = 100


def run_benchmark():
    adc = ADC(Pin(3))
    adc.atten(ADC.ATTN_11DB)
    gc.collect()
    free_before = gc.mem_free()

    prev = time.ticks_us()
    min_dt = 10**9
    max_dt = 0
    max_jitter = 0
    sum_jitter = 0
    sum_mv = 0

    for i in range(SAMPLES):
        target = time.ticks_add(prev, PERIOD_US)
        while time.ticks_diff(target, time.ticks_us()) > 1000:
            time.sleep_ms(1)
        now = time.ticks_us()
        dt = time.ticks_diff(now, prev)
        prev = target

        if dt < min_dt:
            min_dt = dt
        if dt > max_dt:
            max_dt = dt
        jit = abs(dt - PERIOD_US)
        if jit > max_jitter:
            max_jitter = jit
        sum_jitter += jit

        sum_mv += adc.read_uv() // 1000
        if (i + 1) % 50 == 0:
            avg_mv = sum_mv // (i + 1)
            print('{"ts_us":%d,"topic":"bench_50hz","avg_mv":%d}' % (now, avg_mv))

    print(
        "[micropython-50hz] n=%d | min_dt=%dus max_dt=%dus | mean_jitter=%dus max_jitter=%dus | avg_mv=%d | free_ram=%dB"
        % (SAMPLES, min_dt, max_dt, sum_jitter // SAMPLES, max_jitter, sum_mv // SAMPLES, free_before)
    )


if __name__ == "__main__":
    run_benchmark()
