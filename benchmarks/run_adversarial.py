#!/usr/bin/env python3
"""
Moly OS v1.6.0 — Real-Silicon Adversarial Wasm32 Sandbox Benchmark Suite.

Runs all 6 adversarial / crashing .mapp test vectors across physical hardware
(ESP32-C3 RV32, Raspberry Pi Pico WH ARMv6-M, Seeed XIAO BLE nRF52840 ARMv7-M):
  1. Out-of-bounds linear memory read/write (adv-oob-mem.mapp)
  2. Infinite-loop CPU DoS + 256-step cancel poll abort (adv-inf-loop.mapp)
  3. Deep non-tail recursion stack overflow MAX_CALL_DEPTH=16 (adv-deep-rec.mapp)
  4. Integer divide-by-zero / Rust panic! abort (adv-div-zero.mapp)
  5. Forged illegal hostcall pointer/length (adv-bad-hostcall.mapp)
  6. Malformed Wasm32 header OOM bomb (17 B `n_params=0xFFFFFFFF` + 28 B `table_min=0x100000`)
  7. 100x consecutive on-chip crash-restart torture loop (ESP32-C3 MolyFS) +
     Shell-history-warmed heap leak verification (0 B delta) across all 3 boards.
"""

import argparse
import base64
import hashlib
import json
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
RES_DIR.mkdir(parents=True, exist_ok=True)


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


def read_until(ser: serial.Serial, pat: str, timeout: float = 6.0):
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


def cmd(ser: serial.Serial, c: str, wait: str = "moly> ", timeout: float = 6.0):
    ser.write((c + "\r").encode("ascii"))
    ser.flush()
    return read_until(ser, wait, timeout=timeout)


def parse_heap_used(mem_out: str):
    m = re.search(r"before:\s*(\d+)\s*B", mem_out)
    if m:
        return int(m.group(1))
    m2 = re.search(r"used:\s*(\d+)\s*B", mem_out)
    return int(m2.group(1)) if m2 else None


def stream_mapp(ser: serial.Serial, name: str, raw: bytes, cancel_after_s: float = 0.0):
    ok_r, out_r = cmd(ser, f"mapp stream {name}", wait="MAPP_STREAM_READY", timeout=4.0)
    if not ok_r:
        return False, 0.0, f"STREAM_READY_FAIL: {out_r}"
    b64 = base64.b64encode(raw).decode("ascii")
    for i in range(0, len(b64), 60):
        ser.write((b64[i : i + 60] + "\r").encode("ascii"))
        ser.flush()
        time.sleep(0.010)
    crc = zlib.crc32(raw) & 0xFFFFFFFF
    t_eof = time.perf_counter()
    ser.write(f"EOF {crc:08X}\r".encode("ascii"))
    ser.flush()
    if cancel_after_s > 0.0:
        time.sleep(cancel_after_s)
        t_cancel = time.perf_counter()
        ser.write(b"\x03")
        ser.flush()
        ok_e, out_e = read_until(ser, "moly> ", timeout=6.0)
        dt_ms = (time.perf_counter() - t_cancel) * 1000.0
        return ok_e, dt_ms, out_e
    ok_e, out_e = read_until(ser, "moly> ", timeout=8.0)
    dt_ms = (time.perf_counter() - t_eof) * 1000.0
    return ok_e, dt_ms, out_e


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


def extract_trap_line(out: str) -> str:
    for line in out.splitlines():
        s = line.strip()
        if any(k in s for k in ("Trap", "trap", "Error", "error", "MAPP_ERR", "cancel", "Cancel", "out of bounds", "stack", "divide", "unreachable")):
            return s
    return out.strip()[-160:]


def test_board(kind: str, port: str, label: str, has_fs: bool):
    print(f"\n==================== ADVERSARIAL SUITE: {kind} ({port}) ====================", flush=True)
    ser = open_board(port, kind)
    cmd(ser, "", timeout=1.5)
    # Clean any stale background task
    _, m0 = cmd(ser, "mem test", timeout=4.0)
    heap_before = parse_heap_used(m0)
    print(f"  [baseline mem test] PASS={'PASS' in m0} | heap_used={heap_before} B", flush=True)

    # Warm up the 24-entry Shell command history ring on EVERY board so before/after
    # heap delta measures strictly Wasm sandbox allocation hygiene (0 B expected).
    for i in range(28):
        cmd(ser, f"echo w{i:02d}", timeout=2.0)
    _, m0 = cmd(ser, "mem test", timeout=4.0)
    heap_before = parse_heap_used(m0)

    # Synthetic 17-byte malformed Wasm header (`n_params = 0xFFFFFFFF` LEB128)
    # and 18-byte `table_min = 0x100000` OOM bombs caught by v1.6.3 parser ceilings.
    malformed_params_bomb = bytes([
        0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00,
        0x01, 0x07, 0x01, 0x60, 0xFF, 0xFF, 0xFF, 0xFF, 0x0F,
    ])
    malformed_table_bomb = bytes([
        0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00,
        0x04, 0x06, 0x01, 0x70, 0x00, 0x80, 0x80, 0x40,
    ])

    vectors = [
        ("adv-oob-mem", "adv-oob-mem.mapp", 0.0, "Out-of-bounds linear memory read/write", None),
        ("adv-inf-loop", "adv-inf-loop.mapp", 0.5, "Uncooperative infinite-loop CPU DoS (256-step cancel)", None),
        ("adv-deep-rec", "adv-deep-rec.mapp", 0.0, "Deep non-tail recursion (MAX_CALL_DEPTH=16)", None),
        ("adv-div-zero", "adv-div-zero.mapp", 0.0, "Integer divide-by-zero / Rust panic! trap", None),
        ("adv-bad-hostcall", "adv-bad-hostcall.mapp", 0.0, "Forged illegal hostcall ptr/len past sandbox", None),
        ("adv-oom-params", "adv-oom-params.mapp", 0.0, "17 B malformed Wasm header n_params=0xFFFFFFFF OOM bomb", malformed_params_bomb),
        ("adv-oom-table", "adv-oom-table.mapp", 0.0, "16 B malformed Wasm header table_min=0x100000 OOM bomb", malformed_table_bomb),
    ]

    results = {
        "board": kind,
        "port": port,
        "label": label,
        "heap_before_bytes": heap_before,
        "vectors": {},
    }

    for vname, fname, cancel_s, desc, inline_raw in vectors:
        raw = inline_raw if inline_raw is not None else (BIN_DIR / fname).read_bytes()
        ok, dt_ms, out = stream_mapp(ser, fname, raw, cancel_after_s=cancel_s)
        trapped = ok and ("MAPP_OK" not in out) and ("MAPP_TRAP" in out or "MAPP_ERR" in out or "exceeds" in out or "Error" in out)
        # Verify kernel is 100% alive after trap
        ok_m, m_out = cmd(ser, "mem test", timeout=4.0)
        heap_now = parse_heap_used(m_out)
        mem_pass = "PASS" in m_out
        trap_msg = extract_trap_line(out)
        print(
            f"  [{vname:16s}] trapped={trapped} | teardown={dt_ms:6.1f} ms | mem_pass={mem_pass} (heap={heap_now} B) | {trap_msg}",
            flush=True,
        )
        results["vectors"][vname] = {
            "description": desc,
            "binary_bytes": len(raw),
            "sha256": hashlib.sha256(raw).hexdigest()[:16],
            "trapped": trapped,
            "teardown_ms": round(dt_ms, 2),
            "mem_pass": mem_pass,
            "heap_used_bytes": heap_now,
            "trap_message": trap_msg,
        }

    # Test #6: 100x consecutive crash-restart loop on ESP32-C3 MolyFS (on-chip zero-transfer timing!)
    if has_fs:
        print("\n  --- [Test #6] Uploading 4 crashing .mapp + adv-inf-loop to ESP32-C3 MolyFS ---", flush=True)
        crash_files = ["adv-oob-mem.mapp", "adv-deep-rec.mapp", "adv-div-zero.mapp", "adv-bad-hostcall.mapp"]
        short_map = {
            "adv-oob-mem.mapp": "t_oob.mapp",
            "adv-deep-rec.mapp": "t_rec.mapp",
            "adv-div-zero.mapp": "t_div.mapp",
            "adv-bad-hostcall.mapp": "t_abi.mapp",
        }
        for orig, short in short_map.items():
            ok_u = upload_to_molyfs(ser, short, (BIN_DIR / orig).read_bytes())
            print(f"    uploaded {short}: {ok_u}", flush=True)
        ok_inf = upload_to_molyfs(ser, "t_inf.mapp", (BIN_DIR / "adv-inf-loop.mapp").read_bytes())
        print(f"    uploaded t_inf.mapp: {ok_inf}", flush=True)

        # Also test background infinite-loop preemption + `kill <tid>`!
        _, sp_out = cmd(ser, "run t_inf.mapp", timeout=4.0)
        m_tid = re.search(r"#(\d+)", sp_out)
        bg_tid = int(m_tid.group(1)) if m_tid else None
        time.sleep(0.35)
        _, ps_out = cmd(ser, "ps", timeout=3.0)
        t_k0 = time.perf_counter()
        if bg_tid is not None:
            _, k_out = cmd(ser, f"kill {bg_tid}", timeout=3.0)
        else:
            k_out = "no tid"
        kill_ms = (time.perf_counter() - t_k0) * 1000.0
        time.sleep(0.1)
        _, m_bg = cmd(ser, "mem test", timeout=4.0)
        print(f"    [bg inf-loop kill] tid={bg_tid} | kill_cmd={kill_ms:.1f} ms | mem_pass={'PASS' in m_bg}", flush=True)
        results["bg_inf_loop_kill"] = {
            "tid": bg_tid,
            "kill_ms": round(kill_ms, 2),
            "ps_while_running": ps_out.strip(),
            "mem_pass": "PASS" in m_bg,
            "heap_used_bytes": parse_heap_used(m_bg),
        }

        # Warm up Shell history ring (24 slots) so heap delta measures pure Wasm sandbox leak
        shorts = list(short_map.values())
        for i in range(28):
            cmd(ser, f"mapp exec {shorts[i % len(shorts)]}", timeout=4.0)

        # Now run 100 consecutive on-chip crash-restart executions (`mapp exec`)!
        _, m_pre100 = cmd(ser, "mem test", timeout=4.0)
        heap_pre100 = parse_heap_used(m_pre100)
        latencies = []
        trapped_count = 0
        print("  --- Running 100x consecutive on-chip crash-restart loop on ESP32-C3 ---", flush=True)
        for i in range(100):
            fn = shorts[i % len(shorts)]
            t0 = time.perf_counter()
            ok_x, out_x = cmd(ser, f"mapp exec {fn}", timeout=4.0)
            dt_ms = (time.perf_counter() - t0) * 1000.0
            latencies.append(dt_ms)
            if ok_x and ("exited cleanly" not in out_x):
                trapped_count += 1
            if (i + 1) % 25 == 0:
                print(f"    progress: {i + 1}/100 trapped={trapped_count} (median={statistics.median(latencies):.1f} ms)", flush=True)

        _, m_post100 = cmd(ser, "mem test", timeout=4.0)
        heap_post100 = parse_heap_used(m_post100)
        leak_bytes = (heap_post100 - heap_pre100) if (heap_pre100 is not None and heap_post100 is not None) else None
        print(
            f"  [100x crash loop] {trapped_count}/100 intercepted | min={min(latencies):.1f} ms med={statistics.median(latencies):.1f} ms max={max(latencies):.1f} ms | leak={leak_bytes} B | mem_pass={'PASS' in m_post100}",
            flush=True,
        )
        results["crash_100x"] = {
            "iterations": 100,
            "intercepted": trapped_count,
            "intercept_rate_pct": round(trapped_count, 2),
            "min_ms": round(min(latencies), 2),
            "median_ms": round(statistics.median(latencies), 2),
            "p95_ms": round(sorted(latencies)[94], 2),
            "max_ms": round(max(latencies), 2),
            "heap_before_bytes": heap_pre100,
            "heap_after_bytes": heap_post100,
            "leak_bytes": leak_bytes,
            "mem_pass": "PASS" in m_post100,
        }
        # Clean up temporary adversarial test files from MolyFS
        for fn in list(short_map.values()) + ["t_inf.mapp"]:
            cmd(ser, f"rm {fn}", timeout=2.0)

    # Re-fill the 24-entry Shell command history ring with the exact same 8-byte
    # entries used before the test so `heap_after_bytes - heap_before_bytes`
    # measures strictly kernel/Wasm allocation leaks (0 B expected).
    for i in range(28):
        cmd(ser, f"echo w{i:02d}", timeout=2.0)
    _, m_end = cmd(ser, "mem test", timeout=4.0)
    results["heap_after_bytes"] = parse_heap_used(m_end)
    results["heap_leak_bytes"] = (
        (results["heap_after_bytes"] - results["heap_before_bytes"])
        if (results["heap_before_bytes"] is not None and results["heap_after_bytes"] is not None)
        else None
    )
    results["final_mem_pass"] = "PASS" in m_end
    ser.close()
    return results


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
        all_res["boards"][kind] = test_board(kind, port, label, has_fs)

    out_json = RES_DIR / "adversarial_results.json"
    out_json.write_text(json.dumps(all_res, indent=2, ensure_ascii=False), encoding="utf-8")
    print(f"\nSaved full adversarial results -> {out_json}", flush=True)


if __name__ == "__main__":
    main()
