# TLA+ Bounded Model Checking of Moly OS Core Kernel Protocols

This directory contains executable [TLA+](https://lamport.azurewebsites.net/tla/tla.html) specifications and **TLC bounded model-checking** configurations for the three frozen foundational protocols in `moly-core`:

1. **[`IrqSpinLock.tla`](IrqSpinLock.tla)** — Single-core interrupt-safe spinlock with nested locks (`L1 -> L2`), hardware ISR preemption, and explicit `CAS` vs ESP32-C3 `NO_CAS` modeling (`crates/moly-core/src/sync.rs:16-83`)
2. **[`DeferredReap.tla`](DeferredReap.tla)** — Priority-preemptive (`PRIO_IDLE=0 .. PRIO_REALTIME=4`) cooperative cancellation, 3-step `exit_current()`, and 3-phase preemptible `reap_terminated()` under **pure Weak Fairness (`WF`, zero `SF`)** (`crates/moly-core/src/task/mod.rs:29-1055`, `crates/moly-core/src/lib.rs:43-48`, `crates/moly-osal/src/lib.rs:976, 1142`)
3. **[`MolyFSv2Crash.tla`](MolyFSv2Crash.tla)** — Multi-slot (`1..=2` contiguous slots across 6 Flash slots) copy-on-write `write_extent()`, serialized across concurrent tasks by `FS_TX` (`TaskMutex` with Priority Inheritance at `fs.rs:492`), arbitrary mid-operation `PowerLoss`, continuation-slot ghost headers, and 3-pass descending-`seq` `init()` mount recovery (`crates/moly-core/src/fs.rs:108-610`)

> **Honest Scope Statement (Bounded Model Checking, Not Full Code Proof)**:  
> TLC performs **finite-state bounded model checking** over protocol-level abstractions (e.g., 2 tasks / 2 locks, 4–5 priority-scheduled tasks, 6 Flash slots / `MaxSeq = 3`). Passing checks establish that **no counterexample exists within the bounded model under the stated preconditions**, not an unbounded theorem over Rust/LLVM codegen or silicon hardware. Negative configurations confirm that invariants are non-vacuous and reproduce concrete kernel defects or contract violations; they do not prove source-to-model equivalence.

---

## Verified Summary (TLC `v1.8.0`, 17 Configurations)

### 1. `IrqSpinLock.tla` (2 Tasks + 2 Nested Locks `L1 -> L2` + Hardware ISR)

| # | Config | Mode / Arch | Generated | Distinct | Depth | Outcome | Checked Properties / Reproduced Defect |
| :-: | :--- | :--- | ---: | ---: | :-: | :---: | :--- |
| 1 | `IrqSpinLock.cfg` | `SAFE` / `CAS` | 401 | 240 | 27 | **PASS** | `MutualExclusion`, `NoIsrSpinOnHeldLock`, `IrqMaskedWhileHoldingLock`, `NoDeadlock`, `TaskEventuallyExitsLock`, `IsrEventuallyServiced` (pure `WF`) |
| 2 | `IrqSpinLockNoCas.cfg` | `SAFE` / `NO_CAS` | 401 | 240 | 27 | **PASS** | Same safety + pure-`WF` liveness for ESP32-C3 (`rv32imc`) unconditional `store(true)` branch under no-yield-while-locked contract |
| 3 | `IrqSpinLockBuggyReorder.cfg` | `BUGGY_REORDER` / `CAS` | 43 | 35 | 6 | **CAUGHT** | ARM Cortex-M3 2-insn bug (`irq_restore` before `unlock`) → `NoIsrSpinOnHeldLock` |
| 4 | `IrqSpinLockBuggyNoMask.cfg` | `BUGGY_NO_MASK` / `CAS` | 38 | 34 | 5 | **CAUGHT** | Skipping IRQ mask before lock → `NoIsrSpinOnHeldLock` |
| 5 | `IrqSpinLockBuggyUncondEnable.cfg` | `BUGGY_UNCOND_ENABLE` / `CAS` | 82 | 59 | 9 | **CAUGHT** | Nested `L2` drop ignoring `saved_irq = FALSE` → unmasks IRQs while `L1` is held → `NoIsrSpinOnHeldLock` |
| 6 | `IrqSpinLockBuggyNoCasYield.cfg` | `BUGGY_YIELD_WHILE_LOCKED` / `NO_CAS` | 46 | 37 | 6 | **CAUGHT** | Illegal `ecall` yield while holding `L1` on `NO_CAS` → Task 2 overwrites `locked=TRUE` → `MutualExclusion` (`&mut T` aliasing UB) |

### 2. `DeferredReap.tla` (3-Step Exit + 3-Phase Concurrent Reap + Priorities `0..4`, Zero `SF`)

| # | Config | Configuration Highlights | Generated | Distinct | Depth | Outcome | Checked Properties / Reproduced Defect |
| :-: | :--- | :--- | ---: | ---: | :-: | :---: | :--- |
| 7 | `DeferredReapSafetyUnconditional.cfg` | `SAFE` + 50 ms force-kill + `BlockedUartRx` + `PRIO_REALTIME=4` + 2 concurrent 3-phase reapers (`IDLE`, `SHELL`) | **140,603** | **44,259** | 28 | **PASS** | **Unconditional safety**: `NoUseAfterFree`, `SingleRunningTask`, `NoDoubleFree`, `FlagSoundness`, `StackConsistency` |
| 8 | `DeferredReapCoopLiveness.cfg` | `SAFE` under explicit preconditions (`WAKE_UART_ON_KILL`, no `RT=4` starvation, `BOOST_IDLE_REAP`, `SHELL` reap-before-sleep, bounded cancel poll, **pure `WF` only**) | **13,057** | **5,385** | 26 | **PASS** | All safety invariants + `ZeroHeapLeak` + `EventualTermination` + `EventualDetachment` + `EventualReclamation` (6 temporal branches, 32,310 product states) |
| 9 | `DeferredReapBuggyUartNoWake.cfg` | Single-variable control: `v1.5.1` bug (fixed at `task/mod.rs:802`; `WAKE_UART_ON_KILL = FALSE`, timeout disabled, `BOOST_IDLE_REAP = TRUE`) | 493 | 233 | 21 | **CAUGHT** | **Reproduced v1.5.1 kernel bug**: Worker genuinely enters `BlockedUartRx`, receives `kill()`, never wakes → `EventualTermination` violated |
| 10 | `DeferredReapBuggyRealtimeStarve.cfg` | `moly-osal:976, 1142` (`ALLOW_REALTIME = TRUE`) | 1,917 | 641 | 23 | **CAUGHT** | **Real starvation boundary**: busy `PRIO_REALTIME=4` task starves `PRIO_HIGH=3` cancelled worker → `EventualTermination` violated |
| 11 | `DeferredReapBuggyIdleReapInversion.cfg` | `v1.5.1` finding (fixed at `task/mod.rs:874-936`; `BOOST_IDLE_REAP = FALSE`) | 13,492 | 5,547 | 26 | **CAUGHT** | **Reproduced v1.5.1 priority-inversion finding**: `IDLE` (`prio 0`) detaches stack into local `to_free` and is preempted by `SHELL` (`prio 3`) before `dealloc` → `EventualReclamation` violated |
| 12 | `DeferredReapBuggyHardKill.cfg` | `MODE = "BUGGY_HARD_KILL"` | 186 | 116 | 7 | **CAUGHT** | Direct termination skipping `Drop` → `ZeroHeapLeak` |
| 13 | `DeferredReapBuggySelfFree.cfg` | `MODE = "BUGGY_SELF_FREE"` | 55 | 39 | 5 | **CAUGHT** | Self-freeing stack prior to `ExitYieldAway` → `NoUseAfterFree` |
| 14 | `DeferredReapBuggyEarlyClear.cfg` | `MODE = "BUGGY_EARLY_CLEAR_FLAG"` | 3,118 | 1,398 | 12 | **CAUGHT** | Clearing `NEED_REAP` without checking `any_left` → `FlagSoundness` |

### 3. `MolyFSv2Crash.tla` (6 Flash Slots, 2 Files, `1..=2` Contiguous Extents, Multi-Crash Recovery)

| # | Config | Mode | Generated | Distinct | Depth | Outcome | Checked Properties / Reproduced Defect |
| :-: | :--- | :--- | ---: | ---: | :-: | :---: | :--- |
| 15 | `MolyFSv2Crash.cfg` | `SAFE` (`MaxSeq = 3`) | **5,081** | **2,503** | 24 | **PASS** | `CrashAtomicity`, `NoLiveOverlap`, `NoGhostHeader` across arbitrary mid-write `PowerLoss` + 3-pass `init()` recovery + repeated crash cycles |
| 16 | `MolyFSv2BuggyEraseOldFirst.cfg` | `BUGGY_ERASE_OLD_FIRST` | 238 | 114 | 9 | **CAUGHT** | Erasing old extent before writing new extent → power loss destroys committed file (`CrashAtomicity`) |
| 17 | `MolyFSv2BuggyHeaderFirst.cfg` | `BUGGY_HEADER_FIRST` | 78 | 44 | 6 | **CAUGHT** | Writing header before payload (without CRC32 guard) → power loss mounts partial/erased payload (`CrashAtomicity`) |

---

## Real Kernel Boundaries & Findings Surfaced by Modeling

Rather than hiding edge cases behind overly strong fairness axioms, bounded model checking explicitly exposed and documented five concrete implementation boundaries in `v1.5.1`:

1. **`BlockedUartRx` missing from `kill()` wakeup (`v1.5.1` bug → FIXED in `v1.6.0` at `crates/moly-core/src/task/mod.rs:802`)**: In `v1.5.1`, `kill()` woke `Sleeping`, `BlockedIpc`, and `Paused`, but omitted `BlockedUartRx`. Reproduced as a pure single-variable counterexample in `DeferredReapBuggyUartNoWake.cfg` (`WorkerBlockUart(2)` → `RequestKill(2)` → stuck in `BlockedUartRx`, violating `EventualTermination`). Fixed in `v1.6.0` by adding `TaskState::BlockedUartRx` to the `kill()` wakeup match.
2. **`PRIO_REALTIME = 4` starvation of `PRIO_HIGH = 3` cancellation (`crates/moly-osal/src/lib.rs:976, 1142`)**: Cooperative zero-leak termination assumes real-time radio driver tasks yield/block rather than spinning continuously. Reproduced in `DeferredReapBuggyRealtimeStarve.cfg`.
3. **3-phase `reap_terminated()` priority inversion on `IDLE` (`v1.5.1` finding → FIXED in `v1.6.0` at `crates/moly-core/src/task/mod.rs:874-936`)**: In `v1.5.1`, if `IDLE` (`PRIO_IDLE = 0`) detached terminated stacks into a heap `Vec` and dropped `SCHED_LOCK`, a waking higher-priority task (`PRIO_HIGH = 3`) could preempt `IDLE` before `dealloc()` ran, pinning those stacks until higher-priority tasks went idle. Reproduced in `DeferredReapBuggyIdleReapInversion.cfg`. Fixed in `v1.6.0` with a zero-allocation stack array `[Option<(*mut u8, Layout)>; MAX_TASKS]` and temporary priority inheritance (`PRIO_IDLE -> PRIO_HIGH` while draining `to_free`, matching `BOOST_IDLE_REAP = TRUE`).
4. **Reaper-invocation precondition for `EventualReclamation` (`DeferredReapCoopLiveness.cfg`, `ShellBlock` `~need_reap` guard)**: In `DeferredReapCoopLiveness.cfg`, the `~need_reap` guard on `ShellBlock` explicitly models the precondition that when `NEED_REAP = TRUE`, `SHELL` invokes `reap_terminated()` before going back to sleep (matching `kill()`'s post-termination reap at `task/mod.rs:861` or periodic shell maintenance). For a worker that exits *naturally* without a `kill()` call while another busy worker prevents `IDLE` from running, stack reclamation waits until either `IDLE` runs or the next `spawn` / `kill` / `ps` invocation (the same idle-reaper precondition documented by FreeRTOS `vTaskDelete`).
5. **ESP32-C3 (`rv32imc`) `NO_CAS` no-yield-under-lock contract (`crates/moly-core/src/sync.rs:48-53`)**: Mutual exclusion on targets without 8-bit CAS relies on never synchronously yielding (`ecall`) or re-entering the same lock while holding an `IrqSpinLockGuard`. Reproduced in `IrqSpinLockBuggyNoCasYield.cfg`.
6. **`MolyFS v2` multi-writer serialization, disk-full fallback & adversarial pre-commit continuation payload (`crates/moly-core/src/fs.rs:492, 550-564`)**:
   - In `v1.6.3`, all Flash-touching `MolyFS v2` operations (`read`/`write`/`append`/`rename`/`delete`/`format`) are serialized under the true-blocking `FS_TX` `TaskMutex` (`fs.rs:492`, Priority Inheritance, IRQs unmasked), enforcing the single-writer precondition of `MolyFSv2Crash.tla` across concurrent preemptible tasks.
   - Crash atomicity applies strictly to the disjoint copy-on-write path (`find_free_run` returns `Some`). When the partition has zero free runs, `fs.rs:550` intentionally falls back to in-place overwrite, which is not crash-atomic.
   - `NoGhostHeader` assumes benign payload bytes do not adversarially forge a self-consistent CRC32-valid `MFS2` file image at byte offset 16 KiB with power dropped *before* `CommitHeaderStep` (post-commit lower-`seq` ghosts are rejected by Pass 2 descending-`seq` overlap filtering).

---

## One-Command Reproduction

Requires **Java 11+** (OpenJDK). The runner runs TLC deterministically with `-workers 1` (eliminating multi-threaded BFS depth jitter), automatically downloads and caches `tla2tools.jar` (`v1.8.0`) in `~/.cache/tla` outside the repository, and places TLC scratch state in OS temporary directories (zero leftover files).

### Linux / macOS / Git Bash
```bash
bash specs/tla/verify.sh
```

### Windows PowerShell
```powershell
powershell -ExecutionPolicy Bypass -File specs\tla\verify.ps1
```
