#!/usr/bin/env bash
set -euo pipefail

# Moly OS automated full-system regression test suite on Espressif QEMU (ESP32-C3).
# Verifies: Boot, Console ANSI filter, Heap coalescing, Preemptive scheduling, GPIO,
# Calc, Multi-line paste & Rust-Lite REPL, Dual-UART1 (text & HEX), Blocking IPC,
# Hardware RNG, SPI Flash KV persistence ACROSS real hardware reboot, PWM, I2C, ADC,
# MolyFS autorun, SPI loopback, JSON/Event telemetry, Wi-Fi/BLE/Power HAL, and Wasm32 .mapp.

if [ -f "$HOME/.cargo/env" ]; then
  # shellcheck disable=SC1090
  source "$HOME/.cargo/env"
fi
export PATH="$HOME/.local/bin:$HOME/opt/esp-qemu/qemu/bin:$PATH"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

if [[ "${1:-}" != "--no-build" ]]; then
  bash run.sh --build-only
fi

# Work on a temporary copy of the 4MB Flash image so Flash KV writes don't dirty build/
TEST_FLASH="/tmp/moly-test-flash.bin"
cp "build/moly-esp32c3-flash.bin" "$TEST_FLASH"

python3 - "$TEST_FLASH" <<'PY'
import subprocess, time, sys, select, os, pty, socket, threading

srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
srv.bind(("127.0.0.1", 0))
port = srv.getsockname()[1]
srv.listen(1)

u1_rx_buf = bytearray()
stop_flag = False
replied_at = False
replied_hex = False
replied_mesh = False

def virtual_iot_module():
    global replied_at, replied_hex, replied_mesh
    srv.settimeout(12.0)
    try:
        conn, _ = srv.accept()
    except Exception:
        return
    conn.settimeout(0.05)
    while not stop_flag:
        try:
            data = conn.recv(256)
            if not data:
                break
            u1_rx_buf.extend(data)
            if not replied_at and b"AT+MOLY\r\n" in u1_rx_buf:
                replied_at = True
                conn.sendall(b"+MOLY:OK\r\n")
            if not replied_hex and bytes([0xAA, 0x55, 0x01, 0x0D]) in u1_rx_buf:
                replied_hex = True
                conn.sendall(bytes([0x55, 0xAA, 0x99, 0x0D]))
            if not replied_mesh and b"PING:MOLY\r\n" in u1_rx_buf:
                replied_mesh = True
                conn.sendall(b"PONG:PEER\r\n")
        except socket.timeout:
            pass
        except Exception:
            break
    conn.close()

threading.Thread(target=virtual_iot_module, daemon=True).start()

master, slave = pty.openpty()
proc = subprocess.Popen(
    [
        "qemu-system-riscv32", "-nographic", "-machine", "esp32c3",
        "-drive", f"file={sys.argv[1]},if=mtd,format=raw",
        "-serial", "mon:stdio",
        "-serial", f"tcp:127.0.0.1:{port}",
    ],
    stdin=slave, stdout=slave, stderr=slave, close_fds=True,
)
os.close(slave)

def read_for(duration):
    out = bytearray()
    end = time.time() + duration
    while time.time() < end:
        r, _, _ = select.select([master], [], [], 0.04)
        if r:
            try:
                chunk = os.read(master, 4096)
                if not chunk:
                    break
                out.extend(chunk)
            except OSError:
                break
    return bytes(out)

def cmd(text, wait=0.35):
    os.write(master, (text + "\r").encode("utf-8"))
    return read_for(wait)

results = []
def check(suite, desc, cond, detail=""):
    status = "PASS" if cond else "FAIL"
    results.append((suite, status, desc))
    extra = f" ({detail})" if (not cond and detail) else ""
    print(f"[{status}] {suite}: {desc}{extra}")

# T1: Boot & system info
boot_raw = read_for(1.8)
boot_moly = boot_raw.split(b"Loaded app from partition at offset 0x20000")[-1]
boot_txt = boot_moly.decode("utf-8", errors="replace")
check("T1-Boot", "ESP32-C3 ROM -> 2nd-stage -> Moly OS v1.6.3 booted (ota_0 @ 0x20000)", "Moly OS v1.6.3" in boot_txt and "moly>" in boot_txt, boot_txt[-200:])
check("T1-Boot", "Default plain-text mode emits 0 ANSI ESC bytes", b"\x1b" not in boot_moly)
info_txt = cmd("info", 0.3).decode("utf-8", errors="replace")
check("T1-Boot", "`info` reports ESP32-C3 160MHz / 400KiB / 1000Hz / HAL ABI v1.0", "ESP32-C3" in info_txt and "160 MHz" in info_txt and "1000 Hz" in info_txt and "HAL ABI     : v1.0" in info_txt)

# T2: Console ANSI toggle
check("T2-Console", "`color on` enables ANSI escapes", b"\x1b[" in cmd("color on", 0.25))
check("T2-Console", "`color off` restores 0-ESC plain text", b"\x1b" not in cmd("color off", 0.25))

# T3: Heap allocator
mem_txt = cmd("mem test", 0.45).decode("utf-8", errors="replace")
check("T3-Heap", "`mem test` zero leak & complete coalescing", "PASS: zero leak & complete coalescing!" in mem_txt)

# T4: Preemptive scheduling & task lifecycle
import re as _re
cmd("run blink 2 200", 0.3)
cmd("run stress", 0.3)
bc = cmd("run beacon 250 2", 1.2).decode("utf-8", errors="replace")
check("T4-Sched", "`beacon` runs concurrently under 100% CPU `stress`", "[beacon #01]" in bc and "[beacon #02]" in bc)
ps_txt = cmd("ps", 0.3).decode("utf-8", errors="replace")
check("T4-Sched", "`stress` preempted & finished `beacon` reaped", "cpu_stress" in ps_txt and "uart_beacon" not in ps_txt)
check("T4-Sched", "Protected task `idle` cannot be killed", "cannot kill protected" in cmd("kill 1", 0.25).decode("utf-8", errors="replace"))
for m in _re.finditer(r"^\s*(\d+)\s+(?!\*)(cpu_stress|led_gpio2)\b", ps_txt, _re.MULTILINE):
    cmd(f"kill {m.group(1)}", 0.25)

# T5: GPIO & pin guards
cmd("gpio mode 4 out; gpio set 4 1", 0.25)
g1 = cmd("gpio get 4", 0.2).decode("utf-8", errors="replace")
cmd("gpio toggle 4", 0.2)
g0 = cmd("gpio get 4", 0.2).decode("utf-8", errors="replace")
check("T5-GPIO", "GPIO set/get/toggle accurate", "HIGH (1)" in g1 and "LOW (0)" in g0)
check("T5-GPIO", "Flash pin 12 & USB pin 18 blocked by safety guards",
      "SPI Flash" in cmd("gpio mode 12 out", 0.2).decode("utf-8", errors="replace")
      and "USB-Serial/JTAG" in cmd("gpio mode 18 out", 0.2).decode("utf-8", errors="replace"))

# T6: Fixed-point calc
check("T6-Calc", "Fixed-point `(0.1+0.2)*100-5 == 25`", "= 25" in cmd("calc (0.1 + 0.2) * 100 - 5", 0.25).decode("utf-8", errors="replace"))
check("T6-Calc", "Division by zero caught safely", "division by zero" in cmd("calc 10 / 0", 0.25).decode("utf-8", errors="replace"))

# T7: Multi-line CRLF paste burst + REPL + Ctrl+C + spawn
paste = (
    "# Paste test\r\n"
    "repl\r\n"
    "let sum = 0\r\n"
    "for i in 0..10 {\r\n"
    "\tif i == 5 { break }\r\n"
    "\tsum = sum + i\r\n"
    "}\r\n"
    "sum\r\n"
)
os.write(master, paste.encode("utf-8"))
paste_out = read_for(0.9).decode("utf-8", errors="replace")
check("T7-REPL", "Multi-line CRLF+Tab paste burst + `for`/`if`/`break` (`=> 10`)", "=> 10" in paste_out and "[syntax]" not in paste_out)

os.write(master, b"loop { time::sleep(500) }\r")
read_for(0.2)
os.write(master, b"\x03")
check("T7-REPL", "Foreground `loop` aborted instantly by `Ctrl+C`", "interrupted (Ctrl+C)" in read_for(0.35).decode("utf-8", errors="replace"))

cmd('spawn("repl_bg", { gpio::mode(4, out); loop { gpio::toggle(4); time::sleep(120) } })', 0.4)
cmd("exit", 0.25)
check("T7-REPL", "`spawn` task survives `exit` to `moly>`", "repl_bg" in cmd("ps", 0.3).decode("utf-8", errors="replace"))

# T8: Dual-UART (UART1) with external virtual module
cmd("repl", 0.25)
check("T8-UART1", "UART1 rejects send when OFF", "uart1 is off" in cmd('uart1::send("x")', 0.2).decode("utf-8", errors="replace"))
check("T8-UART1", "UART1 rejects Flash pin 12", "SPI Flash" in cmd("uart1::on(9600, 12, 7)", 0.2).decode("utf-8", errors="replace"))
cmd("uart1::on(115200)", 0.3)
u1_tx = cmd('uart1::send("AT+MOLY\\r\\n")', 0.25).decode("utf-8", errors="replace")
u1_rx = cmd("uart1::recv(250)", 0.45).decode("utf-8", errors="replace")
check("T8-UART1", "UART1 text TX/RX with external module", "=> 9" in u1_tx and "+MOLY:OK\\r\\n" in u1_rx)
u1_htx = cmd('uart1::send_hex("AA 55 01 0D")', 0.25).decode("utf-8", errors="replace")
u1_hrx = cmd("uart1::recv_hex(250)", 0.45).decode("utf-8", errors="replace")
check("T8-UART1", "UART1 HEX TX/RX (`55 AA 99 0D`)", "=> 4" in u1_htx and "55 AA 99 0D" in u1_hrx)
cmd("uart1::off()", 0.2)

# T9: Blocking IPC Channels (REPL + Native Rust App)
cmd('spawn("ipc_tx", { time::sleep(80); ipc::send("demo", "hello_ipc") })', 0.25)
ipc_rx = cmd('ipc::recv("demo", 1000)', 0.5).decode("utf-8", errors="replace")
check("T9-IPC", "REPL blocking `ipc::recv` woken immediately by `spawn` sender", '=> "hello_ipc"' in ipc_rx, ipc_rx)
cmd("exit", 0.25)

pipe_out = cmd("run pipe 3", 0.9).decode("utf-8", errors="replace")
check("T9-IPC", "Native Rust `run pipe 3` producer/consumer IPC pipeline works", "[pipe #01]" in pipe_out and "[pipe #03]" in pipe_out, pipe_out)

# T10: Hardware RNG
r1 = cmd("rand", 0.2).decode("utf-8", errors="replace")
r2 = cmd("rand", 0.2).decode("utf-8", errors="replace")
check("T10-RNG", "Hardware RNG produces distinct 32-bit values", "[rng] 0x" in r1 and "[rng] 0x" in r2 and r1 != r2)

# T11: PWM (LEDC) setup, servo angle, pin guard
p_setup = cmd("pwm setup 0 4 50", 0.25).decode("utf-8", errors="replace")
p_servo = cmd("pwm servo 0 90", 0.25).decode("utf-8", errors="replace")
p_stat = cmd("pwm status", 0.25).decode("utf-8", errors="replace")
p_guard = cmd("pwm setup 1 12 1000", 0.2).decode("utf-8", errors="replace")
cmd("pwm off 0", 0.2)
check("T11-PWM", "PWM LEDC setup + 50Hz servo 90 deg (7.5% duty) + Flash guard",
      "CH0 ready" in p_setup and "7.5% duty" in p_servo and "CH0" in p_stat and "SPI Flash" in p_guard)

# T12: I2C0 Master config, timeout-safe bus scan, pin guard
i_guard = cmd("i2c on 12 6", 0.2).decode("utf-8", errors="replace")
i_on = cmd("i2c on 5 6 100000", 0.25).decode("utf-8", errors="replace")
i_scan = cmd("i2c scan", 1.5).decode("utf-8", errors="replace")
cmd("i2c off", 0.2)
check("T12-I2C", "I2C0 config + pin guard + non-hanging bus scan in QEMU",
      "SPI Flash" in i_guard and "SDA=GPIO5 SCL=GPIO6" in i_on and "Scan complete" in i_scan, i_scan)

# T13: ADC1 pin guard & timeout safety
a_guard = cmd("adc 8", 0.2).decode("utf-8", errors="replace")
a_to = cmd("adc 0", 0.25).decode("utf-8", errors="replace")
check("T13-ADC", "ADC1 enforces GPIO0..4 guard & clean 5ms timeout in QEMU",
      "GPIO0..4 only" in a_guard and "timeout" in a_to)

# T14: Power-Loss-Safe 6-Sector Rotating COW SPI Flash KV ACROSS REAL HARDWARE REBOOT!
kv_s1 = cmd("kv set node_id moly-c3", 0.35).decode("utf-8", errors="replace")
kv_s2 = cmd("kv set baud 115200", 0.35).decode("utf-8", errors="replace")
kv_s3 = cmd("kv set baud 921600", 0.35).decode("utf-8", errors="replace")
kv_st_pre = cmd("kv status", 0.25).decode("utf-8", errors="replace")
check("T14-FlashKV", "6-sector rotating COW KV commits 3 revisions across distinct sectors (slot=2/6, seq=3)",
      "Saved to Flash" in kv_s1 and "Saved to Flash" in kv_s2 and "Saved to Flash" in kv_s3
      and "6-sector rotating COW" in kv_st_pre and "slot=2/6" in kv_st_pre and "seq=3" in kv_st_pre,
      kv_st_pre)

reb = cmd("reboot", 2.2).decode("utf-8", errors="replace")
check("T14-FlashKV", "Real `RTC_SW_SYS_RST` reboot mounts highest-seq MKV2 sector (2 keys)!",
      "RTC_SW_SYS_RST" in reb and "Flash KV: 2 keys" in reb and "moly>" in reb, reb[-300:])

kv_g1 = cmd("kv get node_id", 0.25).decode("utf-8", errors="replace")
kv_g2 = cmd("kv get baud", 0.25).decode("utf-8", errors="replace")
kv_st_post = cmd("kv status", 0.25).decode("utf-8", errors="replace")
check("T14-FlashKV", "Persisted COW KV values & slot/seq intact after hardware reboot (`moly-c3`, `921600`, seq=3)",
      "node_id = moly-c3" in kv_g1 and "baud = 921600" in kv_g2
      and "slot=2/6" in kv_st_post and "seq=3" in kv_st_post,
      kv_g1 + kv_g2 + kv_st_post)

kv_clr = cmd("kv clear", 0.45).decode("utf-8", errors="replace")
check("T14-FlashKV", "`kv clear` commits empty MKV2 revision & scrubs stale Flash sectors",
      "Cleared Flash KV" in kv_clr)

# T15: Zero-leak cooperative cancellation on repeated REPL `spawn` + `kill` cycles
# Saturate Shell's 24-entry command history ring with uniform-length entries
for h in range(26):
    cmd(f"put h{h:02d}", 0.08)
read_for(0.3)

def mem_snapshot():
    m_txt = cmd("mem", 0.25).decode("utf-8", errors="replace")
    used = int(_re.search(r"Used\s*:\s*(\d+)\s*B", m_txt).group(1))
    blks = int(_re.search(r"Free Blocks\s*:\s*(\d+)", m_txt).group(1))
    af = _re.search(r"Allocs/Free\s*:\s*(\d+)\s*/\s*(\d+)", m_txt)
    live = int(af.group(1)) - int(af.group(2)) if af else -1
    return used, blks, live

def run_repl_spawn_kill(batch_idx):
    cmd("repl", 0.25)
    killed = 0
    for idx in range(5):
        s_out = cmd(
            f'spawn("z_{batch_idx}_{idx}", {{ let s = "payload_{idx}"; loop {{ time::sleep(500) }} }})',
            0.25,
        ).decode("utf-8", errors="replace")
        m_id = _re.search(r"=>\s*(\d+)", s_out)
        if m_id:
            cmd(f"task::kill({m_id.group(1)})", 0.25)
            killed += 1
    cmd("exit", 0.25)
    return mem_snapshot(), killed

(u_b1, b_b1, l_b1), k1 = run_repl_spawn_kill(1)
(u_b2, b_b2, l_b2), k2 = run_repl_spawn_kill(2)
check(
    "T15-ZeroLeak",
    f"{k1+k2}x REPL spawn+kill cycles leak 0 allocs & 0 B ({u_b1}B/live={l_b1} -> {u_b2}B/live={l_b2})",
    k1 == 5 and k2 == 5 and u_b2 == u_b1 and l_b2 == l_b1,
    f"k={k1},{k2} {u_b1}B/{b_b1}/live={l_b1} -> {u_b2}B/{b_b2}/live={l_b2}",
)

# T16: Rust-Lite `fn` functions, bitwise ops (`<<`, `>>`, `|`, `&`, `^`), and `hex::byte()` (DHT20 formula!)
cmd("repl", 0.2)
dht_script = (
    'fn parse_temp10(raw) {\r\n'
    '    let b3 = hex::byte(raw, 3)\r\n'
    '    let b4 = hex::byte(raw, 4)\r\n'
    '    let b5 = hex::byte(raw, 5)\r\n'
    '    let s_t = ((b3 & 0x0F) << 16) | (b4 << 8) | b5\r\n'
    '    return (s_t * 2000) / 1048576 - 500\r\n'
    '}\r\n'
    'parse_temp10("18 60 97 F5 C2 40 8C")\r\n'
)
os.write(master, dht_script.encode("utf-8"))
dht_out = read_for(0.9).decode("utf-8", errors="replace")
cmd("exit", 0.2)
check("T16-ReplFn", "`fn` + bitwise ops + `hex::byte` decodes real DHT20 frame to 219 (21.9 C)", "=> 219" in dht_out, dht_out[-200:])

# T17: MolyFS Base64 Upload + CRC32 Verify + Download Round-Trip + Background Run + Autorun Reboot!
import base64, zlib
moly_src = (
    'fn add(a, b) { return a + b }\n'
    'kv::set("mfs_boot", "ran_ok")\n'
    'gpio::mode(4, out)\n'
    'loop { gpio::toggle(4); time::sleep(120) }\n'
).encode("utf-8")
moly_crc = zlib.crc32(moly_src) & 0xFFFFFFFF
moly_b64 = base64.b64encode(moly_src).decode("ascii")

up_ready = cmd("fs upload auto_demo.moly 1", 0.3).decode("utf-8", errors="replace")
up_done = ""
if "MFS_UPLOAD_READY" in up_ready:
    for i in range(0, len(moly_b64), 64):
        os.write(master, (moly_b64[i:i+64] + "\r").encode("ascii"))
        time.sleep(0.02)
    up_done = cmd(f"EOF {moly_crc:08X}", 0.5).decode("utf-8", errors="replace")
check("T17-MolyFS", "Base64 upload with CRC32 verified writes `auto_demo.moly` to Flash",
      f"MFS_UPLOAD_OK auto_demo.moly {len(moly_src)} 1 {moly_crc:08X}" in up_done, up_ready + up_done)

dl_out = cmd("fs download auto_demo.moly", 0.5).decode("utf-8", errors="replace")
dl_ok = False
if "MFS_DL_BEGIN" in dl_out and "MFS_DL_END" in dl_out:
    mid = dl_out.split("MFS_DL_BEGIN", 1)[1].split("\n", 1)[1].split("MFS_DL_END", 1)[0]
    dl_bytes = base64.b64decode("".join(mid.split()))
    dl_ok = (dl_bytes == moly_src)
check("T17-MolyFS", "Base64 download matches uploaded bytes bit-for-bit", dl_ok, dl_out[-200:])

# T18: Real hardware reboot auto-launches MolyFS `AUTORUN` file as concurrent background task!
reb2 = cmd("reboot", 1.8).decode("utf-8", errors="replace")
ps_reb = cmd("ps", 0.3).decode("utf-8", errors="replace")
kv_mfs = cmd("kv get mfs_boot", 0.25).decode("utf-8", errors="replace")
check("T18-Autorun", "MolyFS file survives reboot & auto-starts concurrently (`auto_demo.moly`)",
      "MolyFS: 1 file(s) (1/64 slots)" in reb2 and "Autorun: 1 task(s)" in reb2 and "auto_demo.moly" in ps_reb and "ran_ok" in kv_mfs,
      reb2[-250:] + ps_reb + kv_mfs)

# Clean up autorun file & format check
for m in _re.finditer(r"^\s*(\d+)\s+auto_demo\.moly\b", ps_reb, _re.MULTILINE):
    cmd(f"kill {m.group(1)}", 0.25)
rm_out = cmd("rm auto_demo.moly", 0.35).decode("utf-8", errors="replace")
check("T18-Autorun", "`rm auto_demo.moly` deletes file cleanly from Flash", "MFS_RM_OK" in rm_out, rm_out)

# T19: Full MolyFS File CRUD (write / append / read / exists / size / cp / mv / rm) from REPL & Shell
cmd("repl", 0.2)
crud_script = (
    'fs::write("log.csv", "a,1\\n")\r\n'
    'fs::append("log.csv", "b," + str(20 + 2) + "\\n")\r\n'
    'let ex = fs::exists("log.csv")\r\n'
    'let sz = fs::size("log.csv")\r\n'
    'fs::cp("log.csv", "bak.csv")\r\n'
    'fs::mv("bak.csv", "moved.csv")\r\n'
    'let content = fs::read("moved.csv")\r\n'
    'print("CRUD:", ex, sz, len(content), content)\r\n'
    'fs::rm("log.csv"); fs::rm("moved.csv")\r\n'
)
os.write(master, crud_script.encode("utf-8"))
crud_out = read_for(1.4).decode("utf-8", errors="replace")
check("T19-FileCRUD", "REPL fs::write/append/exists/size/cp/mv/read/rm + str()/len() all pass",
      "CRUD: true 9 9 a,1\nb,22" in crud_out.replace("\r", ""), crud_out[-300:])

# T20: `try / catch` error isolation + `import("lib.moly")` cross-file module loading!
lib_src = (
    'fs::write("math_lib.moly", "fn triple(n) { return n * 3 }\\n")\r\n'
    'import("math_lib.moly")\r\n'
    'let caught = ""\r\n'
    'try { let bad = 10 / 0 } catch e { caught = e }\r\n'
    'print("MOD:", triple(14), "|", caught)\r\n'
    'fs::rm("math_lib.moly")\r\n'
)
os.write(master, lib_src.encode("utf-8"))
mod_out = read_for(1.1).decode("utf-8", errors="replace")
cmd("exit", 0.2)
check("T20-TryImport", "`import(\"math_lib.moly\")` + `try/catch` catches div-by-zero cleanly",
      "MOD: 42 | division by zero" in mod_out, mod_out[-250:])

# T21: Native UTF-8 / CJK Chinese strings in interactive REPL & MolyFS scripts (no Latin-1 mojibake!)
cmd("repl", 0.2)
utf8_script = (
    'print("UTF8_LIVE: 红外隔空控舵机")\r\n'
    'fs::write("cn_test.moly", "print(\\"UTF8_FS: 旋钮控舵机OK\\")\\n")\r\n'
    'import("cn_test.moly")\r\n'
    'fs::rm("cn_test.moly")\r\n'
)
os.write(master, utf8_script.encode("utf-8"))
utf8_out = read_for(1.0).decode("utf-8", errors="replace")
cmd("exit", 0.2)
check("T21-UTF8", "Native UTF-8 Chinese prints cleanly in REPL & MolyFS (zero mojibake)",
      "UTF8_LIVE: 红外隔空控舵机" in utf8_out and "UTF8_FS: 旋钮控舵机OK" in utf8_out, utf8_out[-250:])

# T22: Hardware SPI2 Master (pin safety guard + full-duplex loopback transfer)
spi_guard = cmd("spi on 12 7 2", 0.25).decode("utf-8", errors="replace")
spi_on = cmd("spi on 6 7 2 5 1000000 0", 0.25).decode("utf-8", errors="replace")
spi_lb = cmd("spi loopback on", 0.2).decode("utf-8", errors="replace")
spi_xf = cmd("spi xfer 9F 55 AA 01 42", 0.3).decode("utf-8", errors="replace")
cmd("spi off", 0.2)
check("T22-SPI", "SPI2 blocks Flash pin 12 & executes full-duplex loopback (`9F 55 AA 01 42`)",
      "Flash" in spi_guard and "ON" in spi_on and "RX: 9F 55 AA 01 42" in spi_xf,
      spi_guard + spi_on + spi_lb + spi_xf)

# T23: GPIO EXTI Edge Interrupts & Zero-CPU Blocking `gpio::wait_edge`
cmd("repl", 0.2)
exti_script = (
    'gpio::mode(4, out); gpio::set(4, 0); gpio::irq_clear(4)\r\n'
    'spawn("pulser", { time::sleep(80); gpio::set(4, 1) })\r\n'
    'let hit = gpio::wait_edge(4, "rising", 1500)\r\n'
    'print("EXTI:", hit, gpio::irq_count(4))\r\n'
    'gpio::irq_off(4)\r\n'
)
os.write(master, exti_script.encode("utf-8"))
exti_out = read_for(1.0).decode("utf-8", errors="replace")
check("T23-GpioExti", "`gpio::wait_edge(4, rising)` wakes immediately on edge & tracks irq_count",
      "EXTI: true 1" in exti_out, exti_out[-250:])

# T24: Structured JSONL Telemetry Event Stream (`evt::emit` & `evt::kv`)
evt_script = 'evt::kv("rfid", "tag", "E2003412", "rssi", -48)\r\n'
os.write(master, evt_script.encode("utf-8"))
evt_out = read_for(0.5).decode("utf-8", errors="replace")
cmd("exit", 0.2)
check("T24-EventJson", "`evt::kv` emits valid microsecond-stamped JSONL record",
      '"ts_us":' in evt_out and '"topic":"rfid"' in evt_out and '"tag":"E2003412"' in evt_out and '"rssi":-48' in evt_out,
      evt_out[-250:])

# T25: Native Wireless (`wifi`, `net`, `ble`) Shell & REPL APIs + QEMU PHY Guard (incl. https:// accepted!)
w_st = cmd("wifi status", 0.25).decode("utf-8", errors="replace")
w_on = cmd("wifi on", 0.25).decode("utf-8", errors="replace")
b_sc = cmd("ble scan 1000", 0.25).decode("utf-8", errors="replace")
n_ht = cmd("net http get https://example.com", 0.25).decode("utf-8", errors="replace")
check("T25-Wireless", "`wifi status` works, `https://` passes URL validation & QEMU PHY guard rejects radio",
      "Radio   : OFF" in w_st and "not emulated in QEMU" in w_on and "not emulated in QEMU" in b_sc and "not emulated in QEMU" in n_ht,
      w_st + w_on + b_sc + n_ht)

cmd("repl", 0.2)
w_repl = cmd('print("W_REPL:", wifi::status(), "|", len(wifi::ip()))', 0.3).decode("utf-8", errors="replace")
check("T25-Wireless", "REPL `wifi::status()` and `wifi::ip()` execute cleanly",
      "W_REPL: false | 0" in w_repl, w_repl[-200:])

# T26: Lightweight JSON Path Extractor (`json::get` & `json::has` — flat, nested & array indices)
j_out = cmd(
    'let j = "{\\"servo\\":120,\\"ok\\":true,\\"nested\\":{\\"os\\":\\"MolyOS\\"},\\"arr\\":[{\\"v\\":77}]}"; '
    'print("JSON:", json::get(j, "servo"), json::get(j, "ok"), json::get(j, "nested.os"), json::get(j, "arr.0.v"), json::has(j, "missing"))',
    0.45,
).decode("utf-8", errors="replace")
check("T26-Json", "`json::get/has` decodes ints, bools, nested strings & array paths",
      "JSON: 120 true MolyOS 77 false" in j_out, j_out[-250:])

# T27: Hardware Watchdog Timer (TIMG0 MWDT arm / feed / disarm + range guard)
wdt_out = cmd(
    'let t = sys::wdt_on(5000); sys::wdt_feed(); sys::wdt_off(); print("WDT:", t)',
    0.35,
).decode("utf-8", errors="replace")
cmd("exit", 0.2)
wdt_bad = cmd("wdt on 100", 0.25).decode("utf-8", errors="replace")
wdt_st = cmd("wdt status", 0.25).decode("utf-8", errors="replace")
check("T27-WDT", "Hardware TIMG0 WDT arms/feeds/disarms cleanly & rejects <1000ms timeout",
      "WDT: 5000" in wdt_out and "1000..=60000" in wdt_bad and "[wdt] OFF" in wdt_st,
      wdt_out + wdt_bad + wdt_st)

# T28: MQTT / SNTP / fs::fetch QEMU guards & Shell CLI surface
mq_st = cmd("mqtt status", 0.25).decode("utf-8", errors="replace")
mq_co = cmd("mqtt connect 1.2.3.4", 0.25).decode("utf-8", errors="replace")
tm_sy = cmd("time sync", 0.25).decode("utf-8", errors="replace")
fs_ft = cmd("fs fetch http://1.2.3.4/a.moly a.moly", 0.25).decode("utf-8", errors="replace")
check("T28-CloudOps", "`mqtt`, `time sync`, and `fs fetch` validate & fail gracefully in QEMU",
      "DISCONNECTED" in mq_st and "not emulated in QEMU" in mq_co and "not emulated in QEMU" in tm_sy and "not emulated in QEMU" in fs_ft,
      mq_st + mq_co + tm_sy + fs_ft)

# T29: HAL v1 10th Optional Slot (`PowerOps`: reset cause, clock-scaled light sleep, deep sleep guard)
pw_st = cmd("power status", 0.25).decode("utf-8", errors="replace")
pw_sl = cmd("power sleep 140", 0.45).decode("utf-8", errors="replace")
pw_st2 = cmd("power status", 0.25).decode("utf-8", errors="replace")
pw_dp = cmd("power deep 1000", 0.25).decode("utf-8", errors="replace")
check("T29-Power", "`power status` & clock-scaled `power sleep` work, `power deep` guards QEMU",
      "Reset Cause :" in pw_st and "Woke from light sleep after" in pw_sl and "1 cycles" in pw_st2 and "real ESP32-C3 silicon" in pw_dp,
      pw_st + pw_sl + pw_st2 + pw_dp)

# T30: BLE 5.0 Beacon Advertiser (`ble status`, `ble adv start/stop` QEMU guards)
bl_st = cmd("ble status", 0.25).decode("utf-8", errors="replace")
bl_ad = cmd("ble adv start MolyBeacon 200", 0.25).decode("utf-8", errors="replace")
bl_sp = cmd("ble adv stop", 0.25).decode("utf-8", errors="replace")
check("T30-BleAdv", "`ble status` / `ble adv start` / `ble adv stop` validate & guard cleanly in QEMU",
      "IDLE" in bl_st and "not emulated in QEMU" in bl_ad and "Beacon OFF" in bl_sp,
      bl_st + bl_ad + bl_sp)

# T31: v1.1 REPL ergonomics (`let mut`, `+=`/`-=`, line-numbered parse errors, `power::sleep`)
cmd("repl", 0.2)
r_ops = cmd("let mut v = 10; v += 7; v -= 5; v", 0.3).decode("utf-8", errors="replace")
r_pw = cmd("power::sleep(80)", 0.35).decode("utf-8", errors="replace")
os.write(master, b"if true {\r\nlet a = 1\r\nlet = 2\r\n}\r\n")
r_err = read_for(0.45).decode("utf-8", errors="replace")
cmd("exit", 0.2)
check("T31-ReplV11", "`let mut`, `+=`/`-=`, `power::sleep()`, and `line N:` syntax errors work",
      "=> 12" in r_ops and "=>" in r_pw and "line 3:" in r_err,
      r_ops + r_pw + r_err)

# T32: Native Standard Rust Wasm32 `.mapp` persisted in MolyFS (FLAG_BINARY) + Fault Isolation
import base64 as _b64, zlib as _zlib, pathlib as _pl
_hello_p = _pl.Path("examples/mapp-hello/target/wasm32-unknown-unknown/release/mapp_hello.wasm")
_trap_p = _pl.Path("examples/mapp-trap-test/target/wasm32-unknown-unknown/release/mapp_trap_test.wasm")
if _hello_p.exists() and _trap_p.exists():
    def _upload_bin(fname, raw):
        r0 = cmd(f"fs upload {fname} 2", 0.35).decode("utf-8", errors="replace")
        if "MFS_UPLOAD_READY" not in r0:
            return r0
        enc = _b64.b64encode(raw).decode("ascii")
        for i in range(0, len(enc), 120):
            os.write(master, (enc[i:i+120] + "\r").encode("ascii"))
            time.sleep(0.015)
        crc = _zlib.crc32(raw) & 0xFFFFFFFF
        return cmd(f"EOF {crc:08X}", 0.9).decode("utf-8", errors="replace")

    up_h = _upload_bin("hello.mapp", _hello_p.read_bytes())
    inf_h = cmd("mapp info hello.mapp", 0.35).decode("utf-8", errors="replace")
    ex_h = cmd("mapp exec hello.mapp", 0.7).decode("utf-8", errors="replace")
    check("T32-Mapp-MolyFS", "Standard Rust `.mapp` uploaded to MolyFS, inspected & executed (fib10=55, deg=118, exit=42)",
          "MFS_UPLOAD_OK hello.mapp" in up_h and "Entrypoint  : moly_main" in inf_h and "fib(10)=55" in ex_h and "deg=118" in ex_h and "code=42" in ex_h,
          up_h[-150:] + inf_h[-150:] + ex_h[-250:])

    bg_h = cmd("run hello.mapp", 0.8).decode("utf-8", errors="replace")
    check("T32-Mapp-BG", "`run hello.mapp` spawns concurrent sandboxed task and exits cleanly",
          "fib(10)=55" in bg_h and "Exited (code=42" in bg_h, bg_h[-250:])

    up_t = _upload_bin("trap.mapp", _trap_p.read_bytes())
    ex_t = cmd("mapp exec trap.mapp", 0.6).decode("utf-8", errors="replace")
    mem_after = cmd("mem test", 0.45).decode("utf-8", errors="replace")
    cmd("rm hello.mapp; rm trap.mapp", 0.35)
    check("T32-Mapp-TrapIsolation", "Deliberate Rust `panic!()` trapped cleanly inside sandbox with 0-byte kernel leak",
          "MFS_UPLOAD_OK trap.mapp" in up_t and "Trapped:" in ex_t and "unreachable" in ex_t and "PASS: zero leak & complete coalescing!" in mem_after,
          ex_t[-200:] + mem_after[-200:])

    # T33: MolyFS v2 multi-slot extents (>16 KiB: 24 KiB 2-slot -> COW 36 KiB 3-slot -> full reclaim)
    big_24k = bytes((i * 37 + 13) & 0xFF for i in range(24576))
    big_36k = bytes((i * 73 + 5) & 0xFF for i in range(36000))
    def _upload_large(fname, raw):
        r0 = cmd(f"fs upload {fname} 2", 0.35).decode("utf-8", errors="replace")
        if "MFS_UPLOAD_READY" not in r0:
            return r0
        enc = _b64.b64encode(raw).decode("ascii")
        for i in range(0, len(enc), 120):
            os.write(master, (enc[i:i+120] + "\r").encode("ascii"))
            time.sleep(0.012)
        crc = _zlib.crc32(raw) & 0xFFFFFFFF
        return cmd(f"EOF {crc:08X}", 1.4).decode("utf-8", errors="replace")

    up_24 = _upload_large("big.bin", big_24k)
    ls_24 = cmd("ls --raw", 0.35).decode("utf-8", errors="replace")
    up_36 = _upload_large("big.bin", big_36k)
    ls_36 = cmd("ls --raw", 0.35).decode("utf-8", errors="replace")
    cmd("rm big.bin", 0.4)
    ls_0 = cmd("ls --raw", 0.35).decode("utf-8", errors="replace")
    check("T33-MolyFS-v2-MultiSlot", "24 KiB (2-slot) -> COW 36 KiB (3-slot) -> rm reclaims all slots @ 0x300000 (1024 KiB)",
          f"MFS_UPLOAD_OK big.bin 24576 2 {_zlib.crc32(big_24k) & 0xFFFFFFFF:08X}" in up_24
          and "S 2 64 24576 1048576" in ls_24
          and f"MFS_UPLOAD_OK big.bin 36000 2 {_zlib.crc32(big_36k) & 0xFFFFFFFF:08X}" in up_36
          and "S 3 64 36000 1048576" in ls_36
          and "S 0 64 0 1048576" in ls_0,
          up_24[-120:] + ls_24 + up_36[-120:] + ls_36 + ls_0)

    # T34: Cross-chip self-organizing `.mapp` (board::caps -> GATEWAY, IPC round-trip, UART1 peer ping-pong)
    _mesh_p = _pl.Path("examples/mapp-mesh-node/target/wasm32-unknown-unknown/release/mapp_mesh_node.wasm")
    if _mesh_p.exists():
        up_m = _upload_bin("mesh.mapp", _mesh_p.read_bytes())
        ex_m = cmd("mapp exec mesh.mapp", 1.2).decode("utf-8", errors="replace")
        cmd("rm mesh.mapp", 0.3)
        check("T34-Mapp-MeshNode", "Cross-chip `.mapp` self-detects GATEWAY role, passes IPC & UART1 peer ping-pong",
              "MFS_UPLOAD_OK mesh.mapp" in up_m
              and "role=GATEWAY" in ex_m
              and "ipc_roundtrip=OK" in ex_m
              and "uart1_peer='PONG:PEER'" in ex_m
              and "code=0" in ex_m,
              up_m[-120:] + ex_m[-300:])

    # T35: v1.4.0 Persistent Offline Ring-Log Spool (`logbuf` push/wrap/peek/pop/reboot persistence)
    cmd("logbuf clear ring.log", 0.3)
    cmd("repl", 0.2)
    lb_wrap = cmd(
        'logbuf::push("rec1_aaaaaaaaaaaaaaaaaaaa", "ring.log", 64); '
        'logbuf::push("rec2_bbbbbbbbbbbbbbbbbbbb", "ring.log", 64); '
        'logbuf::push("rec3_cccccccccccccccccccc", "ring.log", 64); '
        'print("LB_WRAP:", logbuf::count("ring.log"), "|", logbuf::peek(4, "ring.log"))',
        0.9,
    ).decode("utf-8", errors="replace")
    cmd("exit", 0.2)
    reb3 = cmd("reboot", 1.8).decode("utf-8", errors="replace")
    lb_pk = cmd("logbuf peek 4 ring.log", 0.3).decode("utf-8", errors="replace")
    lb_pop = cmd("logbuf pop 1 ring.log", 0.35).decode("utf-8", errors="replace")
    lb_clr = cmd("logbuf clear ring.log", 0.35).decode("utf-8", errors="replace")
    check("T35-LogBuf-Ring", "`logbuf` wraps oldest records under cap, persists across reboot & pops atomically",
          "LB_WRAP: 2 |" in lb_wrap
          and "rec1_" not in lb_pk
          and "rec2_" in lb_pk and "rec3_" in lb_pk
          and "Popped 1 record(s)" in lb_pop and "1 remaining" in lb_pop
          and "Cleared 'ring.log' (1 record(s)" in lb_clr,
          lb_wrap[-200:] + lb_pk + lb_pop + lb_clr)

    # T36: v1.4.0 `wifi ensure` KV guard + `mqtts://` TLS 1.3 auto-port 8883 dispatch
    we_no_kv = cmd("wifi ensure 1", 0.3).decode("utf-8", errors="replace")
    mqs_out = cmd("mqtt connect mqtts://broker.example.com", 0.3).decode("utf-8", errors="replace")
    check("T36-WifiEnsure-MQTTS", "`wifi ensure` checks Flash KV & `mqtts://` routes TLS 1.3 on default port 8883",
          "no saved Wi-Fi in Flash KV" in we_no_kv
          and ":8883" in mqs_out and "(TLS 1.3)" in mqs_out and "not emulated in QEMU" in mqs_out,
          we_no_kv + mqs_out)

    # T37: v1.4.0 Store-and-Forward Field Node `.mapp` (`mapp-field-node`: sample -> logbuf -> 0 leak)
    _field_p = _pl.Path("examples/mapp-field-node/target/wasm32-unknown-unknown/release/mapp_field_node.wasm")
    if _field_p.exists():
        cmd("logbuf clear field.log", 0.3)
        up_f = _upload_bin("field.mapp", _field_p.read_bytes())
        ex_f = cmd("mapp exec field.mapp", 1.2).decode("utf-8", errors="replace")
        st_f = cmd("logbuf status field.log", 0.3).decode("utf-8", errors="replace")
        cmd("logbuf clear field.log; rm field.mapp", 0.4)
        mem_f = cmd("mem test", 0.45).decode("utf-8", errors="replace")
        check("T37-Mapp-FieldNode", "`mapp-field-node` samples, spools JSONL to `field.log`, exits cleanly with 0-byte leak",
              "MFS_UPLOAD_OK field.mapp" in up_f
              and "[field] sampled:" in ex_f
              and "spooled -> 'field.log' (1 pending record(s))" in ex_f
              and "code=0" in ex_f
              and "'field.log' : 1 record(s)" in st_f
              and "PASS: zero leak & complete coalescing!" in mem_f,
              up_f[-120:] + ex_f[-280:] + st_f + mem_f[-120:])

    # T38: v1.6.3 Dual-Slot A/B Kernel OTA (full SHA-256 verify, NEW -> confirm -> VALID & rollback!)
    ota0 = cmd("ota status", 0.35).decode("utf-8", errors="replace")
    ota_cl = cmd("ota clone", 6.0).decode("utf-8", errors="replace")
    ota_sw = cmd("ota switch", 1.5).decode("utf-8", errors="replace")
    ota_b1 = cmd("reboot", 2.2).decode("utf-8", errors="replace")
    ota1 = cmd("ota status", 0.35).decode("utf-8", errors="replace")
    ota_cf = cmd("ota confirm", 0.35).decode("utf-8", errors="replace")
    ota1c = cmd("ota status", 0.35).decode("utf-8", errors="replace")
    ota_rb = cmd("ota rollback", 1.5).decode("utf-8", errors="replace")
    ota_b2 = cmd("reboot", 2.2).decode("utf-8", errors="replace")
    ota2 = cmd("ota status", 0.35).decode("utf-8", errors="replace")
    check("T38-DualSlot-OTA-AB", "Dual-slot A/B OTA SHA-256 clones, switches `ota_0 -> ota_1` (NEW -> confirm -> VALID) & rolls back",
          "Active Slot   : ota_0 @ 0x020000" in ota0
          and "Cloned & verified" in ota_cl
          and "Next boot switched to ota_1" in ota_sw
          and "offset 0x190000" in ota_b1
          and "Active Slot   : ota_1 @ 0x190000" in ota1
          and "(NEW)" in ota1
          and "Confirmed" in ota_cf
          and "(VALID)" in ota1c
          and "offset 0x20000" in ota_b2
          and "Active Slot   : ota_0 @ 0x020000" in ota2,
          ota0 + ota_cl + ota1 + ota_cf + ota1c + ota2)

    # T39: v1.5.0 BLE GATT NUS Server guard & `MolyLink` status
    bg_st = cmd("ble gatt status", 0.25).decode("utf-8", errors="replace")
    bg_on = cmd("ble gatt on", 0.25).decode("utf-8", errors="replace")
    lk_st = cmd("link status", 0.25).decode("utf-8", errors="replace")
    check("T39-BleGatt-MolyLink", "`ble gatt` guards QEMU cleanly & `link status` reports esp32c3 CRC16 counters",
          "[ble-gatt] OFF" in bg_st and "not emulated in QEMU" in bg_on
          and "Node ID    : esp32c3" in lk_st and "CRC_ERR=0" in lk_st,
          bg_st + bg_on + lk_st)

stop_flag = True
proc.terminate()
try:
    proc.wait(timeout=2)
except Exception:
    proc.kill()
os.close(master)
srv.close()

passed = sum(1 for r in results if r[1] == "PASS")
total = len(results)
print(f"\n=== MOLY OS v1.6.3 REGRESSION SUITE: {passed}/{total} PASSED ===")
sys.exit(0 if passed == total else 1)
PY
rm -f "$TEST_FLASH"
