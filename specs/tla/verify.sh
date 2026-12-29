#!/usr/bin/env bash
# Reproducible TLA+ / TLC bounded model-checking runner for Moly OS core protocols.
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
    echo "=== [CHECK] $label ==="
    local log metadir
    log="$(mktemp)"
    metadir="$(mktemp -d)"
    if java -XX:+UseParallelGC -cp "$JAR" tlc2.TLC -metadir "$metadir" -cleanup -noGenerateSpecTE -workers 1 -config "$cfg" "$tla" >"$log" 2>&1; then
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
            grep -E "Error: (Invariant|Temporal)|states generated|depth of the complete|Finished in" "$log" || true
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

# --- 1. IrqSpinLock (2 Tasks, 2 Nested Locks L1->L2, ISR, CAS vs NO_CAS) ---
expect_pass      "IrqSpinLock [SAFE, CAS] (Safety + WF Liveness)"                  "IrqSpinLock.cfg"                       "IrqSpinLock.tla"
expect_pass      "IrqSpinLock [SAFE, NO_CAS ESP32-C3] (Safety + WF Liveness)"      "IrqSpinLockNoCas.cfg"                  "IrqSpinLock.tla"
expect_violation "IrqSpinLock [BUGGY_REORDER] (ARM 2-insn IRQ bug)"                "IrqSpinLockBuggyReorder.cfg"           "IrqSpinLock.tla" "NoIsrSpinOnHeldLock"
expect_violation "IrqSpinLock [BUGGY_NO_MASK] (No IRQ masking)"                    "IrqSpinLockBuggyNoMask.cfg"            "IrqSpinLock.tla" "NoIsrSpinOnHeldLock"
expect_violation "IrqSpinLock [BUGGY_UNCOND_ENABLE] (Nested saved_irq=FALSE bug)"  "IrqSpinLockBuggyUncondEnable.cfg"      "IrqSpinLock.tla" "NoIsrSpinOnHeldLock"
expect_violation "IrqSpinLock [BUGGY_NOCAS_YIELD] (ESP32-C3 yield-under-lock UB)"  "IrqSpinLockBuggyNoCasYield.cfg"        "IrqSpinLock.tla" "MutualExclusion"

# --- 2. DeferredReap (3-step exit, 3-phase preemptible reap, Prio 0..4, Pure WF) ---
expect_pass      "DeferredReap [UNCONDITIONAL SAFETY] (Timeout + UART + RT=4)"     "DeferredReapSafetyUnconditional.cfg"   "DeferredReap.tla"
expect_pass      "DeferredReap [CONDITIONAL ZERO-LEAK + PURE WF LIVENESS]"         "DeferredReapCoopLiveness.cfg"          "DeferredReap.tla"
expect_violation "DeferredReap [REAL BUG: task/mod.rs:592 UART block no wake]"     "DeferredReapBuggyUartNoWake.cfg"       "DeferredReap.tla" "EventualTermination"
expect_violation "DeferredReap [REAL FINDING: moly-osal PRIO_REALTIME=4 starve]"   "DeferredReapBuggyRealtimeStarve.cfg"   "DeferredReap.tla" "EventualTermination"
expect_violation "DeferredReap [REAL FINDING: IDLE prio-inversion to_free pin]"    "DeferredReapBuggyIdleReapInversion.cfg" "DeferredReap.tla" "EventualReclamation"
expect_violation "DeferredReap [BUGGY_HARD_KILL] (Skips Rust Drop)"                "DeferredReapBuggyHardKill.cfg"         "DeferredReap.tla" "ZeroHeapLeak"
expect_violation "DeferredReap [BUGGY_SELF_FREE] (Self stack dealloc)"             "DeferredReapBuggySelfFree.cfg"         "DeferredReap.tla" "NoUseAfterFree"
expect_violation "DeferredReap [BUGGY_EARLY_CLEAR] (Premature NEED_REAP clear)"    "DeferredReapBuggyEarlyClear.cfg"       "DeferredReap.tla" "FlagSoundness"

# --- 3. MolyFSv2Crash (6 Slots, 2 Files, 1..=2 Extents, Ghost Hdr, Multi-Crash) ---
expect_pass      "MolyFSv2Crash [SAFE] (COW + Commit-Last + 3-Pass Mount)"         "MolyFSv2Crash.cfg"                     "MolyFSv2Crash.tla"
expect_violation "MolyFSv2Crash [BUGGY_ERASE_OLD_FIRST] (Wipes committed file)"    "MolyFSv2BuggyEraseOldFirst.cfg"        "MolyFSv2Crash.tla" "CrashAtomicity"
expect_violation "MolyFSv2Crash [BUGGY_HEADER_FIRST] (Mounts partial payload)"     "MolyFSv2BuggyHeaderFirst.cfg"          "MolyFSv2Crash.tla" "CrashAtomicity"

echo ""
echo "================================================================"
echo "TLA+ BOUNDED MODEL CHECKING SUMMARY: ${PASS}/$((PASS + FAIL)) PASSED"
echo "================================================================"
[ "$FAIL" -eq 0 ]
