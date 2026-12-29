#!/usr/bin/env python3
"""
Moly Studio Multi-Board 3-ISA Virtual Crossbar Bus Daemon (WSL2 helper).

Boots three heterogeneous Moly OS QEMU kernels simultaneously and bridges their
real hardware UART1 ports onto a virtual 3-wire crossbar bus:
  - esp32c3  (32-bit RISC-V `riscv32imc` — Gateway)
  - arm-cm3  (32-bit ARM Cortex-M3 `thumbv7m` — Worker 1)
  - sifive-u (64-bit RISC-V `riscv64imac` + GPIO0 — Worker 2)

Accepts newline-delimited JSON commands on stdin and replies with JSON lines on stdout:
  {"op": "status"}
  {"op": "cmd", "node": "esp32c3", "command": "link ping arm-cm3"}
  {"op": "stop"}
"""

from __future__ import annotations

import json
import os
import pty
import select
import shutil
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
TARGET_DIR = Path(os.environ.get("CARGO_TARGET_DIR", str(Path.home() / ".cache" / "moly-os-target")))
ESP_FLASH_SRC = REPO_ROOT / "build" / "moly-esp32c3-flash.bin"
ESP_FLASH_TMP = Path("/tmp/moly-studio-cluster-esp32c3.bin")
ARM_ELF = TARGET_DIR / "thumbv7m-none-eabi" / "release" / "moly-mps2-an385"
RV64_ELF = TARGET_DIR / "riscv64imac-unknown-none-elf" / "release" / "moly-sifive-u"

bus_servers: dict[str, tuple[socket.socket, int]] = {}
bus_clients: dict[str, socket.socket] = {}
bus_lock = threading.Lock()
stop_bus = False
bus_bytes = 0
bus_frames = 0


def emit(obj: dict) -> None:
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()


def make_bus_endpoint(name: str) -> int:
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", 0))
    srv.listen(1)
    port = srv.getsockname()[1]
    bus_servers[name] = (srv, port)
    return port


def bus_worker(name: str, srv: socket.socket) -> None:
    global bus_bytes, bus_frames
    srv.settimeout(20.0)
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
                if b"\xaa\x55" in data:
                    bus_frames += data.count(b"\xaa\x55")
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


class QemuNode:
    def __init__(self, node_id: str, board: str, arch: str, role: str, argv: list[str]) -> None:
        self.node_id = node_id
        self.board = board
        self.arch = arch
        self.role = role
        self.ready = False
        self.lock = threading.Lock()
        self.master, slave = pty.openpty()
        self.proc = subprocess.Popen(
            argv, stdin=slave, stdout=slave, stderr=slave, close_fds=True
        )
        os.close(slave)

    def read_for(self, sec: float) -> str:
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

    def read_until(self, needle: str, timeout: float = 12.0) -> tuple[bool, str]:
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

    def cmd(self, text: str, wait: float = 0.8) -> str:
        with self.lock:
            os.write(self.master, (text + "\r").encode("utf-8"))
            raw = self.read_for(wait)
        lines = [ln.strip() for ln in raw.replace("\r", "").splitlines() if ln.strip()]
        # Drop echoed input line and trailing prompt
        if lines and lines[0] == text.strip():
            lines = lines[1:]
        if lines and lines[-1] == "moly>":
            lines = lines[:-1]
        return "\n".join(lines)

    def info_dict(self) -> dict:
        return {
            "id": self.node_id,
            "board": self.board,
            "arch": self.arch,
            "role": self.role,
            "online": self.ready and (self.proc.poll() is None),
        }

    def close(self) -> None:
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


def main() -> int:
    global stop_bus
    if not ESP_FLASH_SRC.exists():
        emit({"type": "error", "msg": f"Missing {ESP_FLASH_SRC}; build ESP32-C3 first"})
        return 1
    if not ARM_ELF.exists() or not RV64_ELF.exists():
        emit({"type": "log", "msg": "Building ARM Cortex-M3 & SiFive U540 workers..."})
        subprocess.run(
            ["bash", "-lc", f"cd '{REPO_ROOT}' && cargo build --release --target thumbv7m-none-eabi -p moly-board-mps2-an385 && cargo build --release --target riscv64imac-unknown-none-elf -p moly-board-sifive-u"],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )

    shutil.copy2(ESP_FLASH_SRC, ESP_FLASH_TMP)

    p_esp = make_bus_endpoint("esp32c3")
    p_arm = make_bus_endpoint("arm-cm3")
    p_rv64 = make_bus_endpoint("sifive-u")

    for nm, (srv, _) in bus_servers.items():
        threading.Thread(target=bus_worker, args=(nm, srv), daemon=True).start()

    esp_qemu = str(Path.home() / "opt" / "esp-qemu" / "qemu" / "bin" / "qemu-system-riscv32")
    if not Path(esp_qemu).exists():
        esp_qemu = "qemu-system-riscv32"

    nodes: dict[str, QemuNode] = {
        "esp32c3": QemuNode(
            "esp32c3",
            "ESP32-C3 (RISC-V IoT MCU)",
            "riscv32imc",
            "GATEWAY",
            [
                esp_qemu, "-nographic", "-machine", "esp32c3",
                "-drive", f"file={ESP_FLASH_TMP},if=mtd,format=raw",
                "-serial", "mon:stdio",
                "-serial", f"tcp:127.0.0.1:{p_esp}",
            ],
        ),
        "arm-cm3": QemuNode(
            "arm-cm3",
            "ARM V2M-MPS2 AN385 (Cortex-M3)",
            "thumbv7m",
            "WORKER",
            [
                "/usr/bin/qemu-system-arm", "-nographic", "-machine", "mps2-an385",
                "-kernel", str(ARM_ELF),
                "-serial", "mon:stdio",
                "-serial", f"tcp:127.0.0.1:{p_arm}",
            ],
        ),
        "sifive-u": QemuNode(
            "sifive-u",
            "SiFive Freedom U540 (64-bit)",
            "riscv64imac",
            "WORKER",
            [
                "/usr/bin/qemu-system-riscv64", "-nographic", "-machine", "sifive_u",
                "-bios", "none", "-kernel", str(RV64_ELF),
                "-serial", "mon:stdio",
                "-serial", f"tcp:127.0.0.1:{p_rv64}",
            ],
        ),
    }

    try:
        for n in nodes.values():
            ok, _ = n.read_until("moly> ", 12.0)
            n.ready = ok
        nodes["arm-cm3"].cmd("link on; link serve", 0.7)
        nodes["sifive-u"].cmd("link on; link serve", 0.7)
        nodes["esp32c3"].cmd("link on", 0.5)

        emit({
            "type": "ready",
            "bus_bytes": bus_bytes,
            "bus_frames": bus_frames,
            "nodes": [n.info_dict() for n in nodes.values()],
        })

        for line in sys.stdin:
            line = line.strip()
            if not line:
                continue
            try:
                req = json.loads(line)
            except Exception:
                continue
            op = req.get("op")
            req_id = req.get("req_id")
            if op == "stop":
                emit({"type": "reply", "req_id": req_id, "ok": True})
                break
            elif op == "status":
                emit({
                    "type": "reply",
                    "req_id": req_id,
                    "ok": True,
                    "bus_bytes": bus_bytes,
                    "bus_frames": bus_frames,
                    "nodes": [n.info_dict() for n in nodes.values()],
                })
            elif op == "cmd":
                nid = req.get("node", "esp32c3")
                command = str(req.get("command", "")).strip()
                wait = float(req.get("wait", 1.1))
                node = nodes.get(nid)
                if not node:
                    emit({"type": "reply", "req_id": req_id, "ok": False, "error": f"Unknown node '{nid}'"})
                else:
                    out = node.cmd(command, wait=wait)
                    emit({
                        "type": "reply",
                        "req_id": req_id,
                        "ok": True,
                        "node": nid,
                        "command": command,
                        "output": out,
                        "bus_bytes": bus_bytes,
                        "bus_frames": bus_frames,
                        "nodes": [n.info_dict() for n in nodes.values()],
                    })
    finally:
        stop_bus = True
        for n in nodes.values():
            n.close()
        for srv, _ in bus_servers.values():
            try:
                srv.close()
            except Exception:
                pass
        try:
            ESP_FLASH_TMP.unlink(missing_ok=True)
        except Exception:
            pass
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
