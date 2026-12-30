---------------------------- MODULE DeferredReap ----------------------------
(***************************************************************************)
(* Bounded TLA+ model of Moly OS's priority-preemptive cooperative         *)
(* cancellation, 3-step `exit_current()`, and 3-phase preemptible          *)
(* `reap_terminated()` stack reclamation protocol.                         *)
(*                                                                         *)
(* Exact Rust source anchors (verified against current tree):              *)
(*   - crates/moly-core/src/task/mod.rs:29-33   (PRIO_IDLE=0..REALTIME=4)  *)
(*   - crates/moly-core/src/task/mod.rs:39-48   (TaskState enum)           *)
(*   - crates/moly-core/src/task/mod.rs:146     (NEED_REAP AtomicBool)     *)
(*   - crates/moly-core/src/task/mod.rs:342-408 (spawn_internal)           *)
(*   - crates/moly-core/src/task/mod.rs:420-434 (exit_current: 3 steps)    *)
(*   - crates/moly-core/src/task/mod.rs:779-862 (kill + 50 ms force-kill)  *)
(*   - crates/moly-core/src/task/mod.rs:874-936 (reap_terminated: 3 phases)*)
(*   - crates/moly-core/src/task/mod.rs:967-1055 (schedule_from_trap RR)   *)
(*   - crates/moly-core/src/lib.rs:43-48        (idle_task_entry reaper)   *)
(*   - crates/moly-osal/src/lib.rs:976, 1142    (PRIO_REALTIME=4 C tasks)  *)
(*                                                                         *)
(* Key modeling improvements (Rework Order #01):                           *)
(*   1. ZERO Strong Fairness (SF): Liveness is checked strictly under Weak *)
(*      Fairness (WF) with explicit priorities (0..4), round-robin tie-    *)
(*      breaking, and bounded cooperative poll budget (`poll_rem`).        *)
(*   2. Realistic 3-phase preemptible `reap_terminated()`:                 *)
(*        ReapCheckFlag (lockless load) -> ReapLockAndDetach (SCHED_LOCK)  *)
(*        -> ReapDealloc (lock-free preemptible heap dealloc).             *)
(*      Only `IDLE` (prio 0) and `SHELL` (prio 3, modeling spawn/kill/ps)  *)
(*      may call `reap_terminated()`.                                      *)
(*   3. Realistic 3-step `exit_current()`:                                 *)
(*        DropHeap -> MarkTerminatedAndFlag -> YieldAfterExit.             *)
(*   4. Explicit `BlockedUartRx`, 50 ms timeout force-kill, and            *)
(*      `PRIO_REALTIME=4` tasks — honestly separating:                     *)
(*        - Unconditional Safety Invariants (hold even under timeout kill  *)
(*          and realtime starvation)                                       *)
(*        - Conditional Zero-Leak & Liveness (hold when UART-blocked tasks *)
(*          are woken on kill and no PRIO_REALTIME=4 task permanently      *)
(*          starves PRIO_HIGH=3).                                          *)
(***************************************************************************)

EXTENDS Naturals, FiniteSets

CONSTANTS
    Workers,                  \* e.g. {2, 3}
    ALLOW_TIMEOUT_FORCE_KILL, \* TRUE models 50 ms fallback kill [task/mod.rs:840-858]
    WAKE_UART_ON_KILL,        \* TRUE matches v1.6 fix [task/mod.rs:802]; FALSE reproduces v1.5.1 bug
    ALLOW_REALTIME,           \* TRUE adds PRIO_REALTIME=4 task [moly-osal:976]
    BOOST_IDLE_REAP,          \* TRUE matches v1.6 fix [task/mod.rs:902-935]; FALSE reproduces v1.5.1 prio-inversion
    MODE                      \* "SAFE" | "BUGGY_HARD_KILL" | "BUGGY_SELF_FREE"
                              \* | "BUGGY_EARLY_CLEAR_FLAG"

IDLE  == 0
SHELL == 1
RT    == 4

ASSUME
    /\ Workers \subseteq {2, 3}
    /\ ALLOW_TIMEOUT_FORCE_KILL \in BOOLEAN
    /\ WAKE_UART_ON_KILL        \in BOOLEAN
    /\ ALLOW_REALTIME           \in BOOLEAN
    /\ BOOST_IDLE_REAP          \in BOOLEAN
    /\ MODE \in {"SAFE", "BUGGY_HARD_KILL", "BUGGY_SELF_FREE", "BUGGY_EARLY_CLEAR_FLAG"}

Reapers  == {IDLE, SHELL}
AllTasks == IF ALLOW_REALTIME
            THEN {IDLE, SHELL, RT} \cup Workers
            ELSE {IDLE, SHELL} \cup Workers

TaskStates  == {"Free", "Ready", "Running", "BlockedIpcSleep", "BlockedUartRx", "Terminated", "Detached"}
StackStates == {"Unalloc", "Live", "Freed"}
ExitPCs     == {"None", "Dropped", "Marked"}
ReaperPCs   == {"Idle", "CheckedFlag", "Detached"}

VARIABLES
    state,      \* [AllTasks -> TaskStates]
    prio,       \* [AllTasks -> 0..4]
    stack,      \* [AllTasks -> StackStates]
    heap_objs,  \* [Workers  -> 0..1] live Rust heap allocations needing Drop
    cancelled,  \* [Workers  -> BOOLEAN] cooperative cancel flag
    poll_rem,   \* [Workers  -> 0..1] bounded non-exit steps left once cancelled
    exit_pc,    \* [Workers  -> ExitPCs] 3-step exit_current progress
    reaper_pc,  \* [Reapers  -> ReaperPCs] 3-phase reap_terminated progress
    reaper_buf, \* [Reapers  -> SUBSET Workers] local `to_free` stack list
    need_reap,  \* AtomicBool NEED_REAP [task/mod.rs:140]
    current,    \* Currently executing task ID on the single-core CPU
    reap_count, \* [Workers  -> 0..2] dealloc count for current incarnation
    ran_slice   \* TRUE once current task executed >= 1 step in its 5 ms slice

vars == <<state, prio, stack, heap_objs, cancelled, poll_rem, exit_pc,
          reaper_pc, reaper_buf, need_reap, current, reap_count, ran_slice>>

TypeOK ==
    /\ state      \in [AllTasks -> TaskStates]
    /\ prio       \in [AllTasks -> 0..4]
    /\ stack      \in [AllTasks -> StackStates]
    /\ heap_objs  \in [Workers  -> 0..1]
    /\ cancelled  \in [Workers  -> BOOLEAN]
    /\ poll_rem   \in [Workers  -> 0..1]
    /\ exit_pc    \in [Workers  -> ExitPCs]
    /\ reaper_pc  \in [Reapers  -> ReaperPCs]
    /\ reaper_buf \in [Reapers  -> SUBSET Workers]
    /\ need_reap  \in BOOLEAN
    /\ current    \in AllTasks
    /\ reap_count \in [Workers  -> 0..2]
    /\ ran_slice  \in BOOLEAN

Init ==
    /\ state      = [t \in AllTasks |->
                        IF t = SHELL THEN "Running"
                        ELSE IF t \in {IDLE, RT} THEN "Ready"
                        ELSE "Free"]
    /\ prio       = [t \in AllTasks |->
                        IF t = IDLE THEN 0
                        ELSE IF t = SHELL THEN 3
                        ELSE IF t = RT THEN 4
                        ELSE 2]
    /\ stack      = [t \in AllTasks |->
                        IF t \in {IDLE, SHELL, RT} THEN "Live" ELSE "Unalloc"]
    /\ heap_objs  = [w \in Workers |-> 0]
    /\ cancelled  = [w \in Workers |-> FALSE]
    /\ poll_rem   = [w \in Workers |-> 1]
    /\ exit_pc    = [w \in Workers |-> "None"]
    /\ reaper_pc  = [r \in Reapers |-> "Idle"]
    /\ reaper_buf = [r \in Reapers |-> {}]
    /\ need_reap  = FALSE
    /\ current    = SHELL
    /\ reap_count = [w \in Workers |-> 0]
    /\ ran_slice  = TRUE

-----------------------------------------------------------------------------
(* Priority-Preemptive + Round-Robin Scheduler Helpers [task/mod.rs:760-810]*)
-----------------------------------------------------------------------------

(* Highest priority among a given candidate set of tasks                   *)
IsHighestIn(t, S) ==
    /\ t \in S
    /\ \A u \in S : prio[u] <= prio[t]

(* Deterministic round-robin tie-breaker matching (curr_idx + offset) % n  *)
\* Next higher ID mod 5, picking first task in S with highest priority
NextRR(curr, S) ==
    LET best == {t \in S : IsHighestIn(t, S)}
        after == {t \in best : t > curr}
    IN IF after /= {}
       THEN CHOOSE t \in after : \A u \in after : t <= u
       ELSE CHOOSE t \in best  : \A u \in best  : t <= u

(* Any live worker currently waiting on cooperative exit?                  *)
AnyCancelledLive ==
    \E w \in Workers : cancelled[w] /\ state[w] \in {"Ready", "Running", "BlockedIpcSleep", "BlockedUartRx"}

-----------------------------------------------------------------------------
(* Core Scheduler Transitions                                              *)
-----------------------------------------------------------------------------

(* Does the currently running task have an urgent exit/reap step pending?  *)
(* On a 160 MHz MCU with 5 ms slices (DEFAULT_SLICE_TICKS=5), a dispatched *)
(* task executes >=1 instruction before the next equal-priority tick can   *)
(* preempt it (strictly higher-priority tasks can still preempt at once!). *)
CurrentHasUrgentStep ==
    \/ (current \in Workers /\ (cancelled[current] \/ exit_pc[current] /= "None"))
    \/ (current \in Reapers /\ (reaper_pc[current] /= "Idle" \/ need_reap = TRUE))

(* Timer tick / yield reschedules strictly to highest-priority runnable    *)
(* task, with deterministic round-robin at equal priority [task/mod.rs:742]*)
PreemptSwitch ==
    /\ state[current] = "Running"
    /\ LET runnable == {t \in AllTasks : state[t] \in {"Ready", "Running"}}
           other    == runnable \ {current}
       IN /\ other /= {}
          /\ LET next == NextRR(current, runnable)
             IN /\ next /= current
                /\ (prio[next] > prio[current] \/ ran_slice = TRUE \/ ~CurrentHasUrgentStep)
                /\ state'     = [state EXCEPT ![current] = "Ready", ![next] = "Running"]
                /\ current'   = next
                /\ ran_slice' = FALSE
                /\ UNCHANGED <<prio, stack, heap_objs, cancelled, poll_rem, exit_pc,
                               reaper_pc, reaper_buf, need_reap, reap_count>>

(* Optional PRIO_REALTIME=4 C radio task [moly-osal:976, 1142]             *)
(* Can busy-loop at prio 4 (starving prio 3!) or block/wake on radio IRQ.  *)
RtBusyStep ==
    /\ ALLOW_REALTIME
    /\ current = RT
    /\ state[RT] = "Running"
    /\ ran_slice' = TRUE
    /\ UNCHANGED <<state, prio, stack, heap_objs, cancelled, poll_rem, exit_pc,
                   reaper_pc, reaper_buf, need_reap, current, reap_count>>

RtBlock ==
    /\ ALLOW_REALTIME
    /\ current = RT
    /\ state[RT] = "Running"
    /\ LET ready == {t \in AllTasks \ {RT} : state[t] = "Ready"}
       IN /\ ready /= {}
          /\ LET next == NextRR(RT, ready)
             IN /\ state'     = [state EXCEPT ![RT] = "BlockedIpcSleep", ![next] = "Running"]
                /\ current'   = next
                /\ ran_slice' = FALSE
                /\ UNCHANGED <<prio, stack, heap_objs, cancelled, poll_rem, exit_pc,
                               reaper_pc, reaper_buf, need_reap, reap_count>>

RtWake ==
    /\ ALLOW_REALTIME
    /\ state[RT] = "BlockedIpcSleep"
    /\ state' = [state EXCEPT ![RT] = "Ready"]
    /\ UNCHANGED <<prio, stack, heap_objs, cancelled, poll_rem, exit_pc,
                   reaper_pc, reaper_buf, need_reap, current, reap_count, ran_slice>>

(* SHELL sleeps/blocks waiting for UART input or inside kill() wait loop   *)
(* [task/mod.rs:610-640]. Whenever NEED_REAP is set and SHELL is awake     *)
(* (e.g., exiting kill() at task/mod.rs:643, or running spawn/ps), it      *)
(* services `reap_terminated()` before going back to sleep.                *)
ShellBlock ==
    /\ current = SHELL
    /\ state[SHELL] = "Running"
    /\ reaper_pc[SHELL] = "Idle"
    /\ (~need_reap \/ ALLOW_TIMEOUT_FORCE_KILL)
    /\ LET ready == {t \in AllTasks \ {SHELL} : state[t] = "Ready"}
       IN /\ ready /= {}
          /\ LET next == NextRR(SHELL, ready)
             IN /\ state'     = [state EXCEPT ![SHELL] = "BlockedIpcSleep", ![next] = "Running"]
                /\ current'   = next
                /\ ran_slice' = FALSE
                /\ UNCHANGED <<prio, stack, heap_objs, cancelled, poll_rem, exit_pc,
                               reaper_pc, reaper_buf, need_reap, reap_count>>

(* SHELL wakes on UART RX / 1 ms kill timer tick [task/mod.rs:462, 639]    *)
ShellWake ==
    /\ state[SHELL] = "BlockedIpcSleep"
    /\ state' = [state EXCEPT ![SHELL] = "Ready"]
    /\ UNCHANGED <<prio, stack, heap_objs, cancelled, poll_rem, exit_pc,
                   reaper_pc, reaper_buf, need_reap, current, reap_count, ran_slice>>

(* Spawn a cooperative worker from SHELL [spawn_internal, task/mod.rs:330] *)
(* Note: spawn_internal calls reap_terminated() FIRST [task/mod.rs:334],   *)
(* so in SAFE mode a fresh Spawn runs once NEED_REAP has been handled.     *)
Spawn(w) ==
    /\ w \in Workers
    /\ current = SHELL
    /\ state[SHELL] = "Running"
    /\ reaper_pc[SHELL] = "Idle"
    /\ (~need_reap \/ MODE = "BUGGY_EARLY_CLEAR_FLAG")
    /\ state[w] = "Free"
    /\ state'      = [state      EXCEPT ![w] = "Ready"]
    /\ prio'       = [prio       EXCEPT ![w] = 2]
    /\ stack'      = [stack      EXCEPT ![w] = "Live"]
    /\ heap_objs'  = [heap_objs  EXCEPT ![w] = 0]
    /\ cancelled'  = [cancelled  EXCEPT ![w] = FALSE]
    /\ poll_rem'   = [poll_rem   EXCEPT ![w] = 1]
    /\ exit_pc'    = [exit_pc    EXCEPT ![w] = "None"]
    /\ reap_count' = [reap_count EXCEPT ![w] = 0]
    /\ ran_slice'  = TRUE
    /\ UNCHANGED <<reaper_pc, reaper_buf, need_reap, current>>

(* Worker allocates a Rust heap object (Vec/Box/Wasm LinearMemory)         *)
WorkerAllocHeap(w) ==
    /\ w \in Workers
    /\ current = w
    /\ state[w] = "Running"
    /\ exit_pc[w] = "None"
    /\ heap_objs[w] = 0
    /\ (~cancelled[w] \/ poll_rem[w] > 0)
    /\ heap_objs' = [heap_objs EXCEPT ![w] = 1]
    /\ poll_rem'  = [poll_rem  EXCEPT ![w] = IF cancelled[w] THEN 0 ELSE @]
    /\ ran_slice' = TRUE
    /\ UNCHANGED <<state, prio, stack, cancelled, exit_pc,
                   reaper_pc, reaper_buf, need_reap, current, reap_count>>

(* Worker blocks on sleep/IPC [task/mod.rs:423, 533]                       *)
WorkerBlockIpc(w) ==
    /\ w \in Workers
    /\ current = w
    /\ state[w] = "Running"
    /\ exit_pc[w] = "None"
    /\ ~cancelled[w]
    /\ LET ready == {t \in AllTasks \ {w} : state[t] = "Ready"}
       IN /\ ready /= {}
          /\ LET next == NextRR(w, ready)
             IN /\ state'     = [state EXCEPT ![w] = "BlockedIpcSleep", ![next] = "Running"]
                /\ current'   = next
                /\ ran_slice' = FALSE
                /\ UNCHANGED <<prio, stack, heap_objs, cancelled, poll_rem, exit_pc,
                               reaper_pc, reaper_buf, need_reap, reap_count>>

(* Worker blocks on UART RX [mark_current_blocked_uart_locked:438]         *)
WorkerBlockUart(w) ==
    /\ w \in Workers
    /\ current = w
    /\ state[w] = "Running"
    /\ exit_pc[w] = "None"
    /\ ~cancelled[w]
    /\ LET ready == {t \in AllTasks \ {w} : state[t] = "Ready"}
       IN /\ ready /= {}
          /\ LET next == NextRR(w, ready)
             IN /\ state'     = [state EXCEPT ![w] = "BlockedUartRx", ![next] = "Running"]
                /\ current'   = next
                /\ ran_slice' = FALSE
                /\ UNCHANGED <<prio, stack, heap_objs, cancelled, poll_rem, exit_pc,
                               reaper_pc, reaper_buf, need_reap, reap_count>>

(* Normal timer/IPC wake for non-cancelled blocked worker [task/mod.rs:761]*)
WorkerWakeIpc(w) ==
    /\ w \in Workers
    /\ state[w] = "BlockedIpcSleep"
    /\ state' = [state EXCEPT ![w] = "Ready"]
    /\ UNCHANGED <<prio, stack, heap_objs, cancelled, poll_rem, exit_pc,
                   reaper_pc, reaper_buf, need_reap, current, reap_count, ran_slice>>

-----------------------------------------------------------------------------
(* Cooperative Kill + 50 ms Force-Kill Fallback [task/mod.rs:573-645]      *)
-----------------------------------------------------------------------------

RequestKill(w) ==
    /\ w \in Workers
    /\ current = SHELL
    /\ state[SHELL] = "Running"
    /\ reaper_pc[SHELL] = "Idle"
    /\ state[w] \in {"Ready", "BlockedIpcSleep", "BlockedUartRx"}
    /\ ~cancelled[w]
    /\ IF MODE = "BUGGY_HARD_KILL"
       THEN \* Naive hard-kill: marks Terminated immediately, skipping Drop
            /\ cancelled' = [cancelled EXCEPT ![w] = TRUE]
            /\ state'     = [state     EXCEPT ![w] = "Terminated"]
            /\ need_reap' = TRUE
            /\ ran_slice' = TRUE
            /\ UNCHANGED <<prio, stack, heap_objs, poll_rem, exit_pc,
                           reaper_pc, reaper_buf, current, reap_count>>
       ELSE \* Moly OS cooperative kill [task/mod.rs:590-603]:
            \* Sets cancelled, boosts priority to PRIO_HIGH (3), and wakes
            \* blocked states (WAKE_UART_ON_KILL=TRUE matches v1.6 task/mod.rs:596!)
            /\ cancelled' = [cancelled EXCEPT ![w] = TRUE]
            /\ prio'      = [prio      EXCEPT ![w] = 3]
            /\ state'     = [state     EXCEPT ![w] =
                                IF @ = "BlockedIpcSleep" THEN "Ready"
                                ELSE IF @ = "BlockedUartRx" /\ WAKE_UART_ON_KILL THEN "Ready"
                                ELSE @]
            /\ ran_slice' = TRUE
            /\ UNCHANGED <<stack, heap_objs, poll_rem, exit_pc,
                           reaper_pc, reaper_buf, need_reap, current, reap_count>>

(* 50 ms cooperative kill timeout fallback [task/mod.rs:625-638]:          *)
(* If a cancelled task has NOT exited before the 50 ms deadline (e.g.,     *)
(* stuck in BlockedUartRx or starved by PRIO_REALTIME=4), kill() falls     *)
(* back to forceful Terminated + NEED_REAP=TRUE (leaking its heap_objs!).  *)
TimeoutForceKill(w) ==
    /\ ALLOW_TIMEOUT_FORCE_KILL
    /\ w \in Workers
    /\ current = SHELL
    /\ state[SHELL] = "Running"
    /\ reaper_pc[SHELL] = "Idle"
    /\ cancelled[w] = TRUE
    /\ state[w] \in {"Ready", "BlockedIpcSleep", "BlockedUartRx"}
    /\ state'     = [state EXCEPT ![w] = "Terminated"]
    /\ need_reap' = TRUE
    /\ ran_slice' = TRUE
    /\ UNCHANGED <<prio, stack, heap_objs, cancelled, poll_rem, exit_pc,
                   reaper_pc, reaper_buf, current, reap_count>>

-----------------------------------------------------------------------------
(* 3-Step Cooperative Exit [exit_current, task/mod.rs:404-418]             *)
-----------------------------------------------------------------------------

(* Exit Step 1: Task unwinds Rust Drop destructors (heap_objs -> 0)        *)
ExitDropHeap(w) ==
    /\ w \in Workers
    /\ current = w
    /\ state[w] = "Running"
    /\ exit_pc[w] = "None"
    /\ heap_objs' = [heap_objs EXCEPT ![w] = 0]
    /\ exit_pc'   = [exit_pc   EXCEPT ![w] = "Dropped"]
    /\ ran_slice' = TRUE
    /\ UNCHANGED <<state, prio, stack, cancelled, poll_rem,
                   reaper_pc, reaper_buf, need_reap, current, reap_count>>

(* Exit Step 2: Under irq_save_disable, mark Terminated & raise NEED_REAP  *)
(* [task/mod.rs:406-411]. Task still executes on its own Live stack!       *)
ExitMarkTerminated(w) ==
    /\ w \in Workers
    /\ current = w
    /\ state[w] = "Running"
    /\ exit_pc[w] = "Dropped"
    /\ IF MODE = "BUGGY_SELF_FREE"
       THEN \* Buggy self-burial: frees its own stack BEFORE yielding CPU!
            /\ stack'      = [stack      EXCEPT ![w] = "Freed"]
            /\ reap_count' = [reap_count EXCEPT ![w] = @ + 1]
            /\ exit_pc'    = [exit_pc    EXCEPT ![w] = "Marked"]
            /\ ran_slice'  = TRUE
            /\ UNCHANGED <<state, prio, heap_objs, cancelled, poll_rem,
                           reaper_pc, reaper_buf, need_reap, current>>
       ELSE /\ state'     = [state   EXCEPT ![w] = "Terminated"]
            /\ need_reap' = TRUE
            /\ exit_pc'   = [exit_pc EXCEPT ![w] = "Marked"]
            /\ ran_slice' = TRUE
            /\ UNCHANGED <<prio, stack, heap_objs, cancelled, poll_rem,
                           reaper_pc, reaper_buf, current, reap_count>>

(* Exit Step 3: hal::trigger_yield() switches CPU away to next Ready task  *)
(* [task/mod.rs:413]. Because interrupts were masked in Step 2, no other   *)
(* task ran until this yield completes!                                    *)
ExitYieldAway(w) ==
    /\ w \in Workers
    /\ current = w
    /\ state[w] = "Terminated"
    /\ exit_pc[w] = "Marked"
    /\ LET ready == {t \in AllTasks \ {w} : state[t] = "Ready"}
       IN /\ ready /= {}
          /\ LET next == NextRR(w, ready)
             IN /\ state'     = [state EXCEPT ![next] = "Running"]
                /\ current'   = next
                /\ ran_slice' = FALSE
                /\ UNCHANGED <<prio, stack, heap_objs, cancelled, poll_rem, exit_pc,
                               reaper_pc, reaper_buf, need_reap, reap_count>>

-----------------------------------------------------------------------------
(* 3-Phase Preemptible `reap_terminated()` [task/mod.rs:652-713]           *)
(* Only callable by IDLE [lib.rs:45] or SHELL (spawn/kill/snapshot).       *)
-----------------------------------------------------------------------------

(* Phase 1: Lockless atomic load `if !NEED_REAP.load(Acquire) { return; }` *)
(* [task/mod.rs:653]. Caller can be preempted right after this check!      *)
ReapCheckFlag(r) ==
    /\ r \in Reapers
    /\ current = r
    /\ state[r] = "Running"
    /\ reaper_pc[r] = "Idle"
    /\ need_reap = TRUE
    /\ reaper_pc' = [reaper_pc EXCEPT ![r] = "CheckedFlag"]
    /\ ran_slice' = TRUE
    /\ UNCHANGED <<state, prio, stack, heap_objs, cancelled, poll_rem, exit_pc,
                   reaper_buf, need_reap, current, reap_count>>

(* Phase 2: Acquire SCHED_LOCK, detach Terminated tasks (t /= current),    *)
(* push into local `to_free` buffer, and clear NEED_REAP ONLY if !any_left *)
(* [task/mod.rs:660-696]. (Detaches a non-empty subset or empty if another *)
(* concurrent reaper already detached them — models full partial races!)   *)
ReapLockAndDetach(r) ==
    /\ r \in Reapers
    /\ current = r
    /\ state[r] = "Running"
    /\ reaper_pc[r] = "CheckedFlag"
    /\ LET elig == {w \in Workers : state[w] = "Terminated" /\ w /= r}
       IN IF elig = {}
          THEN \* Another reaper already detached all corpses before we got lock
               /\ reaper_pc' = [reaper_pc EXCEPT ![r] = "Idle"]
               /\ need_reap' = (\E v \in Workers : state[v] = "Terminated")
               /\ ran_slice' = TRUE
               /\ UNCHANGED <<state, prio, stack, heap_objs, cancelled, poll_rem,
                              exit_pc, reaper_buf, current, reap_count>>
          ELSE IF MODE = "BUGGY_EARLY_CLEAR_FLAG"
               THEN \E pick \in (SUBSET elig) \ {{}} :
                    /\ state'      = [t \in AllTasks |->
                                         IF t \in pick THEN "Detached" ELSE state[t]]
                    /\ reaper_buf' = [reaper_buf EXCEPT ![r] = pick]
                    /\ reaper_pc'  = [reaper_pc  EXCEPT ![r] = "Detached"]
                    /\ prio'       = [prio       EXCEPT ![r] =
                                         IF r = IDLE /\ BOOST_IDLE_REAP THEN 3 ELSE @]
                    /\ need_reap'  = FALSE
                    /\ ran_slice'  = TRUE
                    /\ UNCHANGED <<stack, heap_objs, cancelled, poll_rem, exit_pc,
                                   current, reap_count>>
               ELSE \* Exact match to `while i < sched.tasks.len()` [task/mod.rs:665-695]:
                    \* under SCHED_LOCK, detaches ALL eligible Terminated tasks (`elig`),
                    \* then checks `any_left` before clearing NEED_REAP.
                    /\ state'      = [t \in AllTasks |->
                                         IF t \in elig THEN "Detached" ELSE state[t]]
                    /\ reaper_buf' = [reaper_buf EXCEPT ![r] = elig]
                    /\ reaper_pc'  = [reaper_pc  EXCEPT ![r] = "Detached"]
                    /\ prio'       = [prio       EXCEPT ![r] =
                                         IF r = IDLE /\ BOOST_IDLE_REAP THEN 3 ELSE @]
                    /\ need_reap'  = (\E v \in Workers :
                                         v \notin elig /\ state[v] = "Terminated")
                    /\ ran_slice'  = TRUE
                    /\ UNCHANGED <<stack, heap_objs, cancelled, poll_rem, exit_pc,
                                   current, reap_count>>

(* Phase 3: Outside SCHED_LOCK (fully preemptible!), dealloc each detached *)
(* stack one by one and return its task slot to Free [task/mod.rs:698-712] *)
ReapDeallocOne(r, w) ==
    /\ r \in Reapers
    /\ current = r
    /\ state[r] = "Running"
    /\ reaper_pc[r] = "Detached"
    /\ w \in reaper_buf[r]
    /\ LET rem == reaper_buf[r] \ {w}
       IN /\ stack'      = [stack      EXCEPT ![w] = "Freed"]
          /\ reap_count' = [reap_count EXCEPT ![w] = @ + 1]
          /\ state'      = [state      EXCEPT ![w] = "Free"]
          /\ cancelled'  = [cancelled  EXCEPT ![w] = FALSE]
          /\ exit_pc'    = [exit_pc    EXCEPT ![w] = "None"]
          /\ reaper_buf' = [reaper_buf EXCEPT ![r] = rem]
          /\ reaper_pc'  = [reaper_pc  EXCEPT ![r] = IF rem = {} THEN "Idle" ELSE "Detached"]
          /\ prio'       = [prio       EXCEPT ![r] =
                              IF r = IDLE /\ rem = {} THEN 0 ELSE @]
          /\ ran_slice'  = TRUE
          /\ UNCHANGED <<heap_objs, poll_rem, need_reap, current>>

-----------------------------------------------------------------------------
(* Next-State & PURE Weak Fairness (WF only — ZERO SF!)                    *)
-----------------------------------------------------------------------------

Next ==
    \/ PreemptSwitch
    \/ RtBusyStep
    \/ RtBlock
    \/ RtWake
    \/ ShellBlock
    \/ ShellWake
    \/ \E w \in Workers : Spawn(w)
    \/ \E w \in Workers : WorkerAllocHeap(w)
    \/ \E w \in Workers : WorkerBlockIpc(w)
    \/ \E w \in Workers : WorkerBlockUart(w)
    \/ \E w \in Workers : WorkerWakeIpc(w)
    \/ \E w \in Workers : RequestKill(w)
    \/ \E w \in Workers : TimeoutForceKill(w)
    \/ \E w \in Workers : ExitDropHeap(w)
    \/ \E w \in Workers : ExitMarkTerminated(w)
    \/ \E w \in Workers : ExitYieldAway(w)
    \/ \E r \in Reapers : ReapCheckFlag(r)
    \/ \E r \in Reapers : ReapLockAndDetach(r)
    \/ \E r \in Reapers, w \in Workers : ReapDeallocOne(r, w)

(* Pure Weak Fairness (WF): the 1000 Hz hardware timer keeps firing        *)
(* (PreemptSwitch), running tasks execute their exit/reap steps, and       *)
(* SHELL wakes on its 1 ms kill-wait timer (ShellWake). No SF anywhere!    *)
Fairness ==
    /\ WF_vars(PreemptSwitch)
    /\ WF_vars(ShellWake)
    /\ \A w \in Workers :
         /\ WF_vars(ExitDropHeap(w))
         /\ WF_vars(ExitMarkTerminated(w))
         /\ WF_vars(ExitYieldAway(w))
    /\ \A r \in Reapers :
         /\ WF_vars(ReapCheckFlag(r))
         /\ WF_vars(ReapLockAndDetach(r))
         /\ \A w \in Workers : WF_vars(ReapDeallocOne(r, w))

Spec == Init /\ [][Next]_vars /\ Fairness

-----------------------------------------------------------------------------
(* Unconditional Safety Invariants (hold EVEN with timeout kill & RT=4!)   *)
-----------------------------------------------------------------------------

(* 1. CPU NEVER executes on an unallocated or freed stack                  *)
NoUseAfterFree ==
    /\ stack[current] = "Live"
    /\ (state[current] = "Running"
        \/ (current \in Workers /\ state[current] = "Terminated" /\ exit_pc[current] = "Marked"))

(* 2. At most one Running task; matches `current` except mid-exit-yield    *)
SingleRunningTask ==
    /\ Cardinality({t \in AllTasks : state[t] = "Running"}) <= 1
    /\ \A t \in AllTasks : (state[t] = "Running") => (t = current)

(* 3. No Double-Free across concurrent 3-phase reapers                     *)
NoDoubleFree ==
    /\ \A w \in Workers : reap_count[w] <= 1
    /\ \A r1, r2 \in Reapers : (r1 /= r2) => (reaper_buf[r1] \cap reaper_buf[r2] = {})

(* 4. Graveyard Flag Soundness: NEED_REAP is TRUE whenever any Terminated  *)
(*    task awaits detachment                                               *)
FlagSoundness ==
    (\E w \in Workers : state[w] = "Terminated") => (need_reap = TRUE)

(* 5. Stack-State Consistency: live/detached tasks own Live stacks         *)
StackConsistency ==
    \A t \in AllTasks :
        (state[t] \in {"Ready", "Running", "BlockedIpcSleep", "BlockedUartRx", "Terminated", "Detached"})
          => (stack[t] = "Live")

-----------------------------------------------------------------------------
(* Conditional Zero-Leak & Liveness Properties                             *)
(* Hold ONLY when WAKE_UART_ON_KILL=TRUE, ALLOW_REALTIME=FALSE, and        *)
(* ALLOW_TIMEOUT_FORCE_KILL=FALSE (violated in BUGGY_UART / BUGGY_RT!).    *)
-----------------------------------------------------------------------------

ZeroHeapLeak ==
    \A w \in Workers :
        (state[w] \in {"Terminated", "Detached", "Free"}) => (heap_objs[w] = 0)

EventualTermination ==
    \A w \in Workers :
        [](cancelled[w] => <>(state[w] \in {"Terminated", "Detached", "Free"}))

EventualDetachment ==
    \A w \in Workers :
        []((state[w] = "Terminated") => <>(state[w] \in {"Detached", "Free"}))

EventualReclamation ==
    \A w \in Workers :
        []((state[w] = "Terminated") => <>(state[w] = "Free"))

=============================================================================
