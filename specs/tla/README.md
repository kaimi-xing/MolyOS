# Formal TLA+ Verification of Moly OS Core Kernel Protocols

This directory contains executable [TLA+](https://lamport.azurewebsites.net/tla/tla.html) specifications and exhaustive TLC model-checking configurations for the two frozen foundational concurrency protocols in `moly-core`:

1. **[`IrqSpinLock.tla`](IrqSpinLock.tla)** — Single-core interrupt-safe spinlock (`crates/moly-core/src/sync.rs:11-76`)
2. **[`DeferredReap.tla`](DeferredReap.tla)** — Cooperative `Drop`-safe cancellation & deferred stack reclamation (`crates/moly-core/src/task/mod.rs:324-770`, `crates/moly-core/src/lib.rs:43-48`)

Each model includes both **positive exhaustive verification** (Safety invariants + Temporal Liveness properties) and **negative counterexample checks** (intentionally injecting real-world kernel bugs to verify that TLC automatically discovers the exact shortest failure trace).

---

## Verified Summary (TLC `v1.8.0`)

| # | Model & Configuration | Mode | States Generated | Distinct States | Search Depth | Result | Verified Property / Caught Bug |
| :-: | :--- | :--- | ---: | ---: | :-: | :---: | :--- |
| 1 | `IrqSpinLock.tla` (`IrqSpinLock.cfg`) | `SAFE` | 25 | 18 | 10 | **PASS** | `MutualExclusion`, `NoIsrSpinOnHeldLock`, `IrqMaskedWhileTaskHoldsLock`, `NoDeadlock`, `TaskEventuallyFinishes`, `IsrEventuallyServiced` |
| 2 | `IrqSpinLock.tla` (`IrqSpinLockBuggy.cfg`) | `BUGGY_REORDER` | 21 | 16 | 7 | **CAUGHT** | Reproduces the real ARM Cortex-M3 2-instruction release-order bug (`irq_restore` before `unlock`) as a 7-state deadlock trace (`NoIsrSpinOnHeldLock`) |
| 3 | `DeferredReap.tla` (`DeferredReap.cfg`, 3 Workers + `IDLE`) | `SAFE` | 12,301 | 2,200 | 14 | **PASS** | `NoUseAfterFree`, `SingleRunningTask`, `NoDoubleFree`, `ZeroHeapLeak`, `FlagSoundness`, `StackConsistency`, `EventualTermination`, `EventualReclamation` (6 temporal branches, 13,200 product states) |
| 4 | `DeferredReap.tla` (`DeferredReapBuggyHardKill.cfg`) | `BUGGY_HARD_KILL` | 142 | 66 | 6 | **CAUGHT** | Naive direct termination skips Rust `Drop` destructors → 6-state `ZeroHeapLeak` counterexample |
| 5 | `DeferredReap.tla` (`DeferredReapBuggySelfFree.cfg`) | `BUGGY_SELF_FREE` | 18 | 15 | 4 | **CAUGHT** | Self-freeing stack prior to context yield → 4-state `NoUseAfterFree` counterexample |
| 6 | `DeferredReap.tla` (`DeferredReapBuggyEarlyClear.cfg`) | `BUGGY_EARLY_CLEAR_FLAG` | 232 | 105 | 7 | **CAUGHT** | Clearing `NEED_REAP` without checking `any_left` under lock → 7-state `FlagSoundness` violation (orphaned zombie stack) |

---

## Explicit Model Scope & Assumptions

TLA+ exhaustively verifies **protocol-level concurrency and memory-ownership logic**, not hardware silicon or LLVM codegen. To keep the verification honest and auditable, all modeling assumptions are stated explicitly:

- **`IrqSpinLock.tla`**:
  - Models a single-core MCU where an active hardware ISR preempts and freezes the interrupted task until exception return (`mret` / `EXC_RETURN`).
  - Assumes compiler/hardware memory ordering is preserved around IRQ mask boundaries (`compiler_fence(SeqCst)` in `crates/moly-arch-*/src/lib.rs`).
- **`DeferredReap.tla`**:
  - Models `N = 3` concurrent cooperative worker tasks plus the protected kernel `IDLE` task (`0`) on a single-core preemptive scheduler (`4` concurrent tasks total).
  - Assumes cooperative tasks (such as Wasm32 `.mapp` apps polling `is_current_cancelled()` every 256 branch/call steps in `crates/moly-core/src/mapp/vm.rs:23`) observe cancellation in bounded time and unwind Rust `Drop` destructors before invoking `exit_current()`.
  - Models `kill()`'s priority boost (`PRIO_HIGH`, `crates/moly-core/src/task/mod.rs:593`) and `idle_task_entry` / `spawn` / `kill` / `ps` reclamation via Strong Fairness (`SF`) on cancelled dispatch, cooperative exit, and `ReapOne`.

---

## One-Command Reproduction

Requires **Java 11+** (OpenJDK). The runner automatically caches `tla2tools.jar` (`v1.8.0`) in `~/.cache/tla` outside the repository.

### Linux / macOS / Git Bash
```bash
bash specs/tla/verify.sh
```

### Windows PowerShell
```powershell
powershell -ExecutionPolicy Bypass -File specs\tla\verify.ps1
```
