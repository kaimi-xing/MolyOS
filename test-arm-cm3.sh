#!/usr/bin/env bash
set -euo pipefail

PROJECT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/moly-os-target}"
ELF="$CARGO_TARGET_DIR/thumbv7m-none-eabi/release/moly-mps2-an385"

echo "=== [1/2] Building Moly OS v1.1.0 for ARM Cortex-M3 (V2M-MPS2 AN385 / thumbv7m-none-eabi) ==="
cd "$PROJECT_DIR"
cargo build --release --target thumbv7m-none-eabi -p moly-board-mps2-an385

echo "=== [2/2] Running Cross-ISA Portability Suite on qemu-system-arm (-machine mps2-an385) ==="
python3 - "$ELF" <<'PYEOF'
import os, pty, re, select, subprocess, sys, time

elf = sys.argv[1]
ANSI = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")
def strip(s): return ANSI.sub("", s)

master, slave = pty.openpty()
proc = subprocess.Popen(
    [
        "qemu-system-arm",
        "-machine", "mps2-an385",
        "-nographic",
        "-kernel", elf,
    ],
    stdin=slave, stdout=slave, stderr=slave, close_fds=True,
)
os.close(slave)

def drain(wait=0.12):
    out = ""
    end = time.time() + wait
    while time.time() < end:
        r, _, _ = select.select([master], [], [], 0.03)
        if r:
            try:
                data = os.read(master, 4096)
                if not data:
                    break
                out += data.decode("utf-8", errors="replace")
            except OSError:
                break
    return strip(out)

def read_until(pat, timeout=8.0):
    buf = ""
    end = time.time() + timeout
    while time.time() < end:
        if pat in strip(buf):
            return True, strip(buf)
        r, _, _ = select.select([master], [], [], 0.04)
        if r:
            try:
                data = os.read(master, 4096)
                if not data:
                    break
                buf += data.decode("utf-8", errors="replace")
            except OSError:
                break
    return pat in strip(buf), strip(buf)

def send_cmd(cmd, wait_pat="moly> ", timeout=6.0):
    drain(0.06)
    os.write(master, (cmd + "\r").encode())
    return read_until(wait_pat, timeout=timeout)

passed = 0
failed = 0
def check(name, cond, detail=""):
    global passed, failed
    if cond:
        passed += 1
        print(f"  [PASS] {name}")
    else:
        failed += 1
        print(f"  [FAIL] {name} :: {detail}")

try:
    ok, boot_txt = read_until("moly> ", timeout=8.0)
    check("A1-Boot-Banner", ok and "Moly OS v1.1.0" in boot_txt and "ARM V2M-MPS2 AN385 (Cortex-M3)" in boot_txt, boot_txt[-300:])
    check("A1-CoreOnly-Caps", "Core-Only (UART0/Timer/Heap)" in boot_txt and "MolyFS: disabled" in boot_txt, boot_txt[-300:])

    ok, out = send_cmd("info")
    check("A2-Info-HALv1", ok and "HAL ABI     : v1.0" in out and "thumbv7m (ARM Cortex-M3)" in out and "1000 Hz tick" in out, out)

    ok, out = send_cmd("mem test")
    check("A3-MemTest-ZeroLeak", ok and "PASS: zero leak & complete coalescing!" in out, out)

    ok1, out1 = send_cmd("run beacon 150 2; run stress")
    bg_out = drain(0.85)
    ok3, out3 = send_cmd("ps")
    combined = out1 + bg_out + out3
    check(
        "A4-SysTick-PendSV-Preemption",
        ok1 and ok3
        and "[beacon #01]" in combined
        and "[beacon #02]" in combined
        and "idle" in out3
        and "shell" in out3
        and "preemptive context switches" in out3,
        combined,
    )

    drain(1.5)

    ok, out = send_cmd("repl", wait_pat="repl> ")
    check("A5-REPL-Enter", ok, out)

    ok, out = send_cmd('let j = "{\\"arch\\":\\"arm-cm3\\",\\"ok\\":true}"; json::get(j, "arch")', wait_pat="repl> ")
    check("A5-REPL-JSON", ok and "arm-cm3" in out, out)

    ok, out = send_cmd('evt::kv("sys", "arch", "thumbv7m")', wait_pat="repl> ")
    check("A5-REPL-EVT-JSONL", ok and '"topic":"sys"' in out and '"arch":"thumbv7m"' in out, out)

    ok, out = send_cmd('spawn("arm_bg", { loop { time::sleep(80) } })', wait_pat="repl> ")
    m = re.search(r"task #(\d+)", out)
    tid = m.group(1) if m else None
    check("A5-REPL-Spawn-BG", ok and tid is not None, out)

    ok, out = send_cmd("task::ps()", wait_pat="repl> ")
    check("A5-REPL-PS-Shows-BG", ok and "arm_bg" in out, out)

    if tid:
        ok, out = send_cmd(f"task::kill({tid})", wait_pat="repl> ")
        check("A5-REPL-Kill-BG", ok and f"Killed #{tid}" in out, out)

    ok, out = send_cmd("exit", wait_pat="moly> ")
    check("A5-REPL-Exit", ok, out)

    degrade_cases = [
        ("A6-Degrade-GPIO", "gpio mode 1 out", "unsupported on this board"),
        ("A6-Degrade-WiFi", "wifi on", "unsupported on this board"),
        ("A6-Degrade-BLE", "ble scan 1000", "unsupported on this board"),
        ("A6-Degrade-SPI", "spi on 1 2 3", "unsupported on this board"),
        ("A6-Degrade-I2C", "i2c on 1 2", "unsupported on this board"),
        ("A6-Degrade-PWM", "pwm setup 0 1 1000", "unsupported on this board"),
        ("A6-Degrade-ADC", "adc 0", "unsupported on this board"),
        ("A6-Degrade-KV", "kv set foo bar", "unsupported on this board"),
        ("A6-Degrade-MolyFS", "write hi.txt hello", "unsupported on this board"),
        ("A6-Degrade-WDT", "wdt on 5000", "unsupported on this board"),
        ("A6-Degrade-Power", "power status", "unsupported on this board"),
    ]
    for name, cmd, expected in degrade_cases:
        ok, out = send_cmd(cmd)
        check(name, ok and expected in out and "PANIC" not in out and "HARDFAULT" not in out, out)

    ok, out = send_cmd("rand")
    check("A7-PRNG", ok and "0x" in out, out)

    print(f"\n=== ARM CORTEX-M3 (MPS2-AN385) RESULT: {passed}/{passed + failed} PASSED ===")
    sys.exit(0 if failed == 0 else 1)
finally:
    proc.terminate()
    try:
        proc.wait(timeout=2)
    except subprocess.TimeoutExpired:
        proc.kill()
    os.close(master)
PYEOF
