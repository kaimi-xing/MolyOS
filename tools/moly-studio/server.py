#!/usr/bin/env python3
"""
Moly Studio — Local Web Workbench for Moly OS (ESP32-C3 / RISC-V IoT OS)

Features:
- Automatic Windows COM port detection with ESP32-C3 Native USB-JTAG / USB-UART tagging
- One-click firmware flashing via `esptool` with live progress streaming (auto-pauses terminal)
- Dual-mode live terminal: Real Hardware COM (with auto-reconnect on reboot) OR local WSL2 QEMU TCP
- Multi-line Rust-Lite script sender + hardware reset (DTR/RTS) + Ctrl+C interrupt
- One-click WSL2 firmware build (`run.sh --build-only`) and QEMU TCP server launch (`run.sh --tcp`)
- GitHub Releases update checker & `.bin` downloader (`kaimi-xing/MolyOS`)
"""

from __future__ import annotations

import asyncio
import base64
import codecs
import json
import os
import queue
import re
import socket
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import zlib
from datetime import datetime
from pathlib import Path
from typing import Any, Optional

import serial
import serial.tools.list_ports
import uvicorn
from fastapi import FastAPI, HTTPException, WebSocket, WebSocketDisconnect
from fastapi.responses import FileResponse
from fastapi.staticfiles import StaticFiles
from pydantic import BaseModel

STUDIO_DIR = Path(__file__).resolve().parent
STATIC_DIR = STUDIO_DIR / "static"
PROJECT_ROOT = STUDIO_DIR.parent.parent
BUILD_DIR = PROJECT_ROOT / "build"
RELEASES_DIR = BUILD_DIR / "releases"
DEFAULT_REPO = "kaimi-xing/MolyOS"
DEFAULT_QEMU_PORT = 4320
WSL_DISTRO = os.environ.get("MOLY_WSL_DISTRO", "Ubuntu-22.04")

BUILD_DIR.mkdir(parents=True, exist_ok=True)
RELEASES_DIR.mkdir(parents=True, exist_ok=True)


def get_local_os_version() -> str:
    cargo = PROJECT_ROOT / "Cargo.toml"
    if cargo.exists():
        text = cargo.read_text(encoding="utf-8", errors="replace")
        m = re.search(r'^version\s*=\s*"([^"]+)"', text, re.MULTILINE)
        if m:
            return m.group(1)
    return "0.5.1"


def classify_usb_port(p: Any) -> dict[str, Any]:
    vid = p.vid
    pid = p.pid
    desc = p.description or ""
    hwid = p.hwid or ""
    badge = "USB Serial"
    recommended = False

    if vid == 0x303A and pid == 0x1001:
        badge = "ESP32-C3 Native USB-JTAG"
        recommended = True
    elif vid == 0x303A:
        badge = "Espressif USB"
        recommended = True
    elif vid == 0x10C4:
        badge = "CP210x USB-UART"
        recommended = True
    elif vid == 0x1A86:
        badge = "CH340/CH9102 USB-UART"
        recommended = True
    elif vid == 0x0403:
        badge = "FTDI USB-UART"
        recommended = True
    elif "bluetooth" in desc.lower():
        badge = "Bluetooth Serial"

    return {
        "device": p.device,
        "description": desc,
        "manufacturer": p.manufacturer or "",
        "vid": f"0x{vid:04X}" if vid is not None else None,
        "pid": f"0x{pid:04X}" if pid is not None else None,
        "hwid": hwid,
        "badge": badge,
        "recommended": recommended,
    }


def list_firmware_files() -> list[dict[str, Any]]:
    items: list[dict[str, Any]] = []
    local_bin = BUILD_DIR / "moly-esp32c3-flash.bin"
    if local_bin.exists():
        st = local_bin.stat()
        items.append(
            {
                "id": "local:moly-esp32c3-flash.bin",
                "name": "moly-esp32c3-flash.bin (Local)",
                "source": "local",
                "version": f"v{get_local_os_version()}",
                "path": str(local_bin),
                "size": st.st_size,
                "modified": datetime.fromtimestamp(st.st_mtime).strftime("%Y-%m-%d %H:%M:%S"),
            }
        )

    if RELEASES_DIR.exists():
        for f in sorted(RELEASES_DIR.glob("*.bin"), key=lambda x: x.stat().st_mtime, reverse=True):
            st = f.stat()
            items.append(
                {
                    "id": f"release:{f.name}",
                    "name": f.name,
                    "source": "github",
                    "version": f.name.split("-")[0] if "-" in f.name else "release",
                    "path": str(f),
                    "size": st.st_size,
                    "modified": datetime.fromtimestamp(st.st_mtime).strftime("%Y-%m-%d %H:%M:%S"),
                }
            )
    return items


def resolve_firmware_path(fw_id: str) -> Path:
    if fw_id == "local:moly-esp32c3-flash.bin":
        path = BUILD_DIR / "moly-esp32c3-flash.bin"
    elif fw_id.startswith("release:"):
        fname = Path(fw_id.split(":", 1)[1]).name
        path = RELEASES_DIR / fname
    else:
        raise HTTPException(status_code=400, detail="Invalid firmware identifier")
    if not path.exists():
        raise HTTPException(status_code=404, detail=f"Firmware file not found: {path.name}")
    return path


class TerminalBridge:
    """Manages a single active hardware COM or QEMU TCP session and broadcasts to WebSockets."""

    def __init__(self) -> None:
        self.mode: str = "idle"  # "idle" | "serial" | "tcp"
        self.target: str = ""
        self.baud: int = 115200
        self.auto_reconnect: bool = True
        self.connected: bool = False

        self._ser: Optional[serial.Serial] = None
        self._sock: Optional[socket.socket] = None
        self._stop_evt = threading.Event()
        self._thread: Optional[threading.Thread] = None
        self._io_lock = threading.Lock()
        self._clients: set[WebSocket] = set()
        self._loop: Optional[asyncio.AbstractEventLoop] = None
        # Synchronous RPC capture channel for clean MolyFS file transfers
        self._rpc_lock = threading.Lock()
        self._rpc_queue: Optional[queue.Queue[str]] = None
        self._rpc_suppress_ui: bool = False
        self._rpc_line_buf: str = ""
        self._utf8_decoder = codecs.getincrementaldecoder("utf-8")("replace")

    def bind_loop(self, loop: asyncio.AbstractEventLoop) -> None:
        self._loop = loop

    def add_client(self, ws: WebSocket) -> None:
        self._clients.add(ws)

    def remove_client(self, ws: WebSocket) -> None:
        self._clients.discard(ws)

    def status_payload(self, msg: str = "") -> dict[str, Any]:
        return {
            "type": "status",
            "connected": self.connected,
            "mode": self.mode,
            "target": self.target,
            "baud": self.baud,
            "auto_reconnect": self.auto_reconnect,
            "msg": msg,
        }

    def broadcast(self, payload: dict[str, Any]) -> None:
        if not self._loop or not self._clients:
            return
        text = json.dumps(payload, ensure_ascii=False)
        for ws in list(self._clients):
            asyncio.run_coroutine_threadsafe(self._safe_send(ws, text), self._loop)

    async def _safe_send(self, ws: WebSocket, text: str) -> None:
        try:
            await ws.send_text(text)
        except Exception:
            self._clients.discard(ws)

    def disconnect(self, reason: str = "Disconnected") -> None:
        self._stop_evt.set()
        with self._io_lock:
            if self._ser is not None:
                try:
                    self._ser.close()
                except Exception:
                    pass
                self._ser = None
            if self._sock is not None:
                try:
                    self._sock.shutdown(socket.SHUT_RDWR)
                except Exception:
                    pass
                try:
                    self._sock.close()
                except Exception:
                    pass
                self._sock = None
        if self._thread and self._thread.is_alive() and self._thread is not threading.current_thread():
            self._thread.join(timeout=1.5)
        self._thread = None
        self.connected = False
        self.mode = "idle"
        self.target = ""
        self._utf8_decoder.reset()
        self.broadcast(self.status_payload(reason))

    def connect_serial(self, port: str, baud: int = 115200, auto_reconnect: bool = True) -> None:
        self.disconnect("Switching connection...")
        self._stop_evt.clear()
        try:
            ser = serial.Serial()
            ser.port = port
            ser.baudrate = baud
            ser.timeout = 0.05
            ser.write_timeout = 1.0
            # Keep DTR/RTS inactive before opening so opening the console doesn't accidentally hold chip in reset
            ser.dtr = False
            ser.rts = False
            ser.open()
        except Exception as exc:
            self.broadcast(self.status_payload(f"Failed to open {port}: {exc}"))
            return

        with self._io_lock:
            self._ser = ser
        self.mode = "serial"
        self.target = port
        self.baud = baud
        self.auto_reconnect = auto_reconnect
        self.connected = True
        self.broadcast(self.status_payload(f"Connected to {port} @ {baud} baud"))
        self._thread = threading.Thread(target=self._serial_reader_loop, daemon=True)
        self._thread.start()

    def connect_tcp(self, host: str = "127.0.0.1", port: int = DEFAULT_QEMU_PORT) -> None:
        self.disconnect("Switching connection...")
        self._stop_evt.clear()
        try:
            sock = socket.create_connection((host, port), timeout=3.0)
            sock.settimeout(0.05)
        except Exception as exc:
            self.broadcast(
                self.status_payload(
                    f"Cannot connect to QEMU TCP {host}:{port} ({exc}) — start QEMU first."
                )
            )
            return

        with self._io_lock:
            self._sock = sock
        self.mode = "tcp"
        self.target = f"{host}:{port}"
        self.connected = True
        self.broadcast(self.status_payload(f"Connected to local QEMU ({host}:{port})"))
        self._thread = threading.Thread(target=self._tcp_reader_loop, daemon=True)
        self._thread.start()

    def send_bytes(self, data: bytes) -> bool:
        if not self.connected:
            return False
        with self._io_lock:
            try:
                if self.mode == "serial" and self._ser and self._ser.is_open:
                    self._ser.write(data)
                    self._ser.flush()
                    return True
                if self.mode == "tcp" and self._sock:
                    self._sock.sendall(data)
                    return True
            except Exception as exc:
                self.broadcast({"type": "sys", "level": "warn", "msg": f"TX error: {exc}"})
        return False

    def hardware_reset(self) -> bool:
        """Pulse RTS on ESP32-C3 USB-JTAG / USB-UART to cleanly reboot the MCU."""
        if self.mode != "serial":
            return False
        with self._io_lock:
            ser = self._ser
            if not ser or not ser.is_open:
                return False
            try:
                ser.dtr = False
                ser.rts = True
                time.sleep(0.08)
                ser.rts = False
                self.broadcast({"type": "sys", "level": "info", "msg": "Hardware reset triggered (RTS pulse)"})
                return True
            except Exception as exc:
                self.broadcast({"type": "sys", "level": "warn", "msg": f"Hardware reset failed: {exc}"})
                return False

    def _emit_rx(self, raw: bytes) -> None:
        text = self._utf8_decoder.decode(raw, final=False)
        q = self._rpc_queue
        if q is not None:
            clean = re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", text).replace("\r\n", "\n").replace("\r", "\n")
            self._rpc_line_buf += clean
            while "\n" in self._rpc_line_buf:
                line, self._rpc_line_buf = self._rpc_line_buf.split("\n", 1)
                q.put(line)
            if self._rpc_suppress_ui:
                return

        self.broadcast(
            {
                "type": "rx",
                "text": text,
                "hex": " ".join(f"{b:02X}" for b in raw),
            }
        )

    def _rpc_read_until(
        self,
        q: queue.Queue[str],
        stop_prefixes: tuple[str, ...],
        timeout: float = 6.0,
    ) -> tuple[list[str], Optional[str]]:
        lines: list[str] = []
        deadline = time.time() + timeout
        while time.time() < deadline:
            rem = max(0.02, deadline - time.time())
            try:
                line = q.get(timeout=min(0.15, rem))
            except queue.Empty:
                continue
            stripped = line.strip()
            lines.append(stripped)
            for pfx in stop_prefixes:
                if pfx in stripped:
                    return lines, stripped
            if "repl>" in stripped or "[syntax]" in stripped:
                return lines, "IN_REPL"
        return lines, None

    def _rpc_drain_prompt(self, q: queue.Queue[str], wait_s: float = 0.04) -> None:
        """Consume the trailing `moly> ` prompt chunk before re-enabling UI streaming
        so partial ANSI escape sequences never leak into the terminal."""
        deadline = time.time() + wait_s
        while time.time() < deadline:
            try:
                q.get(timeout=0.015)
            except queue.Empty:
                if "moly>" in self._rpc_line_buf or "repl>" in self._rpc_line_buf:
                    break

    def fs_list(self) -> dict[str, Any]:
        if not self.connected:
            raise HTTPException(status_code=409, detail="Not connected to a serial port or local QEMU")
        with self._rpc_lock:
            q: queue.Queue[str] = queue.Queue()
            self._rpc_line_buf = ""
            self._rpc_suppress_ui = True
            self._rpc_queue = q
            try:
                self.send_bytes(b"fs ls --raw\r")
                lines, match = self._rpc_read_until(q, ("MFS_LS_END", "Unknown command"), timeout=4.0)
                self._rpc_drain_prompt(q)
            finally:
                self._rpc_queue = None
                self._rpc_suppress_ui = False
                self._rpc_line_buf = ""

        if match == "IN_REPL":
            raise HTTPException(status_code=409, detail="Currently in repl> mode; run `exit` back to moly> first")
        if not match or "MFS_LS_END" not in match:
            raise HTTPException(
                status_code=504,
                detail="MolyFS did not respond (verify Moly OS v0.5.1 firmware and moly> prompt)",
            )

        files: list[dict[str, Any]] = []
        stats = {"used_slots": 0, "max_slots": 32, "used_bytes": 0, "total_bytes": 524288}
        in_block = False
        for ln in lines:
            if ln == "MFS_LS_BEGIN":
                in_block = True
                continue
            if ln == "MFS_LS_END":
                break
            if not in_block:
                continue
            parts = ln.split()
            if len(parts) == 5 and parts[0] == "S":
                stats = {
                    "used_slots": int(parts[1]),
                    "max_slots": int(parts[2]),
                    "used_bytes": int(parts[3]),
                    "total_bytes": int(parts[4]),
                }
            elif len(parts) == 5 and parts[0] == "F":
                flags = int(parts[3])
                files.append(
                    {
                        "name": parts[1],
                        "size": int(parts[2]),
                        "flags": flags,
                        "autorun": bool(flags & 1),
                        "binary": bool(flags & 2),
                        "crc32": parts[4],
                    }
                )
        return {"files": files, "stats": stats}

    def fs_upload(self, name: str, content: str, autorun: bool = False) -> dict[str, Any]:
        if not self.connected:
            raise HTTPException(status_code=409, detail="Not connected to a serial port or local QEMU")
        raw_bytes = content.encode("utf-8")
        if len(raw_bytes) > 16256:
            raise HTTPException(status_code=400, detail="File exceeds 16,256-byte single-slot limit")
        crc = zlib.crc32(raw_bytes) & 0xFFFFFFFF
        b64 = base64.b64encode(raw_bytes).decode("ascii")
        flags = 1 if autorun else 0
        t0 = time.perf_counter()

        with self._rpc_lock:
            q: queue.Queue[str] = queue.Queue()
            self._rpc_line_buf = ""
            self._rpc_suppress_ui = True
            self._rpc_queue = q
            try:
                self.send_bytes(f"fs upload {name} {flags}\r".encode("utf-8"))
                _, ready = self._rpc_read_until(q, ("MFS_UPLOAD_READY", "MFS_ERR"), timeout=3.0)
                if ready == "IN_REPL":
                    raise HTTPException(status_code=409, detail="Currently in repl> mode; run `exit` back to moly> first")
                if not ready or "MFS_UPLOAD_READY" not in ready:
                    raise HTTPException(status_code=500, detail=f"Device rejected upload: {ready or 'timeout'}")

                for i in range(0, len(b64), 64):
                    self.send_bytes((b64[i : i + 64] + "\r").encode("ascii"))
                    time.sleep(0.008)
                self.send_bytes(f"EOF {crc:08X}\r".encode("ascii"))

                _, done = self._rpc_read_until(q, ("MFS_UPLOAD_OK", "MFS_ERR"), timeout=8.0)
                self._rpc_drain_prompt(q)
            finally:
                self._rpc_queue = None
                self._rpc_suppress_ui = False
                self._rpc_line_buf = ""

        if not done or "MFS_UPLOAD_OK" not in done:
            raise HTTPException(status_code=500, detail=f"Upload verification failed: {done or 'write timeout'}")

        dt_ms = round((time.perf_counter() - t0) * 1000.0, 1)
        self.broadcast(
            {
                "type": "sys",
                "level": "info",
                "msg": f"Uploaded {name} ({len(raw_bytes)} B, CRC32={crc:08X}, autorun={'ON' if autorun else 'OFF'}, {dt_ms} ms)",
            }
        )
        return {
            "ok": True,
            "name": name,
            "size": len(raw_bytes),
            "autorun": autorun,
            "crc32": f"{crc:08X}",
            "elapsed_ms": dt_ms,
        }

    def fs_download(self, name: str) -> dict[str, Any]:
        if not self.connected:
            raise HTTPException(status_code=409, detail="Not connected to a serial port or local QEMU")
        with self._rpc_lock:
            q: queue.Queue[str] = queue.Queue()
            self._rpc_line_buf = ""
            self._rpc_suppress_ui = True
            self._rpc_queue = q
            try:
                self.send_bytes(f"fs download {name}\r".encode("utf-8"))
                lines, done = self._rpc_read_until(q, ("MFS_DL_END", "MFS_ERR"), timeout=6.0)
                self._rpc_drain_prompt(q)
            finally:
                self._rpc_queue = None
                self._rpc_suppress_ui = False
                self._rpc_line_buf = ""

        if done == "IN_REPL":
            raise HTTPException(status_code=409, detail="Currently in repl> mode; run `exit` back to moly> first")
        if not done or "MFS_DL_END" not in done:
            raise HTTPException(status_code=404, detail=f"Download failed: {done or 'timeout'}")

        b64_chunks: list[str] = []
        meta = {"name": name, "size": 0, "flags": 0, "crc32": ""}
        in_dl = False
        for ln in lines:
            if ln.startswith("MFS_DL_BEGIN "):
                parts = ln.split()
                if len(parts) >= 5:
                    meta = {
                        "name": parts[1],
                        "size": int(parts[2]),
                        "flags": int(parts[3]),
                        "crc32": parts[4],
                    }
                in_dl = True
                continue
            if ln == "MFS_DL_END":
                break
            if in_dl and ln:
                b64_chunks.append(ln)

        raw_bytes = base64.b64decode("".join(b64_chunks))
        actual_crc = f"{zlib.crc32(raw_bytes) & 0xFFFFFFFF:08X}"
        if meta["crc32"] and actual_crc != meta["crc32"].upper():
            raise HTTPException(status_code=500, detail="Download CRC32 mismatch")
        return {
            "ok": True,
            "name": meta["name"],
            "size": len(raw_bytes),
            "autorun": bool(meta["flags"] & 1),
            "crc32": actual_crc,
            "content": raw_bytes.decode("utf-8", errors="replace"),
        }

    def fs_delete(self, name: str) -> dict[str, Any]:
        if not self.connected:
            raise HTTPException(status_code=409, detail="Not connected to a serial port or local QEMU")
        with self._rpc_lock:
            q: queue.Queue[str] = queue.Queue()
            self._rpc_line_buf = ""
            self._rpc_suppress_ui = True
            self._rpc_queue = q
            try:
                self.send_bytes(f"rm {name}\r".encode("utf-8"))
                _, done = self._rpc_read_until(q, ("MFS_RM_OK", "MFS_ERR"), timeout=4.0)
                self._rpc_drain_prompt(q)
            finally:
                self._rpc_queue = None
                self._rpc_suppress_ui = False
                self._rpc_line_buf = ""

        if not done or "MFS_RM_OK" not in done:
            raise HTTPException(status_code=500, detail=f"Delete failed: {done or 'timeout'}")
        self.broadcast({"type": "sys", "level": "info", "msg": f"Deleted {name} from onboard Flash"})
        return {"ok": True, "name": name}

    def fs_set_autorun(self, name: str, enable: bool) -> dict[str, Any]:
        if not self.connected:
            raise HTTPException(status_code=409, detail="Not connected to a serial port or local QEMU")
        flag = "on" if enable else "off"
        with self._rpc_lock:
            q: queue.Queue[str] = queue.Queue()
            self._rpc_line_buf = ""
            self._rpc_suppress_ui = True
            self._rpc_queue = q
            try:
                self.send_bytes(f"fs auto {name} {flag}\r".encode("utf-8"))
                _, done = self._rpc_read_until(q, ("MFS_AUTO_OK", "MFS_ERR"), timeout=5.0)
                self._rpc_drain_prompt(q)
            finally:
                self._rpc_queue = None
                self._rpc_suppress_ui = False
                self._rpc_line_buf = ""

        if not done or "MFS_AUTO_OK" not in done:
            raise HTTPException(status_code=500, detail=f"Failed to update autorun: {done or 'timeout'}")
        self.broadcast(
            {"type": "sys", "level": "info", "msg": f"Set autorun for {name} -> {'ON' if enable else 'OFF'}"}
        )
        return {"ok": True, "name": name, "autorun": enable}

    def tasks_list(self) -> dict[str, Any]:
        if not self.connected:
            raise HTTPException(status_code=409, detail="Not connected to a serial port or local QEMU")
        with self._rpc_lock:
            q: queue.Queue[str] = queue.Queue()
            self._rpc_line_buf = ""
            self._rpc_suppress_ui = True
            self._rpc_queue = q
            try:
                self.send_bytes(b"ps\r")
                lines, match = self._rpc_read_until(q, ("preemptive context switches",), timeout=3.5)
                self._rpc_drain_prompt(q)
            finally:
                self._rpc_queue = None
                self._rpc_suppress_ui = False
                self._rpc_line_buf = ""

        if match == "IN_REPL":
            raise HTTPException(status_code=409, detail="Currently in repl> mode; run `exit` back to moly> first")
        if not match:
            raise HTTPException(status_code=504, detail="Timed out reading task list")

        row_re = re.compile(
            r"^\s*(\d+)\s+(\*)?\s*(\S+)\s+(\d+)\s+(\S+)\s+(\d+)\s+(\d+)\s+(\d+/\d+\s*B)"
        )
        tasks: list[dict[str, Any]] = []
        for ln in lines:
            m = row_re.match(ln)
            if m:
                tasks.append(
                    {
                        "id": int(m.group(1)),
                        "protected": bool(m.group(2)),
                        "name": m.group(3),
                        "priority": int(m.group(4)),
                        "state": m.group(5),
                        "cpu_ms": int(m.group(6)),
                        "switches": int(m.group(7)),
                        "stack": m.group(8),
                    }
                )
        return {"tasks": tasks}

    def task_action(self, task_id: int, action: str) -> dict[str, Any]:
        if not self.connected:
            raise HTTPException(status_code=409, detail="Not connected to a serial port or local QEMU")
        if action not in ("pause", "resume", "kill"):
            raise HTTPException(status_code=400, detail="Unsupported task action")
        with self._rpc_lock:
            q: queue.Queue[str] = queue.Queue()
            self._rpc_line_buf = ""
            self._rpc_suppress_ui = True
            self._rpc_queue = q
            try:
                self.send_bytes(f"{action} {task_id}\r".encode("ascii"))
                _, done = self._rpc_read_until(
                    q, ("Paused", "Resumed", "Killed", "Error:", "task not found"), timeout=3.5
                )
                self._rpc_drain_prompt(q)
            finally:
                self._rpc_queue = None
                self._rpc_suppress_ui = False
                self._rpc_line_buf = ""

        if done == "IN_REPL":
            raise HTTPException(status_code=409, detail="Currently in repl> mode; run `exit` back to moly> first")
        if not done or "Error:" in done:
            raise HTTPException(status_code=400, detail=done or "Operation timed out")
        verb = {"pause": "Paused", "resume": "Resumed", "kill": "Stopped"}[action]
        self.broadcast({"type": "sys", "level": "info", "msg": f"{verb} task #{task_id}"})
        return {"ok": True, "id": task_id, "action": action, "detail": done}

    def _serial_reader_loop(self) -> None:
        port = self.target
        baud = self.baud
        while not self._stop_evt.is_set():
            try:
                with self._io_lock:
                    ser = self._ser
                if ser is None or not ser.is_open:
                    break
                n = ser.in_waiting
                chunk = ser.read(max(1, min(n, 2048)))
                if chunk:
                    self._emit_rx(chunk)
            except (serial.SerialException, OSError) as exc:
                if self._stop_evt.is_set():
                    break
                with self._io_lock:
                    if self._ser:
                        try:
                            self._ser.close()
                        except Exception:
                            pass
                        self._ser = None
                self.connected = False
                if not self.auto_reconnect:
                    self.mode = "idle"
                    self.broadcast(self.status_payload(f"Port {port} disconnected: {exc}"))
                    return

                self.broadcast(
                    self.status_payload(
                        f"{port} disconnected (device rebooting?) — waiting to auto-reconnect..."
                    )
                )
                reconnected = False
                deadline = time.time() + 10.0
                while not self._stop_evt.is_set() and time.time() < deadline:
                    time.sleep(0.35)
                    try:
                        ser = serial.Serial()
                        ser.port = port
                        ser.baudrate = baud
                        ser.timeout = 0.05
                        ser.write_timeout = 1.0
                        ser.dtr = False
                        ser.rts = False
                        ser.open()
                        with self._io_lock:
                            self._ser = ser
                        self.connected = True
                        reconnected = True
                        self.broadcast(self.status_payload(f"Auto-reconnected to {port}"))
                        break
                    except Exception:
                        continue
                if not reconnected:
                    self.mode = "idle"
                    self.target = ""
                    self.broadcast(self.status_payload(f"Auto-reconnect timed out for {port}"))
                    return

    def _tcp_reader_loop(self) -> None:
        target = self.target
        while not self._stop_evt.is_set():
            try:
                with self._io_lock:
                    sock = self._sock
                if sock is None:
                    break
                chunk = sock.recv(2048)
                if not chunk:
                    if not self._stop_evt.is_set():
                        self.connected = False
                        self.mode = "idle"
                        self.target = ""
                        self.broadcast(self.status_payload(f"QEMU TCP {target} closed"))
                    return
                self._emit_rx(chunk)
            except socket.timeout:
                continue
            except OSError as exc:
                if not self._stop_evt.is_set():
                    self.connected = False
                    self.mode = "idle"
                    self.target = ""
                    self.broadcast(self.status_payload(f"QEMU TCP {target} error: {exc}"))
                return


class QemuManager:
    """Starts and stops the local WSL2 Espressif QEMU ESP32-C3 simulator in TCP mode."""

    def __init__(self) -> None:
        self.proc: Optional[subprocess.Popen[str]] = None
        self.port: int = DEFAULT_QEMU_PORT
        self.uart1_port: Optional[int] = None
        self.logs: list[str] = []
        self._lock = threading.Lock()

    def is_running(self) -> bool:
        return self.proc is not None and self.proc.poll() is None

    def status(self) -> dict[str, Any]:
        return {
            "running": self.is_running(),
            "port": self.port,
            "uart1_port": self.uart1_port,
            "pid": self.proc.pid if self.is_running() and self.proc else None,
            "recent_logs": self.logs[-12:],
        }

    def start(self, port: int = DEFAULT_QEMU_PORT, uart1_port: Optional[int] = None) -> dict[str, Any]:
        with self._lock:
            if self.is_running():
                return self.status()
            self.port = port
            self.uart1_port = uart1_port
            self.logs = []

            bash_cmd = f"bash run.sh --tcp {port}"
            if uart1_port:
                bash_cmd += f" --uart1 {uart1_port}"

            cmd = [
                "wsl",
                "-d",
                WSL_DISTRO,
                "--cd",
                str(PROJECT_ROOT),
                "--",
                "bash",
                "-c",
                bash_cmd,
            ]
            self.proc = subprocess.Popen(
                cmd,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                encoding="utf-8",
                errors="replace",
                bufsize=1,
            )

            def _drain() -> None:
                assert self.proc and self.proc.stdout
                for line in self.proc.stdout:
                    self.logs.append(line.rstrip())
                    if len(self.logs) > 200:
                        self.logs = self.logs[-100:]

            threading.Thread(target=_drain, daemon=True).start()

        # Wait up to 20s for build + QEMU exec line (without opening a probe socket that would prematurely trigger wait=on)
        deadline = time.time() + 20.0
        while time.time() < deadline:
            if not self.is_running():
                break
            if any("[run]" in line for line in self.logs):
                time.sleep(0.45)
                break
            time.sleep(0.2)

        return self.status()

    def stop(self) -> dict[str, Any]:
        with self._lock:
            if self.proc and self.proc.poll() is None:
                try:
                    self.proc.terminate()
                    self.proc.wait(timeout=2.0)
                except Exception:
                    try:
                        self.proc.kill()
                    except Exception:
                        pass
            self.proc = None
            # Also ensure stray qemu-system-riscv32 inside WSL bound to this port is cleaned up
            try:
                subprocess.run(
                    [
                        "wsl",
                        "-d",
                        WSL_DISTRO,
                        "--",
                        "bash",
                        "-c",
                        f"pkill -f 'qemu-system-riscv32.*:{self.port}' 2>/dev/null || true",
                    ],
                    timeout=3.0,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
            except Exception:
                pass
        return self.status()


app = FastAPI(title="Moly Studio", version="0.5.1")
bridge = TerminalBridge()
qemu_mgr = QemuManager()


@app.on_event("startup")
async def _on_startup() -> None:
    bridge.bind_loop(asyncio.get_running_loop())


@app.on_event("shutdown")
async def _on_shutdown() -> None:
    bridge.disconnect("Server shutting down")
    qemu_mgr.stop()


@app.get("/")
async def index() -> FileResponse:
    return FileResponse(STATIC_DIR / "index.html")


app.mount("/static", StaticFiles(directory=str(STATIC_DIR)), name="static")


@app.get("/api/info")
async def api_info() -> dict[str, Any]:
    return {
        "studio_version": "0.5.1",
        "local_os_version": get_local_os_version(),
        "default_repo": DEFAULT_REPO,
        "project_root": str(PROJECT_ROOT),
        "python": sys.version.split()[0],
        "qemu": qemu_mgr.status(),
        "terminal": bridge.status_payload(),
    }


class FsUploadReq(BaseModel):
    name: str
    content: str
    autorun: bool = False
    run_after: bool = False


class FsNameReq(BaseModel):
    name: str


class FsAutorunReq(BaseModel):
    name: str
    enable: bool


@app.get("/api/fs/list")
async def api_fs_list() -> dict[str, Any]:
    return await asyncio.to_thread(bridge.fs_list)


@app.post("/api/fs/upload")
async def api_fs_upload(req: FsUploadReq) -> dict[str, Any]:
    res = await asyncio.to_thread(bridge.fs_upload, req.name.strip(), req.content, req.autorun)
    if req.run_after:
        await asyncio.sleep(0.05)
        await asyncio.to_thread(bridge.send_bytes, f"run {req.name.strip()}\r".encode("utf-8"))
    return res


@app.get("/api/fs/download")
async def api_fs_download(name: str) -> dict[str, Any]:
    return await asyncio.to_thread(bridge.fs_download, name.strip())


@app.post("/api/fs/delete")
async def api_fs_delete(req: FsNameReq) -> dict[str, Any]:
    return await asyncio.to_thread(bridge.fs_delete, req.name.strip())


@app.post("/api/fs/autorun")
async def api_fs_autorun(req: FsAutorunReq) -> dict[str, Any]:
    return await asyncio.to_thread(bridge.fs_set_autorun, req.name.strip(), req.enable)


@app.post("/api/fs/run")
async def api_fs_run(req: FsNameReq) -> dict[str, Any]:
    if not bridge.connected:
        raise HTTPException(status_code=409, detail="Not connected to a serial port or local QEMU")
    await asyncio.to_thread(bridge.send_bytes, f"run {req.name.strip()}\r".encode("utf-8"))
    return {"ok": True, "name": req.name.strip()}


class TaskActionReq(BaseModel):
    id: int
    action: str  # "pause" | "resume" | "kill"


@app.get("/api/tasks")
async def api_tasks() -> dict[str, Any]:
    return await asyncio.to_thread(bridge.tasks_list)


@app.post("/api/tasks/action")
async def api_task_action(req: TaskActionReq) -> dict[str, Any]:
    return await asyncio.to_thread(bridge.task_action, req.id, req.action)


@app.post("/api/fs/stop")
async def api_fs_stop(req: FsNameReq) -> dict[str, Any]:
    """Stop all running task instances matching a given filename."""
    target_name = req.name.strip()
    data = await asyncio.to_thread(bridge.tasks_list)
    stopped: list[int] = []
    for t in data["tasks"]:
        if not t["protected"] and t["name"] == target_name:
            await asyncio.to_thread(bridge.task_action, t["id"], "kill")
            stopped.append(t["id"])
    return {"ok": True, "name": target_name, "stopped_ids": stopped}


@app.post("/api/tasks/stop_all")
async def api_tasks_stop_all() -> dict[str, Any]:
    """Stop all non-protected user tasks currently running on the MCU."""
    data = await asyncio.to_thread(bridge.tasks_list)
    stopped: list[int] = []
    for t in data["tasks"]:
        if not t["protected"]:
            await asyncio.to_thread(bridge.task_action, t["id"], "kill")
            stopped.append(t["id"])
    return {"ok": True, "stopped_ids": stopped}


@app.get("/api/ports")
async def api_ports() -> dict[str, Any]:
    ports = [classify_usb_port(p) for p in serial.tools.list_ports.comports()]
    ports.sort(key=lambda x: (not x["recommended"], x["device"]))
    return {"ports": ports}


@app.get("/api/firmware")
async def api_firmware() -> dict[str, Any]:
    return {"firmware": list_firmware_files(), "local_version": get_local_os_version()}


class QemuStartReq(BaseModel):
    port: int = DEFAULT_QEMU_PORT
    uart1_port: Optional[int] = None


@app.get("/api/qemu/status")
async def api_qemu_status() -> dict[str, Any]:
    return qemu_mgr.status()


@app.post("/api/qemu/start")
async def api_qemu_start(req: QemuStartReq) -> dict[str, Any]:
    return await asyncio.to_thread(qemu_mgr.start, req.port, req.uart1_port)


@app.post("/api/qemu/stop")
async def api_qemu_stop() -> dict[str, Any]:
    if bridge.mode == "tcp":
        bridge.disconnect("QEMU stopped")
    return await asyncio.to_thread(qemu_mgr.stop)


class GithubCheckReq(BaseModel):
    repo: str = DEFAULT_REPO


def _validate_repo(repo: str) -> str:
    clean = repo.strip().removeprefix("https://github.com/").strip("/")
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", clean):
        raise HTTPException(status_code=400, detail="Invalid GitHub repo format (expected owner/repo)")
    return clean


def _github_get_json(url: str) -> tuple[int, Any]:
    req = urllib.request.Request(
        url,
        headers={
            "Accept": "application/vnd.github+json",
            "User-Agent": "MolyStudio/0.4.0",
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:
            return resp.status, json.loads(resp.read().decode("utf-8", errors="replace"))
    except urllib.error.HTTPError as e:
        body = e.read().decode("utf-8", errors="replace")
        try:
            parsed = json.loads(body)
        except Exception:
            parsed = {"message": body}
        return e.code, parsed


@app.post("/api/github/check")
async def api_github_check(req: GithubCheckReq) -> dict[str, Any]:
    repo = _validate_repo(req.repo)
    local_ver = get_local_os_version()

    def _query() -> dict[str, Any]:
        try:
            code, data = _github_get_json(f"https://api.github.com/repos/{repo}/releases/latest")
        except Exception as exc:
            return {
                "ok": False,
                "status": "network_error",
                "repo": repo,
                "local_version": f"v{local_ver}",
                "message": f"Cannot reach GitHub API: {exc}",
            }

        if code == 404:
            # Check if repository itself exists (might just have no published release yet)
            rcode, rdata = _github_get_json(f"https://api.github.com/repos/{repo}")
            if rcode == 200:
                return {
                    "ok": True,
                    "status": "no_releases",
                    "repo": repo,
                    "repo_url": rdata.get("html_url", f"https://github.com/{repo}"),
                    "local_version": f"v{local_ver}",
                    "message": "Repository reachable. No GitHub Releases published yet; use local build to flash.",
                    "assets": [],
                }
            return {
                "ok": False,
                "status": "not_found",
                "repo": repo,
                "local_version": f"v{local_ver}",
                "message": f"Repository '{repo}' not found or private (HTTP {rcode}).",
            }

        if code != 200:
            return {
                "ok": False,
                "status": "api_error",
                "repo": repo,
                "local_version": f"v{local_ver}",
                "message": data.get("message", f"GitHub API HTTP {code}"),
            }

        tag = str(data.get("tag_name", ""))
        norm_remote = tag.lstrip("vV")
        norm_local = local_ver.lstrip("vV")
        has_update = bool(norm_remote and norm_remote != norm_local)
        assets = [
            {
                "name": a.get("name", ""),
                "size": a.get("size", 0),
                "download_url": a.get("browser_download_url", ""),
            }
            for a in data.get("assets", [])
            if str(a.get("name", "")).lower().endswith(".bin")
        ]
        return {
            "ok": True,
            "status": "update_available" if has_update else "up_to_date",
            "repo": repo,
            "repo_url": f"https://github.com/{repo}",
            "release_url": data.get("html_url", ""),
            "tag": tag,
            "name": data.get("name") or tag,
            "published_at": data.get("published_at", ""),
            "body": (data.get("body") or "")[:1200],
            "local_version": f"v{local_ver}",
            "assets": assets,
        }

    return await asyncio.to_thread(_query)


class GithubDownloadReq(BaseModel):
    tag: str
    name: str
    download_url: str


@app.post("/api/github/download")
async def api_github_download(req: GithubDownloadReq) -> dict[str, Any]:
    parsed = urllib.parse.urlparse(req.download_url)
    allowed_hosts = {
        "github.com",
        "objects.githubusercontent.com",
        "release-assets.githubusercontent.com",
    }
    if parsed.scheme != "https" or parsed.hostname not in allowed_hosts:
        raise HTTPException(status_code=400, detail="Only official GitHub release HTTPS URLs are allowed")

    safe_tag = re.sub(r"[^A-Za-z0-9._-]", "_", req.tag or "release")
    safe_name = re.sub(r"[^A-Za-z0-9._-]", "_", Path(req.name).name)
    if not safe_name.lower().endswith(".bin"):
        raise HTTPException(status_code=400, detail="Only .bin firmware assets are allowed")

    dest = RELEASES_DIR / f"{safe_tag}-{safe_name}"

    def _download() -> int:
        http_req = urllib.request.Request(
            req.download_url, headers={"User-Agent": "MolyStudio/0.4.0"}
        )
        total = 0
        with urllib.request.urlopen(http_req, timeout=30) as resp, open(dest, "wb") as fp:
            while True:
                buf = resp.read(65536)
                if not buf:
                    break
                fp.write(buf)
                total += len(buf)
                if total > 16 * 1024 * 1024:
                    raise RuntimeError("Firmware asset exceeds 16 MB safety limit")
        return total

    try:
        size = await asyncio.to_thread(_download)
    except Exception as exc:
        if dest.exists():
            dest.unlink(missing_ok=True)
        raise HTTPException(status_code=502, detail=f"Download failed: {exc}")

    return {
        "ok": True,
        "id": f"release:{dest.name}",
        "name": dest.name,
        "size": size,
        "path": str(dest),
    }


@app.websocket("/ws/terminal")
async def ws_terminal(ws: WebSocket) -> None:
    await ws.accept()
    bridge.add_client(ws)
    await ws.send_text(json.dumps(bridge.status_payload("Ready"), ensure_ascii=False))
    try:
        while True:
            raw = await ws.receive_text()
            try:
                msg = json.loads(raw)
            except json.JSONDecodeError:
                continue

            cmd = msg.get("cmd")
            if cmd == "connect_serial":
                port = str(msg.get("port", "")).strip()
                baud = int(msg.get("baud", 115200))
                auto_rc = bool(msg.get("auto_reconnect", True))
                if port:
                    await asyncio.to_thread(bridge.connect_serial, port, baud, auto_rc)
            elif cmd == "connect_tcp":
                host = str(msg.get("host", "127.0.0.1")).strip()
                port = int(msg.get("port", DEFAULT_QEMU_PORT))
                await asyncio.to_thread(bridge.connect_tcp, host, port)
            elif cmd == "disconnect":
                await asyncio.to_thread(bridge.disconnect, "Disconnected by user")
            elif cmd == "send":
                data = str(msg.get("data", ""))
                if data:
                    await asyncio.to_thread(bridge.send_bytes, data.encode("utf-8"))
            elif cmd == "send_script":
                script = str(msg.get("script", ""))
                # Normalize line endings to \r, drop blank separator lines, and pace cleanly
                # so both `moly>` and `repl>` execute pasted multi-line blocks strictly in order.
                lines = script.replace("\r\n", "\n").replace("\r", "\n").split("\n")
                for line in lines:
                    if not line.strip():
                        continue
                    payload = (line + "\r").encode("utf-8")
                    await asyncio.to_thread(bridge.send_bytes, payload)
                    await asyncio.sleep(0.035)
            elif cmd == "send_hex":
                hex_str = str(msg.get("hex", "")).strip()
                try:
                    raw_bytes = bytes.fromhex(hex_str)
                    if raw_bytes:
                        await asyncio.to_thread(bridge.send_bytes, raw_bytes)
                except ValueError as exc:
                    await ws.send_text(
                        json.dumps({"type": "sys", "level": "warn", "msg": f"Invalid HEX: {exc}"})
                    )
            elif cmd == "reset_hw":
                await asyncio.to_thread(bridge.hardware_reset)
    except WebSocketDisconnect:
        pass
    finally:
        bridge.remove_client(ws)


async def _stream_subprocess(ws: WebSocket, cmd: list[str], cwd: Optional[str] = None) -> int:
    proc = await asyncio.create_subprocess_exec(
        *cmd,
        cwd=cwd,
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.STDOUT,
    )
    assert proc.stdout is not None
    pct_re = re.compile(r"\((\d+)\s*%\)")
    while True:
        line_bytes = await proc.stdout.readline()
        if not line_bytes:
            break
        line = line_bytes.decode("utf-8", errors="replace").rstrip("\r\n")
        payload: dict[str, Any] = {"type": "log", "line": line}
        m = pct_re.search(line)
        if m:
            payload["percent"] = int(m.group(1))
        await ws.send_text(json.dumps(payload, ensure_ascii=False))
    return await proc.wait()


@app.websocket("/ws/flash")
async def ws_flash(ws: WebSocket) -> None:
    await ws.accept()
    try:
        req = json.loads(await ws.receive_text())
        port = str(req.get("port", "")).strip()
        baud = int(req.get("baud", 460800))
        fw_id = str(req.get("firmware_id", "local:moly-esp32c3-flash.bin"))
        erase = bool(req.get("erase", False))
        auto_connect = bool(req.get("auto_connect", True))

        if not port:
            await ws.send_text(json.dumps({"type": "done", "ok": False, "msg": "No COM port selected"}))
            return

        try:
            fw_path = resolve_firmware_path(fw_id)
        except HTTPException as exc:
            await ws.send_text(json.dumps({"type": "done", "ok": False, "msg": exc.detail}))
            return

        # Release COM port cleanly if currently held by the serial terminal
        if bridge.mode == "serial" and bridge.target.upper() == port.upper():
            await ws.send_text(
                json.dumps({"type": "log", "line": f"[Studio] Releasing {port} for firmware flashing..."})
            )
            await asyncio.to_thread(bridge.disconnect, f"Paused {port} console for flashing")
            await asyncio.sleep(0.25)

        if erase:
            await ws.send_text(json.dumps({"type": "log", "line": f"[Flash] Erasing full Flash on {port}..."}))
            rc = await _stream_subprocess(
                ws,
                [sys.executable, "-m", "esptool", "--chip", "esp32c3", "--port", port, "erase_flash"],
            )
            if rc != 0:
                await ws.send_text(json.dumps({"type": "done", "ok": False, "msg": f"Erase failed (exit code {rc})"}))
                return

        await ws.send_text(
            json.dumps(
                {
                    "type": "log",
                    "line": f"[Flash] Writing {fw_path.name} ({fw_path.stat().st_size:,} B) -> {port} @ {baud} baud...",
                    "percent": 2,
                }
            )
        )
        cmd = [
            sys.executable,
            "-m",
            "esptool",
            "--chip",
            "esp32c3",
            "--port",
            port,
            "--baud",
            str(baud),
            "--before",
            "default_reset",
            "--after",
            "hard_reset",
            "write_flash",
            "-z",
            "0x0",
            str(fw_path),
        ]
        rc = await _stream_subprocess(ws, cmd)
        if rc == 0:
            await ws.send_text(
                json.dumps(
                    {
                        "type": "done",
                        "ok": True,
                        "percent": 100,
                        "msg": f"Flashed {fw_path.name} to {port} successfully!",
                    }
                )
            )
            if auto_connect:
                # Give ESP32-C3 USB-JTAG ~0.8s to hard-reset and re-enumerate
                await asyncio.sleep(0.9)
                await asyncio.to_thread(bridge.connect_serial, port, 115200, True)
        else:
            await ws.send_text(
                json.dumps(
                    {
                        "type": "done",
                        "ok": False,
                        "msg": f"esptool exited with code {rc} (tip: hold BOOT -> tap RST -> release BOOT and retry)",
                    }
                )
            )
    except WebSocketDisconnect:
        pass
    except Exception as exc:
        try:
            await ws.send_text(json.dumps({"type": "done", "ok": False, "msg": str(exc)}))
        except Exception:
            pass


@app.websocket("/ws/build")
async def ws_build(ws: WebSocket) -> None:
    await ws.accept()
    try:
        await ws.send_text(
            json.dumps({"type": "log", "line": "[Build] Compiling Moly OS (ESP32-C3 release) via WSL2..."})
        )
        cmd = [
            "wsl",
            "-d",
            WSL_DISTRO,
            "--cd",
            str(PROJECT_ROOT),
            "--",
            "bash",
            "run.sh",
            "--build-only",
        ]
        rc = await _stream_subprocess(ws, cmd)
        if rc == 0:
            await ws.send_text(
                json.dumps(
                    {
                        "type": "done",
                        "ok": True,
                        "msg": "Build succeeded! Updated build/moly-esp32c3-flash.bin",
                    }
                )
            )
        else:
            await ws.send_text(
                json.dumps({"type": "done", "ok": False, "msg": f"Build failed (exit code {rc})"})
            )
    except WebSocketDisconnect:
        pass
    except Exception as exc:
        try:
            await ws.send_text(json.dumps({"type": "done", "ok": False, "msg": str(exc)}))
        except Exception:
            pass


if __name__ == "__main__":
    host = os.environ.get("MOLY_STUDIO_HOST", "127.0.0.1")
    port = int(os.environ.get("MOLY_STUDIO_PORT", "8765"))
    print(f"=== Moly Studio v0.4.0 ===")
    print(f"Project : {PROJECT_ROOT}")
    print(f"Web UI  : http://{host}:{port}")
    uvicorn.run(app, host=host, port=port, log_level="warning")
