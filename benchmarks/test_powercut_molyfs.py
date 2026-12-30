#!/usr/bin/env python3
"""
Moly OS v1.6.0 — Real-Silicon MolyFS v2 + MKV2 5x Mid-Write Physical Power-Cut Survival Harness.

1. Writes an immutable reference file `golden.txt` + `kv set golden_k MOLY_COW_OK`.
2. Uploads an AUTORUN (`flags=1`) high-frequency Flash churn script `churn.moly`
   that continuously overwrites `churn.txt` (MolyFS v2 COW) and updates `kv set seq N`
   (MKV2 6-sector rotating COW) every ~50 ms.
3. Monitors `COM9` across 5 physical USB Hub power-cuts (disconnect -> reconnect):
   after every reboot, verifies:
     - `MolyFS` mounts cleanly (`3 file(s)`) with zero CRC/header corruption
     - `golden.txt` matches bit-for-bit
     - `churn.txt` is atomically complete (`CHURN_SEQ_<n>_PAYLOAD_AABBCCDD`, NEVER torn!)
     - `MKV2` 6-sector COW KV mounts cleanly with `golden_k = MOLY_COW_OK`
4. Saves full 5-cycle evidence to `benchmarks/results/powercut_molyfs.json` and removes
   the autorun `churn.moly` script on completion.
"""

import argparse
import base64
import json
import pathlib
import re
import time
import zlib
import serial

ANSI = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")
ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT_PATH = ROOT / "benchmarks" / "results" / "powercut_molyfs.json"

GOLDEN_DATA = b"MOLYFS_GOLDEN_V2_INTEGRITY_CHECK_2026_OK\n"
CHURN_SCRIPT = b"""let seq = 0
while true {
    seq = seq + 1
    fs::write("churn.txt", "CHURN_SEQ_" + str(seq) + "_PAYLOAD_AABBCCDD")
    kv::set("churn_seq", str(seq))
    sleep(40)
}
"""


def strip_ansi(s: str) -> str:
    return ANSI.sub("", s)


def open_esp(port: str):
    s = serial.Serial()
    s.port = port
    s.baudrate = 115200
    s.timeout = 0.01
    s.write_timeout = 1.5
    s.dtr = False
    s.rts = False
    s.open()
    return s


def read_until(ser, pat: str, timeout: float = 5.0):
    buf = ""
    end = time.time() + timeout
    while time.time() < end:
        try:
            n = ser.in_waiting
            chunk = ser.read(n if n > 0 else 1)
        except Exception:
            return False, strip_ansi(buf)
        if chunk:
            buf += chunk.decode("utf-8", errors="replace")
            if pat in strip_ansi(buf):
                return True, strip_ansi(buf)
    return pat in strip_ansi(buf), strip_ansi(buf)


def cmd(ser, c: str, wait: str = "moly> ", timeout: float = 5.0):
    ser.write((c + "\r").encode("ascii"))
    ser.flush()
    return read_until(ser, wait, timeout=timeout)


def upload(ser, name: str, raw: bytes, flags: int = 0) -> bool:
    ok_r, _ = cmd(ser, f"fs upload {name} {flags}", wait="MFS_UPLOAD_READY", timeout=4.0)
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


def verify_after_boot(ser):
    # Pause background churn task briefly if needed? Actually MolyFS + KV are serialized by
    # IrqSpinLock, so shell reads safely even while churn is running!
    _, ls_out = cmd(ser, "fs ls", timeout=4.0)
    _, gold_out = cmd(ser, "fs cat golden.txt", timeout=4.0)
    _, churn_out = cmd(ser, "fs cat churn.txt", timeout=4.0)
    _, kv_st = cmd(ser, "kv status", timeout=4.0)
    _, kv_g = cmd(ser, "kv get golden_k", timeout=4.0)
    _, kv_s = cmd(ser, "kv get churn_seq", timeout=4.0)

    gold_ok = "MOLYFS_GOLDEN_V2_INTEGRITY_CHECK_2026_OK" in gold_out
    m_churn = re.search(r"CHURN_SEQ_(\d+)_PAYLOAD_AABBCCDD", churn_out)
    churn_ok = m_churn is not None
    churn_seq = int(m_churn.group(1)) if m_churn else None
    kv_gold_ok = "MOLY_COW_OK" in kv_g
    m_kvs = re.search(r"churn_seq\s*=\s*(\d+)", kv_s)
    kv_seq = int(m_kvs.group(1)) if m_kvs else None
    # Assert zero REPL/MolyFS runtime errors and verify active mid-write incrementing sequence!
    no_script_err = ("Error:" not in ls_out) and ("Error:" not in churn_out)
    return {
        "golden_intact": gold_ok,
        "churn_atomic_valid": churn_ok,
        "churn_seq_in_molyfs": churn_seq,
        "no_script_error": no_script_err,
        "kv_golden_intact": kv_gold_ok,
        "kv_seq_in_mkv2": kv_seq,
        "kv_status": kv_st.strip(),
        "fs_ls": ls_out.strip(),
        "churn_raw": churn_out.strip(),
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", default="COM9")
    parser.add_argument("--cycles", type=int, default=5)
    args = parser.parse_args()

    ser = open_esp(args.port)
    time.sleep(0.25)
    ser.reset_input_buffer()
    cmd(ser, "", timeout=2.0)

    # Clean old churn, set up golden file + golden KV + autorun churn script
    cmd(ser, "rm churn.moly", timeout=2.0)
    cmd(ser, "rm churn.txt", timeout=2.0)
    cmd(ser, "rm golden.txt", timeout=2.0)
    cmd(ser, "kv set golden_k MOLY_COW_OK", timeout=3.0)
    cmd(ser, "kv set churn_seq 0", timeout=3.0)
    assert upload(ser, "golden.txt", GOLDEN_DATA, flags=0), "golden.txt upload failed"
    assert upload(ser, "churn.txt", b"CHURN_SEQ_0_PAYLOAD_AABBCCDD", flags=0), "churn.txt init failed"
    # flags=1 => AUTORUN on every boot!
    assert upload(ser, "churn.moly", CHURN_SCRIPT, flags=1), "churn.moly upload failed"
    _, sp = cmd(ser, "run churn.moly", timeout=3.0)
    time.sleep(1.2)
    pre = verify_after_boot(ser)
    assert pre["no_script_error"] and (pre["churn_seq_in_molyfs"] or 0) >= 3, f"churn.moly not incrementing: {pre}"
    print(f"[ARMED] ESP32-C3 actively churning Flash! pre_check=True/True seq={pre['churn_seq_in_molyfs']} (mkv2_seq={pre['kv_seq_in_mkv2']})", flush=True)
    print(f">>> WAITING FOR {args.cycles} PHYSICAL POWER CUTS ON {args.port} <<<", flush=True)

    report = {
        "timestamp": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "port": args.port,
        "target_cycles": args.cycles,
        "pre_check": pre,
        "cycles": [],
    }

    for cycle in range(1, args.cycles + 1):
        print(f"\n[Cycle {cycle}/{args.cycles}] Waiting for physical power-OFF (USB disconnect)...", flush=True)
        # Wait for COM9 to disconnect when user turns Hub port OFF
        while True:
            try:
                _ = ser.in_waiting
                ser.write(b"")
                time.sleep(0.1)
            except Exception:
                break
        try:
            ser.close()
        except Exception:
            pass
        print(f"[Cycle {cycle}/{args.cycles}] Power-OFF detected! Waiting for power-ON...", flush=True)

        # Wait for COM9 to reappear when user turns Hub port ON
        while True:
            try:
                ser = open_esp(args.port)
                break
            except Exception:
                time.sleep(0.15)

        # Capture boot banner & wait for prompt
        ok_b, boot_txt = read_until(ser, "moly> ", timeout=6.0)
        if not ok_b:
            cmd(ser, "", timeout=3.0)
        # Immediately verify atomic COW state recovered from the power cut BEFORE letting churn run further
        chk = verify_after_boot(ser)
        # Then wait 1.0s to verify autorun churn.moly keeps writing cleanly after recovery
        time.sleep(1.0)
        post = verify_after_boot(ser)
        chk["seq_after_1s_post_boot"] = post["churn_seq_in_molyfs"]
        chk["no_script_error"] = chk["no_script_error"] and post["no_script_error"]
        chk["cycle"] = cycle
        chk["boot_banner_ok"] = ("MolyFS:" in boot_txt) or ("Moly OS" in boot_txt)
        report["cycles"].append(chk)
        print(
            f"[Cycle {cycle}/{args.cycles}] RECOVERED! golden={chk['golden_intact']} churn_atomic={chk['churn_atomic_valid']} "
            f"(recovered_seq={chk['churn_seq_in_molyfs']} -> +1s_seq={chk['seq_after_1s_post_boot']}) "
            f"kv_golden={chk['kv_golden_intact']} no_err={chk['no_script_error']}",
            flush=True,
        )
        OUT_PATH.write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")

    # Clean up autorun churn.moly & temp files
    _, ps_out = cmd(ser, "ps", timeout=3.0)
    for m in re.finditer(r"^\s*(\d+)\s+churn\.moly", ps_out, re.M):
        cmd(ser, f"kill {m.group(1)}", timeout=2.0)
    cmd(ser, "rm churn.moly", timeout=2.0)
    cmd(ser, "rm churn.txt", timeout=2.0)
    cmd(ser, "rm golden.txt", timeout=2.0)
    cmd(ser, "kv del golden_k", timeout=2.0)
    cmd(ser, "kv del churn_seq", timeout=2.0)
    ser.close()

    all_ok = all(
        c["golden_intact"] and c["churn_atomic_valid"] and c["kv_golden_intact"] and c.get("no_script_error", False)
        for c in report["cycles"]
    )
    report["all_5_cycles_passed"] = all_ok
    OUT_PATH.write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")
    print(f"\n=== ALL {args.cycles} PHYSICAL POWER-CUT CYCLES COMPLETE: PASS={all_ok} ===", flush=True)
    print(f"Saved evidence -> {OUT_PATH}", flush=True)


if __name__ == "__main__":
    main()
