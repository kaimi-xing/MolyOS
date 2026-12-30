#!/usr/bin/env bash
set -euo pipefail

PROJECT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/moly-os-target}"
ELF="$CARGO_TARGET_DIR/riscv64imac-unknown-none-elf/release/moly-sifive-u"

echo "=== [1/2] Building Moly OS v1.6.2 for 64-bit SiFive Freedom U540 (riscv64imac) ==="
cd "$PROJECT_DIR"
cargo build --release --target riscv64imac-unknown-none-elf -p moly-board-sifive-u

echo "=== [2/2] Running 64-bit Cross-Chip Portability Suite on qemu-system-riscv64 (-machine sifive_u) ==="
python3 -u - "$ELF" <<'PYEOF'
import os, pty, re, select, subprocess, sys, time

elf = sys.argv[1]
ANSI = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")
def strip(s): return ANSI.sub("", s)

master, slave = pty.openpty()
proc = subprocess.Popen(
    [
        "qemu-system-riscv64",
        "-machine", "sifive_u",
        "-display", "none",
        "-monitor", "none",
        "-serial", "stdio",
        "-serial", "null",
        "-bios", "none",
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
        one_line = " | ".join(line.strip() for line in detail.splitlines() if line.strip())
        print(f"  [FAIL] {name} :: {one_line}")

try:
    ok, boot_txt = read_until("moly> ", timeout=12.0)
    check("S1-Boot-Banner", ok and "Moly OS v1.6.2" in boot_txt and "SiFive Freedom U540 (HiFive Unleashed)" in boot_txt, boot_txt[-300:])
    check("S1-GPIO-Caps", "GPIO 0..15" in boot_txt and "MolyFS: disabled" in boot_txt, boot_txt[-300:])

    ok, out = send_cmd("info")
    check("S2-Info-HALv1-64bit", ok and "HAL ABI     : v1.0" in out and "riscv64imac (64-bit M-Mode)" in out and "GPIOs: 0..15" in out and "1000 Hz tick" in out, out)

    ok, out = send_cmd("mem test")
    check("S3-MemTest-ZeroLeak", ok and "PASS: zero leak & complete coalescing!" in out, out)

    ok1, out1 = send_cmd("run beacon 150 2; run stress")
    _, bg_wait = read_until("[beacon #02]", timeout=6.0)
    bg_out = bg_wait + drain(0.25)
    ok3, out3 = send_cmd("ps")
    combined = out1 + bg_out + out3
    check(
        "S4-CLINT-1MHz-Preemption",
        ok1 and ok3
        and "[beacon #01]" in combined
        and "[beacon #02]" in combined
        and "idle" in out3
        and "shell" in out3
        and "preemptive context switches" in out3,
        combined,
    )

    drain(1.5)

    # Real SiFive GPIO0 hardware peripheral sub-table (`Some(&SIFIVE_U_GPIO)`)!
    ok, _ = send_cmd("gpio mode 5 out; gpio set 5 1")
    ok_g1, g1 = send_cmd("gpio get 5")
    ok_tg, _ = send_cmd("gpio toggle 5")
    ok_g0, g0 = send_cmd("gpio get 5")
    check("S5-SiFive-GPIO-SetGetToggle", ok and ok_g1 and ok_tg and ok_g0 and "HIGH (1)" in g1 and "LOW (0)" in g0, g1 + g0)

    ok, gguard = send_cmd("gpio mode 16 out")
    check("S5-SiFive-GPIO-RangeGuard", ok and "0..15" in gguard, gguard)

    # Rust-Lite REPL + JSON + EVT + GPIO + Background task on 64-bit RV64
    ok, out = send_cmd("repl", wait_pat="repl> ")
    check("S6-REPL-Enter", ok, out)

    ok, out = send_cmd('let j = "{\\"soc\\":\\"fu540\\",\\"bits\\":64}"; json::get(j, "bits")', wait_pat="repl> ")
    check("S6-REPL-JSON", ok and "64" in out, out)

    ok, out = send_cmd('evt::kv("soc", "arch", "rv64")', wait_pat="repl> ")
    check("S6-REPL-EVT-JSONL", ok and '"topic":"soc"' in out and '"arch":"rv64"' in out, out)

    ok, out = send_cmd("gpio::mode(3, out); gpio::set(3, 1); gpio::get(3)", wait_pat="repl> ")
    check("S6-REPL-SiFive-GPIO", ok and "=> 1" in out, out)

    ok, out = send_cmd('spawn("rv64_bg", { loop { time::sleep(80) } })', wait_pat="repl> ")
    m = re.search(r"task #(\d+)", out)
    tid = m.group(1) if m else None
    check("S6-REPL-Spawn-BG", ok and tid is not None, out)

    ok, out = send_cmd("task::ps()", wait_pat="repl> ")
    check("S6-REPL-PS-Shows-BG", ok and "rv64_bg" in out, out)

    if tid:
        ok, out = send_cmd(f"task::kill({tid})", wait_pat="repl> ")
        check("S6-REPL-Kill-BG", ok and f"Killed #{tid}" in out, out)

    ok, out = send_cmd("exit", wait_pat="moly> ")
    check("S6-REPL-Exit", ok, out)

    # All 8 omitted HAL v1 optional sub-tables must degrade gracefully
    degrade_cases = [
        ("S7-Degrade-WiFi", "wifi on", "unsupported on this board"),
        ("S7-Degrade-BLE", "ble scan 1000", "unsupported on this board"),
        ("S7-Degrade-SPI", "spi on 1 2 3", "unsupported on this board"),
        ("S7-Degrade-I2C", "i2c on 1 2", "unsupported on this board"),
        ("S7-Degrade-PWM", "pwm setup 0 1 1000", "unsupported on this board"),
        ("S7-Degrade-ADC", "adc 0", "unsupported on this board"),
        ("S7-Degrade-KV", "kv set foo bar", "unsupported on this board"),
        ("S7-Degrade-MolyFS", "write hi.txt hello", "unsupported on this board"),
        ("S7-Degrade-WDT", "wdt on 5000", "unsupported on this board"),
        ("S7-Degrade-Power", "power status", "unsupported on this board"),
    ]
    for name, cmd, expected in degrade_cases:
        ok, out = send_cmd(cmd)
        check(name, ok and expected in out and "PANIC" not in out and "FATAL" not in out, out)

    ok, out = send_cmd("rand")
    check("S8-PRNG", ok and "0x" in out, out)

    # S9: Exact same compiled Rust Wasm32 `.mapp` runs unmodified on 64-bit RISC-V!
    import base64, zlib, pathlib
    hello_wasm = pathlib.Path("examples/mapp-hello/target/wasm32-unknown-unknown/release/mapp_hello.wasm")
    trap_wasm = pathlib.Path("examples/mapp-trap-test/target/wasm32-unknown-unknown/release/mapp_trap_test.wasm")
    if hello_wasm.exists() and trap_wasm.exists():
        def stream_mapp(name, raw):
            ok_r, _ = send_cmd(f"mapp stream {name}", wait_pat="MAPP_STREAM_READY", timeout=6.0)
            if not ok_r:
                return False, "no MAPP_STREAM_READY"
            b64 = base64.b64encode(raw).decode("ascii")
            for i in range(0, len(b64), 60):
                os.write(master, (b64[i:i+60] + "\r").encode("ascii"))
                time.sleep(0.02)
                # Keep PTY output buffer drained while streaming on loaded CI runners
                r, _, _ = select.select([master], [], [], 0.0)
                if r:
                    try:
                        os.read(master, 4096)
                    except OSError:
                        pass
            crc = zlib.crc32(raw) & 0xFFFFFFFF
            return send_cmd(f"EOF {crc:08X}", wait_pat="moly> ", timeout=30.0)

        ok_h, out_h = stream_mapp("hello.mapp", hello_wasm.read_bytes())
        check("S9-Mapp-Hello-RV64", ok_h and "fib(10)=55" in out_h and "deg=118" in out_h and "MAPP_OK exit=42" in out_h, out_h[-300:])
        ok_t, out_t = stream_mapp("trap.mapp", trap_wasm.read_bytes())
        check("S9-Mapp-Trap-Contained", ok_t and "MAPP_TRAP" in out_t and "unreachable" in out_t and "FATAL" not in out_t, out_t[-300:])
        mesh_wasm = pathlib.Path("examples/mapp-mesh-node/target/wasm32-unknown-unknown/release/mapp_mesh_node.wasm")
        if mesh_wasm.exists():
            ok_mn, out_mn = stream_mapp("mesh.mapp", mesh_wasm.read_bytes())
            check("S9-Mapp-Mesh-Worker", ok_mn and "role=WORKER" in out_mn and "ipc_roundtrip=OK" in out_mn and "MAPP_OK exit=0" in out_mn, out_mn[-300:])
        ok_m, out_m = send_cmd("mem test")
        check("S9-Mapp-ZeroLeak", ok_m and "PASS: zero leak & complete coalescing!" in out_m, out_m[-200:])

    print(f"\n=== 64-BIT SIFIVE FU540 (SIFIVE_U) RESULT: {passed}/{passed + failed} PASSED ===")
    sys.exit(0 if failed == 0 else 1)
finally:
    proc.terminate()
    try:
        proc.wait(timeout=2)
    except subprocess.TimeoutExpired:
        proc.kill()
    os.close(master)
PYEOF
