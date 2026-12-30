#!/usr/bin/env bash
set -euo pipefail

PROJECT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$PROJECT_DIR"

FAIL=0
pass() { echo "  [PASS] $1"; }
fail() { echo "  [FAIL] $1"; FAIL=$((FAIL + 1)); }

echo "=== Moly OS v1.6.2 Static Architecture & Hygiene Guard ==="

# 1. Shared crates & non-Espressif boards MUST NOT depend on Espressif PAC/radio blobs
for toml in \
    crates/moly-core/Cargo.toml \
    crates/moly-arch-riscv32/Cargo.toml \
    crates/moly-arch-riscv64/Cargo.toml \
    crates/moly-arch-arm-cm/Cargo.toml \
    crates/moly-arch-arm-cm0/Cargo.toml \
    crates/moly-net/Cargo.toml \
    crates/moly-osal/Cargo.toml \
    crates/moly-app/Cargo.toml \
    crates/moly-sdk/Cargo.toml \
    boards/qemu-virt/Cargo.toml \
    boards/mps2-an385/Cargo.toml \
    boards/sifive-u/Cargo.toml \
    boards/stm32f4-nucleo/Cargo.toml \
    boards/rp2350-pico2/Cargo.toml \
    boards/pico-wh/Cargo.toml \
    boards/xiao-nrf52840/Cargo.toml; do
    if grep -E 'esp32|esp-wifi-sys|esp-hal' "$toml" >/dev/null 2>&1; then
        fail "Chip dependency leaked into $toml"
    else
        pass "Zero chip deps in $toml"
    fi
done

# 2. Shared crates MUST NOT contain raw chip PAC imports or ESP32-C3 MMIO addresses
for crate_dir in crates/moly-core/src crates/moly-net/src crates/moly-osal/src crates/moly-app/src crates/moly-sdk/src; do
    if grep -rnE 'esp32c3::|esp_wifi_sys::|0x6000_|0x6001_|0x6002_|0x4000_0|0x3FC8_' "$crate_dir" >/dev/null 2>&1; then
        fail "Raw chip MMIO/PAC symbol leaked into $crate_dir"
        grep -rnE 'esp32c3::|esp_wifi_sys::|0x6000_|0x6001_|0x6002_|0x4000_0|0x3FC8_' "$crate_dir"
    else
        pass "Zero raw chip MMIO/PAC leakage in $crate_dir"
    fi
done

# 3. Every target board MUST declare frozen HAL ABI v1 (`MOLY_HAL_ABI_V1`)
for main_rs in boards/*/src/main.rs; do
    if grep -q 'MOLY_HAL_ABI_V1' "$main_rs"; then
        pass "HAL ABI v1 verified in $main_rs"
    else
        fail "Missing MOLY_HAL_ABI_V1 in $main_rs"
    fi
done

# 4. Kernel & BSP source MUST stay 100% English (zero CJK characters in crates/ & boards/)
if python3 - <<'PYEOF'
import pathlib, re, sys
cjk = re.compile(r'[\u4e00-\u9fff]')
hits = []
for root in ("crates", "boards"):
    for p in pathlib.Path(root).rglob("*.rs"):
        text = p.read_text(encoding="utf-8", errors="ignore")
        for lineno, line in enumerate(text.splitlines(), 1):
            if cjk.search(line):
                hits.append(f"{p}:{lineno}: {line.strip()[:80]}")
if hits:
    print("\n".join(hits[:10]))
    sys.exit(1)
PYEOF
then
    pass "Zero CJK characters in kernel/BSP Rust source (100% English native OS)"
else
    fail "Found CJK characters in crates/ or boards/"
fi

# 5. Zero private keys, API tokens, or local host file paths leaked into tracked files
if grep -rnI --exclude-dir=__pycache__ --exclude-dir=target -E 'BEGIN (RSA|OPENSSH|EC|DSA) PRIVATE KEY|ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|file:///|[A-Z]:\\Users\\' crates/ boards/ tools/ docs/ benchmarks/ test*.sh run.sh README*.md 2>/dev/null; then
    fail "Secret token, private key, or local host path detected in repository files!"
else
    pass "Zero private keys, tokens, or local host paths leaked in repository files"
fi

if [ "$FAIL" -eq 0 ]; then
    echo "=== ARCH GUARD RESULT: ALL CHECKS PASSED ==="
    exit 0
else
    echo "=== ARCH GUARD RESULT: $FAIL FAILURE(S) ==="
    exit 1
fi
