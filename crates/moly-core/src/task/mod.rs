//! Preemptive priority + round-robin multitasking scheduler for Moly OS.
//!
//! FROZEN PROTOCOL — Cooperative cancellation (`kill`), task teardown
//! (`exit_current`), and 3-phase deferred stack reclamation (`reap_terminated`)
//! are bounded model-checked by `specs/tla/DeferredReap.tla`. Any change to task
//! termination states, `NEED_REAP` clearing, or priority wake rules MUST update
//! and re-verify `specs/tla/verify.sh`.
//!
//! Each task gets its own heap-allocated stack with `0xA5` high-water-mark
//! canary bytes and a full CPU register context saved on stack across traps.
//! Context switches happen inside the hardware timer ISR (preemptive) or via
//! synchronous `ecall` yield (blocking sleep / UART wait / voluntary yield),
//! with ZERO heap allocations or blocking I/O in the trap path.

use alloc::alloc::{alloc, dealloc};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::alloc::Layout;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::hal;
use crate::sync::IrqSpinLock;

pub const MAX_TASKS: usize = 24;
pub const DEFAULT_SLICE_TICKS: u32 = 5; // 5 ms time slice at 1 kHz tick

pub const PRIO_IDLE: u8 = 0;
pub const PRIO_LOW: u8 = 1;
pub const PRIO_NORMAL: u8 = 2;
pub const PRIO_HIGH: u8 = 3;
pub const PRIO_REALTIME: u8 = 4;

const STACK_CANARY: u8 = 0xA5;
const MAX_OWNED_MUTEXES: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Ready,
    Running,
    Sleeping(u64),       // wake_us
    BlockedUartRx,
    BlockedIpc(u64),     // timeout_us (woken early by ipc::send)
    BlockedMutex(usize), // mutex address key (true blocking + Priority Inheritance)
    Paused,
    Terminated,
}

#[derive(Debug, Clone)]
pub struct TaskSnapshot {
    pub id: usize,
    pub name: String,
    pub priority: u8,
    pub state: TaskState,
    pub cpu_ticks: u64,
    pub switches_in: u64,
    pub stack_used: usize,
    pub stack_size: usize,
    pub protected: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct SchedulerStats {
    pub ticks: u64,
    pub total_switches: u64,
    pub active_tasks: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ReschedReason {
    TimerTick,
    UartRx,
    ExplicitYield,
}

struct TaskControlBlock {
    id: usize,
    name: String,
    base_priority: u8,
    priority: u8,
    state: TaskState,
    saved_sp: usize,
    stack_ptr: *mut u8,
    stack_layout: Layout,
    stack_size: usize,
    slice_remaining: u32,
    cpu_ticks: u64,
    switches_in: u64,
    protected: bool,
    cooperative_cancel: bool,
    cancelled: bool,
    reap_boost: bool,
    owned_mutexes: [usize; MAX_OWNED_MUTEXES],
    owned_mutex_len: u8,
}

unsafe impl Send for TaskControlBlock {}

impl TaskControlBlock {
    fn stack_used_bytes(&self) -> usize {
        if self.stack_ptr.is_null() {
            return 0;
        }
        let mut untouched = 0usize;
        while untouched < self.stack_size {
            let b = unsafe { *self.stack_ptr.add(untouched) };
            if b != STACK_CANARY {
                break;
            }
            untouched += 1;
        }
        self.stack_size.saturating_sub(untouched)
    }
}

struct SchedulerInner {
    started: bool,
    next_id: usize,
    current_idx: usize,
    ticks: u64,
    total_switches: u64,
    tasks: Vec<TaskControlBlock>,
}

impl SchedulerInner {
    const fn new() -> Self {
        Self {
            started: false,
            next_id: 1,
            current_idx: 0,
            ticks: 0,
            total_switches: 0,
            tasks: Vec::new(),
        }
    }
}

/// Wrapper allowing lock-free access inside the non-nested M-mode trap handler
/// (where hardware already has `MIE = 0`) and IRQ-masked access in task context.
struct SchedCell(UnsafeCell<SchedulerInner>);
unsafe impl Sync for SchedCell {}

static SCHED: SchedCell = SchedCell(UnsafeCell::new(SchedulerInner::new()));
static SCHED_LOCK: IrqSpinLock<()> = IrqSpinLock::new(());
static NEED_REAP: AtomicBool = AtomicBool::new(false);
static SCHED_STARTED: AtomicBool = AtomicBool::new(false);

#[inline]
pub fn is_scheduler_started() -> bool {
    SCHED_STARTED.load(Ordering::Acquire)
}

pub fn init() {
    let _g = SCHED_LOCK.lock();
    let sched = unsafe { &mut *SCHED.0.get() };
    sched.tasks = Vec::with_capacity(MAX_TASKS);
}

#[inline]
pub fn ticks() -> u64 {
    let _g = SCHED_LOCK.lock();
    let sched = unsafe { &*SCHED.0.get() };
    sched.ticks
}

pub fn stats() -> SchedulerStats {
    let _g = SCHED_LOCK.lock();
    let sched = unsafe { &*SCHED.0.get() };
    let active_tasks = sched
        .tasks
        .iter()
        .filter(|t| t.state != TaskState::Terminated)
        .count();
    SchedulerStats {
        ticks: sched.ticks,
        total_switches: sched.total_switches,
        active_tasks,
    }
}

/// Trampoline for boxed Rust closures (`spawn_fn`).
fn closure_trampoline(raw_box: usize) {
    let boxed: Box<Box<dyn FnOnce() + Send + 'static>> =
        unsafe { Box::from_raw(raw_box as *mut Box<dyn FnOnce() + Send + 'static>) };
    boxed();
}

struct CTaskArgs {
    entry: extern "C" fn(*mut core::ffi::c_void),
    arg: *mut core::ffi::c_void,
}

fn c_task_trampoline(raw_args: usize) {
    let args = unsafe { *Box::from_raw(raw_args as *mut CTaskArgs) };
    (args.entry)(args.arg);
}

/// Return the unique numeric ID of the currently executing task (or `0` before scheduler start).
#[inline]
pub fn current_task_id() -> usize {
    let saved = hal::irq_save_disable();
    let id = unsafe {
        let sched = &*SCHED.0.get();
        if sched.started && sched.current_idx < sched.tasks.len() {
            sched.tasks[sched.current_idx].id
        } else {
            0
        }
    };
    hal::irq_restore(saved);
    id
}

/// Spawn a preemptive kernel/driver task with a C ABI entry point `entry(arg)`.
/// Immediately frees the tiny trampoline wrapper before calling `entry` so even
/// if `entry` terminates itself via `exit_current()`, zero bytes leak.
pub fn spawn_c(
    name: &str,
    priority: u8,
    stack_size: usize,
    entry: extern "C" fn(*mut core::ffi::c_void),
    arg: *mut core::ffi::c_void,
) -> Result<usize, &'static str> {
    let raw = Box::into_raw(Box::new(CTaskArgs { entry, arg })) as usize;
    match spawn_internal(name, priority, stack_size, c_task_trampoline, raw, false, false) {
        Ok(id) => Ok(id),
        Err(e) => {
            unsafe {
                drop(Box::from_raw(raw as *mut CTaskArgs));
            }
            Err(e)
        }
    }
}

/// Delete a task by ID (`0` or current task ID terminates self immediately).
pub fn delete_task(id: usize) {
    if id == 0 || id == current_task_id() {
        exit_current();
    } else {
        let _ = kill(id);
    }
}

/// Spawn a new preemptible task running `entry(arg)`.
pub fn spawn(
    name: &str,
    priority: u8,
    stack_size: usize,
    entry: fn(usize),
    arg: usize,
) -> Result<usize, &'static str> {
    spawn_internal(name, priority, stack_size, entry, arg, false, false)
}

/// Spawn a protected system task (cannot be killed from Shell).
pub(crate) fn spawn_protected(
    name: &str,
    priority: u8,
    stack_size: usize,
    entry: fn(usize),
    arg: usize,
) -> Result<usize, &'static str> {
    spawn_internal(name, priority, stack_size, entry, arg, true, false)
}

/// Ergonomic Rust API: spawn any `FnOnce() + Send + 'static` closure as a concurrent OS task!
pub fn spawn_fn<F>(
    name: &str,
    priority: u8,
    stack_size: usize,
    f: F,
) -> Result<usize, &'static str>
where
    F: FnOnce() + Send + 'static,
{
    spawn_fn_internal(name, priority, stack_size, f, false)
}

/// Spawn a closure task that participates in cooperative cancellation on `kill()`,
/// allowing Rust `Drop` destructors (heap AST / env / buffers) to run cleanly with 0 leak.
pub fn spawn_cancelable_fn<F>(
    name: &str,
    priority: u8,
    stack_size: usize,
    f: F,
) -> Result<usize, &'static str>
where
    F: FnOnce() + Send + 'static,
{
    spawn_fn_internal(name, priority, stack_size, f, true)
}

fn spawn_fn_internal<F>(
    name: &str,
    priority: u8,
    stack_size: usize,
    f: F,
    cooperative_cancel: bool,
) -> Result<usize, &'static str>
where
    F: FnOnce() + Send + 'static,
{
    let double_box: Box<Box<dyn FnOnce() + Send + 'static>> = Box::new(Box::new(f));
    let raw = Box::into_raw(double_box) as usize;
    match spawn_internal(
        name,
        priority,
        stack_size,
        closure_trampoline,
        raw,
        false,
        cooperative_cancel,
    ) {
        Ok(id) => Ok(id),
        Err(e) => {
            unsafe {
                drop(Box::from_raw(
                    raw as *mut Box<dyn FnOnce() + Send + 'static>,
                ));
            }
            Err(e)
        }
    }
}

/// Returns `true` if `kill()` has requested cooperative cancellation of the running task.
#[inline]
pub fn is_current_cancelled() -> bool {
    let saved = hal::irq_save_disable();
    let cancelled = unsafe {
        let sched = &*SCHED.0.get();
        sched.started
            && sched.current_idx < sched.tasks.len()
            && sched.tasks[sched.current_idx].cancelled
    };
    hal::irq_restore(saved);
    cancelled
}

fn spawn_internal(
    name: &str,
    priority: u8,
    stack_size: usize,
    entry: fn(usize),
    arg: usize,
    protected: bool,
    cooperative_cancel: bool,
) -> Result<usize, &'static str> {
    // Reap any previously terminated tasks before allocating a new stack
    reap_terminated();

    // On 64-bit targets (e.g. RV64), TrapFrame (288 B) and Rust call frames are ~2x wider
    #[cfg(target_pointer_width = "64")]
    let stack_size = stack_size.saturating_mul(2);

    let aligned_size = ((stack_size.max(2048) + 15) & !15) as usize;
    let layout = Layout::from_size_align(aligned_size, 16).map_err(|_| "invalid stack layout")?;
    let stack_ptr = unsafe { alloc(layout) };
    if stack_ptr.is_null() {
        return Err("out of kernel heap memory for task stack");
    }

    // Fill with stack canary for live high-water-mark diagnostics
    unsafe {
        core::ptr::write_bytes(stack_ptr, STACK_CANARY, aligned_size);
    }

    // Build initial TrapFrame at top of stack: mepc = entry, a0 = arg, ra = exit trampoline
    let stack_top = (stack_ptr as usize) + aligned_size;
    let initial_sp = hal::init_task_stack(stack_top, entry as usize, arg);

    let _g = SCHED_LOCK.lock();
    let sched = unsafe { &mut *SCHED.0.get() };
    let live_count = sched
        .tasks
        .iter()
        .filter(|t| t.state != TaskState::Terminated)
        .count();
    if live_count >= MAX_TASKS {
        unsafe { dealloc(stack_ptr, layout) };
        return Err("maximum concurrent task limit reached");
    }

    let id = sched.next_id;
    sched.next_id += 1;

    sched.tasks.push(TaskControlBlock {
        id,
        name: String::from(name),
        base_priority: priority,
        priority,
        state: TaskState::Ready,
        saved_sp: initial_sp,
        stack_ptr,
        stack_layout: layout,
        stack_size: aligned_size,
        slice_remaining: DEFAULT_SLICE_TICKS,
        cpu_ticks: 0,
        switches_in: 0,
        protected,
        cooperative_cancel,
        cancelled: false,
        reap_boost: false,
        owned_mutexes: [0; MAX_OWNED_MUTEXES],
        owned_mutex_len: 0,
    });

    Ok(id)
}

/// Called automatically if any task's `fn(usize)` returns normally (via initial `ra`).
#[no_mangle]
pub extern "C" fn moly_task_exit_trampoline() -> ! {
    exit_current()
}

/// Terminate the currently executing task cleanly and switch away immediately.
pub fn exit_current() -> ! {
    let saved = hal::irq_save_disable();
    {
        let sched = unsafe { &mut *SCHED.0.get() };
        if sched.started && sched.current_idx < sched.tasks.len() {
            sched.tasks[sched.current_idx].state = TaskState::Terminated;
            NEED_REAP.store(true, Ordering::Release);
        }
    }
    hal::trigger_yield();
    hal::irq_restore(saved);
    loop {
        hal::wait_for_event();
    }
}

/// Voluntarily yield the remainder of the current task's time slice.
#[inline]
pub fn yield_now() {
    hal::trigger_yield();
}

/// Atomically put current task to sleep until monotonic `wake_us`.
pub fn sleep_until_us(wake_us: u64) {
    let saved = hal::irq_save_disable();
    {
        let sched = unsafe { &mut *SCHED.0.get() };
        if sched.started && sched.current_idx < sched.tasks.len() {
            sched.tasks[sched.current_idx].state = TaskState::Sleeping(wake_us);
        }
    }
    hal::trigger_yield();
    hal::irq_restore(saved);
}

/// Internal: called by `uart::read_byte_blocking` while interrupts are already masked.
pub(crate) fn mark_current_blocked_uart_locked() {
    let sched = unsafe { &mut *SCHED.0.get() };
    if sched.started && sched.current_idx < sched.tasks.len() {
        sched.tasks[sched.current_idx].state = TaskState::BlockedUartRx;
    }
}

/// Called from UART RX ISR or USB-CDC polling task: wake tasks waiting on UART input.
/// Self-masks interrupts so calling from preemptible task context is always race-free.
pub(crate) fn wake_uart_waiters_from_irq() {
    let saved = hal::irq_save_disable();
    let sched = unsafe { &mut *SCHED.0.get() };
    if sched.started {
        for t in &mut sched.tasks {
            if t.state == TaskState::BlockedUartRx {
                t.state = TaskState::Ready;
            }
        }
    }
    hal::irq_restore(saved);
}

/// Block the calling task on IPC until woken by `wake_ipc_waiters()` or `deadline_us`.
pub(crate) fn block_current_ipc_locked(deadline_us: u64) {
    let sched = unsafe { &mut *SCHED.0.get() };
    if sched.started && sched.current_idx < sched.tasks.len() {
        sched.tasks[sched.current_idx].state = TaskState::BlockedIpc(deadline_us);
    }
}

/// Wake all tasks blocked on IPC / EXTI events (called from `ipc::send`).
pub(crate) fn wake_ipc_waiters() {
    wake_ipc_waiters_from_irq();
}

/// ISR-safe wakeup for tasks blocked on IPC, radio, or hardware GPIO EXTI interrupts.
/// Self-masks interrupts so task-context and ISR callers share one sound implementation.
pub(crate) fn wake_ipc_waiters_from_irq() {
    let saved = hal::irq_save_disable();
    let sched = unsafe { &mut *SCHED.0.get() };
    if sched.started {
        for t in &mut sched.tasks {
            if matches!(t.state, TaskState::BlockedIpc(_)) {
                t.state = TaskState::Ready;
            }
        }
    }
    hal::irq_restore(saved);
}

// ---------------------------------------------------------------------------
// True-Blocking TaskMutex Support with Transitive Priority Inheritance (PI)
// ---------------------------------------------------------------------------

#[inline]
fn record_owned_mutex(t: &mut TaskControlBlock, key: usize) {
    let len = t.owned_mutex_len as usize;
    if len < MAX_OWNED_MUTEXES && !t.owned_mutexes[..len].contains(&key) {
        t.owned_mutexes[len] = key;
        t.owned_mutex_len = (len + 1) as u8;
    }
}

#[inline]
fn remove_owned_mutex(t: &mut TaskControlBlock, key: usize) {
    let len = t.owned_mutex_len as usize;
    if let Some(pos) = t.owned_mutexes[..len].iter().position(|&k| k == key) {
        for i in pos..len.saturating_sub(1) {
            t.owned_mutexes[i] = t.owned_mutexes[i + 1];
        }
        t.owned_mutexes[len - 1] = 0;
        t.owned_mutex_len = (len - 1) as u8;
    }
}

/// Recompute a task's effective priority from `base_priority`, active `reap_boost`,
/// and the maximum priority among all tasks currently blocked on mutexes it owns.
fn recompute_effective_priority(sched: &mut SchedulerInner, idx: usize) {
    let mut eff = sched.tasks[idx].base_priority;
    if sched.tasks[idx].reap_boost && PRIO_HIGH > eff {
        eff = PRIO_HIGH;
    }
    let owned_len = sched.tasks[idx].owned_mutex_len as usize;
    if owned_len > 0 {
        let owned = sched.tasks[idx].owned_mutexes;
        for t in &sched.tasks {
            if let TaskState::BlockedMutex(mkey) = t.state {
                if owned[..owned_len].contains(&mkey) && t.priority > eff {
                    eff = t.priority;
                }
            }
        }
    }
    sched.tasks[idx].priority = eff;
}

/// Transitive Priority Inheritance: elevate `owner_id` (and any upstream owner
/// along a blocked-mutex chain) to at least `boosted_prio`.
fn propagate_pi(sched: &mut SchedulerInner, mut owner_id: usize, boosted_prio: u8) {
    for _ in 0..MAX_TASKS {
        let Some(o_idx) = sched
            .tasks
            .iter()
            .position(|t| t.id == owner_id && t.state != TaskState::Terminated)
        else {
            break;
        };
        if boosted_prio <= sched.tasks[o_idx].priority {
            break;
        }
        sched.tasks[o_idx].priority = boosted_prio;
        if let TaskState::BlockedMutex(next_key) = sched.tasks[o_idx].state {
            let next_owner = sched.tasks.iter().find_map(|t| {
                let len = t.owned_mutex_len as usize;
                if t.state != TaskState::Terminated && t.owned_mutexes[..len].contains(&next_key) {
                    Some(t.id)
                } else {
                    None
                }
            });
            match next_owner {
                Some(nid) if nid != owner_id => owner_id = nid,
                _ => break,
            }
        } else {
            break;
        }
    }
}

/// Acquire a `TaskMutex` with true 0%-CPU scheduler blocking and transitive PI.
pub(crate) fn mutex_lock(owner: &AtomicUsize, key: usize) {
    let mut waited = false;
    loop {
        let saved = hal::irq_save_disable();
        let sched = unsafe { &mut *SCHED.0.get() };
        if !sched.started {
            owner.store(usize::MAX, Ordering::Release);
            hal::irq_restore(saved);
            return;
        }
        let curr_idx = sched.current_idx;
        let curr_id = sched.tasks[curr_idx].id;
        let cur_owner = owner.load(Ordering::Acquire);

        if cur_owner == 0 {
            owner.store(curr_id, Ordering::Release);
            record_owned_mutex(&mut sched.tasks[curr_idx], key);
            hal::irq_restore(saved);
            return;
        }
        if cur_owner == curr_id && waited {
            // Direct ownership handoff completed by the releasing task
            hal::irq_restore(saved);
            return;
        }
        if cur_owner == curr_id {
            hal::irq_restore(saved);
            panic!("TaskMutex re-entrant lock by same task");
        }

        let caller_prio = sched.tasks[curr_idx].priority;
        sched.tasks[curr_idx].state = TaskState::BlockedMutex(key);
        propagate_pi(sched, cur_owner, caller_prio);
        waited = true;
        hal::trigger_yield();
        hal::irq_restore(saved);
    }
}

/// Non-blocking attempt to acquire a `TaskMutex`.
pub(crate) fn mutex_try_lock(owner: &AtomicUsize, key: usize) -> bool {
    let saved = hal::irq_save_disable();
    let sched = unsafe { &mut *SCHED.0.get() };
    let acquired = if !sched.started {
        if owner.load(Ordering::Acquire) == 0 {
            owner.store(usize::MAX, Ordering::Release);
            true
        } else {
            false
        }
    } else if owner.load(Ordering::Acquire) == 0 {
        let curr_idx = sched.current_idx;
        let curr_id = sched.tasks[curr_idx].id;
        owner.store(curr_id, Ordering::Release);
        record_owned_mutex(&mut sched.tasks[curr_idx], key);
        true
    } else {
        false
    };
    hal::irq_restore(saved);
    acquired
}

/// Release a `TaskMutex`, restore the owner's effective priority, and directly
/// hand ownership to the highest-priority waiter (preempting immediately if higher).
pub(crate) fn mutex_unlock(owner: &AtomicUsize, key: usize) {
    let saved = hal::irq_save_disable();
    let sched = unsafe { &mut *SCHED.0.get() };
    if !sched.started {
        owner.store(0, Ordering::Release);
        hal::irq_restore(saved);
        return;
    }

    let curr_idx = sched.current_idx;
    remove_owned_mutex(&mut sched.tasks[curr_idx], key);
    recompute_effective_priority(sched, curr_idx);

    let n = sched.tasks.len();
    let mut best_idx: Option<usize> = None;
    for offset in 1..=n {
        let idx = (curr_idx + offset) % n;
        if sched.tasks[idx].state == TaskState::BlockedMutex(key) {
            if best_idx.map_or(true, |b| sched.tasks[idx].priority > sched.tasks[b].priority) {
                best_idx = Some(idx);
            }
        }
    }

    let need_resched = if let Some(w_idx) = best_idx {
        let waiter_id = sched.tasks[w_idx].id;
        owner.store(waiter_id, Ordering::Release);
        record_owned_mutex(&mut sched.tasks[w_idx], key);
        sched.tasks[w_idx].state = TaskState::Ready;
        recompute_effective_priority(sched, w_idx);
        sched.tasks[w_idx].priority > sched.tasks[curr_idx].priority
    } else {
        owner.store(0, Ordering::Release);
        false
    };

    if need_resched {
        hal::trigger_yield();
    }
    hal::irq_restore(saved);
}

/// Public ISR-safe wakeup for board drivers (e.g. Wi-Fi / BLE OSI semaphores & queues).
/// Returns `true` if at least one blocked task was moved to `Ready`.
pub fn notify_event_from_irq() -> bool {
    let saved = hal::irq_save_disable();
    let mut woke = false;
    let sched = unsafe { &mut *SCHED.0.get() };
    if sched.started {
        for t in &mut sched.tasks {
            if matches!(t.state, TaskState::BlockedIpc(_)) {
                t.state = TaskState::Ready;
                woke = true;
            }
        }
    }
    hal::irq_restore(saved);
    woke
}

/// Public task-context wakeup for board drivers (semaphores, queues, timers).
#[inline]
pub fn notify_event() {
    let _ = notify_event_from_irq();
}

/// Race-free 0%-CPU blocking wait until `try_acquire()` succeeds or `deadline_us` elapses.
///
/// `try_acquire` is executed with interrupts masked so an ISR calling `notify_event_from_irq()`
/// cannot be lost between checking the condition and marking the task blocked.
pub fn wait_event_until<F>(deadline_us: u64, mut try_acquire: F) -> bool
where
    F: FnMut() -> bool,
{
    loop {
        let saved = hal::irq_save_disable();
        if try_acquire() {
            hal::irq_restore(saved);
            return true;
        }
        let now = hal::now_us();
        if now >= deadline_us {
            hal::irq_restore(saved);
            return false;
        }
        block_current_ipc_locked(deadline_us);
        hal::trigger_yield();
        hal::irq_restore(saved);
    }
}

/// Pause (suspend) a task by ID.
pub fn pause(id: usize) -> Result<(), &'static str> {
    let _g = SCHED_LOCK.lock();
    let sched = unsafe { &mut *SCHED.0.get() };
    let idx = sched
        .tasks
        .iter()
        .position(|t| t.id == id && t.state != TaskState::Terminated)
        .ok_or("task not found")?;
    if sched.tasks[idx].protected {
        return Err("cannot pause protected system task");
    }
    sched.tasks[idx].state = TaskState::Paused;
    Ok(())
}

/// Resume a paused task by ID.
pub fn resume(id: usize) -> Result<(), &'static str> {
    let _g = SCHED_LOCK.lock();
    let sched = unsafe { &mut *SCHED.0.get() };
    let idx = sched
        .tasks
        .iter()
        .position(|t| t.id == id && t.state != TaskState::Terminated)
        .ok_or("task not found")?;
    if sched.tasks[idx].state == TaskState::Paused {
        sched.tasks[idx].state = TaskState::Ready;
        Ok(())
    } else {
        Err("task is not paused")
    }
}

/// Terminate a non-protected task by ID; cooperative tasks (e.g. REPL `spawn`) are
/// woken and given up to 50 ms to unwind and drop their heap state cleanly (0-byte leak)
/// before falling back to forceful termination and stack reaping.
pub fn kill(id: usize) -> Result<(), &'static str> {
    let cooperative = {
        let _g = SCHED_LOCK.lock();
        let sched = unsafe { &mut *SCHED.0.get() };
        let idx = sched
            .tasks
            .iter()
            .position(|t| t.id == id && t.state != TaskState::Terminated)
            .ok_or("task not found")?;
        if sched.tasks[idx].protected {
            return Err("cannot kill protected system task");
        }
        if idx == sched.current_idx {
            return Err("cannot kill self via kill()");
        }
        let t = &mut sched.tasks[idx];
        t.cancelled = true;
        if t.cooperative_cancel {
            // Wake immediately from sleep / IPC / UART RX / pause and boost priority so it unwinds now
            if matches!(
                t.state,
                TaskState::Sleeping(_)
                    | TaskState::BlockedIpc(_)
                    | TaskState::BlockedUartRx
                    | TaskState::Paused
            ) {
                t.state = TaskState::Ready;
            }
            t.base_priority = PRIO_HIGH;
            if t.priority < PRIO_HIGH {
                t.priority = PRIO_HIGH;
            }
            true
        } else if t.owned_mutex_len > 0 {
            // Defer non-cooperative termination until the kernel mutex transaction finishes
            t.base_priority = PRIO_HIGH;
            if t.priority < PRIO_HIGH {
                t.priority = PRIO_HIGH;
            }
            true
        } else {
            t.state = TaskState::Terminated;
            NEED_REAP.store(true, Ordering::Release);
            false
        }
    };

    if cooperative {
        let deadline_us = hal::now_us().saturating_add(50_000);
        let hard_deadline_us = hal::now_us().saturating_add(500_000);
        loop {
            yield_now();
            let (done, holding_mutex) = {
                let _g = SCHED_LOCK.lock();
                let sched = unsafe { &*SCHED.0.get() };
                match sched
                    .tasks
                    .iter()
                    .find(|t| t.id == id && t.state != TaskState::Terminated)
                {
                    None => (true, false),
                    Some(t) => (false, t.owned_mutex_len > 0),
                }
            };
            if done {
                break;
            }
            let now = hal::now_us();
            if now >= deadline_us && (!holding_mutex || now >= hard_deadline_us) {
                let _g = SCHED_LOCK.lock();
                let sched = unsafe { &mut *SCHED.0.get() };
                if let Some(t) = sched
                    .tasks
                    .iter_mut()
                    .find(|t| t.id == id && t.state != TaskState::Terminated)
                {
                    t.state = TaskState::Terminated;
                    NEED_REAP.store(true, Ordering::Release);
                }
                break;
            }
            sleep_until_us(now.saturating_add(1_000));
        }
    }

    reap_terminated();
    Ok(())
}

/// Reclaim stacks of terminated tasks safely in normal (non-ISR) task context.
///
/// Uses a fixed stack-allocated array (`MAX_TASKS`) so ZERO heap allocations occur
/// under `SCHED_LOCK`. If `IDLE` (`PRIO_IDLE`) detaches terminated stacks, it
/// temporarily inherits `PRIO_HIGH` while draining `to_free` outside `SCHED_LOCK`
/// to prevent priority-inversion pinning (proven in `specs/tla/DeferredReap.tla`).
pub fn reap_terminated() {
    if !NEED_REAP.load(Ordering::Acquire) {
        return;
    }
    let mut to_free: [Option<(*mut u8, Layout)>; MAX_TASKS] = [None; MAX_TASKS];
    let mut free_count: usize = 0;
    let mut boosted_idle = false;
    {
        let _g = SCHED_LOCK.lock();
        let sched = unsafe { &mut *SCHED.0.get() };
        let curr_id = sched.tasks.get(sched.current_idx).map(|t| t.id);

        let mut i = 0;
        while i < sched.tasks.len() {
            if sched.tasks[i].state == TaskState::Terminated && Some(sched.tasks[i].id) != curr_id {
                let removed = sched.tasks.remove(i);
                if !removed.stack_ptr.is_null() && free_count < MAX_TASKS {
                    to_free[free_count] = Some((removed.stack_ptr, removed.stack_layout));
                    free_count += 1;
                }
                if i < sched.current_idx {
                    sched.current_idx -= 1;
                }
            } else {
                i += 1;
            }
        }

        if free_count > 0 {
            if let Some(curr) = sched.tasks.get_mut(sched.current_idx) {
                if curr.base_priority == PRIO_IDLE {
                    curr.reap_boost = true;
                    if curr.priority < PRIO_HIGH {
                        curr.priority = PRIO_HIGH;
                    }
                    boosted_idle = true;
                }
            }
        }

        let any_left = sched
            .tasks
            .iter()
            .any(|t| t.state == TaskState::Terminated);
        if !any_left {
            NEED_REAP.store(false, Ordering::Release);
        }
    }

    for entry in to_free.iter().take(free_count) {
        if let Some((ptr, layout)) = *entry {
            unsafe { dealloc(ptr, layout) };
        }
    }

    if boosted_idle {
        let _g = SCHED_LOCK.lock();
        let sched = unsafe { &mut *SCHED.0.get() };
        let curr_idx = sched.current_idx;
        if let Some(curr) = sched.tasks.get_mut(curr_idx) {
            curr.reap_boost = false;
            recompute_effective_priority(sched, curr_idx);
        }
    }
}

/// Return a snapshot of all live tasks for `ps`.
pub fn snapshot() -> Vec<TaskSnapshot> {
    reap_terminated();
    let _g = SCHED_LOCK.lock();
    let sched = unsafe { &*SCHED.0.get() };
    sched
        .tasks
        .iter()
        .filter(|t| t.state != TaskState::Terminated)
        .map(|t| TaskSnapshot {
            id: t.id,
            name: t.name.clone(),
            priority: t.priority,
            state: t.state,
            cpu_ticks: t.cpu_ticks,
            switches_in: t.switches_in,
            stack_used: t.stack_used_bytes(),
            stack_size: t.stack_size,
            protected: t.protected,
        })
        .collect()
}

/// Core non-allocating preemptive scheduler invoked directly from the trap handler.
///
/// Receives `current_sp` of the interrupted/yielding task and returns the `saved_sp`
/// of the task to resume after `mret`.
pub fn schedule_from_trap(current_sp: usize, reason: ReschedReason) -> usize {
    let sched = unsafe { &mut *SCHED.0.get() };
    if !sched.started || sched.tasks.is_empty() {
        return current_sp;
    }

    let curr_idx = sched.current_idx;
    sched.tasks[curr_idx].saved_sp = current_sp;

    if sched.tasks[curr_idx].state == TaskState::Running {
        sched.tasks[curr_idx].state = TaskState::Ready;
    }

    if reason == ReschedReason::TimerTick {
        sched.ticks += 1;
        sched.tasks[curr_idx].cpu_ticks += 1;
        if sched.tasks[curr_idx].slice_remaining > 0 {
            sched.tasks[curr_idx].slice_remaining -= 1;
        }
    }

    // Wake any sleeping or IPC-waiting tasks whose deadline has elapsed
    let now_us = hal::now_us();
    for t in &mut sched.tasks {
        match t.state {
            TaskState::Sleeping(wake_us) | TaskState::BlockedIpc(wake_us) => {
                if now_us >= wake_us {
                    t.state = TaskState::Ready;
                }
            }
            _ => {}
        }
    }

    // Find highest priority among all Ready tasks
    let mut max_prio: u8 = 0;
    let mut found_any = false;
    for t in &sched.tasks {
        if t.state == TaskState::Ready {
            if !found_any || t.priority > max_prio {
                max_prio = t.priority;
                found_any = true;
            }
        }
    }

    if !found_any {
        // Fallback: keep current (idle task should always be Ready)
        sched.tasks[curr_idx].state = TaskState::Running;
        return current_sp;
    }

    // Keep current task running if it still has slice remaining, is highest priority,
    // and did not explicitly yield
    let keep_current = sched.tasks[curr_idx].state == TaskState::Ready
        && sched.tasks[curr_idx].priority == max_prio
        && sched.tasks[curr_idx].slice_remaining > 0
        && reason != ReschedReason::ExplicitYield;

    let next_idx = if keep_current {
        curr_idx
    } else {
        // Round-robin pick starting after `curr_idx` among tasks with `max_prio`
        let n = sched.tasks.len();
        let mut pick = curr_idx;
        for offset in 1..=n {
            let idx = (curr_idx + offset) % n;
            if sched.tasks[idx].state == TaskState::Ready && sched.tasks[idx].priority == max_prio {
                pick = idx;
                break;
            }
        }
        pick
    };

    sched.current_idx = next_idx;
    sched.tasks[next_idx].state = TaskState::Running;

    if next_idx != curr_idx || sched.tasks[next_idx].slice_remaining == 0 {
        sched.tasks[next_idx].slice_remaining = DEFAULT_SLICE_TICKS;
    }
    let prev_tid = sched.tasks[curr_idx].id as u8;
    let next_tid = sched.tasks[next_idx].id as u16;
    if reason == ReschedReason::TimerTick {
        crate::trace::record_tick(prev_tid, next_tid);
    }
    if next_idx != curr_idx {
        sched.total_switches += 1;
        sched.tasks[next_idx].switches_in += 1;
        crate::trace::record_switch(prev_tid, next_tid, reason as u8);
    }

    sched.tasks[next_idx].saved_sp
}

/// Start the preemptive scheduler by jumping into the highest-priority Ready task.
/// Never returns.
pub(crate) fn start_scheduler() -> ! {
    let first_sp = {
        let _g = SCHED_LOCK.lock();
        let sched = unsafe { &mut *SCHED.0.get() };

        // Pick highest priority ready task (typically Shell)
        let mut best_idx = 0usize;
        let mut best_prio = 0u8;
        for (i, t) in sched.tasks.iter().enumerate() {
            if t.state == TaskState::Ready && t.priority >= best_prio {
                best_prio = t.priority;
                best_idx = i;
            }
        }
        sched.started = true;
        SCHED_STARTED.store(true, Ordering::Release);
        sched.current_idx = best_idx;
        sched.tasks[best_idx].state = TaskState::Running;
        sched.tasks[best_idx].slice_remaining = DEFAULT_SLICE_TICKS;
        sched.tasks[best_idx].switches_in = 1;
        sched.tasks[best_idx].saved_sp
    };

    hal::start_first_task(first_sp)
}
