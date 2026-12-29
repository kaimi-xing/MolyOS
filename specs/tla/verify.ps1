# Reproducible TLA+ / TLC formal verification runner for Windows PowerShell 5.1+.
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
    Write-Host "=== [PROVE] $Label ==="
    $meta = Join-Path ([System.IO.Path]::GetTempPath()) ("tlc-meta-" + [guid]::NewGuid().ToString("N"))
    $out = & java -XX:+UseParallelGC -cp $Jar tlc2.TLC -metadir $meta -cleanup -noGenerateSpecTE -workers auto -config $Cfg $Tla 2>&1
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
        $out | Where-Object { $_ -match 'Error: Invariant|states generated|depth of the complete|Finished in' } | ForEach-Object { Write-Host "  $_" }
        Write-Host "  [PASS] $Label — TLC caught expected violation: $Expected" -ForegroundColor Green
        $script:Pass++
    } else {
        $out | Select-Object -Last 35 | ForEach-Object { Write-Host $_ }
        Write-Host "  [FAIL] $Label (expected violation '$Expected', exit=$code)" -ForegroundColor Red
        $script:Fail++
    }
}

Invoke-TlcExpectPass      "IrqSpinLock (SAFE — Safety + Liveness)"                  "IrqSpinLock.cfg"                  "IrqSpinLock.tla"
Invoke-TlcExpectViolation "IrqSpinLock (BUGGY_REORDER — ARM 2-insn IRQ bug)"        "IrqSpinLockBuggy.cfg"             "IrqSpinLock.tla"  "NoIsrSpinOnHeldLock"
Invoke-TlcExpectPass      "DeferredReap (SAFE, 3 Workers + IDLE — Safety+Liveness)" "DeferredReap.cfg"                 "DeferredReap.tla"
Invoke-TlcExpectViolation "DeferredReap (BUGGY_HARD_KILL — Skips Rust Drop)"        "DeferredReapBuggyHardKill.cfg"    "DeferredReap.tla" "ZeroHeapLeak"
Invoke-TlcExpectViolation "DeferredReap (BUGGY_SELF_FREE — Self stack dealloc)"     "DeferredReapBuggySelfFree.cfg"    "DeferredReap.tla" "NoUseAfterFree"
Invoke-TlcExpectViolation "DeferredReap (BUGGY_EARLY_CLEAR — Premature NEED_REAP)"  "DeferredReapBuggyEarlyClear.cfg"  "DeferredReap.tla" "FlagSoundness"

Write-Host ""
Write-Host "================================================================"
Write-Host "TLA+ FORMAL VERIFICATION SUMMARY: $($script:Pass)/$($script:Pass + $script:Fail) PASSED"
Write-Host "================================================================"
if ($script:Fail -ne 0) { exit 1 } else { exit 0 }
