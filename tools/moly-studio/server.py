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
from contextlib import asynccontextmanager
import json
import os
import queue
import re
import shutil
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
from fastapi.responses import FileResponse, PlainTextResponse
from fastapi.staticfiles import StaticFiles
from pydantic import BaseModel

STUDIO_VERSION = "1.6.3"
MAX_MFS_FILE_SIZE = 65408  # MolyFS v2: up to 4 contiguous 16 KiB slots (~64 KiB)
STUDIO_DIR = Path(__file__).resolve().parent
STATIC_DIR = STUDIO_DIR / "static"
PROJECT_ROOT = STUDIO_DIR.parent.parent
BUILD_DIR = PROJECT_ROOT / "build"
RELEASES_DIR = BUILD_DIR / "releases"
DEFAULT_REPO = "kaimi-xing/MolyOS"
DEFAULT_QEMU_PORT = 4320
STUDIO_PORT = int(os.environ.get("MOLY_STUDIO_PORT", "8765"))
WSL_DISTRO = os.environ.get("MOLY_WSL_DISTRO", "Ubuntu-22.04")

BUILD_DIR.mkdir(parents=True, exist_ok=True)
RELEASES_DIR.mkdir(parents=True, exist_ok=True)

# In-memory LAN HTTP OTA staging store (`GET /ota/{filename}`)
OTA_STAGING: dict[str, bytes] = {}
OTA_LOCK = threading.Lock()


def detect_lan_ipv4() -> str:
    """Best-effort detection of this PC's active LAN IPv4 address for Wi-Fi LAN OTA."""
    for target in (("8.8.8.8", 80), ("1.1.1.1", 80), ("192.168.1.1", 80)):
        try:
            s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            s.settimeout(0.3)
            s.connect(target)
            ip = s.getsockname()[0]
            s.close()
            if ip and not ip.startswith("127."):
                return ip
        except Exception:
            pass
    try:
        ip = socket.gethostbyname(socket.gethostname())
        if ip:
            return ip
    except Exception:
        pass
    return "127.0.0.1"


def validate_ws_origin(ws: WebSocket) -> bool:
    """Reject cross-site WebSocket handshakes from untrusted browser origins."""
    origin = (ws.headers.get("origin") or "").strip()
    if not origin:
        return True
    parsed = urllib.parse.urlparse(origin)
    host = (parsed.hostname or "").lower()
    req_host = (ws.headers.get("host") or "").split(":")[0].lower()
    allowed = {"127.0.0.1", "localhost", "::1"}
    if req_host:
        allowed.add(req_host)
    return parsed.scheme in ("http", "https") and host in allowed


def validate_ota_filename(name: str) -> str:
    clean = name.strip()
    if not re.fullmatch(r"[A-Za-z0-9._-]{1,48}", clean) or ".." in clean:
        raise HTTPException(status_code=400, detail="Invalid filename (use 1..48 safe ASCII chars)")
    return clean


def get_local_os_version() -> str:
    cargo = PROJECT_ROOT / "Cargo.toml"
    if cargo.exists():
        text = cargo.read_text(encoding="utf-8", errors="replace")
        m = re.search(r'^version\s*=\s*"([^"]+)"', text, re.MULTILINE)
        if m:
            return m.group(1)
    return STUDIO_VERSION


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
        self._tx_consecutive_timeouts: int = 0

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
        # Wake any in-flight Win32 pyserial read before joining the reader thread so
        # `close()` never tears down `_overlapped_read` underneath an active `ser.read()`.
        with self._io_lock:
            ser_to_cancel = self._ser
        if ser_to_cancel is not None and hasattr(ser_to_cancel, "cancel_read"):
            try:
                ser_to_cancel.cancel_read()
            except Exception:
                pass
        if self._thread and self._thread.is_alive() and self._thread is not threading.current_thread():
            self._thread.join(timeout=0.6)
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
            self._thread.join(timeout=1.0)
        self._thread = None
        self.connected = False
        self.mode = "idle"
        self.target = ""
        self._utf8_decoder.reset()
        self._tx_consecutive_timeouts = 0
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
        self._tx_consecutive_timeouts = 0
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
                    self._tx_consecutive_timeouts = 0
                    return True
                if self.mode == "tcp" and self._sock:
                    self._sock.sendall(data)
                    self._tx_consecutive_timeouts = 0
                    return True
            except serial.SerialTimeoutException:
                self._tx_consecutive_timeouts += 1
                if self._tx_consecutive_timeouts == 1:
                    self.broadcast(
                        {
                            "type": "sys",
                            "level": "warn",
                            "msg": "TX error: Write timeout (MCU not draining USB RX — try HW Reset or Disconnect/Reconnect)",
                        }
                    )
                elif self._tx_consecutive_timeouts == 2:
                    self.broadcast(
                        {
                            "type": "sys",
                            "level": "warn",
                            "msg": "Serial TX stalled — aborting pending transfer (click HW Reset or Disconnect/Reconnect)",
                        }
                    )
                return False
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
        self._tx_consecutive_timeouts = 0
        text = self._utf8_decoder.decode(raw, final=False)
        q = self._rpc_queue
        if q is not None:
            self._rpc_line_buf += text.replace("\r\n", "\n").replace("\r", "\n")
            while "\n" in self._rpc_line_buf:
                raw_line, self._rpc_line_buf = self._rpc_line_buf.split("\n", 1)
                clean_line = re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", raw_line)
                q.put(clean_line)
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
                if not self.send_bytes(b"fs ls --raw\r"):
                    raise HTTPException(
                        status_code=504,
                        detail="Serial TX write timeout — board is not responding (click HW Reset or reconnect)",
                    )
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
                detail="MolyFS did not respond (verify Moly OS v1.2.0 firmware and moly> prompt)",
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
        return self.fs_upload_bytes(name, content.encode("utf-8"), autorun=autorun, binary=False)

    def fs_upload_bytes(
        self, name: str, raw_bytes: bytes, autorun: bool = False, binary: bool = False
    ) -> dict[str, Any]:
        name = validate_ota_filename(name)
        if not self.connected:
            raise HTTPException(status_code=409, detail="Not connected to a serial port or local QEMU")
        if len(raw_bytes) > MAX_MFS_FILE_SIZE:
            raise HTTPException(
                status_code=400,
                detail=f"File exceeds {MAX_MFS_FILE_SIZE:,}-byte MolyFS v2 limit",
            )
        crc = zlib.crc32(raw_bytes) & 0xFFFFFFFF
        b64 = base64.b64encode(raw_bytes).decode("ascii")
        flags = (1 if autorun else 0) | (2 if binary else 0)
        t0 = time.perf_counter()

        with self._rpc_lock:
            q: queue.Queue[str] = queue.Queue()
            self._rpc_line_buf = ""
            self._rpc_suppress_ui = True
            self._rpc_queue = q
            try:
                if not self.send_bytes(f"fs upload {name} {flags}\r".encode("utf-8")):
                    raise HTTPException(
                        status_code=504,
                        detail="Serial TX write timeout — board is not responding (click HW Reset or reconnect)",
                    )
                _, ready = self._rpc_read_until(q, ("MFS_UPLOAD_READY", "MFS_ERR"), timeout=3.0)
                if ready == "IN_REPL":
                    raise HTTPException(status_code=409, detail="Currently in repl> mode; run `exit` back to moly> first")
                if not ready or "MFS_UPLOAD_READY" not in ready:
                    raise HTTPException(status_code=500, detail=f"Device rejected upload: {ready or 'timeout'}")

                for i in range(0, len(b64), 64):
                    if not self.send_bytes((b64[i : i + 64] + "\r").encode("ascii")):
                        raise HTTPException(
                            status_code=504,
                            detail="Upload aborted: serial TX write timeout (click HW Reset or reconnect)",
                        )
                    time.sleep(0.008)
                if not self.send_bytes(f"EOF {crc:08X}\r".encode("ascii")):
                    raise HTTPException(
                        status_code=504,
                        detail="Upload aborted at EOF: serial TX write timeout",
                    )

                _, done = self._rpc_read_until(q, ("MFS_UPLOAD_OK", "MFS_ERR"), timeout=10.0)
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
            "binary": binary,
            "crc32": f"{crc:08X}",
            "elapsed_ms": dt_ms,
        }

    def mapp_stream(self, name: str, raw_bytes: bytes, bg: bool = False) -> dict[str, Any]:
        """Stream a compiled Wasm32 `.mapp` straight into RAM on ANY board (even RAM-only chips!)."""
        if not self.connected:
            raise HTTPException(status_code=409, detail="Not connected to a serial port or local QEMU")
        if len(raw_bytes) > MAX_MFS_FILE_SIZE:
            raise HTTPException(
                status_code=400,
                detail=f".mapp binary exceeds {MAX_MFS_FILE_SIZE:,}-byte limit",
            )
        crc = zlib.crc32(raw_bytes) & 0xFFFFFFFF
        b64 = base64.b64encode(raw_bytes).decode("ascii")
        t0 = time.perf_counter()

        with self._rpc_lock:
            q: queue.Queue[str] = queue.Queue()
            self._rpc_line_buf = ""
            self._rpc_suppress_ui = False
            self._rpc_queue = q
            try:
                cmd = f"mapp stream {name}" + (" bg" if bg else "")
                if not self.send_bytes((cmd + "\r").encode("utf-8")):
                    raise HTTPException(
                        status_code=504,
                        detail="Serial TX write timeout — board is not responding (click HW Reset or reconnect)",
                    )
                _, ready = self._rpc_read_until(q, ("MAPP_STREAM_READY", "MAPP_ERR"), timeout=3.5)
                if ready == "IN_REPL":
                    raise HTTPException(status_code=409, detail="Currently in repl> mode; run `exit` back to moly> first")
                if not ready or "MAPP_STREAM_READY" not in ready:
                    raise HTTPException(status_code=500, detail=f"Board rejected mapp stream: {ready or 'timeout'}")

                self._rpc_suppress_ui = True
                for i in range(0, len(b64), 80):
                    if not self.send_bytes((b64[i : i + 80] + "\r").encode("ascii")):
                        raise HTTPException(
                            status_code=504,
                            detail=".mapp stream aborted: serial TX write timeout (click HW Reset or reconnect)",
                        )
                    time.sleep(0.01)
                self._rpc_suppress_ui = False
                if not self.send_bytes(f"EOF {crc:08X}\r".encode("ascii")):
                    raise HTTPException(
                        status_code=504,
                        detail=".mapp stream aborted at EOF: serial TX write timeout",
                    )
                lines, done = self._rpc_read_until(q, ("MAPP_OK", "MAPP_TRAP", "MAPP_ERR"), timeout=15.0)
                self._rpc_drain_prompt(q)
            finally:
                self._rpc_queue = None
                self._rpc_suppress_ui = False
                self._rpc_line_buf = ""

        dt_ms = round((time.perf_counter() - t0) * 1000.0, 1)
        if not done or "MAPP_ERR" in done:
            raise HTTPException(status_code=500, detail=f".mapp stream failed: {done or 'timeout'}")
        trapped = "MAPP_TRAP" in done
        self.broadcast(
            {
                "type": "sys",
                "level": "warn" if trapped else "info",
                "msg": f"Streamed {name} ({len(raw_bytes)} B) -> {done} ({dt_ms} ms)",
            }
        )
        return {"ok": not trapped, "name": name, "size": len(raw_bytes), "result": done, "elapsed_ms": dt_ms}

    def fs_download(self, name: str) -> dict[str, Any]:
        name = validate_ota_filename(name)
        if not self.connected:
            raise HTTPException(status_code=409, detail="Not connected to a serial port or local QEMU")
        with self._rpc_lock:
            q: queue.Queue[str] = queue.Queue()
            self._rpc_line_buf = ""
            self._rpc_suppress_ui = True
            self._rpc_queue = q
            try:
                if not self.send_bytes(f"fs download {name}\r".encode("utf-8")):
                    raise HTTPException(
                        status_code=504,
                        detail="Serial TX write timeout — board is not responding (click HW Reset or reconnect)",
                    )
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
        name = validate_ota_filename(name)
        if not self.connected:
            raise HTTPException(status_code=409, detail="Not connected to a serial port or local QEMU")
        with self._rpc_lock:
            q: queue.Queue[str] = queue.Queue()
            self._rpc_line_buf = ""
            self._rpc_suppress_ui = True
            self._rpc_queue = q
            try:
                if not self.send_bytes(f"rm {name}\r".encode("utf-8")):
                    raise HTTPException(
                        status_code=504,
                        detail="Serial TX write timeout — board is not responding (click HW Reset or reconnect)",
                    )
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
        name = validate_ota_filename(name)
        if not self.connected:
            raise HTTPException(status_code=409, detail="Not connected to a serial port or local QEMU")
        flag = "on" if enable else "off"
        with self._rpc_lock:
            q: queue.Queue[str] = queue.Queue()
            self._rpc_line_buf = ""
            self._rpc_suppress_ui = True
            self._rpc_queue = q
            try:
                if not self.send_bytes(f"fs auto {name} {flag}\r".encode("utf-8")):
                    raise HTTPException(
                        status_code=504,
                        detail="Serial TX write timeout — board is not responding (click HW Reset or reconnect)",
                    )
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
                if not self.send_bytes(b"ps\r"):
                    raise HTTPException(
                        status_code=504,
                        detail="Serial TX write timeout — board is not responding (click HW Reset or reconnect)",
                    )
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

    def _rpc_run_until_prompt(self, cmd_line: str, timeout: float = 8.0) -> list[str]:
        """Run a shell command silently and capture all output lines until `moly>` returns."""
        if not self.connected:
            raise HTTPException(status_code=409, detail="Not connected to a serial port or local QEMU")
        with self._rpc_lock:
            q: queue.Queue[str] = queue.Queue()
            self._rpc_line_buf = ""
            self._rpc_suppress_ui = True
            self._rpc_queue = q
            lines: list[str] = []
            try:
                if not self.send_bytes((cmd_line + "\r").encode("utf-8")):
                    raise HTTPException(
                        status_code=504,
                        detail="Serial TX write timeout — board is not responding (click HW Reset or reconnect)",
                    )
                deadline = time.time() + timeout
                saw_output = False
                while time.time() < deadline:
                    try:
                        ln = q.get(timeout=0.04)
                        s = ln.strip()
                        lines.append(s)
                        if s:
                            saw_output = True
                        if "repl>" in s:
                            raise HTTPException(
                                status_code=409,
                                detail="Currently in repl> mode; run `exit` back to moly> first",
                            )
                    except queue.Empty:
                        buf_tail = self._rpc_line_buf.strip()
                        if saw_output and ("moly>" in buf_tail):
                            break
                        if "repl>" in buf_tail:
                            raise HTTPException(
                                status_code=409,
                                detail="Currently in repl> mode; run `exit` back to moly> first",
                            )
                # Drain any stragglers
                while True:
                    try:
                        lines.append(q.get_nowait().strip())
                    except queue.Empty:
                        break
            finally:
                self._rpc_queue = None
                self._rpc_suppress_ui = False
                self._rpc_line_buf = ""
        return lines

    def board_info(self) -> dict[str, Any]:
        lines = self._rpc_run_until_prompt("info", timeout=4.0)
        out: dict[str, Any] = {
            "os": "",
            "hal_abi": "",
            "caps": [],
            "board": "",
            "arch": "",
            "molyfs_enabled": True,
        }
        for ln in lines:
            if ln.startswith("OS ") or ln.startswith("OS:"):
                out["os"] = ln.split(":", 1)[1].strip()
            elif ln.startswith("HAL ABI"):
                val = ln.split(":", 1)[1].strip()
                parts = val.split("|")
                out["hal_abi"] = parts[0].strip()
                if len(parts) > 1 and "Caps:" in parts[1]:
                    raw_caps = parts[1].split("Caps:", 1)[1].strip()
                    if "Core-Only" in raw_caps:
                        out["caps"] = []
                    else:
                        out["caps"] = [c.strip() for c in raw_caps.split("/") if c.strip()]
            elif ln.startswith("Board"):
                out["board"] = ln.split(":", 1)[1].strip()
            elif ln.startswith("Arch"):
                out["arch"] = ln.split(":", 1)[1].strip()
            elif ln.startswith("MolyFS"):
                out["molyfs_enabled"] = "disabled" not in ln.lower()
        return out

    def wireless_status(self) -> dict[str, Any]:
        w_lines = self._rpc_run_until_prompt("wifi status", timeout=4.0)
        m_lines = self._rpc_run_until_prompt("mqtt status", timeout=4.0)

        wifi: dict[str, Any] = {
            "supported": True,
            "radio_on": False,
            "connected": False,
            "mac": "",
            "ssid": "",
            "channel": 0,
            "rssi": 0,
            "ip": "",
            "gateway": "",
            "dns": "",
        }
        for ln in w_lines:
            if "unsupported on this board" in ln.lower():
                wifi["supported"] = False
            elif ln.startswith("Radio"):
                wifi["radio_on"] = "ON" in ln.split(":", 1)[1]
            elif ln.startswith("MAC"):
                wifi["mac"] = ln.split(":", 1)[1].strip()
            elif ln.startswith("Link"):
                v = ln.split(":", 1)[1].strip()
                if v.startswith("CONNECTED"):
                    wifi["connected"] = True
                    m = re.search(r"to '([^']*)'\s*\(ch\s*(\d+),\s*(-?\d+)\s*dBm", v)
                    if m:
                        wifi["ssid"] = m.group(1)
                        wifi["channel"] = int(m.group(2))
                        wifi["rssi"] = int(m.group(3))
            elif ln.startswith("IPv4"):
                v = ln.split(":", 1)[1].strip()
                if v and "(none)" not in v:
                    wifi["ip"] = v
            elif ln.startswith("Gateway"):
                wifi["gateway"] = ln.split(":", 1)[1].strip()
            elif ln.startswith("DNS"):
                wifi["dns"] = ln.split(":", 1)[1].strip()

        mqtt: dict[str, Any] = {
            "supported": True,
            "connected": False,
            "broker": "",
            "port": 1883,
            "client_id": "",
            "inbox_len": 0,
        }
        for ln in m_lines:
            if "unsupported on this board" in ln.lower():
                mqtt["supported"] = False
            elif "[mqtt] CONNECTED" in ln:
                mqtt["connected"] = True
                m = re.search(r"->\s*([^:\s]+):(\d+)\s*\(id='([^']*)',\s*inbox=(\d+)", ln)
                if m:
                    mqtt["broker"] = m.group(1)
                    mqtt["port"] = int(m.group(2))
                    mqtt["client_id"] = m.group(3)
                    mqtt["inbox_len"] = int(m.group(4))
        return {"wifi": wifi, "mqtt": mqtt}

    def wifi_scan(self) -> dict[str, Any]:
        lines = self._rpc_run_until_prompt("wifi scan", timeout=14.0)
        for ln in lines:
            if "[wifi] Error:" in ln or "unsupported on this board" in ln.lower():
                raise HTTPException(status_code=400, detail=ln)
        row_re = re.compile(r"^(\d+)\s+(-?\d+)\s+(\S+)\s+([0-9A-Fa-f:]{17})\s*(.*)$")
        aps: list[dict[str, Any]] = []
        for ln in lines:
            m = row_re.match(ln)
            if m:
                aps.append(
                    {
                        "channel": int(m.group(1)),
                        "rssi": int(m.group(2)),
                        "auth": m.group(3),
                        "bssid": m.group(4),
                        "ssid": m.group(5).strip() or "(hidden)",
                    }
                )
        aps.sort(key=lambda a: a["rssi"], reverse=True)
        return {"aps": aps}

    def wifi_connect(
        self, ssid: str = "", password: str = "", save_kv: bool = False, from_kv: bool = False
    ) -> dict[str, Any]:
        clean_ssid = ssid.strip()
        if from_kv or not clean_ssid:
            cmd = "wifi connect"
        else:
            q_ssid = f'"{clean_ssid}"' if " " in clean_ssid else clean_ssid
            q_pass = f'"{password}"' if " " in password else password
            cmd = f"wifi connect {q_ssid} {q_pass}" if password else f"wifi connect {q_ssid}"
        # Password NEVER leaves silent RPC or appears in terminal output
        lines = self._rpc_run_until_prompt(cmd, timeout=22.0)
        for ln in lines:
            if (
                "[wifi] Error:" in ln
                or "unsupported on this board" in ln.lower()
                or ln.startswith("Usage: wifi connect")
            ):
                raise HTTPException(status_code=400, detail=ln)
        if save_kv and clean_ssid:
            try:
                self._rpc_run_until_prompt(f"kv set wifi_ssid {clean_ssid}", timeout=4.0)
                if password:
                    self._rpc_run_until_prompt(f"kv set wifi_pass {password}", timeout=4.0)
            except Exception:
                pass
        st = self.wireless_status()
        w = st["wifi"]
        if w["connected"]:
            self.broadcast(
                {
                    "type": "sys",
                    "level": "info",
                    "msg": f"Wi-Fi connected to '{w['ssid']}' (IP {w['ip'] or 'pending'}, {w['rssi']} dBm)",
                }
            )
        return st

    def wifi_off(self) -> dict[str, Any]:
        lines = self._rpc_run_until_prompt("wifi off", timeout=6.0)
        for ln in lines:
            if "[wifi] Error:" in ln or "unsupported on this board" in ln.lower():
                raise HTTPException(status_code=400, detail=ln)
        self.broadcast({"type": "sys", "level": "info", "msg": "Wi-Fi radio turned OFF"})
        return self.wireless_status()

    def ble_scan(self, duration_ms: int = 3000) -> dict[str, Any]:
        ms = max(1000, min(10000, int(duration_ms)))
        # Auto-release Wi-Fi if active (ESP32-C3 2.4 GHz radio is mutually exclusive)
        st = self.wireless_status()
        if st["wifi"].get("radio_on"):
            self.broadcast({"type": "sys", "level": "info", "msg": "Switching 2.4 GHz radio: Wi-Fi OFF -> BLE 5.0 scan"})
            self._rpc_run_until_prompt("wifi off", timeout=6.0)
        lines = self._rpc_run_until_prompt(f"ble scan {ms}", timeout=(ms / 1000.0) + 10.0)
        for ln in lines:
            low = ln.lower()
            if "error:" in low or "unsupported on this board" in low:
                raise HTTPException(status_code=400, detail=ln)
        row_re = re.compile(r"^(-?\d+)\s+(PUB|RND)\s+([0-9A-Fa-f:]{17})\s*(.*)$")
        devs: list[dict[str, Any]] = []
        for ln in lines:
            m = row_re.match(ln)
            if m:
                devs.append(
                    {
                        "rssi": int(m.group(1)),
                        "addr_type": m.group(2),
                        "addr": m.group(3),
                        "name": m.group(4).strip() or "(unnamed)",
                    }
                )
        devs.sort(key=lambda d: d["rssi"], reverse=True)
        self.broadcast({"type": "sys", "level": "info", "msg": f"BLE scan found {len(devs)} device(s)"})
        return {"devices": devs}

    def ble_adv_start(self, name: str = "MolyBeacon", interval_ms: int = 200, mfg_hex: str = "") -> dict[str, Any]:
        clean_name = re.sub(r"\s+", "_", (name or "MolyBeacon").strip())[:24] or "MolyBeacon"
        iv = max(20, min(10240, int(interval_ms)))
        mfg = re.sub(r"[^0-9A-Fa-f]", "", mfg_hex or "")
        st = self.wireless_status()
        if st["wifi"].get("radio_on"):
            self.broadcast({"type": "sys", "level": "info", "msg": "Switching 2.4 GHz radio: Wi-Fi OFF -> BLE 5.0 beacon"})
            self._rpc_run_until_prompt("wifi off", timeout=6.0)
        cmd = f"ble adv start {clean_name} {iv}" + (f" {mfg}" if mfg else "")
        lines = self._rpc_run_until_prompt(cmd, timeout=10.0)
        for ln in lines:
            low = ln.lower()
            if "error:" in low or "unsupported on this board" in low:
                raise HTTPException(status_code=400, detail=ln)
        detail = next((ln for ln in lines if "Beacon ON" in ln), " ".join(lines[-2:]))
        self.broadcast({"type": "sys", "level": "info", "msg": detail})
        return {"ok": True, "detail": detail, "wireless": self.wireless_status()}

    def ble_adv_stop(self) -> dict[str, Any]:
        lines = self._rpc_run_until_prompt("ble adv stop", timeout=6.0)
        for ln in lines:
            low = ln.lower()
            if "error:" in low or "unsupported on this board" in low:
                raise HTTPException(status_code=400, detail=ln)
        self.broadcast({"type": "sys", "level": "info", "msg": "BLE 5.0 beacon stopped (radio released)"})
        return {"ok": True, "wireless": self.wireless_status()}

    def ntp_sync(self, server: str = "pool.ntp.org") -> dict[str, Any]:
        srv = server.strip() or "pool.ntp.org"
        lines = self._rpc_run_until_prompt(f"time sync {srv}", timeout=14.0)
        for ln in lines:
            if "Error:" in ln or "unsupported on this board" in ln.lower():
                raise HTTPException(status_code=400, detail=ln)
        detail = next((ln for ln in lines if "Synced" in ln or "epoch" in ln.lower()), " ".join(lines[-2:]))
        self.broadcast({"type": "sys", "level": "info", "msg": detail})
        return {"ok": True, "detail": detail}

    def mqtt_connect(
        self, host: str, port: int = 1883, client_id: str = "moly-esp32c3", user: str = "", password: str = ""
    ) -> dict[str, Any]:
        h = host.strip()
        if not h:
            raise HTTPException(status_code=400, detail="MQTT broker host is required")
        cid = client_id.strip() or "moly-esp32c3"
        parts = ["mqtt", "connect", h, str(int(port)), cid]
        if user.strip():
            parts.append(user.strip())
            if password:
                parts.append(password)
        lines = self._rpc_run_until_prompt(" ".join(parts), timeout=20.0)
        for ln in lines:
            if "[mqtt] Error:" in ln or "unsupported on this board" in ln.lower():
                raise HTTPException(status_code=400, detail=ln)
        self.broadcast({"type": "sys", "level": "info", "msg": f"MQTT connected -> {h}:{port} (id={cid})"})
        return self.wireless_status()

    def mqtt_pub(self, topic: str, payload: str) -> dict[str, Any]:
        t = topic.strip()
        if not t:
            raise HTTPException(status_code=400, detail="MQTT topic is required")
        lines = self._rpc_run_until_prompt(f"mqtt pub {t} {payload}", timeout=10.0)
        for ln in lines:
            if "[mqtt] Error:" in ln:
                raise HTTPException(status_code=400, detail=ln)
        self.broadcast({"type": "sys", "level": "info", "msg": f"MQTT published -> {t} ({len(payload)} B)"})
        return {"ok": True, "topic": t}

    def mqtt_sub(self, topic: str) -> dict[str, Any]:
        t = topic.strip()
        if not t:
            raise HTTPException(status_code=400, detail="MQTT topic is required")
        lines = self._rpc_run_until_prompt(f"mqtt sub {t}", timeout=10.0)
        for ln in lines:
            if "[mqtt] Error:" in ln:
                raise HTTPException(status_code=400, detail=ln)
        self.broadcast({"type": "sys", "level": "info", "msg": f"MQTT subscribed -> {t}"})
        return {"ok": True, "topic": t}

    def mqtt_recv(self, timeout_ms: int = 3000) -> dict[str, Any]:
        ms = max(500, min(15000, int(timeout_ms)))
        lines = self._rpc_run_until_prompt(f"mqtt recv {ms}", timeout=(ms / 1000.0) + 5.0)
        for ln in lines:
            if "[mqtt] Error:" in ln:
                raise HTTPException(status_code=400, detail=ln)
            m = re.search(r"\[mqtt\]\s+([^\s]+)\s*=>\s*(.*)$", ln)
            if m:
                self.broadcast({"type": "sys", "level": "info", "msg": f"MQTT RX {m.group(1)} => {m.group(2)}"})
                return {"received": True, "topic": m.group(1), "payload": m.group(2)}
        return {"received": False, "topic": "", "payload": ""}

    def mqtt_close(self) -> dict[str, Any]:
        self._rpc_run_until_prompt("mqtt close", timeout=5.0)
        self.broadcast({"type": "sys", "level": "info", "msg": "MQTT session closed"})
        return self.wireless_status()

    def ota_push(
        self,
        name: str,
        content: str,
        lan_ip: Optional[str] = None,
        autorun: bool = False,
        run_after: bool = False,
    ) -> dict[str, Any]:
        return self.ota_push_raw(
            name, content.encode("utf-8"), is_binary=False, lan_ip=lan_ip, autorun=autorun, run_after=run_after
        )

    def ota_push_raw(
        self,
        name: str,
        raw: bytes,
        is_binary: bool = False,
        lan_ip: Optional[str] = None,
        autorun: bool = False,
        run_after: bool = False,
    ) -> dict[str, Any]:
        clean_name = validate_ota_filename(name)
        if len(raw) > MAX_MFS_FILE_SIZE:
            raise HTTPException(
                status_code=400,
                detail=f"File exceeds {MAX_MFS_FILE_SIZE:,}-byte MolyFS v2 limit",
            )
        staged_payload = (
            ("MAPP_B64:" + base64.b64encode(raw).decode("ascii")).encode("ascii") if is_binary else raw
        )
        with OTA_LOCK:
            OTA_STAGING[clean_name] = staged_payload

        host_ip = (lan_ip or "").strip() or detect_lan_ipv4()
        ota_url = f"http://{host_ip}:{STUDIO_PORT}/ota/{clean_name}"
        if not self.connected:
            return {
                "ok": True,
                "staged_only": True,
                "name": clean_name,
                "size": len(raw),
                "ota_url": ota_url,
                "cmd": f"fs fetch {ota_url} {clean_name}",
            }

        t0 = time.perf_counter()
        lines = self._rpc_run_until_prompt(f"fs fetch {ota_url} {clean_name}", timeout=18.0)
        for ln in lines:
            if "Error:" in ln or "unsupported on this board" in ln.lower():
                raise HTTPException(status_code=400, detail=ln)
        if not any("Fetched" in ln or "CRC32=" in ln for ln in lines):
            raise HTTPException(
                status_code=502,
                detail=f"Wireless fetch failed (ensure board Wi-Fi can reach {ota_url}): {' | '.join(lines[-3:])}",
            )
        if autorun:
            self._rpc_run_until_prompt(f"fs auto {clean_name} on", timeout=5.0)
        if run_after:
            self.send_bytes(f"run {clean_name}\r".encode("utf-8"))
        dt_ms = round((time.perf_counter() - t0) * 1000.0, 1)
        self.broadcast(
            {
                "type": "sys",
                "level": "info",
                "msg": f"LAN OTA pushed {clean_name} ({len(raw)} B over Wi-Fi from {ota_url}, {dt_ms} ms)",
            }
        )
        return {
            "ok": True,
            "staged_only": False,
            "name": clean_name,
            "size": len(raw),
            "ota_url": ota_url,
            "elapsed_ms": dt_ms,
        }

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
                if not self.send_bytes(f"{action} {task_id}\r".encode("ascii")):
                    raise HTTPException(
                        status_code=504,
                        detail="Serial TX write timeout — board is not responding (click HW Reset or reconnect)",
                    )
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
        if done and "task not found" in done:
            raise HTTPException(status_code=404, detail=f"Task #{task_id} already exited (no longer running)")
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
            except (serial.SerialException, OSError, AttributeError, TypeError, ValueError) as exc:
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
    """Starts and stops local WSL2 QEMU targets (ESP32-C3, RISC-V virt, ARM Cortex-M3, SiFive U540) in TCP mode."""

    def __init__(self) -> None:
        self.proc: Optional[subprocess.Popen[str]] = None
        self.port: int = DEFAULT_QEMU_PORT
        self.board: str = "esp32c3"
        self.uart1_port: Optional[int] = None
        self.logs: list[str] = []
        self._lock = threading.Lock()

    def is_running(self) -> bool:
        return self.proc is not None and self.proc.poll() is None

    def status(self) -> dict[str, Any]:
        return {
            "running": self.is_running(),
            "board": self.board,
            "port": self.port,
            "uart1_port": self.uart1_port,
            "pid": self.proc.pid if self.is_running() and self.proc else None,
            "recent_logs": self.logs[-12:],
        }

    def start(
        self,
        port: int = DEFAULT_QEMU_PORT,
        uart1_port: Optional[int] = None,
        board: str = "esp32c3",
    ) -> dict[str, Any]:
        target_board = board if board in ("esp32c3", "qemu-virt", "mps2-an385", "sifive-u") else "esp32c3"
        if self.is_running():
            if self.board == target_board and self.port == port and self.uart1_port == uart1_port:
                return self.status()
            bridge.disconnect(f"Switching QEMU board: {self.board} -> {target_board}")
            self.stop()

        with self._lock:
            self.port = port
            self.board = target_board
            self.uart1_port = uart1_port
            self.logs = []

            bash_cmd = f"bash run.sh --board {self.board} --tcp {port}"
            if self.board == "esp32c3" and uart1_port:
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

        deadline = time.time() + 25.0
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
            try:
                subprocess.run(
                    [
                        "wsl",
                        "-d",
                        WSL_DISTRO,
                        "--",
                        "bash",
                        "-c",
                        f"pkill -f 'qemu-system-.*:{self.port}' 2>/dev/null || true",
                    ],
                    timeout=3.0,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
            except Exception:
                pass
        return self.status()


class ClusterBusManager:
    """Manages the 3-ISA Heterogeneous QEMU Virtual Crossbar Bus (`cluster_bus.py`)."""

    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.proc: Optional[subprocess.Popen] = None
        self.running = False
        self.nodes: list[dict[str, Any]] = []
        self.bus_bytes = 0
        self.bus_frames = 0
        self.log: list[str] = []
        self._req_seq = 0
        self._pending: dict[int, queue.Queue] = {}
        self._ready_ev = threading.Event()
        self._start_err: Optional[str] = None

    def _reader_loop(self, proc: subprocess.Popen) -> None:
        assert proc.stdout is not None
        try:
            for raw in proc.stdout:
                line = raw.decode("utf-8", errors="replace").strip()
                if not line:
                    continue
                try:
                    msg = json.loads(line)
                except Exception:
                    continue
                mtype = msg.get("type")
                if mtype == "ready":
                    with self.lock:
                        self.running = True
                        self.nodes = msg.get("nodes", [])
                        self.bus_bytes = int(msg.get("bus_bytes", 0))
                        self.bus_frames = int(msg.get("bus_frames", 0))
                    self._ready_ev.set()
                elif mtype == "error":
                    self._start_err = msg.get("msg", "Cluster startup failed")
                    self._ready_ev.set()
                elif mtype == "reply":
                    rid = msg.get("req_id")
                    with self.lock:
                        if "nodes" in msg:
                            self.nodes = msg["nodes"]
                        if "bus_bytes" in msg:
                            self.bus_bytes = int(msg["bus_bytes"])
                        if "bus_frames" in msg:
                            self.bus_frames = int(msg["bus_frames"])
                        q = self._pending.pop(rid, None)
                    if q is not None:
                        q.put(msg)
        finally:
            with self.lock:
                self.running = False
                for q in self._pending.values():
                    q.put({"ok": False, "error": "Cluster daemon exited"})
                self._pending.clear()
            self._ready_ev.set()

    def status(self) -> dict[str, Any]:
        with self.lock:
            alive = self.running and self.proc is not None and self.proc.poll() is None
            return {
                "running": alive,
                "bus_bytes": self.bus_bytes,
                "bus_frames": self.bus_frames,
                "nodes": list(self.nodes) if alive else [],
                "log": list(self.log[-24:]),
            }

    def start(self) -> dict[str, Any]:
        with self.lock:
            if self.running and self.proc is not None and self.proc.poll() is None:
                return self.status()
        self.stop()
        self._ready_ev.clear()
        self._start_err = None
        proc = subprocess.Popen(
            [
                "wsl",
                "-d",
                WSL_DISTRO,
                "--cd",
                str(PROJECT_ROOT),
                "--",
                "python3",
                "tools/moly-studio/cluster_bus.py",
            ],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
        )
        with self.lock:
            self.proc = proc
            self.log = ["[cluster] Booting ESP32-C3 (RV32) + ARM Cortex-M3 + SiFive U540 (RV64)..."]
        threading.Thread(target=self._reader_loop, args=(proc,), daemon=True).start()
        if not self._ready_ev.wait(timeout=35.0):
            self.stop()
            raise HTTPException(status_code=504, detail="3-ISA Cluster boot timed out")
        if self._start_err:
            err = self._start_err
            self.stop()
            raise HTTPException(status_code=500, detail=err)
        with self.lock:
            self.log.append("[cluster] 3-ISA Virtual Crossbar Bus ONLINE (ESP32-C3 + ARM-CM3 + SiFive-U)")
        bridge.broadcast({"type": "sys", "level": "info", "msg": "3-ISA Virtual Cluster ONLINE (RV32 + ARM Cortex-M3 + RV64)"})
        return self.status()

    def send_cmd(self, node: str, command: str) -> dict[str, Any]:
        with self.lock:
            if not self.running or self.proc is None or self.proc.poll() is not None or self.proc.stdin is None:
                raise HTTPException(status_code=400, detail="Virtual Cluster is not running (click Start 3-ISA Cluster first)")
            self._req_seq += 1
            rid = self._req_seq
            q: queue.Queue = queue.Queue()
            self._pending[rid] = q
            payload = json.dumps({"op": "cmd", "req_id": rid, "node": node, "command": command, "wait": 1.2}) + "\n"
            self.proc.stdin.write(payload.encode("utf-8"))
            self.proc.stdin.flush()
        try:
            reply = q.get(timeout=8.0)
        except queue.Empty:
            raise HTTPException(status_code=504, detail="Cluster RPC timed out")
        if not reply.get("ok"):
            raise HTTPException(status_code=400, detail=reply.get("error", "Cluster RPC failed"))
        out = reply.get("output", "")
        with self.lock:
            self.log.append(f"[{node}] > {command}")
            if out:
                for ln in out.splitlines()[:4]:
                    self.log.append(f"  {ln}")
            self.log = self.log[-40:]
        return {"ok": True, "node": node, "command": command, "output": out, "cluster": self.status()}

    def stop(self) -> dict[str, Any]:
        proc = None
        with self.lock:
            proc = self.proc
            self.proc = None
            self.running = False
            self.nodes = []
        if proc is not None:
            try:
                if proc.stdin:
                    proc.stdin.write(b'{"op":"stop"}\n')
                    proc.stdin.flush()
                proc.wait(timeout=3.0)
            except Exception:
                try:
                    proc.terminate()
                except Exception:
                    pass
        return self.status()


bridge = TerminalBridge()
qemu_mgr = QemuManager()
cluster_mgr = ClusterBusManager()


@asynccontextmanager
async def _lifespan(_app: FastAPI):
    bridge.bind_loop(asyncio.get_running_loop())
    try:
        yield
    finally:
        bridge.disconnect("Server shutting down")
        qemu_mgr.stop()
        cluster_mgr.stop()


app = FastAPI(title="Moly Studio", version=STUDIO_VERSION, lifespan=_lifespan)


@app.get("/")
async def index() -> FileResponse:
    return FileResponse(STATIC_DIR / "index.html")


app.mount("/static", StaticFiles(directory=str(STATIC_DIR)), name="static")


@app.get("/api/info")
async def api_info() -> dict[str, Any]:
    return {
        "studio_version": STUDIO_VERSION,
        "local_os_version": get_local_os_version(),
        "default_repo": DEFAULT_REPO,
        "project_root": str(PROJECT_ROOT),
        "lan_ip": detect_lan_ipv4(),
        "studio_port": STUDIO_PORT,
        "python": sys.version.split()[0],
        "qemu": qemu_mgr.status(),
        "terminal": bridge.status_payload(),
    }


@app.get("/ota/kernel/moly-esp32c3-app.bin")
async def serve_kernel_ota_app() -> FileResponse:
    """Serve raw dual-slot ESP32-C3 kernel image for wireless `ota fetch http://<ip>:8765/ota/kernel/moly-esp32c3-app.bin`."""
    app_bin = BUILD_DIR / "moly-esp32c3-app.bin"
    if not app_bin.exists():
        raise HTTPException(status_code=404, detail="build/moly-esp32c3-app.bin not found (run WSL2 build first)")
    return FileResponse(app_bin, media_type="application/octet-stream", filename="moly-esp32c3-app.bin")


@app.get("/ota/{filename}")
async def serve_lan_ota(filename: str) -> PlainTextResponse:
    """Serve staged .moly script over LAN HTTP for cable-free `fs fetch` OTA updates."""
    clean = validate_ota_filename(filename)
    with OTA_LOCK:
        data = OTA_STAGING.get(clean)
    if data is None:
        raise HTTPException(status_code=404, detail=f"No staged LAN OTA script named '{clean}'")
    return PlainTextResponse(content=data.decode("utf-8", errors="replace"), media_type="text/plain; charset=utf-8")


@app.get("/api/board/info")
async def api_board_info() -> dict[str, Any]:
    return await asyncio.to_thread(bridge.board_info)


@app.get("/api/cluster/status")
async def api_cluster_status() -> dict[str, Any]:
    return cluster_mgr.status()


@app.post("/api/cluster/start")
async def api_cluster_start() -> dict[str, Any]:
    return await asyncio.to_thread(cluster_mgr.start)


@app.post("/api/cluster/stop")
async def api_cluster_stop() -> dict[str, Any]:
    return await asyncio.to_thread(cluster_mgr.stop)


class ClusterCmdReq(BaseModel):
    node: str = "esp32c3"
    command: str = "link ping arm-cm3"


@app.post("/api/cluster/cmd")
async def api_cluster_cmd(req: ClusterCmdReq) -> dict[str, Any]:
    return await asyncio.to_thread(cluster_mgr.send_cmd, req.node, req.command)


@app.get("/api/wireless/status")
async def api_wireless_status() -> dict[str, Any]:
    return await asyncio.to_thread(bridge.wireless_status)


@app.post("/api/wireless/wifi/scan")
async def api_wifi_scan() -> dict[str, Any]:
    return await asyncio.to_thread(bridge.wifi_scan)


class WifiConnectReq(BaseModel):
    ssid: str = ""
    password: str = ""
    save_kv: bool = False
    from_kv: bool = False


@app.post("/api/wireless/wifi/connect")
async def api_wifi_connect(req: WifiConnectReq) -> dict[str, Any]:
    return await asyncio.to_thread(
        bridge.wifi_connect, req.ssid, req.password, req.save_kv, req.from_kv
    )


@app.post("/api/wireless/wifi/off")
async def api_wifi_off() -> dict[str, Any]:
    return await asyncio.to_thread(bridge.wifi_off)


class BleScanReq(BaseModel):
    duration_ms: int = 3000


@app.post("/api/wireless/ble/scan")
async def api_ble_scan(req: BleScanReq) -> dict[str, Any]:
    return await asyncio.to_thread(bridge.ble_scan, req.duration_ms)


class BleAdvStartReq(BaseModel):
    name: str = "MolyBeacon"
    interval_ms: int = 200
    mfg_hex: str = ""


@app.post("/api/wireless/ble/adv/start")
async def api_ble_adv_start(req: BleAdvStartReq) -> dict[str, Any]:
    return await asyncio.to_thread(bridge.ble_adv_start, req.name, req.interval_ms, req.mfg_hex)


@app.post("/api/wireless/ble/adv/stop")
async def api_ble_adv_stop() -> dict[str, Any]:
    return await asyncio.to_thread(bridge.ble_adv_stop)


class NtpSyncReq(BaseModel):
    server: str = "pool.ntp.org"


@app.post("/api/wireless/ntp")
async def api_ntp_sync(req: NtpSyncReq) -> dict[str, Any]:
    return await asyncio.to_thread(bridge.ntp_sync, req.server)


class MqttConnectReq(BaseModel):
    host: str
    port: int = 1883
    client_id: str = "moly-esp32c3"
    user: str = ""
    password: str = ""


class MqttPubReq(BaseModel):
    topic: str
    payload: str = ""


class MqttSubReq(BaseModel):
    topic: str


class MqttRecvReq(BaseModel):
    timeout_ms: int = 3000


@app.post("/api/wireless/mqtt/connect")
async def api_mqtt_connect(req: MqttConnectReq) -> dict[str, Any]:
    return await asyncio.to_thread(
        bridge.mqtt_connect, req.host, req.port, req.client_id, req.user, req.password
    )


@app.post("/api/wireless/mqtt/pub")
async def api_mqtt_pub(req: MqttPubReq) -> dict[str, Any]:
    return await asyncio.to_thread(bridge.mqtt_pub, req.topic, req.payload)


@app.post("/api/wireless/mqtt/sub")
async def api_mqtt_sub(req: MqttSubReq) -> dict[str, Any]:
    return await asyncio.to_thread(bridge.mqtt_sub, req.topic)


@app.post("/api/wireless/mqtt/recv")
async def api_mqtt_recv(req: MqttRecvReq) -> dict[str, Any]:
    return await asyncio.to_thread(bridge.mqtt_recv, req.timeout_ms)


@app.post("/api/wireless/mqtt/close")
async def api_mqtt_close() -> dict[str, Any]:
    return await asyncio.to_thread(bridge.mqtt_close)


class OtaPushReq(BaseModel):
    name: str
    content: Optional[str] = None
    binary_b64: Optional[str] = None
    lan_ip: Optional[str] = None
    autorun: bool = False
    run_after: bool = False


@app.post("/api/ota/push")
async def api_ota_push(req: OtaPushReq) -> dict[str, Any]:
    if req.binary_b64 is not None:
        try:
            raw = base64.b64decode(req.binary_b64, validate=True)
        except Exception as exc:
            raise HTTPException(status_code=400, detail=f"Invalid binary_b64 payload: {exc}")
        return await asyncio.to_thread(
            bridge.ota_push_raw, req.name, raw, True, req.lan_ip, req.autorun, req.run_after
        )
    if req.content is None:
        raise HTTPException(status_code=400, detail="Provide either 'content' or 'binary_b64'")
    return await asyncio.to_thread(
        bridge.ota_push, req.name, req.content, req.lan_ip, req.autorun, req.run_after
    )


MAPP_BUILD_DIR = Path(__file__).resolve().parent / ".mapp-build"
MAPP_COMPILE_LOCK = threading.Lock()


def _win_to_wsl_path(p: Path) -> str:
    s = str(p.resolve())
    if len(s) >= 2 and s[1] == ":":
        return f"/mnt/{s[0].lower()}/{s[2:].lstrip(chr(92) + '/').replace(chr(92), '/')}"
    return s.replace("\\", "/")


def compile_rust_to_mapp(source: str, raw_name: str) -> tuple[str, bytes, float]:
    """Compile standard `no_std` Rust source (referencing `moly-sdk`) into a Wasm32 `.mapp` binary."""
    stem = re.sub(r"[^A-Za-z0-9_.-]", "_", Path(raw_name.strip() or "app.rs").stem) or "app"
    mapp_name = f"{stem}.mapp"
    sdk_dir = (PROJECT_ROOT / "crates" / "moly-sdk").resolve()
    if not sdk_dir.exists():
        raise HTTPException(status_code=500, detail="crates/moly-sdk not found in repository")

    t0 = time.perf_counter()
    with MAPP_COMPILE_LOCK:
        # Decide native cargo vs WSL2 cargo
        use_wsl = False
        if shutil.which("cargo") and shutil.which("rustup"):
            chk = subprocess.run(
                ["rustup", "target", "list", "--installed"],
                capture_output=True,
                text=True,
                timeout=8,
            )
            if "wasm32-unknown-unknown" not in (chk.stdout or ""):
                use_wsl = os.name == "nt" and shutil.which("wsl") is not None
        elif os.name == "nt" and shutil.which("wsl") is not None:
            use_wsl = True
        else:
            raise HTTPException(
                status_code=400,
                detail="Rust toolchain with wasm32-unknown-unknown target not found (install rustup + `rustup target add wasm32-unknown-unknown`)",
            )

        sdk_path_toml = _win_to_wsl_path(sdk_dir) if use_wsl else str(sdk_dir).replace("\\", "/")
        cargo_toml = (
            "[workspace]\n\n"
            "[package]\n"
            'name = "moly_user_app"\n'
            'version = "0.1.0"\n'
            'edition = "2021"\n\n'
            "[lib]\n"
            'crate-type = ["cdylib"]\n\n'
            "[dependencies]\n"
            f'moly-sdk = {{ path = "{sdk_path_toml}" }}\n\n'
            "[profile.release]\n"
            'opt-level = "z"\n'
            "lto = true\n"
            "codegen-units = 1\n"
            'panic = "abort"\n'
            'strip = "symbols"\n'
        )
        cargo_cfg = (
            "[build]\n"
            'target = "wasm32-unknown-unknown"\n\n'
            "[target.wasm32-unknown-unknown]\n"
            "rustflags = [\n"
            '    "-C", "link-arg=--stack-first",\n'
            '    "-C", "link-arg=-zstack-size=8192",\n'
            '    "-C", "link-arg=--max-memory=65536",\n'
            "]\n"
        )

        bridge.broadcast({"type": "sys", "level": "info", "msg": f"Compiling standard Rust -> {mapp_name} (wasm32-unknown-unknown)..."})

        if use_wsl:
            # Build on native WSL ext4 (/tmp/moly-mapp-build) to avoid Windows 9P mtime caching
            # and get ~3x faster incremental Rust builds without cluttering the repo.
            b64_toml = base64.b64encode(cargo_toml.encode("utf-8")).decode("ascii")
            b64_cfg = base64.b64encode(cargo_cfg.encode("utf-8")).decode("ascii")
            b64_src = base64.b64encode(source.encode("utf-8")).decode("ascii")
            wsl_script = (
                'set -e\n'
                'source "$HOME/.cargo/env" 2>/dev/null || true\n'
                'BDIR="/tmp/moly-mapp-build"\n'
                'mkdir -p "$BDIR/src" "$BDIR/.cargo"\n'
                f'printf "%s" "{b64_toml}" | base64 -d > "$BDIR/Cargo.toml.new"\n'
                'cmp -s "$BDIR/Cargo.toml.new" "$BDIR/Cargo.toml" 2>/dev/null || mv "$BDIR/Cargo.toml.new" "$BDIR/Cargo.toml"\n'
                'rm -f "$BDIR/Cargo.toml.new"\n'
                f'printf "%s" "{b64_cfg}" | base64 -d > "$BDIR/.cargo/config.toml.new"\n'
                'cmp -s "$BDIR/.cargo/config.toml.new" "$BDIR/.cargo/config.toml" 2>/dev/null || mv "$BDIR/.cargo/config.toml.new" "$BDIR/.cargo/config.toml"\n'
                'rm -f "$BDIR/.cargo/config.toml.new"\n'
                f'printf "%s" "{b64_src}" | base64 -d > "$BDIR/src/lib.rs"\n'
                'rm -f "$BDIR/target/wasm32-unknown-unknown/release/moly_user_app.wasm"\n'
                'cd "$BDIR"\n'
                'cargo build --release >&2\n'
                'base64 -w0 "$BDIR/target/wasm32-unknown-unknown/release/moly_user_app.wasm"\n'
            )
            proc = subprocess.run(
                ["wsl", "bash", "-s"],
                input=wsl_script.encode("utf-8"),
                capture_output=True,
                timeout=90,
            )
            stdout_txt = (proc.stdout or b"").decode("utf-8", errors="replace")
            stderr_txt = (proc.stderr or b"").decode("utf-8", errors="replace")
            if proc.returncode != 0:
                err_lines = (stderr_txt or stdout_txt or "cargo build failed").strip().splitlines()
                for ln in err_lines[-20:]:
                    bridge.broadcast({"type": "sys", "level": "warn", "msg": ln})
                raise HTTPException(
                    status_code=400,
                    detail="Rust compile failed:\n" + "\n".join(err_lines[-18:]),
                )
            wasm_b64 = stdout_txt.strip()
            if not wasm_b64:
                raise HTTPException(status_code=500, detail="Compiled .wasm output was empty")
            wasm_bytes = base64.b64decode(wasm_b64)
        else:
            src_dir = MAPP_BUILD_DIR / "src"
            cfg_dir = MAPP_BUILD_DIR / ".cargo"
            src_dir.mkdir(parents=True, exist_ok=True)
            cfg_dir.mkdir(parents=True, exist_ok=True)
            toml_p = MAPP_BUILD_DIR / "Cargo.toml"
            if not toml_p.exists() or toml_p.read_text(encoding="utf-8") != cargo_toml:
                toml_p.write_text(cargo_toml, encoding="utf-8")
            cfg_p = cfg_dir / "config.toml"
            if not cfg_p.exists() or cfg_p.read_text(encoding="utf-8") != cargo_cfg:
                cfg_p.write_text(cargo_cfg, encoding="utf-8")
            (src_dir / "lib.rs").write_text(source, encoding="utf-8")
            wasm_path = MAPP_BUILD_DIR / "target" / "wasm32-unknown-unknown" / "release" / "moly_user_app.wasm"
            if wasm_path.exists():
                wasm_path.unlink()
            proc = subprocess.run(
                ["cargo", "build", "--release"],
                cwd=str(MAPP_BUILD_DIR),
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=90,
            )
            if proc.returncode != 0:
                err_lines = (proc.stderr or proc.stdout or "cargo build failed").strip().splitlines()
                for ln in err_lines[-20:]:
                    bridge.broadcast({"type": "sys", "level": "warn", "msg": ln})
                raise HTTPException(
                    status_code=400,
                    detail="Rust compile failed:\n" + "\n".join(err_lines[-18:]),
                )
            if not wasm_path.exists():
                raise HTTPException(status_code=500, detail="Compiled .wasm output not found")
            wasm_bytes = wasm_path.read_bytes()

    if len(wasm_bytes) > MAX_MFS_FILE_SIZE:
        raise HTTPException(
            status_code=400,
            detail=f"Compiled {mapp_name} is {len(wasm_bytes)} B (exceeds {MAX_MFS_FILE_SIZE:,} B MolyFS v2 limit)",
        )

    dt_ms = round((time.perf_counter() - t0) * 1000.0, 1)
    bridge.broadcast(
        {
            "type": "sys",
            "level": "info",
            "msg": f"Compiled {mapp_name} ({len(wasm_bytes)} B Wasm32 in {dt_ms} ms)",
        }
    )
    return mapp_name, wasm_bytes, dt_ms


class MappCompilePushReq(BaseModel):
    name: str = "hello.rs"
    source: str
    mode: str = "auto"  # "auto" | "flash" | "stream" | "ota"
    autorun: bool = False
    run_after: bool = True
    lan_ip: Optional[str] = None


@app.post("/api/mapp/compile_push")
async def api_mapp_compile_push(req: MappCompilePushReq) -> dict[str, Any]:
    mapp_name, wasm_bytes, compile_ms = await asyncio.to_thread(
        compile_rust_to_mapp, req.source, req.name
    )

    mode = (req.mode or "auto").lower()
    if mode == "ota":
        res = await asyncio.to_thread(
            bridge.ota_push_raw,
            mapp_name,
            wasm_bytes,
            True,
            req.lan_ip,
            req.autorun,
            req.run_after,
        )
        res["compile_ms"] = compile_ms
        return res

    if not bridge.connected:
        return {
            "ok": True,
            "compiled_only": True,
            "name": mapp_name,
            "size": len(wasm_bytes),
            "compile_ms": compile_ms,
        }

    if mode == "auto":
        try:
            bi = await asyncio.to_thread(bridge.board_info)
            has_fs = "MolyFS" in (bi.get("caps") or [])
        except Exception:
            has_fs = False
        mode = "flash" if has_fs else "stream"

    if mode == "stream":
        res = await asyncio.to_thread(bridge.mapp_stream, mapp_name, wasm_bytes, False)
        res["compile_ms"] = compile_ms
        res["mode"] = "stream"
        return res

    res = await asyncio.to_thread(bridge.fs_upload_bytes, mapp_name, wasm_bytes, req.autorun, True)
    res["compile_ms"] = compile_ms
    res["mode"] = "flash"
    if req.run_after:
        await asyncio.sleep(0.05)
        await asyncio.to_thread(bridge.send_bytes, f"run {mapp_name}\r".encode("utf-8"))
    return res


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
    clean_name = validate_ota_filename(req.name)
    res = await asyncio.to_thread(bridge.fs_upload, clean_name, req.content, req.autorun)
    if req.run_after:
        await asyncio.sleep(0.05)
        await asyncio.to_thread(bridge.send_bytes, f"run {clean_name}\r".encode("utf-8"))
    return res


@app.get("/api/fs/download")
async def api_fs_download(name: str) -> dict[str, Any]:
    return await asyncio.to_thread(bridge.fs_download, validate_ota_filename(name))


@app.post("/api/fs/delete")
async def api_fs_delete(req: FsNameReq) -> dict[str, Any]:
    return await asyncio.to_thread(bridge.fs_delete, validate_ota_filename(req.name))


@app.post("/api/fs/autorun")
async def api_fs_autorun(req: FsAutorunReq) -> dict[str, Any]:
    return await asyncio.to_thread(bridge.fs_set_autorun, validate_ota_filename(req.name), req.enable)


@app.post("/api/fs/run")
async def api_fs_run(req: FsNameReq) -> dict[str, Any]:
    clean_name = validate_ota_filename(req.name)
    if not bridge.connected:
        raise HTTPException(status_code=409, detail="Not connected to a serial port or local QEMU")
    await asyncio.to_thread(bridge.send_bytes, f"run {clean_name}\r".encode("utf-8"))
    return {"ok": True, "name": clean_name}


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
    board: str = "esp32c3"


@app.get("/api/qemu/status")
async def api_qemu_status() -> dict[str, Any]:
    return qemu_mgr.status()


@app.post("/api/qemu/start")
async def api_qemu_start(req: QemuStartReq) -> dict[str, Any]:
    return await asyncio.to_thread(qemu_mgr.start, req.port, req.uart1_port, req.board)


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
            "User-Agent": f"MolyStudio/{STUDIO_VERSION}",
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
    expected_prefix = f"/{GITHUB_REPO}/releases/download/"
    if parsed.scheme != "https" or parsed.hostname != "github.com" or not parsed.path.startswith(expected_prefix):
        raise HTTPException(
            status_code=400,
            detail=f"Only official {GITHUB_REPO} GitHub Release HTTPS download URLs are allowed",
        )

    safe_tag = re.sub(r"[^A-Za-z0-9._-]", "_", req.tag or "release")
    safe_name = re.sub(r"[^A-Za-z0-9._-]", "_", Path(req.name).name)
    if not safe_name.lower().endswith(".bin"):
        raise HTTPException(status_code=400, detail="Only .bin firmware assets are allowed")

    dest = RELEASES_DIR / f"{safe_tag}-{safe_name}"

    def _download() -> int:
        http_req = urllib.request.Request(
            req.download_url, headers={"User-Agent": f"MolyStudio/{STUDIO_VERSION}"}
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
    if not validate_ws_origin(ws):
        await ws.close(code=1008, reason="Forbidden Origin")
        return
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
                allow_remote = os.environ.get("MOLY_STUDIO_ALLOW_REMOTE_TCP", "0") == "1"
                if not allow_remote and host not in ("127.0.0.1", "localhost", "::1"):
                    await ws.send_text(
                        json.dumps(
                            {
                                "type": "sys",
                                "level": "warn",
                                "msg": "TCP bridge restricted to loopback (set MOLY_STUDIO_ALLOW_REMOTE_TCP=1 to override)",
                            }
                        )
                    )
                    continue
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
                    ok = await asyncio.to_thread(bridge.send_bytes, payload)
                    if not ok:
                        break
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
    if not validate_ws_origin(ws):
        await ws.close(code=1008, reason="Forbidden Origin")
        return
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
    if not validate_ws_origin(ws):
        await ws.close(code=1008, reason="Forbidden Origin")
        return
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
    # Safe local-only default; set MOLY_STUDIO_HOST=0.0.0.0 explicitly on a trusted LAN for Wi-Fi OTA.
    host = os.environ.get("MOLY_STUDIO_HOST", "127.0.0.1")
    port = STUDIO_PORT
    lan_ip = detect_lan_ipv4()
    print(f"=== Moly Studio v{STUDIO_VERSION} ===")
    print(f"Project : {PROJECT_ROOT}")
    print(f"Bind    : http://{host}:{port}")
    print(f"Web UI  : http://127.0.0.1:{port}")
    if host == "0.0.0.0":
        print(f"LAN OTA : http://{lan_ip}:{port}/ota/<filename>")
    else:
        print("LAN OTA : disabled on loopback bind (set MOLY_STUDIO_HOST=0.0.0.0 on a trusted LAN to enable)")
    uvicorn.run(app, host=host, port=port, log_level="warning")
