---------------------------- MODULE DeferredReap ----------------------------
(***************************************************************************)
(* Formal TLA+ specification of Moly OS's cooperative cancellation and     *)
(* deferred stack reclamation protocol ("Write a will, raise a flag,       *)
(* let another live task bury the stack").                                 *)
(*                                                                         *)
(* Source anchors:                                                         *)
(*   - crates/moly-core/src/task/mod.rs:324-386  (spawn_internal)          *)
(*   - crates/moly-core/src/task/mod.rs:396-411  (exit_current)            *)
(*   - crates/moly-core/src/task/mod.rs:569-634  (kill)                    *)
(*   - crates/moly-core/src/task/mod.rs:638-671  (reap_terminated)         *)
(*   - crates/moly-core/src/task/mod.rs:697-770  (schedule_from_trap)      *)
(*   - crates/moly-core/src/lib.rs:43-48         (idle_task_entry)         *)
(*                                                                         *)
(* Model assumptions (explicitly stated for formal soundness):             *)
(*   1. Single-core preemptive scheduler with a protected `IDLE` task      *)
(*      that never terminates and periodically calls `reap_terminated()`.  *)
(*   2. Cooperative worker tasks (Rust/Wasm `.mapp` & `.moly` tasks) poll  *)
(*      `is_current_cancelled()` (e.g., Wasm VM polls every 256 branch/    *)
(*      call steps) and unwind Rust `Drop` destructors before calling      *)
(*      `exit_current()`.                                                  *)
(*   3. `kill()` wakes blocked cooperative tasks and boosts priority so    *)
(*      the scheduler fairly dispatches cancelled tasks.                   *)
(*                                                                         *)
(* Verification modes (set via CONSTANT MODE in .cfg):                     *)
(*   - "SAFE"                   : Exact Moly OS 4-step protocol            *)
(*   - "BUGGY_HARD_KILL"        : Naive immediate termination skipping Drop*)
(*   - "BUGGY_SELF_FREE"        : Task frees its own stack before yielding *)
(*   - "BUGGY_EARLY_CLEAR_FLAG" : Reaper clears NEED_REAP without checking *)
(*                                whether other Terminated tasks remain    *)
(***************************************************************************)

EXTENDS Naturals, FiniteSets

CONSTANTS
    Workers,    \* Set of worker task IDs, e.g. {1, 2, 3}
    IDLE,       \* Protected kernel idle task ID, e.g. 0
    MODE        \* Verification mode

ASSUME
    /\ IDLE \notin Workers
    /\ MODE \in {"SAFE", "BUGGY_HARD_KILL", "BUGGY_SELF_FREE", "BUGGY_EARLY_CLEAR_FLAG"}

AllTasks == Workers \cup {IDLE}

VARIABLES
    state,      \* [AllTasks -> {"Free", "Ready", "Running", "Blocked", "Terminated"}]
    stack,      \* [AllTasks -> {"Unalloc", "Live", "Freed"}]
    heap_objs,  \* [Workers  -> 0..1] live Rust heap allocations needing Drop
    cancelled,  \* [Workers  -> BOOLEAN] cooperative cancellation request flag
    need_reap,  \* AtomicBool NEED_REAP graveyard flag
    current,    \* Task ID currently executing on the single-core CPU
    reap_count  \* [Workers  -> 0..2] dealloc count for current incarnation's stack

vars == <<state, stack, heap_objs, cancelled, need_reap, current, reap_count>>

TaskStates  == {"Free", "Ready", "Running", "Blocked", "Terminated"}
StackStates == {"Unalloc", "Live", "Freed"}

TypeOK ==
    /\ state      \in [AllTasks -> TaskStates]
    /\ stack      \in [AllTasks -> StackStates]
    /\ heap_objs  \in [Workers  -> 0..1]
    /\ cancelled  \in [Workers  -> BOOLEAN]
    /\ need_reap  \in BOOLEAN
    /\ current    \in AllTasks
    /\ reap_count \in [Workers  -> 0..2]

Init ==
    /\ state      = [t \in AllTasks |-> IF t = IDLE THEN "Running" ELSE "Free"]
    /\ stack      = [t \in AllTasks |-> IF t = IDLE THEN "Live"    ELSE "Unalloc"]
    /\ heap_objs  = [t \in Workers  |-> 0]
    /\ cancelled  = [t \in Workers  |-> FALSE]
    /\ need_reap  = FALSE
    /\ current    = IDLE
    /\ reap_count = [t \in Workers  |-> 0]

-----------------------------------------------------------------------------
(* Scheduler & Task Lifecycle Actions                                      *)
-----------------------------------------------------------------------------

(* Spawn a new cooperative worker task [task/mod.rs:324-386]               *)
Spawn(t) ==
    /\ t \in Workers
    /\ state[current] = "Running"
    /\ state[t] = "Free"
    /\ state'      = [state      EXCEPT ![t] = "Ready"]
    /\ stack'      = [stack      EXCEPT ![t] = "Live"]
    /\ heap_objs'  = [heap_objs  EXCEPT ![t] = 0]
    /\ cancelled'  = [cancelled  EXCEPT ![t] = FALSE]
    /\ reap_count' = [reap_count EXCEPT ![t] = 0]
    /\ UNCHANGED <<need_reap, current>>

(* Running worker allocates Rust heap state (Vec / Box / LinearMemory)     *)
AllocHeap(t) ==
    /\ t \in Workers
    /\ current = t
    /\ state[t] = "Running"
    /\ ~cancelled[t]
    /\ heap_objs[t] = 0
    /\ heap_objs' = [heap_objs EXCEPT ![t] = 1]
    /\ UNCHANGED <<state, stack, cancelled, need_reap, current, reap_count>>

(* Running worker blocks on sleep / IPC and yields CPU [task/mod.rs:416]   *)
BlockWorker(t, next) ==
    /\ t \in Workers
    /\ current = t
    /\ state[t] = "Running"
    /\ ~cancelled[t]
    /\ next \in AllTasks \ {t}
    /\ state[next] = "Ready"
    /\ state'   = [state EXCEPT ![t] = "Blocked", ![next] = "Running"]
    /\ current' = next
    /\ UNCHANGED <<stack, heap_objs, cancelled, need_reap, reap_count>>

(* Blocked non-cancelled worker wakes up [task/mod.rs:716]                 *)
WakeWorker(t) ==
    /\ t \in Workers
    /\ state[t] = "Blocked"
    /\ state' = [state EXCEPT ![t] = "Ready"]
    /\ UNCHANGED <<stack, heap_objs, cancelled, need_reap, current, reap_count>>

(* Preemptive 1000 Hz tick or voluntary yield [schedule_from_trap:697-770] *)
PreemptSwitch(next) ==
    /\ next \in AllTasks
    /\ next /= current
    /\ state[current] = "Running"
    /\ state[next] = "Ready"
    /\ state'   = [state EXCEPT ![current] = "Ready", ![next] = "Running"]
    /\ current' = next
    /\ UNCHANGED <<stack, heap_objs, cancelled, need_reap, reap_count>>

-----------------------------------------------------------------------------
(* 4-Step Zero-Leak Cancellation & Deferred Stack Reclamation              *)
-----------------------------------------------------------------------------

(* Step 1: Another live task calls kill(t) [task/mod.rs:569-600]           *)
RequestKill(t) ==
    /\ t \in Workers
    /\ current /= t
    /\ state[current] = "Running"
    /\ state[t] \in {"Ready", "Blocked"}
    /\ ~cancelled[t]
    /\ IF MODE = "BUGGY_HARD_KILL"
       THEN \* Naive hard-kill: marks Terminated immediately, skipping Drop!
            /\ cancelled' = [cancelled EXCEPT ![t] = TRUE]
            /\ state'     = [state     EXCEPT ![t] = "Terminated"]
            /\ need_reap' = TRUE
            /\ UNCHANGED <<stack, heap_objs, current, reap_count>>
       ELSE \* Moly OS cooperative kill: set cancelled, wake if blocked
            /\ cancelled' = [cancelled EXCEPT ![t] = TRUE]
            /\ state'     = [state     EXCEPT ![t] = "Ready"]
            /\ UNCHANGED <<stack, heap_objs, need_reap, current, reap_count>>

(* Step 2 & 3: Task observes cancelled (or finishes naturally), runs all   *)
(* Rust Drop destructors (heap_objs -> 0), marks itself Terminated,        *)
(* sets NEED_REAP = TRUE, and yields away WITHOUT freeing its own stack!   *)
(* [exit_current, task/mod.rs:396-411]                                     *)
DropAndExit(t, next) ==
    /\ t \in Workers
    /\ current = t
    /\ state[t] = "Running"
    /\ next \in AllTasks \ {t}
    /\ state[next] = "Ready"
    /\ IF MODE = "BUGGY_SELF_FREE"
       THEN \* Buggy self-burial: frees its own stack BEFORE switching away!
            /\ heap_objs'  = [heap_objs  EXCEPT ![t] = 0]
            /\ stack'      = [stack      EXCEPT ![t] = "Freed"]
            /\ reap_count' = [reap_count EXCEPT ![t] = @ + 1]
            \* Still executing on current = t right here -> Use-After-Free!
            /\ UNCHANGED <<state, cancelled, need_reap, current>>
       ELSE \* Moly OS safe exit: Drop heap -> Terminated -> NEED_REAP -> yield
            /\ heap_objs' = [heap_objs EXCEPT ![t] = 0]
            /\ state'     = [state     EXCEPT ![t] = "Terminated", ![next] = "Running"]
            /\ need_reap' = TRUE
            /\ current'   = next
            /\ UNCHANGED <<stack, cancelled, reap_count>>

(* Step 4: Another live task (idle / kill / spawn / ps) calls              *)
(* reap_terminated() and reclaims a Terminated task's stack safely         *)
(* [reap_terminated, task/mod.rs:638-671]                                  *)
ReapOne(t) ==
    /\ t \in Workers
    /\ need_reap = TRUE
    /\ state[current] = "Running"
    /\ current /= t                \* Explicit self-reap guard [task/mod.rs:650]
    /\ state[t] = "Terminated"
    /\ stack'      = [stack      EXCEPT ![t] = "Freed"]
    /\ reap_count' = [reap_count EXCEPT ![t] = @ + 1]
    /\ state'      = [state      EXCEPT ![t] = "Free"]
    /\ cancelled'  = [cancelled  EXCEPT ![t] = FALSE]
    /\ IF MODE = "BUGGY_EARLY_CLEAR_FLAG"
       THEN \* Buggy reaper clears NEED_REAP blindly without checking any_left!
            need_reap' = FALSE
       ELSE \* Moly OS checks `any_left` under SCHED_LOCK [task/mod.rs:664-669]
            need_reap' = (\E u \in Workers \ {t} : state[u] = "Terminated")
    /\ UNCHANGED <<heap_objs, current>>

-----------------------------------------------------------------------------
(* Next-State & Fairness Specification                                     *)
-----------------------------------------------------------------------------

Next ==
    \/ \E t \in Workers : Spawn(t)
    \/ \E t \in Workers : AllocHeap(t)
    \/ \E t \in Workers, next \in AllTasks : BlockWorker(t, next)
    \/ \E t \in Workers : WakeWorker(t)
    \/ \E next \in AllTasks : PreemptSwitch(next)
    \/ \E t \in Workers : RequestKill(t)
    \/ \E t \in Workers, next \in AllTasks : DropAndExit(t, next)
    \/ \E t \in Workers : ReapOne(t)

(* Priority boost on kill() [task/mod.rs:593] ensures a Ready cancelled    *)
(* worker is eventually scheduled, exits cooperatively, and gets reaped.   *)
ScheduleCancelled(t) ==
    /\ t \in Workers
    /\ cancelled[t]
    /\ state[t] = "Ready"
    /\ PreemptSwitch(t)

ExitCancelled(t) ==
    /\ t \in Workers
    /\ cancelled[t]
    /\ \E next \in AllTasks : DropAndExit(t, next)

(* Strong fairness (SF) captures two real kernel guarantees:               *)
(*   1. kill() boosts cancelled tasks to PRIO_HIGH [task/mod.rs:593], so   *)
(*      a Ready cancelled worker cannot be indefinitely starved by other   *)
(*      tasks' timer ticks and repeatedly gets scheduled.                  *)
(*   2. Cooperative tasks poll `is_current_cancelled()` in bounded steps   *)
(*      (e.g., Wasm VM every 256 branches [mapp/vm.rs:23]) rather than     *)
(*      looping forever on Spawn/Preempt without observing cancellation.   *)
(*   3. `idle_task_entry` / `kill` / `spawn` / `ps` repeatedly invoke      *)
(*      `reap_terminated()` whenever `NEED_REAP = TRUE`.                   *)
Fairness ==
    /\ \A t \in Workers : SF_vars(ScheduleCancelled(t))
    /\ \A t \in Workers : SF_vars(ExitCancelled(t))
    /\ \A t \in Workers : SF_vars(ReapOne(t))

Spec == Init /\ [][Next]_vars /\ Fairness

-----------------------------------------------------------------------------
(* Safety Invariants                                                       *)
-----------------------------------------------------------------------------

(* 1. No Use-After-Free / No Self-Stack-Free: the CPU NEVER runs on a      *)
(*    freed or unallocated stack.                                          *)
NoUseAfterFree ==
    /\ state[current] = "Running"
    /\ stack[current] = "Live"

(* 2. Exactly one task is Running at any instant (single-core invariant)   *)
SingleRunningTask ==
    \A t \in AllTasks : (state[t] = "Running") <=> (t = current)

(* 3. No Double-Free: every spawned stack is deallocated at most once      *)
NoDoubleFree ==
    \A t \in Workers : reap_count[t] <= 1

(* 4. Zero Heap Leak: no terminated or reaped task ever retains live       *)
(*    Rust heap objects (all Drop destructors executed prior to exit)      *)
ZeroHeapLeak ==
    \A t \in Workers :
        (state[t] \in {"Terminated", "Free"}) => (heap_objs[t] = 0)

(* 5. Graveyard Flag Soundness: NEED_REAP is NEVER cleared while any       *)
(*    Terminated task still awaits stack reclamation                       *)
FlagSoundness ==
    (\E t \in Workers : state[t] = "Terminated") => (need_reap = TRUE)

(* 6. Stack-State Consistency: live tasks always own live stacks           *)
StackConsistency ==
    \A t \in AllTasks :
        (state[t] \in {"Ready", "Running", "Blocked", "Terminated"}) => (stack[t] = "Live")

-----------------------------------------------------------------------------
(* Liveness Properties (Temporal)                                          *)
-----------------------------------------------------------------------------

(* 1. Every cancelled cooperative task eventually terminates & cleans up   *)
EventualTermination ==
    \A t \in Workers : [](cancelled[t] => <>(state[t] \in {"Terminated", "Free"}))

(* 2. Every Terminated task eventually has its stack reclaimed to Free     *)
EventualReclamation ==
    \A t \in Workers : []((state[t] = "Terminated") => <>(state[t] = "Free"))

=============================================================================
