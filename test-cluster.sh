#!/usr/bin/env bash
set -euo pipefail

# Moly OS v1.6.2 — Heterogeneous 3-ISA Multi-Board QEMU Cluster Regression Suite
#
# Launches THREE distinct CPU architectures simultaneously in QEMU and interconnects
# their real hardware UART1 peripherals via a virtual 3-wire crossbar bus:
#   - Node A (Gateway) : Espressif ESP32-C3 (32-bit RISC-V `riscv32imc`)
#   - Node B (Worker1) : ARM V2M-MPS2 AN385 (32-bit ARM Cortex-M3 `thumbv7m`)
#   - Node C (Worker2) : SiFive Freedom U540 (64-bit RISC-V `riscv64imac` + GPIO0)
#
# Proves live CRC16 MolyLink discovery, cross-ISA remote hardware GPIO RPC,
# and multi-MCU telemetry fan-in to MolyFS v2 `logbuf` with zero CRC errors!

if [ -f "$HOME/.cargo/env" ]; then
  # shellcheck disable=SC1090
  source "$HOME/.cargo/env"
fi
export PATH="$HOME/.local/bin:$HOME/opt/esp-qemu/qemu/bin:$PATH"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/moly-os-target}"

if [[ "${1:-}" != "--no-build" ]]; then
  echo "=== [1/2] Building all 3 heterogeneous target boards for Cluster Test ==="
  bash run.sh --build-only
  cargo build --release --target thumbv7m-none-eabi -p moly-board-mps2-an385
  cargo build --release --target riscv64imac-unknown-none-elf -p moly-board-sifive-u
fi

ESP_FLASH="/tmp/moly-cluster-esp32c3.bin"
cp "build/moly-esp32c3-flash.bin" "$ESP_FLASH"
ARM_ELF="${CARGO_TARGET_DIR}/thumbv7m-none-eabi/release/moly-mps2-an385"
RV64_ELF="${CARGO_TARGET_DIR}/riscv64imac-unknown-none-elf/release/moly-sifive-u"

echo "=== [2/2] Booting 3-ISA Cluster (ESP32-C3 + ARM Cortex-M3 + 64-bit SiFive FU540) ==="

python3 - "$ESP_FLASH" "$ARM_ELF" "$RV64_ELF" <<'PY'
import os, pty, select, socket, subprocess, sys, threading, time

esp_flash, arm_elf, rv64_elf = sys.argv[1], sys.argv[2], sys.argv[3]

# Virtual 3-wire UART1 Crossbar Bus: every byte TX'd by node i is broadcast to all peers j != i.
bus_servers = {}
bus_clients = {}
bus_lock = threading.Lock()
stop_bus = False
bus_bytes = 0

def make_bus_endpoint(name):
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", 0))
    srv.listen(1)
    port = srv.getsockname()[1]
    bus_servers[name] = (srv, port)
    return port

def bus_worker(name, srv):
    global bus_bytes
    srv.settimeout(15.0)
    try:
        conn, _ = srv.accept()
    except Exception:
        return
    conn.settimeout(0.05)
    with bus_lock:
        bus_clients[name] = conn
    while not stop_bus:
        try:
            data = conn.recv(512)
            if not data:
                break
            with bus_lock:
                bus_bytes += len(data)
                for peer_name, peer_conn in list(bus_clients.items()):
                    if peer_name != name:
                        try:
                            peer_conn.sendall(data)
                        except Exception:
                            pass
        except socket.timeout:
            pass
        except Exception:
            break
    conn.close()

p_esp = make_bus_endpoint("esp32c3")
p_arm = make_bus_endpoint("arm-cm3")
p_rv64 = make_bus_endpoint("sifive-u")

for nm, (srv, _) in bus_servers.items():
    threading.Thread(target=bus_worker, args=(nm, srv), daemon=True).start()

class QemuNode:
    def __init__(self, name, argv):
        self.name = name
        self.master, slave = pty.openpty()
        self.proc = subprocess.Popen(
            argv, stdin=slave, stdout=slave, stderr=slave, close_fds=True
        )
        os.close(slave)

    def read_for(self, sec):
        out = bytearray()
        end = time.time() + sec
        while time.time() < end:
            r, _, _ = select.select([self.master], [], [], 0.04)
            if r:
                try:
                    chunk = os.read(self.master, 4096)
                    if not chunk:
                        break
                    out.extend(chunk)
                except OSError:
                    break
        return out.decode("utf-8", errors="replace")

    def read_until(self, needle, timeout=10.0):
        out = bytearray()
        end = time.time() + timeout
        b_needle = needle.encode()
        while time.time() < end:
            r, _, _ = select.select([self.master], [], [], 0.04)
            if r:
                try:
                    chunk = os.read(self.master, 4096)
                    if not chunk:
                        break
                    out.extend(chunk)
                    if b_needle in out:
                        return True, out.decode("utf-8", errors="replace")
                except OSError:
                    break
        return False, out.decode("utf-8", errors="replace")

    def cmd(self, text, wait=0.6):
        os.write(self.master, (text + "\r").encode("utf-8"))
        return self.read_for(wait)

    def close(self):
        try:
            self.proc.terminate()
            self.proc.wait(timeout=2)
        except Exception:
            try:
                self.proc.kill()
            except Exception:
                pass
        try:
            os.close(self.master)
        except Exception:
            pass

nodes = [
    QemuNode("esp32c3", [
        "qemu-system-riscv32", "-nographic", "-machine", "esp32c3",
        "-drive", f"file={esp_flash},if=mtd,format=raw",
        "-serial", "mon:stdio",
        "-serial", f"tcp:127.0.0.1:{p_esp}",
    ]),
    QemuNode("arm-cm3", [
        "/usr/bin/qemu-system-arm", "-nographic", "-machine", "mps2-an385",
        "-kernel", arm_elf,
        "-serial", "mon:stdio",
        "-serial", f"tcp:127.0.0.1:{p_arm}",
    ]),
    QemuNode("sifive-u", [
        "/usr/bin/qemu-system-riscv64", "-nographic", "-machine", "sifive_u",
        "-bios", "none", "-kernel", rv64_elf,
        "-serial", "mon:stdio",
        "-serial", f"tcp:127.0.0.1:{p_rv64}",
    ]),
]
esp, arm, rv64 = nodes

passed = 0
failed = 0
def check(name, cond, detail=""):
    global passed, failed
    if cond:
        passed += 1
        print(f"  [PASS] {name}")
    else:
        failed += 1
        print(f"  [FAIL] {name} :: {detail[:260]}")

try:
    ok_e, b_e = esp.read_until("moly> ", 10.0)
    ok_a, b_a = arm.read_until("moly> ", 10.0)
    ok_r, b_r = rv64.read_until("moly> ", 10.0)
    check("C1-Cluster-3ISA-Boot", ok_e and ok_a and ok_r, f"e={ok_e} a={ok_a} r={ok_r}")

    # Enable MolyLink on all 3 architectures; ARM & RV64 act as Workers, ESP32-C3 as Gateway
    a_on = arm.cmd("link on; link serve", 0.7)
    r_on = rv64.cmd("link on; link serve", 0.7)
    e_on = esp.cmd("link on", 0.5)
    check("C2-MolyLink-Online",
          "Responder online as 'arm-cm3'" in a_on
          and "Responder online as 'sifive-u'" in r_on
          and "node_id='esp32c3'" in e_on,
          a_on + r_on + e_on)

    # C3: RV32 ESP32-C3 -> ARM Cortex-M3 CRC16 PING/PONG
    p1 = esp.cmd("link ping arm-cm3", 1.2)
    check("C3-CrossISA-Ping-ARM",
          "PONG from 'arm-cm3'" in p1 and "ARM V2M-MPS2 AN385" in p1 and "thumbv7m" in p1,
          p1)

    # C4: RV32 ESP32-C3 -> 64-bit SiFive FU540 CRC16 PING/PONG
    p2 = esp.cmd("link ping sifive-u", 1.2)
    check("C4-CrossISA-Ping-RV64",
          "PONG from 'sifive-u'" in p2 and "SiFive Freedom U540" in p2 and "riscv64imac" in p2,
          p2)

    # C5: Cross-ISA Remote RPC Info Query (RV32 -> ARM Cortex-M3)
    rpc1 = esp.cmd("link cmd arm-cm3 info", 1.2)
    check("C5-CrossISA-RPC-ARM-Info",
          "[link resp] arm-cm3 => ARM V2M-MPS2 AN385" in rpc1 and "25MHz" in rpc1,
          rpc1)

    # C6: Cross-ISA Remote Hardware GPIO Control (32-bit ESP32-C3 toggles 64-bit SiFive GPIO3!)
    g1 = esp.cmd("link cmd sifive-u gpio mode 3 out", 1.0)
    g2 = esp.cmd("link cmd sifive-u gpio set 3 1", 1.0)
    g3 = esp.cmd("link cmd sifive-u gpio get 3", 1.0)
    g4 = rv64.cmd("gpio status", 0.5)
    check("C6-CrossISA-Remote-GPIO-RV64",
          "sifive-u => OK" in g1 and "OK:1" in g2 and "sifive-u => 1" in g3 and "GPIO3" in g4 and "HIGH (1)" in g4,
          g1 + g2 + g3 + g4)

    # C7: ARM Cortex-M3 -> ESP32-C3 Telemetry Fan-In + Auto-Spool into MolyFS v2 `cluster.log`
    esp.cmd("logbuf clear cluster.log", 0.4)
    esp.cmd("link serve spool", 0.5)
    t_tx = arm.cmd('link telemetry arm_sensor temp=24.6C', 0.6)
    e_rx = esp.read_for(0.9)
    lb_st = esp.cmd("logbuf status cluster.log", 0.5)
    lb_pk = esp.cmd("logbuf peek 4 cluster.log", 0.5)
    esp.cmd("link serve stop; logbuf clear cluster.log", 0.5)
    check("C7-CrossISA-Telemetry-Spool",
          "Sent TELEMETRY" in t_tx
          and '"topic":"molylink"' in e_rx
          and "'cluster.log' : 1 record(s)" in lb_st
          and "temp=24.6C" in lb_pk,
          t_tx + e_rx + lb_st + lb_pk)

    # C8: Zero CRC16 errors & zero heap leaks across all 3 heterogeneous kernels!
    st_e = esp.cmd("link status", 0.4)
    st_a = arm.cmd("link status", 0.4)
    st_r = rv64.cmd("link status", 0.4)
    m_e = esp.cmd("mem test", 0.5)
    m_a = arm.cmd("mem test", 0.5)
    m_r = rv64.cmd("mem test", 0.5)
    check("C8-Cluster-ZeroCRC-ZeroLeak",
          "CRC_ERR=0" in st_e and "CRC_ERR=0" in st_a and "CRC_ERR=0" in st_r
          and "PASS: zero leak" in m_e and "PASS: zero leak" in m_a and "PASS: zero leak" in m_r
          and bus_bytes > 100,
          f"bus={bus_bytes}B | {st_e[-80:]} | {st_a[-80:]} | {st_r[-80:]}")

finally:
    stop_bus = True
    for n in nodes:
        n.close()
    for srv, _ in bus_servers.values():
        try:
            srv.close()
        except Exception:
            pass

print(f"\n=== 3-ISA HETEROGENEOUS CLUSTER RESULT: {passed}/{passed + failed} PASSED (Crossbar transferred {bus_bytes} B) ===")
sys.exit(0 if failed == 0 else 1)
PY
rm -f "$ESP_FLASH"
