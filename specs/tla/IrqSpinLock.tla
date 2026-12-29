---------------------------- MODULE IrqSpinLock ----------------------------
(***************************************************************************)
(* Formal TLA+ specification of Moly OS's single-core interrupt-safe       *)
(* spinlock (`IrqSpinLock<T>`).                                            *)
(*                                                                         *)
(* Source anchor:                                                          *)
(*   - crates/moly-core/src/sync.rs:11-76  (IrqSpinLock / Guard Drop)      *)
(*   - crates/moly-arch-*/src/lib.rs       (irq_save_disable/irq_restore   *)
(*                                          with compiler_fence(SeqCst))   *)
(*                                                                         *)
(* Protocol model:                                                         *)
(*   A single-core MCU executes one preemptible Task and one hardware ISR  *)
(*   sharing a critical resource guarded by `locked`. While the ISR is     *)
(*   active, the preempted Task is completely frozen (cannot step).        *)
(*   Hardware immediately delivers a pending IRQ whenever `irq_enabled`    *)
(*   is TRUE, preempting before the Task can execute its next instruction. *)
(*                                                                         *)
(* Verification modes (set via CONSTANT MODE in .cfg):                     *)
(*   - "SAFE"          : Moly OS order: disable_irq -> lock -> CS          *)
(*                       -> unlock -> restore_irq                          *)
(*   - "BUGGY_REORDER" : Reproduces the real ARM Cortex-M3 2-instruction   *)
(*                       bug: restore_irq BEFORE unlock -> deadlock!       *)
(*   - "BUGGY_NO_MASK" : Naive spinlock without masking IRQs -> deadlock!  *)
(***************************************************************************)

EXTENDS Naturals

CONSTANT MODE

ASSUME MODE \in {"SAFE", "BUGGY_REORDER", "BUGGY_NO_MASK"}

VARIABLES
    irq_enabled,    \* CPU global interrupt enable bit (RISC-V MIE / ARM PRIMASK=0)
    locked,         \* IrqSpinLock.locked (AtomicBool)
    isr_pending,    \* Hardware interrupt controller pending flag (CLINT / NVIC)
    isr_active,     \* TRUE while CPU is executing inside the hardware ISR
    task_pc,        \* Program counter of the preemptible task
    task_saved_irq, \* IrqSpinLockGuard.saved_irq
    isr_pc          \* Program counter of the hardware ISR

vars == <<irq_enabled, locked, isr_pending, isr_active, task_pc, task_saved_irq, isr_pc>>

TaskPCs == {"Idle", "SavedIrq", "Locked", "InCS", "ReleasedOne", "Done"}
IsrPCs  == {"Inactive", "Spinning", "InCS", "Unlocked"}

TypeOK ==
    /\ irq_enabled    \in BOOLEAN
    /\ locked         \in BOOLEAN
    /\ isr_pending    \in BOOLEAN
    /\ isr_active     \in BOOLEAN
    /\ task_pc        \in TaskPCs
    /\ task_saved_irq \in BOOLEAN
    /\ isr_pc         \in IsrPCs

Init ==
    /\ irq_enabled    = TRUE
    /\ locked         = FALSE
    /\ isr_pending    = FALSE
    /\ isr_active     = FALSE
    /\ task_pc        = "Idle"
    /\ task_saved_irq = TRUE
    /\ isr_pc         = "Inactive"

(* On real single-core hardware, if an IRQ is pending and interrupts are   *)
(* enabled, the CPU vectors to the ISR BEFORE the task's next instruction. *)
TaskCanStep == (~isr_active) /\ ~(isr_pending /\ irq_enabled)

-----------------------------------------------------------------------------
(* Task actions — anchored to crates/moly-core/src/sync.rs:33-76           *)
-----------------------------------------------------------------------------

(* Step 1: hal::irq_save_disable() [sync.rs:34]                            *)
TaskSaveDisableIrq ==
    /\ TaskCanStep
    /\ task_pc = "Idle"
    /\ IF MODE = "BUGGY_NO_MASK"
       THEN \* Naive spinlock skips masking IRQs
            /\ task_saved_irq' = irq_enabled
            /\ UNCHANGED irq_enabled
       ELSE /\ task_saved_irq' = irq_enabled
            /\ irq_enabled' = FALSE
    /\ task_pc' = "SavedIrq"
    /\ UNCHANGED <<locked, isr_pending, isr_active, isr_pc>>

(* Step 2: acquire spinlock [sync.rs:36-47]                                *)
TaskAcquireLock ==
    /\ TaskCanStep
    /\ task_pc = "SavedIrq"
    /\ ~locked
    /\ locked' = TRUE
    /\ task_pc' = "Locked"
    /\ UNCHANGED <<irq_enabled, isr_pending, isr_active, task_saved_irq, isr_pc>>

(* Step 3: enter critical section [Deref / DerefMut, sync.rs:55-69]        *)
TaskEnterCS ==
    /\ TaskCanStep
    /\ task_pc = "Locked"
    /\ task_pc' = "InCS"
    /\ UNCHANGED <<irq_enabled, locked, isr_pending, isr_active, task_saved_irq, isr_pc>>

(* Step 4 (SAFE & BUGGY_NO_MASK): unlock FIRST [sync.rs:73]                *)
TaskUnlockFirst ==
    /\ MODE \in {"SAFE", "BUGGY_NO_MASK"}
    /\ TaskCanStep
    /\ task_pc = "InCS"
    /\ locked' = FALSE
    /\ task_pc' = "ReleasedOne"
    /\ UNCHANGED <<irq_enabled, isr_pending, isr_active, task_saved_irq, isr_pc>>

(* Step 5 (SAFE & BUGGY_NO_MASK): restore IRQs LAST [sync.rs:74]           *)
TaskRestoreIrqLast ==
    /\ MODE \in {"SAFE", "BUGGY_NO_MASK"}
    /\ TaskCanStep
    /\ task_pc = "ReleasedOne"
    /\ irq_enabled' = task_saved_irq
    /\ task_pc' = "Done"
    /\ UNCHANGED <<locked, isr_pending, isr_active, task_saved_irq, isr_pc>>

(* Step 4 (BUGGY_REORDER): restore IRQs BEFORE unlock (ARM 2-insn bug!)    *)
TaskBuggyRestoreIrqFirst ==
    /\ MODE = "BUGGY_REORDER"
    /\ TaskCanStep
    /\ task_pc = "InCS"
    /\ irq_enabled' = task_saved_irq
    /\ task_pc' = "ReleasedOne"
    /\ UNCHANGED <<locked, isr_pending, isr_active, task_saved_irq, isr_pc>>

(* Step 5 (BUGGY_REORDER): unlock AFTER IRQs are already enabled           *)
TaskBuggyUnlockSecond ==
    /\ MODE = "BUGGY_REORDER"
    /\ TaskCanStep
    /\ task_pc = "ReleasedOne"
    /\ locked' = FALSE
    /\ task_pc' = "Done"
    /\ UNCHANGED <<irq_enabled, isr_pending, isr_active, task_saved_irq, isr_pc>>

(* Task finishes and may later acquire the lock again                      *)
TaskRestart ==
    /\ TaskCanStep
    /\ task_pc = "Done"
    /\ task_pc' = "Idle"
    /\ UNCHANGED <<irq_enabled, locked, isr_pending, isr_active, task_saved_irq, isr_pc>>

-----------------------------------------------------------------------------
(* Hardware Interrupt (ISR) actions — "Police kicking down the door"       *)
-----------------------------------------------------------------------------

(* Asynchronous peripheral event latches pending IRQ in hardware           *)
IrqArrive ==
    /\ ~isr_active
    /\ ~isr_pending
    /\ isr_pending' = TRUE
    /\ UNCHANGED <<irq_enabled, locked, isr_active, task_pc, task_saved_irq, isr_pc>>

(* Hardware vectors into ISR immediately whenever pending & unmasked       *)
IsrPreempt ==
    /\ isr_pending
    /\ irq_enabled
    /\ ~isr_active
    /\ isr_pending' = FALSE
    /\ isr_active'  = TRUE
    /\ irq_enabled' = FALSE   \* Hardware masks interrupts upon trap entry
    /\ isr_pc'      = "Spinning"
    /\ UNCHANGED <<locked, task_pc, task_saved_irq>>

(* ISR tries to acquire the shared lock (spins if already locked!)         *)
IsrAcquireLock ==
    /\ isr_active
    /\ isr_pc = "Spinning"
    /\ ~locked
    /\ locked' = TRUE
    /\ isr_pc' = "InCS"
    /\ UNCHANGED <<irq_enabled, isr_pending, isr_active, task_pc, task_saved_irq>>

(* ISR completes its work and releases the lock                            *)
IsrReleaseLock ==
    /\ isr_active
    /\ isr_pc = "InCS"
    /\ locked' = FALSE
    /\ isr_pc' = "Unlocked"
    /\ UNCHANGED <<irq_enabled, isr_pending, isr_active, task_pc, task_saved_irq>>

(* Hardware exception return (mret / EXC_RETURN) restores irq_enabled      *)
IsrReturn ==
    /\ isr_active
    /\ isr_pc = "Unlocked"
    /\ isr_active'  = FALSE
    /\ irq_enabled' = TRUE
    /\ isr_pc'      = "Inactive"
    /\ UNCHANGED <<locked, isr_pending, task_pc, task_saved_irq>>

-----------------------------------------------------------------------------
(* Specification                                                           *)
-----------------------------------------------------------------------------

Next ==
    \/ TaskSaveDisableIrq
    \/ TaskAcquireLock
    \/ TaskEnterCS
    \/ TaskUnlockFirst
    \/ TaskRestoreIrqLast
    \/ TaskBuggyRestoreIrqFirst
    \/ TaskBuggyUnlockSecond
    \/ TaskRestart
    \/ IrqArrive
    \/ IsrPreempt
    \/ IsrAcquireLock
    \/ IsrReleaseLock
    \/ IsrReturn

(* Fairness for liveness: CPU instructions keep executing (no permanent    *)
(* clock halt), while IrqArrive remains optional (hardware may stay idle). *)
Fairness ==
    /\ WF_vars(TaskAcquireLock)
    /\ WF_vars(TaskEnterCS)
    /\ WF_vars(TaskUnlockFirst)
    /\ WF_vars(TaskRestoreIrqLast)
    /\ WF_vars(TaskBuggyRestoreIrqFirst)
    /\ WF_vars(TaskBuggyUnlockSecond)
    /\ WF_vars(IsrPreempt)
    /\ WF_vars(IsrAcquireLock)
    /\ WF_vars(IsrReleaseLock)
    /\ WF_vars(IsrReturn)

Spec == Init /\ [][Next]_vars /\ Fairness

-----------------------------------------------------------------------------
(* Safety Invariants                                                       *)
-----------------------------------------------------------------------------

(* 1. Strict mutual exclusion: Task and ISR are NEVER in CS simultaneously *)
MutualExclusion ==
    ~(task_pc = "InCS" /\ isr_pc = "InCS")

(* 2. No police-raid deadlock: ISR NEVER spins on a lock held by the Task  *)
NoIsrSpinOnHeldLock ==
    ~(isr_active /\ isr_pc = "Spinning" /\ locked)

(* 3. Interrupts stay masked throughout the entire task lock-holding span  *)
IrqMaskedWhileTaskHoldsLock ==
    (task_pc \in {"Locked", "InCS"}) => (~irq_enabled)

-----------------------------------------------------------------------------
(* Liveness Properties (Temporal)                                          *)
-----------------------------------------------------------------------------

(* 1. Once a task begins locking, it always finishes and exits the CS      *)
TaskEventuallyFinishes ==
    []((task_pc = "SavedIrq") => <>(task_pc = "Done"))

(* 2. Every pending hardware interrupt is eventually serviced to completion*)
IsrEventuallyServiced ==
    [](isr_pending => <>(isr_pc = "Unlocked"))

=============================================================================
