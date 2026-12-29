# Reproducible TLA+ / TLC bounded model-checking runner for Windows PowerShell 5.1+.
# Requires Java 11+ (OpenJDK). Automatically caches tla2tools.jar v1.8.0 outside the repo.
$ErrorActionPreference = "Continue"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $ScriptDir

$TlaVersion = "v1.8.0"
$CacheDir = if ($env:TLA_CACHE_DIR) { $env:TLA_CACHE_DIR } else { Join-Path $HOME ".cache\tla" }
$Jar = Join-Path $CacheDir "tla2tools.jar"

if (-not (Test-Path $Jar)) {
    New-Item -ItemType Directory -Force -Path $CacheDir | Out-Null
    Write-Host "[tla] Downloading official TLA+ tools ($TlaVersion) to $Jar ..."
    Invoke-WebRequest -Uri "https://github.com/tlaplus/tlaplus/releases/download/$TlaVersion/tla2tools.jar" -OutFile $Jar
}

$script:Pass = 0
$script:Fail = 0

function Invoke-TlcExpectPass($Label, $Cfg, $Tla) {
    Write-Host ""
    Write-Host "=== [CHECK] $Label ==="
    $meta = Join-Path ([System.IO.Path]::GetTempPath()) ("tlc-meta-" + [guid]::NewGuid().ToString("N"))
    $out = & java -XX:+UseParallelGC -cp $Jar tlc2.TLC -metadir $meta -cleanup -noGenerateSpecTE -workers 1 -config $Cfg $Tla 2>&1
    $code = $LASTEXITCODE
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $meta
    if ($code -eq 0) {
        $out | Where-Object { $_ -match 'Model checking completed|states generated|depth of the complete|Finished in' } | ForEach-Object { Write-Host "  $_" }
        Write-Host "  [PASS] $Label" -ForegroundColor Green
        $script:Pass++
    } else {
        $out | Select-Object -Last 35 | ForEach-Object { Write-Host $_ }
        Write-Host "  [FAIL] $Label (exit=$code)" -ForegroundColor Red
        $script:Fail++
    }
}

function Invoke-TlcExpectViolation($Label, $Cfg, $Tla, $Expected) {
    Write-Host ""
    Write-Host "=== [COUNTEREXAMPLE] $Label ==="
    $meta = Join-Path ([System.IO.Path]::GetTempPath()) ("tlc-meta-" + [guid]::NewGuid().ToString("N"))
    $out = & java -XX:+UseParallelGC -cp $Jar tlc2.TLC -metadir $meta -cleanup -noGenerateSpecTE -workers 1 -config $Cfg $Tla 2>&1
    $code = $LASTEXITCODE
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $meta
    $text = ($out | Out-String)
    if ($code -ne 0 -and $text -match $Expected) {
        $out | Where-Object { $_ -match 'Error: (Invariant|Temporal)|states generated|depth of the complete|Finished in' } | ForEach-Object { Write-Host "  $_" }
        Write-Host "  [PASS] $Label — TLC caught expected violation: $Expected" -ForegroundColor Green
        $script:Pass++
    } else {
        $out | Select-Object -Last 35 | ForEach-Object { Write-Host $_ }
        Write-Host "  [FAIL] $Label (expected violation '$Expected', exit=$code)" -ForegroundColor Red
        $script:Fail++
    }
}

# --- 1. IrqSpinLock (2 Tasks, 2 Nested Locks L1->L2, ISR, CAS vs NO_CAS) ---
Invoke-TlcExpectPass      "IrqSpinLock [SAFE, CAS] (Safety + WF Liveness)"                  "IrqSpinLock.cfg"                        "IrqSpinLock.tla"
Invoke-TlcExpectPass      "IrqSpinLock [SAFE, NO_CAS ESP32-C3] (Safety + WF Liveness)"      "IrqSpinLockNoCas.cfg"                   "IrqSpinLock.tla"
Invoke-TlcExpectViolation "IrqSpinLock [BUGGY_REORDER] (ARM 2-insn IRQ bug)"                "IrqSpinLockBuggyReorder.cfg"            "IrqSpinLock.tla" "NoIsrSpinOnHeldLock"
Invoke-TlcExpectViolation "IrqSpinLock [BUGGY_NO_MASK] (No IRQ masking)"                    "IrqSpinLockBuggyNoMask.cfg"             "IrqSpinLock.tla" "NoIsrSpinOnHeldLock"
Invoke-TlcExpectViolation "IrqSpinLock [BUGGY_UNCOND_ENABLE] (Nested saved_irq=FALSE bug)"  "IrqSpinLockBuggyUncondEnable.cfg"       "IrqSpinLock.tla" "NoIsrSpinOnHeldLock"
Invoke-TlcExpectViolation "IrqSpinLock [BUGGY_NOCAS_YIELD] (ESP32-C3 yield-under-lock UB)"  "IrqSpinLockBuggyNoCasYield.cfg"         "IrqSpinLock.tla" "MutualExclusion"

# --- 2. DeferredReap (3-step exit, 3-phase preemptible reap, Prio 0..4, Pure WF) ---
Invoke-TlcExpectPass      "DeferredReap [UNCONDITIONAL SAFETY] (Timeout + UART + RT=4)"     "DeferredReapSafetyUnconditional.cfg"    "DeferredReap.tla"
Invoke-TlcExpectPass      "DeferredReap [CONDITIONAL ZERO-LEAK + PURE WF LIVENESS]"         "DeferredReapCoopLiveness.cfg"           "DeferredReap.tla"
Invoke-TlcExpectViolation "DeferredReap [REAL BUG: task/mod.rs:592 UART block no wake]"     "DeferredReapBuggyUartNoWake.cfg"        "DeferredReap.tla" "EventualTermination"
Invoke-TlcExpectViolation "DeferredReap [REAL FINDING: moly-osal PRIO_REALTIME=4 starve]"   "DeferredReapBuggyRealtimeStarve.cfg"    "DeferredReap.tla" "EventualTermination"
Invoke-TlcExpectViolation "DeferredReap [REAL FINDING: IDLE prio-inversion to_free pin]"    "DeferredReapBuggyIdleReapInversion.cfg" "DeferredReap.tla" "EventualReclamation"
Invoke-TlcExpectViolation "DeferredReap [BUGGY_HARD_KILL] (Skips Rust Drop)"                "DeferredReapBuggyHardKill.cfg"          "DeferredReap.tla" "ZeroHeapLeak"
Invoke-TlcExpectViolation "DeferredReap [BUGGY_SELF_FREE] (Self stack dealloc)"             "DeferredReapBuggySelfFree.cfg"          "DeferredReap.tla" "NoUseAfterFree"
Invoke-TlcExpectViolation "DeferredReap [BUGGY_EARLY_CLEAR] (Premature NEED_REAP clear)"    "DeferredReapBuggyEarlyClear.cfg"        "DeferredReap.tla" "FlagSoundness"

# --- 3. MolyFSv2Crash (6 Slots, 2 Files, 1..=2 Extents, Ghost Hdr, Multi-Crash) ---
Invoke-TlcExpectPass      "MolyFSv2Crash [SAFE] (COW + Commit-Last + 3-Pass Mount)"         "MolyFSv2Crash.cfg"                      "MolyFSv2Crash.tla"
Invoke-TlcExpectViolation "MolyFSv2Crash [BUGGY_ERASE_OLD_FIRST] (Wipes committed file)"    "MolyFSv2BuggyEraseOldFirst.cfg"         "MolyFSv2Crash.tla" "CrashAtomicity"
Invoke-TlcExpectViolation "MolyFSv2Crash [BUGGY_HEADER_FIRST] (Mounts partial payload)"     "MolyFSv2BuggyHeaderFirst.cfg"           "MolyFSv2Crash.tla" "CrashAtomicity"

Write-Host ""
Write-Host "================================================================"
Write-Host "TLA+ BOUNDED MODEL CHECKING SUMMARY: $($script:Pass)/$($script:Pass + $script:Fail) PASSED"
Write-Host "================================================================"
if ($script:Fail -ne 0) { exit 1 } else { exit 0 }
