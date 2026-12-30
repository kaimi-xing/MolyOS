#!/usr/bin/env python3
"""
moly-cli — Standalone Multi-File Rust `.mapp` & `.moly` Developer CLI for Moly OS v1.3.0+

Supports full multi-file Cargo projects (`no_std` + arbitrary crates) from any terminal or IDE:
  python tools/moly-cli/moly.py new my-sensor-app
  python tools/moly-cli/moly.py build my-sensor-app
  python tools/moly-cli/moly.py push my-sensor-app --port COM9 --run
  python tools/moly-cli/moly.py push my-sensor-app --tcp 127.0.0.1:4320 --stream
  python tools/moly-cli/moly.py push my-sensor-app --studio http://127.0.0.1:8765 --ota --run
  python tools/moly-cli/moly.py info my_sensor_app.mapp
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import platform
import re
import shutil
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
import zlib
from pathlib import Path
from typing import Optional

CLI_VERSION = "1.6.3"
MFS_SLOT_SIZE = 16 * 1024
MFS_HEADER_SIZE = 128
MAX_MFS_FILE_SIZE = 4 * MFS_SLOT_SIZE - MFS_HEADER_SIZE  # 65,408 B (MolyFS v2)
REPO_ROOT = Path(__file__).resolve().parent.parent.parent
SDK_DIR = REPO_ROOT / "crates" / "moly-sdk"
WSL_DISTRO = os.environ.get("MOLY_WSL_DISTRO", "Ubuntu-22.04")


def slots_for_size(n: int) -> int:
    total = MFS_HEADER_SIZE + n
    return max(1, (total + MFS_SLOT_SIZE - 1) // MFS_SLOT_SIZE)


def to_wsl_path(p: Path) -> str:
    s = str(p.resolve())
    if len(s) >= 2 and s[1] == ":":
        drive = s[0].lower()
        rest = s[2:].replace("\\", "/")
        return f"/mnt/{drive}{rest}"
    return s.replace("\\", "/")


def validate_filename(name: str) -> str:
    clean = name.strip()
    if not re.fullmatch(r"[A-Za-z0-9._-]{1,48}", clean) or ".." in clean:
        raise SystemExit(f"[moly] Error: invalid MolyFS filename '{name}' (use 1..48 safe ASCII chars)")
    return clean


def cmd_new(args: argparse.Namespace) -> int:
    target_dir = Path(args.dir).resolve()
    if target_dir.exists() and any(target_dir.iterdir()):
        print(f"[moly] Error: directory '{target_dir}' already exists and is not empty", file=sys.stderr)
        return 1

    raw_name = args.name or target_dir.name
    crate_name = re.sub(r"[^A-Za-z0-9_-]", "-", raw_name).strip("-") or "moly-app"
    sdk_rel = os.path.relpath(SDK_DIR, target_dir).replace("\\", "/")

    (target_dir / ".cargo").mkdir(parents=True, exist_ok=True)
    (target_dir / "src").mkdir(parents=True, exist_ok=True)

    (target_dir / "Cargo.toml").write_text(
        f"""[workspace]

[package]
name = "{crate_name}"
version = "0.1.0"
edition = "2021"
publish = false

[lib]
crate-type = ["cdylib"]

[dependencies]
moly-sdk = {{ path = "{sdk_rel}" }}

[profile.release]
opt-level = "s"
lto = true
codegen-units = 1
panic = "abort"
strip = true
""",
        encoding="utf-8",
        newline="\n",
    )

    (target_dir / ".cargo" / "config.toml").write_text(
        """[build]
target = "wasm32-unknown-unknown"

[target.wasm32-unknown-unknown]
rustflags = [
    "-C", "link-arg=--stack-first",
    "-C", "link-arg=-zstack-size=8192",
    "-C", "link-arg=--max-memory=65536",
]
""",
        encoding="utf-8",
        newline="\n",
    )

    (target_dir / "src" / "lib.rs").write_text(
        """//! Sandboxed standard Rust `.mapp` project for Moly OS.
//! Build with: `python tools/moly-cli/moly.py build .`

#![no_std]

use moly_sdk::{board, evt, println, time};

moly_sdk::app!(main);

fn main() -> i32 {
    let mut name_buf = [0u8; 48];
    let mut arch_buf = [0u8; 32];
    let bname = board::name(&mut name_buf);
    let barch = board::arch(&mut arch_buf);
    let role = if board::has_cap(board::caps::WIFI) { "GATEWAY" } else { "WORKER" };

    println!("[app] online on {} ({}) | role={}", bname, barch, role);
    evt::kv_str("app", "role", role);

    for step in 0..3 {
        if time::is_cancelled() {
            break;
        }
        evt::kv_i64("app", "tick", step);
        if time::sleep_ms(500) {
            break;
        }
    }
    0
}
""",
        encoding="utf-8",
        newline="\n",
    )

    print(f"[moly] Created new multi-file Rust .mapp project in {target_dir}")
    print(f"       Next: python tools/moly-cli/moly.py build \"{target_dir}\"")
    return 0


def _detect_package_lib_name(project_dir: Path) -> str:
    cargo_toml = (project_dir / "Cargo.toml").read_text(encoding="utf-8", errors="replace")
    m = re.search(r'^name\s*=\s*"([^"]+)"', cargo_toml, re.MULTILINE)
    if not m:
        raise SystemExit(f"[moly] Error: could not parse package name in {project_dir / 'Cargo.toml'}")
    return m.group(1).replace("-", "_")


def _host_has_wasm_target() -> bool:
    if not shutil.which("cargo") or not shutil.which("rustup"):
        return False
    try:
        out = subprocess.check_output(["rustup", "target", "list", "--installed"], text=True, stderr=subprocess.DEVNULL)
        return "wasm32-unknown-unknown" in out.splitlines()
    except Exception:
        return False


def build_mapp_project(project_dir: Path, out_file: Optional[Path] = None, force_wsl: bool = False) -> Path:
    project_dir = project_dir.resolve()
    if not (project_dir / "Cargo.toml").is_file():
        raise SystemExit(f"[moly] Error: Cargo.toml not found in {project_dir}")

    lib_name = _detect_package_lib_name(project_dir)
    t0 = time.perf_counter()

    use_wsl = force_wsl or (platform.system() == "Windows" and not _host_has_wasm_target())
    if use_wsl:
        wsl_dir = to_wsl_path(project_dir)
        cmd = [
            "wsl",
            "-d",
            WSL_DISTRO,
            "--",
            "bash",
            "-lc",
            f'export PATH="$HOME/.cargo/bin:$PATH"; cd "{wsl_dir}" && cargo build --release --target wasm32-unknown-unknown',
        ]
        print(f"[moly] Building '{lib_name}' via WSL2 ({WSL_DISTRO})...")
    else:
        cmd = ["cargo", "build", "--release", "--target", "wasm32-unknown-unknown"]
        print(f"[moly] Building '{lib_name}' natively with host cargo...")

    proc = subprocess.run(cmd, cwd=None if use_wsl else str(project_dir))
    if proc.returncode != 0:
        raise SystemExit(proc.returncode)

    wasm_path = project_dir / "target" / "wasm32-unknown-unknown" / "release" / f"{lib_name}.wasm"
    if not wasm_path.is_file():
        raise SystemExit(f"[moly] Error: expected output not found: {wasm_path}")

    raw = wasm_path.read_bytes()
    if not raw.startswith(b"\x00asm"):
        raise SystemExit("[moly] Error: compiled output is not a valid Wasm32 binary")
    if len(raw) > MAX_MFS_FILE_SIZE:
        raise SystemExit(
            f"[moly] Error: compiled binary is {len(raw)} B (exceeds {MAX_MFS_FILE_SIZE} B MolyFS v2 limit)"
        )

    dest = out_file.resolve() if out_file else (project_dir / f"{lib_name}.mapp")
    dest.write_bytes(raw)
    crc = zlib.crc32(raw) & 0xFFFFFFFF
    dt_ms = (time.perf_counter() - t0) * 1000.0
    print(
        f"[moly] Built {dest.name}: {len(raw)} B ({slots_for_size(len(raw))}/4 slots, "
        f"CRC32={crc:08X}) in {dt_ms:.0f} ms"
    )
    return dest


def cmd_build(args: argparse.Namespace) -> int:
    out_p = Path(args.output) if args.output else None
    build_mapp_project(Path(args.dir), out_file=out_p, force_wsl=args.wsl)
    return 0


def cmd_info(args: argparse.Namespace) -> int:
    p = Path(args.file).resolve()
    if not p.is_file():
        print(f"[moly] Error: file not found: {p}", file=sys.stderr)
        return 1
    raw = p.read_bytes()
    crc = zlib.crc32(raw) & 0xFFFFFFFF
    is_wasm = raw.startswith(b"\x00asm")
    print(f"=== Moly Artifact Info: {p.name} ===")
    print(f"  Size       : {len(raw)} B / {MAX_MFS_FILE_SIZE} B max ({slots_for_size(len(raw))} x 16 KiB slot(s))")
    print(f"  Format     : {'Wasm32 .mapp binary' if is_wasm else 'UTF-8 .moly / data file'}")
    print(f"  CRC32      : {crc:08X}")
    if len(raw) > MAX_MFS_FILE_SIZE:
        print("  Status     : OVERSIZE (exceeds MolyFS v2 65,408 B limit)")
        return 1
    print("  Status     : OK")
    return 0


class _Link:
    """Minimal unified byte transport over either PySerial COM port or QEMU TCP socket."""

    def __init__(self, port: Optional[str], baud: int, tcp: Optional[str]) -> None:
        self._ser = None
        self._sock = None
        if port:
            try:
                import serial  # type: ignore
            except ImportError as exc:
                raise SystemExit("[moly] Error: pyserial is required for --port (pip install pyserial)") from exc
            ser = serial.Serial()
            ser.port = port
            ser.baudrate = baud
            ser.timeout = 0.05
            ser.write_timeout = 1.5
            ser.dtr = False
            ser.rts = False
            ser.open()
            self._ser = ser
        elif tcp:
            host, _, pstr = tcp.partition(":")
            sock = socket.create_connection((host or "127.0.0.1", int(pstr or "4320")), timeout=3.0)
            sock.settimeout(0.05)
            self._sock = sock
        else:
            raise SystemExit("[moly] Error: specify --port COMx, --tcp host:port, or --ota")

    def write(self, data: bytes) -> None:
        if self._ser is not None:
            self._ser.write(data)
            self._ser.flush()
        elif self._sock is not None:
            self._sock.sendall(data)

    def read_until(self, markers: tuple[str, ...], timeout: float = 8.0, echo: bool = False) -> tuple[str, Optional[str]]:
        buf = ""
        deadline = time.time() + timeout
        while time.time() < deadline:
            chunk = b""
            try:
                if self._ser is not None:
                    n = self._ser.in_waiting
                    chunk = self._ser.read(max(1, min(n, 1024)))
                elif self._sock is not None:
                    chunk = self._sock.recv(1024)
            except socket.timeout:
                continue
            if chunk:
                text = chunk.decode("utf-8", errors="replace")
                if echo:
                    sys.stdout.write(text)
                    sys.stdout.flush()
                buf += text
                clean = re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", buf)
                for m in markers:
                    if m in clean:
                        return clean, m
        return re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", buf), None

    def close(self) -> None:
        if self._ser is not None:
            try:
                self._ser.close()
            except Exception:
                pass
        if self._sock is not None:
            try:
                self._sock.close()
            except Exception:
                pass


def cmd_push(args: argparse.Namespace) -> int:
    target = Path(args.target).resolve()
    if target.is_dir() and (target / "Cargo.toml").is_file():
        artifact = build_mapp_project(target, force_wsl=args.wsl)
    elif target.is_file():
        artifact = target
    else:
        print(f"[moly] Error: '{target}' is neither a file nor a Cargo project directory", file=sys.stderr)
        return 1

    raw = artifact.read_bytes()
    if len(raw) > MAX_MFS_FILE_SIZE:
        print(f"[moly] Error: {artifact.name} is {len(raw)} B (> {MAX_MFS_FILE_SIZE} B limit)", file=sys.stderr)
        return 1

    remote_name = validate_filename(args.name or artifact.name)
    is_bin = raw.startswith(b"\x00asm") or remote_name.endswith((".mapp", ".wasm"))
    crc = zlib.crc32(raw) & 0xFFFFFFFF

    # Mode A: Wireless LAN OTA via local Moly Studio bridge
    if args.ota:
        studio_url = args.studio.rstrip("/")
        payload: dict[str, object] = {
            "name": remote_name,
            "autorun": bool(args.autorun),
            "run_after": bool(args.run),
        }
        if is_bin:
            payload["binary_b64"] = base64.b64encode(raw).decode("ascii")
        else:
            payload["content"] = raw.decode("utf-8", errors="replace")
        req = urllib.request.Request(
            f"{studio_url}/api/ota/push",
            data=json.dumps(payload).encode("utf-8"),
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        try:
            with urllib.request.urlopen(req, timeout=30) as resp:
                data = json.loads(resp.read().decode("utf-8", errors="replace"))
            print(f"[moly] LAN OTA result: {json.dumps(data, ensure_ascii=False)}")
            if data.get("staged_only"):
                print(
                    "[moly] Warning: Studio is not connected to a board; file was only staged locally.",
                    file=sys.stderr,
                )
                return 2
            return 0
        except urllib.error.HTTPError as exc:
            detail = exc.read().decode("utf-8", errors="replace")
            print(f"[moly] LAN OTA failed (HTTP {exc.code}): {detail}", file=sys.stderr)
            return 1
        except Exception as exc:
            print(f"[moly] LAN OTA failed (is Moly Studio running at {studio_url}?): {exc}", file=sys.stderr)
            return 1

    # Mode B: Direct USB Serial or QEMU TCP
    link = _Link(args.port, args.baud, args.tcp)
    try:
        # Wake prompt cleanly
        link.write(b"\r")
        link.read_until(("moly>", "repl>"), timeout=1.0)

        b64 = base64.b64encode(raw).decode("ascii")
        t0 = time.perf_counter()

        if args.stream:
            if not is_bin:
                print("[moly] Error: --stream only applies to Wasm32 .mapp binaries", file=sys.stderr)
                return 1
            cmd = f"mapp stream {remote_name}" + (" bg" if args.run else "")
            link.write((cmd + "\r").encode("ascii"))
            out, hit = link.read_until(("MAPP_STREAM_READY", "MAPP_ERR"), timeout=3.0)
            if hit != "MAPP_STREAM_READY":
                print(f"[moly] Stream rejected: {out.strip()}", file=sys.stderr)
                return 1
            for i in range(0, len(b64), 64):
                link.write((b64[i : i + 64] + "\r").encode("ascii"))
                time.sleep(0.008)
            link.write(f"EOF {crc:08X}\r".encode("ascii"))
            out, hit = link.read_until(("MAPP_OK", "MAPP_TRAP", "MAPP_ERR"), timeout=15.0, echo=True)
            print()
            return 0 if hit == "MAPP_OK" else 1

        flags = (1 if args.autorun else 0) | (2 if is_bin else 0)
        link.write(f"fs upload {remote_name} {flags}\r".encode("ascii"))
        out, hit = link.read_until(("MFS_UPLOAD_READY", "MFS_ERR"), timeout=3.0)
        if hit != "MFS_UPLOAD_READY":
            print(f"[moly] Upload rejected: {out.strip()}", file=sys.stderr)
            return 1
        for i in range(0, len(b64), 64):
            link.write((b64[i : i + 64] + "\r").encode("ascii"))
            time.sleep(0.008)
        link.write(f"EOF {crc:08X}\r".encode("ascii"))
        out, hit = link.read_until(("MFS_UPLOAD_OK", "MFS_ERR"), timeout=15.0)
        if hit != "MFS_UPLOAD_OK":
            print(f"[moly] Upload failed: {out.strip()}", file=sys.stderr)
            return 1
        # Drain the trailing `moly> ` prompt emitted after `MFS_UPLOAD_OK` so --exec/--run waits for the new command's output
        if "moly>" not in out.split("MFS_UPLOAD_OK", 1)[-1]:
            link.read_until(("moly>",), timeout=1.0)

        dt_ms = (time.perf_counter() - t0) * 1000.0
        print(
            f"[moly] Uploaded '{remote_name}' ({len(raw)} B, {slots_for_size(len(raw))} slot(s), "
            f"CRC32={crc:08X}, autorun={'ON' if args.autorun else 'OFF'}) in {dt_ms:.0f} ms"
        )

        if args.exec:
            cmd = f"mapp exec {remote_name}" if is_bin else f"fs exec {remote_name}"
            link.write((cmd + "\r").encode("ascii"))
            link.read_until(("moly>",), timeout=15.0, echo=True)
            print()
        elif args.run:
            link.write(f"run {remote_name}\r".encode("ascii"))
            link.read_until(("moly>",), timeout=5.0, echo=True)
            print()
        return 0
    finally:
        link.close()


def main(argv: Optional[list[str]] = None) -> int:
    parser = argparse.ArgumentParser(
        prog="moly",
        description=f"Moly OS v{CLI_VERSION} Developer CLI — multi-file Rust .mapp & .moly workflow",
    )
    parser.add_argument("--version", action="version", version=f"moly-cli {CLI_VERSION}")
    sub = parser.add_subparsers(dest="command", required=True)

    p_new = sub.add_parser("new", help="Scaffold a new multi-file Rust .mapp Cargo project")
    p_new.add_argument("dir", help="Target directory to create")
    p_new.add_argument("--name", help="Override Cargo package name")
    p_new.set_defaults(func=cmd_new)

    p_build = sub.add_parser("build", help="Compile a multi-file Rust Cargo project to .mapp")
    p_build.add_argument("dir", nargs="?", default=".", help="Cargo project directory (default: .)")
    p_build.add_argument("-o", "--output", help="Output .mapp file path")
    p_build.add_argument("--wsl", action="store_true", help="Force compilation inside WSL2")
    p_build.set_defaults(func=cmd_build)

    p_push = sub.add_parser("push", help="Build (if project dir) and push .mapp/.moly to a board")
    p_push.add_argument("target", help="Path to a .mapp/.moly file or Cargo project directory")
    p_push.add_argument("--port", help="Serial COM/tty port (e.g. COM9 or /dev/ttyACM0)")
    p_push.add_argument("--baud", type=int, default=115200, help="Serial baud rate (default: 115200)")
    p_push.add_argument("--tcp", help="QEMU TCP endpoint (e.g. 127.0.0.1:4320)")
    p_push.add_argument("--ota", action="store_true", help="Push wirelessly via Moly Studio LAN OTA")
    p_push.add_argument("--studio", default="http://127.0.0.1:8765", help="Moly Studio base URL for --ota")
    p_push.add_argument("--name", help="Remote filename on MolyFS")
    p_push.add_argument("--autorun", action="store_true", help="Mark file AUTORUN on boot")
    p_push.add_argument("--run", action="store_true", help="Spawn in background immediately after upload")
    p_push.add_argument("--exec", action="store_true", help="Execute synchronously in foreground after upload")
    p_push.add_argument("--stream", action="store_true", help="Stream directly into RAM (RAM-only boards)")
    p_push.add_argument("--wsl", action="store_true", help="Force WSL2 Cargo build when pushing a directory")
    p_push.set_defaults(func=cmd_push)

    p_info = sub.add_parser("info", help="Inspect size, CRC32, and MolyFS v2 slot usage of a file")
    p_info.add_argument("file", help="Path to .mapp or .moly file")
    p_info.set_defaults(func=cmd_info)

    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
