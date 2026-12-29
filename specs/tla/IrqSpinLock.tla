---------------------------- MODULE IrqSpinLock ----------------------------
(***************************************************************************)
(* Bounded TLA+ model of Moly OS's single-core interrupt-safe spinlock     *)
(* (`IrqSpinLock<T>`), covering:                                           *)
(*   - 2 preemptible tasks (`Tasks = {1, 2}`) on a single-core MCU         *)
(*   - 2 locks (`Locks = {1, 2}`) with nested acquisition (`L1 -> L2`)     *)
(*     so `saved_irq` genuinely exercises both `TRUE` (outer) and `FALSE`  *)
(*     (nested inner) across reachable states                              *)
(*   - Hardware ISR preempting on any lock (`L1` or `L2`) with proper      *)
(*     hardware `isr_saved_irq` save/restore on `IsrPreempt`/`IsrReturn`   *)
(*   - Explicit `ARCH` split: `"CAS"` (ARM Cortex-M / RV64, sync.rs:41-47) *)
(*     vs `"NO_CAS"` (ESP32-C3 rv32imc unconditional store, sync.rs:48-53) *)
(*                                                                         *)
(* Exact Rust source anchors (verified against current tree):              *)
(*   - crates/moly-core/src/sync.rs:16-28  (IrqSpinLock & Guard structs)   *)
(*   - crates/moly-core/src/sync.rs:38-58  (lock(): irq_save_disable,      *)
(*                                          CAS vs NO_CAS store(true))     *)
(*   - crates/moly-core/src/sync.rs:77-83  (Drop::drop(): store(false)     *)
(*                                          BEFORE hal::irq_restore)       *)
(*   - crates/moly-arch-*/src/lib.rs       (compiler_fence(SeqCst) around  *)
(*                                          IRQ mask instructions)         *)
(*                                                                         *)
(* Preconditions (explicit contract for NO_CAS & single-core locking):     *)
(*   - Tasks never invoke synchronous yield (`ecall`) while holding a lock *)
(*   - Tasks do not re-enter the exact same lock (`L1 -> L1`)              *)
(*   - Compiler/CPU do not reorder unlock across irq_restore               *)
(***************************************************************************)

EXTENDS Naturals, FiniteSets

CONSTANTS
    Tasks,  \* e.g. {1, 2}
    Locks,  \* {1, 2} (lock ordering 1 -> 2 for nested critical sections)
    ARCH,   \* "CAS" (ARM/RV64) | "NO_CAS" (ESP32-C3 rv32imc)
    MODE    \* "SAFE" | "BUGGY_REORDER" | "BUGGY_NO_MASK"
            \* | "BUGGY_UNCONDITIONAL_ENABLE" | "BUGGY_YIELD_WHILE_LOCKED"

ASSUME
    /\ Locks = {1, 2}
    /\ ARCH \in {"CAS", "NO_CAS"}
    /\ MODE \in {
         "SAFE",
         "BUGGY_REORDER",
         "BUGGY_NO_MASK",
         "BUGGY_UNCONDITIONAL_ENABLE",
         "BUGGY_YIELD_WHILE_LOCKED"
       }

ISR == 0
Actors == Tasks \cup {ISR}

VARIABLES
    cur_task,       \* Currently scheduled task ID on single-core CPU
    irq_enabled,    \* CPU global interrupt enable bit (RISC-V MIE / ARM PRIMASK=0)
    locked,         \* [Locks -> BOOLEAN] IrqSpinLock.locked (AtomicBool)
    cs_holders,     \* [Locks -> SUBSET Actors] ghost set tracking actual CS occupancy
    pc,             \* [Tasks -> TaskPCs] per-task program counter
    saved1,         \* [Tasks -> BOOLEAN] outer L1 guard saved_irq (reaches TRUE)
    saved2,         \* [Tasks -> BOOLEAN] nested L2 guard saved_irq (reaches FALSE!)
    isr_pending,    \* Hardware IRQ controller pending latch
    isr_active,     \* TRUE while CPU is inside hardware ISR (tasks frozen)
    isr_saved_irq,  \* Hardware saved interrupt-enable state (mstatus.MPIE / xPSR)
    isr_lock,       \* Which lock the active ISR acquires (1 or 2)
    isr_pc          \* ISR program counter

vars == <<cur_task, irq_enabled, locked, cs_holders, pc, saved1, saved2,
          isr_pending, isr_active, isr_saved_irq, isr_lock, isr_pc>>

TaskPCs == {
    "Idle",
    "L1_Saved", "L1_CS",
    "L2_Saved", "L2_CS", "L2_RelOne", "L1_PostL2",
    "L1_RelOne"
}
IsrPCs == {"Inactive", "Spinning", "InCS", "Unlocked"}

TypeOK ==
    /\ cur_task      \in Tasks
    /\ irq_enabled   \in BOOLEAN
    /\ locked        \in [Locks -> BOOLEAN]
    /\ cs_holders    \in [Locks -> SUBSET Actors]
    /\ pc            \in [Tasks -> TaskPCs]
    /\ saved1        \in [Tasks -> BOOLEAN]
    /\ saved2        \in [Tasks -> BOOLEAN]
    /\ isr_pending   \in BOOLEAN
    /\ isr_active    \in BOOLEAN
    /\ isr_saved_irq \in BOOLEAN
    /\ isr_lock      \in Locks
    /\ isr_pc        \in IsrPCs

Init ==
    /\ cur_task      = CHOOSE t \in Tasks : TRUE
    /\ irq_enabled   = TRUE
    /\ locked        = [L \in Locks |-> FALSE]
    /\ cs_holders    = [L \in Locks |-> {}]
    /\ pc            = [t \in Tasks |-> "Idle"]
    /\ saved1        = [t \in Tasks |-> TRUE]
    /\ saved2        = [t \in Tasks |-> TRUE]
    /\ isr_pending   = FALSE
    /\ isr_active    = FALSE
    /\ isr_saved_irq = TRUE
    /\ isr_lock      = 1
    /\ isr_pc        = "Inactive"

(* Hardware immediately delivers a pending IRQ whenever unmasked, before   *)
(* the current task can execute its next instruction.                      *)
TaskCanStep(t) ==
    /\ t = cur_task
    /\ ~isr_active
    /\ ~(isr_pending /\ irq_enabled)

-----------------------------------------------------------------------------
(* Outer Lock 1 Acquisition & Release [crates/moly-core/src/sync.rs:38-83] *)
-----------------------------------------------------------------------------

(* L1 Step 1: hal::irq_save_disable() [sync.rs:39]                         *)
TaskSaveIrqL1(t) ==
    /\ TaskCanStep(t)
    /\ pc[t] = "Idle"
    /\ saved1' = [saved1 EXCEPT ![t] = irq_enabled]
    /\ irq_enabled' = IF MODE = "BUGGY_NO_MASK" THEN irq_enabled ELSE FALSE
    /\ pc' = [pc EXCEPT ![t] = "L1_Saved"]
    /\ UNCHANGED <<cur_task, locked, cs_holders, saved2,
                   isr_pending, isr_active, isr_saved_irq, isr_lock, isr_pc>>

(* L1 Step 2: acquire lock 1 [CAS: sync.rs:41-47 | NO_CAS: sync.rs:48-53]  *)
TaskAcquireL1(t) ==
    /\ TaskCanStep(t)
    /\ pc[t] = "L1_Saved"
    /\ (ARCH = "CAS" => ~locked[1])
    /\ locked'     = [locked     EXCEPT ![1] = TRUE]
    /\ cs_holders' = [cs_holders EXCEPT ![1] = @ \cup {t}]
    /\ pc'         = [pc         EXCEPT ![t] = "L1_CS"]
    /\ UNCHANGED <<cur_task, irq_enabled, saved1, saved2,
                   isr_pending, isr_active, isr_saved_irq, isr_lock, isr_pc>>

-----------------------------------------------------------------------------
(* Nested Inner Lock 2 Acquisition & Release (exercises saved_irq = FALSE) *)
-----------------------------------------------------------------------------

(* L2 Step 1 (nested inside L1): hal::irq_save_disable() [sync.rs:39]      *)
(* Because L1 already masked IRQs, saved2[t] captures FALSE!               *)
TaskSaveIrqL2(t) ==
    /\ TaskCanStep(t)
    /\ pc[t] = "L1_CS"
    /\ saved2' = [saved2 EXCEPT ![t] = irq_enabled]
    /\ irq_enabled' = IF MODE = "BUGGY_NO_MASK" THEN irq_enabled ELSE FALSE
    /\ pc' = [pc EXCEPT ![t] = "L2_Saved"]
    /\ UNCHANGED <<cur_task, locked, cs_holders, saved1,
                   isr_pending, isr_active, isr_saved_irq, isr_lock, isr_pc>>

(* L2 Step 2: acquire lock 2 [sync.rs:41-53]                               *)
TaskAcquireL2(t) ==
    /\ TaskCanStep(t)
    /\ pc[t] = "L2_Saved"
    /\ (ARCH = "CAS" => ~locked[2])
    /\ locked'     = [locked     EXCEPT ![2] = TRUE]
    /\ cs_holders' = [cs_holders EXCEPT ![2] = @ \cup {t}]
    /\ pc'         = [pc         EXCEPT ![t] = "L2_CS"]
    /\ UNCHANGED <<cur_task, irq_enabled, saved1, saved2,
                   isr_pending, isr_active, isr_saved_irq, isr_lock, isr_pc>>

(* L2 Drop Step 1: unlock L2 FIRST (or restore first in BUGGY_REORDER)     *)
TaskDropL2Step1(t) ==
    /\ TaskCanStep(t)
    /\ pc[t] = "L2_CS"
    /\ IF MODE = "BUGGY_REORDER"
       THEN /\ irq_enabled' = saved2[t]
            /\ UNCHANGED <<locked, cs_holders>>
       ELSE /\ locked'     = [locked     EXCEPT ![2] = FALSE]
            /\ cs_holders' = [cs_holders EXCEPT ![2] = @ \ {t}]
            /\ UNCHANGED irq_enabled
    /\ pc' = [pc EXCEPT ![t] = "L2_RelOne"]
    /\ UNCHANGED <<cur_task, saved1, saved2,
                   isr_pending, isr_active, isr_saved_irq, isr_lock, isr_pc>>

(* L2 Drop Step 2: restore saved2[t] (MUST stay FALSE while L1 is held!)   *)
TaskDropL2Step2(t) ==
    /\ TaskCanStep(t)
    /\ pc[t] = "L2_RelOne"
    /\ IF MODE = "BUGGY_REORDER"
       THEN /\ locked'     = [locked     EXCEPT ![2] = FALSE]
            /\ cs_holders' = [cs_holders EXCEPT ![2] = @ \ {t}]
            /\ UNCHANGED irq_enabled
       ELSE IF MODE = "BUGGY_UNCONDITIONAL_ENABLE"
       THEN \* Bug: ignores saved2[t] = FALSE and blindly enables IRQs!
            /\ irq_enabled' = TRUE
            /\ UNCHANGED <<locked, cs_holders>>
       ELSE \* Safe: restores saved2[t] (FALSE), keeping L1 protected!
            /\ irq_enabled' = saved2[t]
            /\ UNCHANGED <<locked, cs_holders>>
    /\ pc' = [pc EXCEPT ![t] = "L1_PostL2"]
    /\ UNCHANGED <<cur_task, saved1, saved2,
                   isr_pending, isr_active, isr_saved_irq, isr_lock, isr_pc>>

-----------------------------------------------------------------------------
(* Outer Lock 1 Drop [crates/moly-core/src/sync.rs:77-83]                  *)
-----------------------------------------------------------------------------

TaskDropL1Step1(t) ==
    /\ TaskCanStep(t)
    /\ pc[t] \in {"L1_CS", "L1_PostL2"}
    /\ IF MODE = "BUGGY_REORDER"
       THEN \* Reproduces real ARM Cortex-M3 2-insn bug: restore BEFORE unlock
            /\ irq_enabled' = saved1[t]
            /\ UNCHANGED <<locked, cs_holders>>
       ELSE \* Safe [sync.rs:80]: locked.store(false, Release) FIRST
            /\ locked'     = [locked     EXCEPT ![1] = FALSE]
            /\ cs_holders' = [cs_holders EXCEPT ![1] = @ \ {t}]
            /\ UNCHANGED irq_enabled
    /\ pc' = [pc EXCEPT ![t] = "L1_RelOne"]
    /\ UNCHANGED <<cur_task, saved1, saved2,
                   isr_pending, isr_active, isr_saved_irq, isr_lock, isr_pc>>

TaskDropL1Step2(t) ==
    /\ TaskCanStep(t)
    /\ pc[t] = "L1_RelOne"
    /\ IF MODE = "BUGGY_REORDER"
       THEN /\ locked'     = [locked     EXCEPT ![1] = FALSE]
            /\ cs_holders' = [cs_holders EXCEPT ![1] = @ \ {t}]
            /\ UNCHANGED irq_enabled
       ELSE IF MODE = "BUGGY_UNCONDITIONAL_ENABLE"
       THEN /\ irq_enabled' = TRUE
            /\ UNCHANGED <<locked, cs_holders>>
       ELSE \* Safe [sync.rs:81]: hal::irq_restore(self.saved_irq) LAST
            /\ irq_enabled' = saved1[t]
            /\ UNCHANGED <<locked, cs_holders>>
    /\ pc' = [pc EXCEPT ![t] = "Idle"]
    /\ UNCHANGED <<cur_task, saved1, saved2,
                   isr_pending, isr_active, isr_saved_irq, isr_lock, isr_pc>>

-----------------------------------------------------------------------------
(* Preemptive Task Switching (and illegal yield-while-locked test mode)    *)
-----------------------------------------------------------------------------

(* Normal timer-driven preemptive switch: only when IRQs are enabled       *)
SwitchTask(next) ==
    /\ next \in Tasks
    /\ next /= cur_task
    /\ ~isr_active
    /\ ~(isr_pending /\ irq_enabled)
    /\ irq_enabled = TRUE
    /\ cur_task' = next
    /\ UNCHANGED <<irq_enabled, locked, cs_holders, pc, saved1, saved2,
                   isr_pending, isr_active, isr_saved_irq, isr_lock, isr_pc>>

(* Negative contract test: task illegally executes `ecall` yield while     *)
(* holding Lock 1; scheduler restores next task's unmasked context!        *)
BuggyYieldWhileLocked(next) ==
    /\ MODE = "BUGGY_YIELD_WHILE_LOCKED"
    /\ next \in Tasks
    /\ next /= cur_task
    /\ ~isr_active
    /\ pc[cur_task] = "L1_CS"
    /\ cur_task' = next
    /\ irq_enabled' = TRUE   \* Next task's saved trap frame has MIE=1
    /\ UNCHANGED <<locked, cs_holders, pc, saved1, saved2,
                   isr_pending, isr_active, isr_saved_irq, isr_lock, isr_pc>>

-----------------------------------------------------------------------------
(* Hardware Interrupt (ISR) Actions                                        *)
-----------------------------------------------------------------------------

IrqArrive ==
    /\ ~isr_active
    /\ ~isr_pending
    /\ isr_pending' = TRUE
    /\ UNCHANGED <<cur_task, irq_enabled, locked, cs_holders, pc, saved1, saved2,
                   isr_active, isr_saved_irq, isr_lock, isr_pc>>

(* Hardware vectors into ISR, saving current irq_enabled to isr_saved_irq  *)
IsrPreempt(L) ==
    /\ L \in Locks
    /\ isr_pending
    /\ irq_enabled
    /\ ~isr_active
    /\ isr_pending'   = FALSE
    /\ isr_active'    = TRUE
    /\ isr_saved_irq' = irq_enabled
    /\ irq_enabled'   = FALSE
    /\ isr_lock'      = L
    /\ isr_pc'        = "Spinning"
    /\ UNCHANGED <<cur_task, locked, cs_holders, pc, saved1, saved2>>

(* ISR acquires `isr_lock` (CAS spins if locked; NO_CAS stores directly)   *)
IsrAcquireLock ==
    /\ isr_active
    /\ isr_pc = "Spinning"
    /\ (ARCH = "CAS" => ~locked[isr_lock])
    /\ locked'     = [locked     EXCEPT ![isr_lock] = TRUE]
    /\ cs_holders' = [cs_holders EXCEPT ![isr_lock] = @ \cup {ISR}]
    /\ isr_pc'     = "InCS"
    /\ UNCHANGED <<cur_task, irq_enabled, pc, saved1, saved2,
                   isr_pending, isr_active, isr_saved_irq, isr_lock>>

IsrReleaseLock ==
    /\ isr_active
    /\ isr_pc = "InCS"
    /\ locked'     = [locked     EXCEPT ![isr_lock] = FALSE]
    /\ cs_holders' = [cs_holders EXCEPT ![isr_lock] = @ \ {ISR}]
    /\ isr_pc'     = "Unlocked"
    /\ UNCHANGED <<cur_task, irq_enabled, pc, saved1, saved2,
                   isr_pending, isr_active, isr_saved_irq, isr_lock>>

(* Hardware exception return restores saved interrupt enable state         *)
IsrReturn ==
    /\ isr_active
    /\ isr_pc = "Unlocked"
    /\ isr_active'  = FALSE
    /\ irq_enabled' = isr_saved_irq
    /\ isr_pc'      = "Inactive"
    /\ UNCHANGED <<cur_task, locked, cs_holders, pc, saved1, saved2,
                   isr_pending, isr_saved_irq, isr_lock>>

-----------------------------------------------------------------------------
(* Specification & Weak Fairness (WF only — no SF!)                        *)
-----------------------------------------------------------------------------

Next ==
    \/ \E t \in Tasks :
         \/ TaskSaveIrqL1(t)
         \/ TaskAcquireL1(t)
         \/ TaskSaveIrqL2(t)
         \/ TaskAcquireL2(t)
         \/ TaskDropL2Step1(t)
         \/ TaskDropL2Step2(t)
         \/ TaskDropL1Step1(t)
         \/ TaskDropL1Step2(t)
    \/ \E next \in Tasks : SwitchTask(next)
    \/ \E next \in Tasks : BuggyYieldWhileLocked(next)
    \/ IrqArrive
    \/ \E L \in Locks : IsrPreempt(L)
    \/ IsrAcquireLock
    \/ IsrReleaseLock
    \/ IsrReturn

(* Weak fairness on executing instructions once inside a lock or ISR       *)
Fairness ==
    /\ \A t \in Tasks :
         /\ WF_vars(TaskAcquireL1(t))
         /\ WF_vars(TaskAcquireL2(t))
         /\ WF_vars(TaskDropL2Step1(t))
         /\ WF_vars(TaskDropL2Step2(t))
         /\ WF_vars(TaskDropL1Step1(t))
         /\ WF_vars(TaskDropL1Step2(t))
    /\ WF_vars(\E L \in Locks : IsrPreempt(L))
    /\ WF_vars(IsrAcquireLock)
    /\ WF_vars(IsrReleaseLock)
    /\ WF_vars(IsrReturn)

Spec == Init /\ [][Next]_vars /\ Fairness

-----------------------------------------------------------------------------
(* Safety Invariants                                                       *)
-----------------------------------------------------------------------------

(* 1. Strict mutual exclusion on EVERY lock (catches NO_CAS aliasing UB!)  *)
MutualExclusion ==
    \A L \in Locks : Cardinality(cs_holders[L]) <= 1

(* 2. No single-core ISR deadlock: ISR never spins on an already-held lock *)
NoIsrSpinOnHeldLock ==
    ~(isr_active /\ isr_pc = "Spinning" /\ locked[isr_lock])

(* 3. Interrupts stay masked across BOTH outer L1 and nested L2 spans      *)
IrqMaskedWhileHoldingLock ==
    (\E t \in Tasks : pc[t] \in {"L1_CS", "L2_Saved", "L2_CS", "L2_RelOne", "L1_PostL2"})
      => (~irq_enabled)

-----------------------------------------------------------------------------
(* Liveness Properties (under WF only)                                     *)
-----------------------------------------------------------------------------

(* Every task that starts locking L1 eventually exits cleanly back to Idle *)
TaskEventuallyExitsLock ==
    \A t \in Tasks : []((pc[t] = "L1_Saved") => <>(pc[t] = "Idle"))

(* Every pending hardware interrupt is eventually serviced to completion   *)
IsrEventuallyServiced ==
    [](isr_pending => <>(isr_pc = "Unlocked"))

=============================================================================
