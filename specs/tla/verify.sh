#!/usr/bin/env bash
# Reproducible TLA+ / TLC formal verification runner for Moly OS core protocols.
# Requires Java 11+ (OpenJDK). Automatically caches tla2tools.jar v1.8.0 outside the repo.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

TLA_VERSION="v1.8.0"
CACHE_DIR="${TLA_CACHE_DIR:-$HOME/.cache/tla}"
JAR="$CACHE_DIR/tla2tools.jar"

if [ ! -f "$JAR" ]; then
    mkdir -p "$CACHE_DIR"
    echo "[tla] Downloading official TLA+ tools ($TLA_VERSION) to $JAR ..."
    curl -fsSL "https://github.com/tlaplus/tlaplus/releases/download/${TLA_VERSION}/tla2tools.jar" -o "$JAR"
fi

PASS=0
FAIL=0

expect_pass() {
    local label="$1" cfg="$2" tla="$3"
    echo ""
    echo "=== [PROVE] $label ==="
    local log metadir
    log="$(mktemp)"
    metadir="$(mktemp -d)"
    if java -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -metadir "$metadir" -cleanup -noGenerateSpecTE -workers auto -config "$cfg" "$tla" >"$log" 2>&1; then
        grep -E 'Model checking completed|states generated|depth of the complete|Finished in' "$log" || true
        echo "  [PASS] $label"
        PASS=$((PASS + 1))
    else
        tail -n 40 "$log"
        echo "  [FAIL] $label (unexpected TLC error)"
        FAIL=$((FAIL + 1))
    fi
    rm -rf "$log" "$metadir"
}

expect_violation() {
    local label="$1" cfg="$2" tla="$3" expected="$4"
    echo ""
    echo "=== [COUNTEREXAMPLE] $label ==="
    local log metadir
    log="$(mktemp)"
    metadir="$(mktemp -d)"
    if java -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -metadir "$metadir" -cleanup -noGenerateSpecTE -workers 1 -config "$cfg" "$tla" >"$log" 2>&1; then
        echo "  [FAIL] $label (expected violation '$expected', but TLC passed!)"
        FAIL=$((FAIL + 1))
    else
        if grep -q "$expected" "$log"; then
            grep -E "Error: Invariant|states generated|depth of the complete|Finished in" "$log" || true
            echo "  [PASS] $label — TLC caught expected violation: $expected"
            PASS=$((PASS + 1))
        else
            tail -n 40 "$log"
            echo "  [FAIL] $label (failed, but missing expected '$expected')"
            FAIL=$((FAIL + 1))
        fi
    fi
    rm -rf "$log" "$metadir"
}

expect_pass      "IrqSpinLock (SAFE — Safety + Liveness)"                  "IrqSpinLock.cfg"                  "IrqSpinLock.tla"
expect_violation "IrqSpinLock (BUGGY_REORDER — ARM 2-insn IRQ bug)"        "IrqSpinLockBuggy.cfg"             "IrqSpinLock.tla"  "NoIsrSpinOnHeldLock"
expect_pass      "DeferredReap (SAFE, 3 Workers + IDLE — Safety+Liveness)" "DeferredReap.cfg"                 "DeferredReap.tla"
expect_violation "DeferredReap (BUGGY_HARD_KILL — Skips Rust Drop)"        "DeferredReapBuggyHardKill.cfg"    "DeferredReap.tla" "ZeroHeapLeak"
expect_violation "DeferredReap (BUGGY_SELF_FREE — Self stack dealloc)"     "DeferredReapBuggySelfFree.cfg"    "DeferredReap.tla" "NoUseAfterFree"
expect_violation "DeferredReap (BUGGY_EARLY_CLEAR — Premature NEED_REAP)"  "DeferredReapBuggyEarlyClear.cfg"  "DeferredReap.tla" "FlagSoundness"

echo ""
echo "================================================================"
echo "TLA+ FORMAL VERIFICATION SUMMARY: ${PASS}/$((PASS + FAIL)) PASSED"
echo "================================================================"
[ "$FAIL" -eq 0 ]
