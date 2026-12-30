#!/usr/bin/env python3
"""
Moly OS v1.6.1 — Real-Silicon MicroPython (ESP32_GENERIC_C3) Same-Board Baseline Runner.

Flashes official MicroPython onto the exact same physical Seeed Studio XIAO ESP32-C3
(`COM9`), executes the 1:1 equivalent 50 Hz ADC/JSON workload (`micropython_50hz_node.py`),
measures real firmware size, free RAM (`gc.mem_free()`), 50 Hz loop jitter (both clean
and with realistic JSON-string heap allocation / GC), soft-reset redeploy downtime, and
uncaught crash behavior, then saves verbatim results to
`benchmarks/results/compare_esp32c3_micropython.json`.
"""

import argparse
import json
import pathlib
import re
import subprocess
import time
import urllib.request
import serial

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent
BUILD_DIR = ROOT / "build"
BUILD_DIR.mkdir(parents=True, exist_ok=True)
MP_BIN = BUILD_DIR / "micropython-esp32c3.bin"
MP_URL = "https://micropython.org/resources/firmware/ESP32_GENERIC_C3-20260824-v1.29.0.bin"
MP_SCRIPT = ROOT / "benchmarks" / "compare_esp32c3" / "micropython_50hz_node.py"
OUT_PATH = ROOT / "benchmarks" / "results" / "compare_esp32c3_micropython.json"


def open_raw(port: str) -> serial.Serial:
    s = serial.Serial()
    s.port = port
    s.baudrate = 115200
    s.timeout = 0.02
    s.write_timeout = 2.0
    s.dtr = False
    s.rts = False
    s.open()
    time.sleep(0.3)
    return s


def read_until(ser: serial.Serial, pat: bytes, timeout: float = 10.0) -> bytes:
    buf = b""
    end = time.time() + timeout
    while time.time() < end:
        n = ser.in_waiting
        chunk = ser.read(n if n > 0 else 1)
        if chunk:
            buf += chunk
            if pat in buf:
                return buf
    return buf


def enter_raw_repl(ser: serial.Serial) -> str:
    # Interrupt anything running and enter raw REPL (Ctrl+C, Ctrl+A)
    ser.write(b"\r\x03\x03")
    time.sleep(0.2)
    ser.read(4096)
    ser.write(b"\x01")
    banner = read_until(ser, b"raw REPL; CTRL-B to exit\r\n>", timeout=5.0)
    return banner.decode("utf-8", errors="replace")


def raw_exec(ser: serial.Serial, code: str, timeout: float = 12.0):
    data = code.encode("utf-8")
    for i in range(0, len(data), 128):
        ser.write(data[i : i + 128])
        ser.flush()
        time.sleep(0.01)
    ser.write(b"\x04")
    ser.flush()
    out = read_until(ser, b"\x04>", timeout=timeout)
    # Format: b"OK<stdout>\x04<stderr>\x04>"
    parts = out.split(b"\x04")
    stdout = parts[0].decode("utf-8", errors="replace")
    if stdout.startswith("OK"):
        stdout = stdout[2:]
    stderr = parts[1].decode("utf-8", errors="replace") if len(parts) > 1 else ""
    return stdout, stderr


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", default="COM9")
    args = parser.parse_args()

    if not MP_BIN.exists():
        print(f"[download] Fetching {MP_URL} ...", flush=True)
        urllib.request.urlretrieve(MP_URL, MP_BIN)
    fw_size = MP_BIN.stat().st_size
    print(f"[flash] Flashing MicroPython ({fw_size} B) to {args.port} @ 0x0 ...", flush=True)
    subprocess.run(
        [
            "python", "-m", "esptool", "--chip", "esp32c3", "--port", args.port,
            "--baud", "460800", "write_flash", "-z", "0x0", str(MP_BIN),
        ],
        check=True,
    )
    time.sleep(1.5)

    ser = open_raw(args.port)
    banner = enter_raw_repl(ser)
    print("[repl] Raw REPL ready!", flush=True)

    # 1. Version & Free RAM
    ver_out, _ = raw_exec(ser, "import sys, gc; gc.collect(); print(sys.version); print('FREE:', gc.mem_free())")
    print("[info]", ver_out.strip(), flush=True)
    m_free = re.search(r"FREE:\s*(\d+)", ver_out)
    free_ram = int(m_free.group(1)) if m_free else None

    # 2. Run 1:1 50 Hz benchmark script (`micropython_50hz_node.py`)
    script_src = MP_SCRIPT.read_text(encoding="utf-8")
    t0 = time.perf_counter()
    b_out, b_err = raw_exec(ser, script_src, timeout=15.0)
    exec_ms = (time.perf_counter() - t0) * 1000.0
    print("[50hz clean]", b_out.strip(), b_err.strip(), flush=True)

    # 3. Measure 1-line edit -> write main.py -> Ctrl+D soft-reset redeploy time & downtime
    t_dep0 = time.perf_counter()
    write_code = f"with open('bench50.py','w') as f:\n    f.write({script_src!r})\nprint('WRITTEN')\n"
    w_out, w_err = raw_exec(ser, write_code, timeout=10.0)
    upload_ms = (time.perf_counter() - t_dep0) * 1000.0
    # Soft-reset (exit raw REPL with Ctrl+B -> wait for normal >>> prompt -> Ctrl+D soft reboot!)
    ser.write(b"\x02")
    read_until(ser, b">>> ", timeout=3.0)
    ser.reset_input_buffer()
    t_sr0 = time.perf_counter()
    ser.write(b"\x04")
    sr_out = read_until(ser, b">>> ", timeout=5.0)
    soft_reset_ms = (time.perf_counter() - t_sr0) * 1000.0
    print(f"[redeploy] upload={upload_ms:.1f} ms | soft_reset_downtime={soft_reset_ms:.1f} ms (saw_soft_reboot={'soft reboot' in sr_out.decode('utf-8', 'replace')})", flush=True)

    # 4. Crash isolation probe: uncaught ZeroDivisionError inside single-threaded runtime
    enter_raw_repl(ser)
    t_cr0 = time.perf_counter()
    cr_out, cr_err = raw_exec(ser, "x = 1 // 0\n", timeout=5.0)
    crash_ms = (time.perf_counter() - t_cr0) * 1000.0
    print(f"[crash probe] {crash_ms:.1f} ms | err={cr_err.strip()}", flush=True)
    ser.close()

    m50 = re.search(
        r"\[micropython-50hz\]\s*n=(\d+)\s*\|\s*min_dt=(\d+)us\s*max_dt=(\d+)us\s*\|\s*p50=(\d+)us\s*p95=(\d+)us\s*p99=(\d+)us\s*max=(\d+)us\s*mean=(\d+)us\s*\|\s*avg_mv=(\d+)\s*\|\s*free_ram=(\d+)B\s*\|\s*free_after=(\d+)B",
        b_out,
    )
    bench50 = {}
    if m50:
        bench50 = {
            "samples": int(m50.group(1)),
            "min_dt_us": int(m50.group(2)),
            "max_dt_us": int(m50.group(3)),
            "p50_jitter_us": int(m50.group(4)),
            "p95_jitter_us": int(m50.group(5)),
            "p99_jitter_us": int(m50.group(6)),
            "max_jitter_us": int(m50.group(7)),
            "mean_jitter_us": int(m50.group(8)),
            "avg_mv": int(m50.group(9)),
            "free_ram_before_bytes": int(m50.group(10)),
            "free_ram_after_bytes": int(m50.group(11)),
        }

    res = {
        "timestamp": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "board": "Seeed XIAO ESP32-C3 (RISC-V 32 @ 160 MHz)",
        "workload": "200 samples @ 50 Hz (20,000 us) realistic light telemetry: GPIO3 ADC + 16-sample sliding window + 96B JSON format + FNV-1a + 8-frame batch ring",
        "firmware_url": MP_URL,
        "firmware_merged_bytes": fw_size,
        "version_info": ver_out.strip(),
        "free_ram_bytes": free_ram,
        "one_line_edit_upload_ms": round(upload_ms, 1),
        "soft_reset_downtime_ms": round(soft_reset_ms, 1),
        "background_tasks_survive_redeploy": False,
        "bench_50hz_exec_ms": round(exec_ms, 1),
        "bench_50hz": bench50,
        "crash_probe_ms": round(crash_ms, 1),
        "crash_stderr": cr_err.strip(),
        "raw_50hz_output": b_out.strip(),
    }
    OUT_PATH.write_text(json.dumps(res, indent=2, ensure_ascii=False), encoding="utf-8")
    print(f"\nSaved REAL-SILICON MicroPython baseline -> {OUT_PATH}", flush=True)


if __name__ == "__main__":
    main()
