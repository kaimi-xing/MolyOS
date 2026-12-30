#!/usr/bin/env python3
"""
Moly OS v1.6.0 — Real-Silicon MolyTrace 1000 Hz WCET / Jitter & Perfetto Export Suite.

Measures real-silicon 1000 Hz preemptive tick jitter (P50 / P95 / P99 / Max in us)
across 3 workloads on all physical hardware boards:
  A. Idle baseline (no user workloads, WFI sleep)
  B. Normal 50 Hz sensor/telemetry .mapp concurrent workload (moly-50hz-node.mapp)
  C. Adversarial uncooperative infinite-loop .mapp preemption (adv-inf-loop.mapp)

Also exports standard Perfetto / Chrome Trace Event JSON files into
`benchmarks/results/traces/` for direct Gantt-chart & histogram rendering.
"""

import argparse
import base64
import json
import math
import pathlib
import re
import statistics
import time
import zlib
import serial

ANSI = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")
ROOT = pathlib.Path(__file__).resolve().parent.parent
BIN_DIR = ROOT / "benchmarks" / "adversarial" / "bin"
RES_DIR = ROOT / "benchmarks" / "results"
TRACE_DIR = RES_DIR / "traces"
TRACE_DIR.mkdir(parents=True, exist_ok=True)


def strip_ansi(s: str) -> str:
    return ANSI.sub("", s)


def open_board(port: str, kind: str) -> serial.Serial:
    ser = serial.Serial()
    ser.port = port
    ser.baudrate = 115200
    ser.timeout = 0.005
    ser.write_timeout = 2.0
    if kind == "esp32c3":
        ser.dtr = False
        ser.rts = False
    elif kind == "nrf52840":
        ser.dtr = True
        ser.rts = True
    ser.open()
    time.sleep(0.25)
    ser.reset_input_buffer()
    return ser


def read_until(ser: serial.Serial, pat: str, timeout: float = 8.0):
    buf = ""
    end = time.time() + timeout
    while time.time() < end:
        n = ser.in_waiting
        chunk = ser.read(n if n > 0 else 1)
        if chunk:
            buf += chunk.decode("utf-8", errors="replace")
            if pat in strip_ansi(buf):
                return True, strip_ansi(buf)
    return pat in strip_ansi(buf), strip_ansi(buf)


def cmd(ser: serial.Serial, c: str, wait: str = "moly> ", timeout: float = 8.0):
    ser.write((c + "\r").encode("ascii"))
    ser.flush()
    return read_until(ser, wait, timeout=timeout)


def parse_trace_status(out: str) -> dict:
    res = {}
    m = re.search(
        r"1000 Hz Tick:\s*(\d+)\s*samples\s*\|\s*min=(\d+)\s*us\s*\|\s*max=(\d+)\s*us\s*\|\s*max_jitter=(\d+)\s*us",
        out,
    )
    if m:
        res["hw_samples"] = int(m.group(1))
        res["hw_min_us"] = int(m.group(2))
        res["hw_max_us"] = int(m.group(3))
        res["hw_max_jitter_us"] = int(m.group(4))
    return res


def dump_perfetto(ser: serial.Serial, out_path: pathlib.Path) -> dict:
    ok, out = cmd(ser, "trace dump", wait="moly> ", timeout=12.0)
    m = re.search(r"MOLY_TRACE_BEGIN\s*(\{.*?\})\s*MOLY_TRACE_END", out, re.S)
    if not m:
        return {"events": 0, "parse_ok": False}
    raw_json = m.group(1)
    data = json.loads(raw_json)
    out_path.write_text(json.dumps(data, indent=2), encoding="utf-8")

    # Compute P50 / P95 / P99 / Max tick jitter directly from `tick` events (`args.dt_us`)
    events = data.get("traceEvents", [])
    intervals = []
    jitters = []
    for e in events:
        if e.get("name") == "tick":
            dt = e.get("args", {}).get("dt_us", 0)
            if 0 < dt < 50_000:
                intervals.append(dt)
                jitters.append(abs(dt - 1000))
    if not intervals:
        tick_ts = sorted(e["ts"] for e in events if e.get("name") == "tick")
        for a, b in zip(tick_ts, tick_ts[1:]):
            dt = b - a
            if 0 < dt < 50_000:
                intervals.append(dt)
                jitters.append(abs(dt - 1000))

    stats = {"events": len(events), "tick_intervals": len(intervals), "parse_ok": True, "file": str(out_path.name)}
    if jitters:
        sj = sorted(jitters)
        def pct(p):
            idx = min(len(sj) - 1, max(0, int(math.ceil(p * len(sj)) - 1)))
            return sj[idx]
        stats.update({
            "p50_jitter_us": pct(0.50),
            "p95_jitter_us": pct(0.95),
            "p99_jitter_us": pct(0.99),
            "max_jitter_us": max(sj),
            "mean_jitter_us": round(statistics.mean(sj), 2),
            "min_dt_us": min(intervals),
            "max_dt_us": max(intervals),
        })
    return stats


def upload_to_molyfs(ser: serial.Serial, name: str, raw: bytes) -> bool:
    ok_r, _ = cmd(ser, f"fs upload {name}", wait="MFS_UPLOAD_READY", timeout=4.0)
    if not ok_r:
        return False
    b64 = base64.b64encode(raw).decode("ascii")
    for i in range(0, len(b64), 60):
        ser.write((b64[i : i + 60] + "\r").encode("ascii"))
        ser.flush()
        time.sleep(0.010)
    crc = zlib.crc32(raw) & 0xFFFFFFFF
    ok_e, out_e = cmd(ser, f"EOF {crc:08X}", wait="moly> ", timeout=6.0)
    return ok_e and ("MFS_UPLOAD_OK" in out_e)


def stream_mapp_bg_or_fg(ser: serial.Serial, name: str, raw: bytes, cancel_after_s: float = 0.0):
    ok_r, out_r = cmd(ser, f"mapp stream {name}", wait="MAPP_STREAM_READY", timeout=4.0)
    if not ok_r:
        return False, out_r
    b64 = base64.b64encode(raw).decode("ascii")
    for i in range(0, len(b64), 60):
        ser.write((b64[i : i + 60] + "\r").encode("ascii"))
        ser.flush()
        time.sleep(0.010)
    crc = zlib.crc32(raw) & 0xFFFFFFFF
    ser.write(f"EOF {crc:08X}\r".encode("ascii"))
    ser.flush()
    if cancel_after_s > 0.0:
        time.sleep(cancel_after_s)
        ser.write(b"\x03")
        ser.flush()
    return read_until(ser, "moly> ", timeout=10.0)


def measure_board(kind: str, port: str, label: str, has_fs: bool):
    print(f"\n==================== MOLYTRACE JITTER SUITE: {kind} ({port}) ====================", flush=True)
    ser = open_board(port, kind)
    cmd(ser, "", timeout=1.5)
    res = {"board": kind, "port": port, "label": label, "scenarios": {}}

    # Scenario A: Idle Baseline (2.0 s pure WFI + 1000 Hz tick)
    cmd(ser, "trace start")
    time.sleep(2.0)
    cmd(ser, "trace stop")
    _, st_a = cmd(ser, "trace status")
    hw_a = parse_trace_status(st_a)
    dump_a = dump_perfetto(ser, TRACE_DIR / f"{kind}_idle.perfetto.json")
    res["scenarios"]["idle_baseline"] = {**hw_a, **dump_a}
    print(f"  [A. Idle Baseline]    hw={hw_a} | dump_p50={dump_a.get('p50_jitter_us')} p99={dump_a.get('p99_jitter_us')} max={dump_a.get('max_jitter_us')} us", flush=True)

    # Scenario B: Normal 50 Hz sensor/telemetry .mapp
    node_bytes = (BIN_DIR / "moly-50hz-node.mapp").read_bytes()
    if has_fs:
        upload_to_molyfs(ser, "b50.mapp", node_bytes)
        cmd(ser, "trace start")
        _, out_b = cmd(ser, "mapp exec b50.mapp", timeout=14.0)
        cmd(ser, "trace stop")
    else:
        # Stream first, start trace right inside? On RAM-only boards, measure trace across the full stream+run,
        # AND extract the in-sandbox 50 Hz self-measured jitter directly from [bench-50hz] output!
        cmd(ser, "trace start")
        _, out_b = stream_mapp_bg_or_fg(ser, "b50.mapp", node_bytes)
        cmd(ser, "trace stop")
    _, st_b = cmd(ser, "trace status")
    hw_b = parse_trace_status(st_b)
    dump_b = dump_perfetto(ser, TRACE_DIR / f"{kind}_normal_mapp.perfetto.json")
    m50 = re.search(r"\[bench-50hz\][^\r\n]+", out_b)
    bench50_line = m50.group(0).strip() if m50 else ""
    res["scenarios"]["normal_mapp_50hz"] = {**hw_b, **dump_b, "bench_50hz_line": bench50_line}
    print(f"  [B. Normal 50Hz mapp] hw={hw_b} | dump_p50={dump_b.get('p50_jitter_us')} p99={dump_b.get('p99_jitter_us')} max={dump_b.get('max_jitter_us')} us | {bench50_line}", flush=True)

    # Scenario C: Malicious infinite-loop .mapp preemption (100% CPU hot loop)
    inf_bytes = (BIN_DIR / "adv-inf-loop.mapp").read_bytes()
    if has_fs:
        upload_to_molyfs(ser, "binf.mapp", inf_bytes)
        _, sp_out = cmd(ser, "run binf.mapp", timeout=4.0)
        m_tid = re.search(r"#(\d+)", sp_out)
        bg_tid = int(m_tid.group(1)) if m_tid else None
        time.sleep(0.1)
        cmd(ser, "trace start")
        time.sleep(1.5)
        cmd(ser, "trace stop")
        if bg_tid is not None:
            cmd(ser, f"kill {bg_tid}", timeout=3.0)
        cmd(ser, "rm b50.mapp", timeout=2.0)
        cmd(ser, "rm binf.mapp", timeout=2.0)
    else:
        cmd(ser, "trace start")
        stream_mapp_bg_or_fg(ser, "binf.mapp", inf_bytes, cancel_after_s=1.2)
        cmd(ser, "trace stop")
    _, st_c = cmd(ser, "trace status")
    hw_c = parse_trace_status(st_c)
    dump_c = dump_perfetto(ser, TRACE_DIR / f"{kind}_inf_loop_mapp.perfetto.json")
    res["scenarios"]["malicious_inf_loop_mapp"] = {**hw_c, **dump_c}
    print(f"  [C. Malicious DoS]    hw={hw_c} | dump_p50={dump_c.get('p50_jitter_us')} p99={dump_c.get('p99_jitter_us')} max={dump_c.get('max_jitter_us')} us", flush=True)

    ser.close()
    return res


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--esp32", default="COM9")
    parser.add_argument("--pico", default="COM10")
    parser.add_argument("--nrf", default="COM13")
    args = parser.parse_args()

    all_res = {
        "timestamp": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "boards": {},
    }
    configs = [
        ("esp32c3", args.esp32, "Seeed XIAO ESP32-C3 (RISC-V 32 @ 160 MHz)", True),
        ("pico-wh", args.pico, "Raspberry Pi Pico WH (ARM Cortex-M0+ @ 125 MHz)", False),
        ("nrf52840", args.nrf, "Seeed XIAO BLE nRF52840 (ARM Cortex-M4F @ 64 MHz)", False),
    ]
    for kind, port, label, has_fs in configs:
        all_res["boards"][kind] = measure_board(kind, port, label, has_fs)

    out_json = RES_DIR / "jitter_results.json"
    out_json.write_text(json.dumps(all_res, indent=2, ensure_ascii=False), encoding="utf-8")
    print(f"\nSaved full MolyTrace jitter results -> {out_json}", flush=True)


if __name__ == "__main__":
    main()
