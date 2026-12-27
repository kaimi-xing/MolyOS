//! `moly-osal` — Chip-agnostic C-RTOS Operating System Abstraction Layer (OSAL)
//! built directly on top of `moly-core`'s 1000 Hz preemptive scheduler & dynamic heap.
//!
//! Designed so any board BSP that integrates a vendor C binary library (such as
//! Espressif Wi-Fi/BLE blobs on ESP32-C3/C6/S3, Bouffalo BL616, Realtek RTL8720,
//! or Nordic SoftDevice) does NOT need to re-implement FreeRTOS-style OS primitives
//! from scratch.
//!
//! Provided chip-agnostic primitives (zero chip/PAC/arch dependencies):
//! - C heap shims (`malloc`, `free`, `calloc`, `realloc`, `zalloc`)
//! - Core C string/time/sleep/assert shims (`strdup`, `strnlen`, `strrchr`, `atoi`,
//!   `strcasecmp`, `strncasecmp`, `gettimeofday`, `random`, `sleep`, `usleep`)
//! - 0%-CPU blocking Counting Semaphores (+ ISR-safe variants)
//! - Recursive & Non-Recursive Mutexes
//! - Byte-copy Ring Queues (+ ISR-safe variants)
//! - Event Groups
//! - Per-task Thread Semaphores
//! - Dedicated Software Timer Wheel (`sw_timer_*`)
//! - C-ABI Task Spawn / Delete / Delay helpers

#![no_std]

extern crate alloc;

use alloc::alloc::{alloc, dealloc};
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::alloc::Layout;
use core::ffi::{c_char, c_int, c_ulong, c_void};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use moly_core::hal;
use moly_core::println;
use moly_core::sync::IrqSpinLock;
use moly_core::task;

// ---------------------------------------------------------------------------
// 0. Optional Board ISR Deferred-Yield Hook
// ---------------------------------------------------------------------------

static ISR_YIELD_HOOK: AtomicUsize = AtomicUsize::new(0);

/// Register a board callback invoked when an `*_from_isr` wakeup unblocks a higher-priority task.
pub fn register_isr_yield_hook(hook: fn()) {
    ISR_YIELD_HOOK.store(hook as usize, Ordering::Release);
}

#[inline]
fn request_isr_yield() {
    let f = ISR_YIELD_HOOK.load(Ordering::Acquire);
    if f != 0 {
        let hook: fn() = unsafe { core::mem::transmute(f) };
        hook();
    }
}

// ---------------------------------------------------------------------------
// 1. C Heap Allocator Shims (8-byte aligned header on Moly OS dynamic heap)
// ---------------------------------------------------------------------------

const HEAP_HDR_SIZE: usize = 8;
const HEAP_MAGIC: u32 = 0x4D4F_4C59; // "MOLY"

#[repr(C, align(8))]
struct AllocHeader {
    size: u32,
    magic: u32,
}

#[no_mangle]
pub unsafe extern "C" fn malloc(size: usize) -> *mut c_void {
    let req = size.max(1);
    let total = match req.checked_add(HEAP_HDR_SIZE) {
        Some(n) => n,
        None => return core::ptr::null_mut(),
    };
    let layout = match Layout::from_size_align(total, 8) {
        Ok(l) => l,
        Err(_) => return core::ptr::null_mut(),
    };
    let raw = alloc(layout);
    if raw.is_null() {
        return core::ptr::null_mut();
    }
    let hdr = raw as *mut AllocHeader;
    (*hdr).size = req as u32;
    (*hdr).magic = HEAP_MAGIC;
    raw.add(HEAP_HDR_SIZE) as *mut c_void
}

#[no_mangle]
pub unsafe extern "C" fn free(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    let raw = (ptr as *mut u8).sub(HEAP_HDR_SIZE);
    let hdr = raw as *mut AllocHeader;
    if (*hdr).magic != HEAP_MAGIC {
        // Guard against invalid/double free
        return;
    }
    let req = (*hdr).size as usize;
    (*hdr).magic = 0;
    if let Ok(layout) = Layout::from_size_align(req + HEAP_HDR_SIZE, 8) {
        dealloc(raw, layout);
    }
}

#[no_mangle]
pub unsafe extern "C" fn calloc(n: usize, size: usize) -> *mut c_void {
    let total = match n.checked_mul(size) {
        Some(t) => t,
        None => return core::ptr::null_mut(),
    };
    let p = malloc(total);
    if !p.is_null() && total > 0 {
        core::ptr::write_bytes(p as *mut u8, 0, total);
    }
    p
}

#[no_mangle]
pub unsafe extern "C" fn realloc(ptr: *mut c_void, new_size: usize) -> *mut c_void {
    if ptr.is_null() {
        return malloc(new_size);
    }
    if new_size == 0 {
        free(ptr);
        return core::ptr::null_mut();
    }
    let raw = (ptr as *mut u8).sub(HEAP_HDR_SIZE);
    let hdr = raw as *const AllocHeader;
    if (*hdr).magic != HEAP_MAGIC {
        return core::ptr::null_mut();
    }
    let old_size = (*hdr).size as usize;
    let new_ptr = malloc(new_size);
    if new_ptr.is_null() {
        return core::ptr::null_mut();
    }
    core::ptr::copy_nonoverlapping(ptr as *const u8, new_ptr as *mut u8, old_size.min(new_size));
    free(ptr);
    new_ptr
}

pub unsafe extern "C" fn zalloc(size: usize) -> *mut c_void {
    calloc(1, size)
}

pub unsafe extern "C" fn malloc_u32(size: u32) -> *mut c_void {
    malloc(size as usize)
}

// ---------------------------------------------------------------------------
// 2. Standard C Library, Monotonic Time & RNG Shims
// ---------------------------------------------------------------------------

#[no_mangle]
pub unsafe extern "C" fn random() -> c_ulong {
    hal::hw_rand_u32() as c_ulong
}

pub unsafe fn fill_random(buf: *mut c_void, len: usize) {
    if buf.is_null() || len == 0 {
        return;
    }
    let out = core::slice::from_raw_parts_mut(buf as *mut u8, len);
    let mut i = 0;
    while i < len {
        let word = hal::hw_rand_u32().to_le_bytes();
        for b in word {
            if i < len {
                out[i] = b;
                i += 1;
            }
        }
    }
}

#[repr(C)]
pub struct TimeVal {
    pub tv_sec: i64,
    pub tv_usec: i32,
}

#[no_mangle]
pub unsafe extern "C" fn gettimeofday(tv: *mut TimeVal, _tz: *mut c_void) -> c_int {
    if !tv.is_null() {
        let us = hal::now_us();
        (*tv).tv_sec = (us / 1_000_000) as i64;
        (*tv).tv_usec = (us % 1_000_000) as i32;
    }
    0
}

#[no_mangle]
pub unsafe extern "C" fn strdup(s: *const c_char) -> *mut c_char {
    if s.is_null() {
        return core::ptr::null_mut();
    }
    let mut len = 0usize;
    while *s.add(len) != 0 {
        len += 1;
    }
    let dst = malloc(len + 1) as *mut c_char;
    if !dst.is_null() {
        core::ptr::copy_nonoverlapping(s, dst, len + 1);
    }
    dst
}

#[no_mangle]
pub unsafe extern "C" fn strnlen(s: *const c_char, maxlen: usize) -> usize {
    if s.is_null() {
        return 0;
    }
    let mut i = 0;
    while i < maxlen && *s.add(i) != 0 {
        i += 1;
    }
    i
}

#[no_mangle]
pub unsafe extern "C" fn strrchr(s: *const c_char, c: c_int) -> *mut c_char {
    if s.is_null() {
        return core::ptr::null_mut();
    }
    let target = (c as u8) as c_char;
    let mut last: *const c_char = core::ptr::null();
    let mut p = s;
    loop {
        if *p == target {
            last = p;
        }
        if *p == 0 {
            break;
        }
        p = p.add(1);
    }
    last as *mut c_char
}

#[no_mangle]
pub unsafe extern "C" fn atoi(s: *const c_char) -> c_int {
    if s.is_null() {
        return 0;
    }
    let mut p = s as *const u8;
    while *p == b' ' || *p == b'\t' || *p == b'\n' || *p == b'\r' {
        p = p.add(1);
    }
    let mut neg = false;
    if *p == b'-' {
        neg = true;
        p = p.add(1);
    } else if *p == b'+' {
        p = p.add(1);
    }
    let mut acc: i32 = 0;
    while *p >= b'0' && *p <= b'9' {
        acc = acc.wrapping_mul(10).wrapping_add((*p - b'0') as i32);
        p = p.add(1);
    }
    if neg {
        acc.wrapping_neg()
    } else {
        acc
    }
}

#[inline]
fn to_lower(b: u8) -> u8 {
    if b >= b'A' && b <= b'Z' {
        b + 32
    } else {
        b
    }
}

#[no_mangle]
pub unsafe extern "C" fn strcasecmp(a: *const c_char, b: *const c_char) -> c_int {
    let mut pa = a as *const u8;
    let mut pb = b as *const u8;
    loop {
        let ca = to_lower(*pa);
        let cb = to_lower(*pb);
        if ca != cb || ca == 0 {
            return (ca as i32) - (cb as i32);
        }
        pa = pa.add(1);
        pb = pb.add(1);
    }
}

#[no_mangle]
pub unsafe extern "C" fn strncasecmp(a: *const c_char, b: *const c_char, n: usize) -> c_int {
    let mut pa = a as *const u8;
    let mut pb = b as *const u8;
    for _ in 0..n {
        let ca = to_lower(*pa);
        let cb = to_lower(*pb);
        if ca != cb || ca == 0 {
            return (ca as i32) - (cb as i32);
        }
        pa = pa.add(1);
        pb = pb.add(1);
    }
    0
}

#[no_mangle]
pub unsafe extern "C" fn mktime(_tm: *mut c_void) -> i64 {
    0
}

#[no_mangle]
pub unsafe extern "C" fn fopen(_path: *const c_char, _mode: *const c_char) -> *mut c_void {
    core::ptr::null_mut()
}

#[no_mangle]
pub unsafe extern "C" fn fclose(_stream: *mut c_void) -> c_int {
    0
}

#[no_mangle]
pub unsafe extern "C" fn fgets(
    _s: *mut c_char,
    _size: c_int,
    _stream: *mut c_void,
) -> *mut c_char {
    core::ptr::null_mut()
}

#[no_mangle]
pub unsafe extern "C" fn fwrite(
    _ptr: *const c_void,
    _size: usize,
    _nmemb: usize,
    _stream: *mut c_void,
) -> usize {
    0
}

#[no_mangle]
pub unsafe extern "C" fn __assert_func(
    file: *const c_char,
    line: c_int,
    func: *const c_char,
    expr: *const c_char,
) -> ! {
    let f = cstr_or(file, "?");
    let fn_name = cstr_or(func, "?");
    let e = cstr_or(expr, "?");
    println!("\n[osal] C ASSERT FAILED: {}:{} ({}) -> {}", f, line, fn_name, e);
    panic!("C library assertion failed");
}

#[no_mangle]
pub unsafe extern "C" fn putchar(_c: c_int) -> c_int {
    0
}

#[no_mangle]
pub unsafe extern "C" fn puts(_s: *const c_char) -> c_int {
    0
}

#[no_mangle]
pub unsafe extern "C" fn sleep(secs: u32) -> u32 {
    let wake = hal::now_us().saturating_add((secs as u64).saturating_mul(1_000_000));
    task::sleep_until_us(wake);
    0
}

#[no_mangle]
pub unsafe extern "C" fn usleep(usec: u32) -> c_int {
    if usec >= 1000 {
        let wake = hal::now_us().saturating_add(usec as u64);
        task::sleep_until_us(wake);
    } else if usec > 0 {
        let deadline = hal::now_us().saturating_add(usec as u64);
        while hal::now_us() < deadline {
            core::hint::spin_loop();
        }
    }
    0
}

pub unsafe fn cstr_or<'a>(p: *const c_char, fallback: &'a str) -> &'a str {
    if p.is_null() {
        return fallback;
    }
    let len = strnlen(p, 64);
    let bytes = core::slice::from_raw_parts(p as *const u8, len);
    core::str::from_utf8(bytes).unwrap_or(fallback)
}

// ---------------------------------------------------------------------------
// 3. Tick / Deadline Helper (Moly OS tick = 1000 Hz = 1 ms)
// ---------------------------------------------------------------------------

#[inline]
fn ticks_to_deadline_us(block_time_tick: u32) -> u64 {
    if block_time_tick == 0 {
        0
    } else if block_time_tick == u32::MAX {
        u64::MAX
    } else {
        hal::now_us().saturating_add((block_time_tick as u64).saturating_mul(1_000))
    }
}

// ---------------------------------------------------------------------------
// 4. Counting Semaphore (0%-CPU Blocking + ISR Safe)
// ---------------------------------------------------------------------------

pub struct Semaphore {
    max: u32,
    count: u32,
}

pub unsafe extern "C" fn semphr_create(max: u32, init: u32) -> *mut c_void {
    let sem = Box::new(IrqSpinLock::new(Semaphore {
        max: max.max(1),
        count: init.min(max.max(1)),
    }));
    Box::into_raw(sem) as *mut c_void
}

pub unsafe extern "C" fn semphr_delete(semphr: *mut c_void) {
    if !semphr.is_null() {
        drop(Box::from_raw(semphr as *mut IrqSpinLock<Semaphore>));
    }
}

pub unsafe extern "C" fn semphr_take(semphr: *mut c_void, block_time_tick: u32) -> i32 {
    if semphr.is_null() {
        return 0;
    }
    let lock = &*(semphr as *const IrqSpinLock<Semaphore>);
    let deadline = ticks_to_deadline_us(block_time_tick);
    let ok = task::wait_event_until(deadline, || {
        let mut s = lock.lock();
        if s.count > 0 {
            s.count -= 1;
            true
        } else {
            false
        }
    });
    if ok { 1 } else { 0 }
}

pub unsafe extern "C" fn semphr_give(semphr: *mut c_void) -> i32 {
    if semphr.is_null() {
        return 0;
    }
    let lock = &*(semphr as *const IrqSpinLock<Semaphore>);
    let ok = {
        let mut s = lock.lock();
        if s.count < s.max {
            s.count += 1;
            true
        } else {
            false
        }
    };
    if ok {
        task::notify_event();
        1
    } else {
        0
    }
}

pub unsafe extern "C" fn semphr_take_from_isr(semphr: *mut c_void, hptw: *mut c_void) -> i32 {
    if !hptw.is_null() {
        *(hptw as *mut i32) = 0;
    }
    if semphr.is_null() {
        return 0;
    }
    let lock = &*(semphr as *const IrqSpinLock<Semaphore>);
    let mut s = lock.lock();
    if s.count > 0 {
        s.count -= 1;
        1
    } else {
        0
    }
}

pub unsafe extern "C" fn semphr_give_from_isr(semphr: *mut c_void, hptw: *mut c_void) -> i32 {
    if !hptw.is_null() {
        *(hptw as *mut i32) = 0;
    }
    if semphr.is_null() {
        return 0;
    }
    let lock = &*(semphr as *const IrqSpinLock<Semaphore>);
    let ok = {
        let mut s = lock.lock();
        if s.count < s.max {
            s.count += 1;
            true
        } else {
            false
        }
    };
    if ok {
        if task::notify_event_from_irq() {
            if !hptw.is_null() {
                *(hptw as *mut i32) = 1;
            }
            request_isr_yield();
        }
        1
    } else {
        0
    }
}

// ---------------------------------------------------------------------------
// 5. Recursive / Non-Recursive Mutex
// ---------------------------------------------------------------------------

struct MutexInner {
    owner: usize,
    depth: u32,
    recursive: bool,
}

pub unsafe extern "C" fn mutex_create() -> *mut c_void {
    let m = Box::new(IrqSpinLock::new(MutexInner {
        owner: 0,
        depth: 0,
        recursive: false,
    }));
    Box::into_raw(m) as *mut c_void
}

pub unsafe extern "C" fn recursive_mutex_create() -> *mut c_void {
    let m = Box::new(IrqSpinLock::new(MutexInner {
        owner: 0,
        depth: 0,
        recursive: true,
    }));
    Box::into_raw(m) as *mut c_void
}

pub unsafe extern "C" fn mutex_delete(mutex: *mut c_void) {
    if !mutex.is_null() {
        drop(Box::from_raw(mutex as *mut IrqSpinLock<MutexInner>));
    }
}

pub unsafe extern "C" fn mutex_lock(mutex: *mut c_void) -> i32 {
    if mutex.is_null() {
        return 0;
    }
    let lock = &*(mutex as *const IrqSpinLock<MutexInner>);
    let tid = task::current_task_id().max(1);
    let ok = task::wait_event_until(u64::MAX, || {
        let mut m = lock.lock();
        if m.depth == 0 || (m.recursive && m.owner == tid) {
            m.owner = tid;
            m.depth += 1;
            true
        } else {
            false
        }
    });
    if ok { 1 } else { 0 }
}

pub unsafe extern "C" fn mutex_unlock(mutex: *mut c_void) -> i32 {
    if mutex.is_null() {
        return 0;
    }
    let lock = &*(mutex as *const IrqSpinLock<MutexInner>);
    let released = {
        let mut m = lock.lock();
        if m.depth > 0 {
            m.depth -= 1;
            if m.depth == 0 {
                m.owner = 0;
                true
            } else {
                false
            }
        } else {
            false
        }
    };
    if released {
        task::notify_event();
    }
    1
}

// ---------------------------------------------------------------------------
// 6. Byte-Copy Ring Queue (FreeRTOS Queue Compatible + ISR Safe)
// ---------------------------------------------------------------------------

pub struct ConcurrentQueue {
    cap: usize,
    item_size: usize,
    buf: Vec<u8>,
    head: usize,
    tail: usize,
    count: usize,
}

impl ConcurrentQueue {
    fn new(cap: usize, item_size: usize) -> Self {
        let cap = cap.max(1);
        let item_size = item_size.max(1);
        Self {
            cap,
            item_size,
            buf: vec![0u8; cap * item_size],
            head: 0,
            tail: 0,
            count: 0,
        }
    }

    unsafe fn try_push_back(&mut self, item: *const u8) -> bool {
        if self.count >= self.cap {
            return false;
        }
        let off = self.tail * self.item_size;
        core::ptr::copy_nonoverlapping(item, self.buf.as_mut_ptr().add(off), self.item_size);
        self.tail = (self.tail + 1) % self.cap;
        self.count += 1;
        true
    }

    unsafe fn try_push_front(&mut self, item: *const u8) -> bool {
        if self.count >= self.cap {
            return false;
        }
        self.head = if self.head == 0 {
            self.cap - 1
        } else {
            self.head - 1
        };
        let off = self.head * self.item_size;
        core::ptr::copy_nonoverlapping(item, self.buf.as_mut_ptr().add(off), self.item_size);
        self.count += 1;
        true
    }

    unsafe fn try_pop(&mut self, out: *mut u8) -> bool {
        if self.count == 0 {
            return false;
        }
        let off = self.head * self.item_size;
        core::ptr::copy_nonoverlapping(self.buf.as_ptr().add(off), out, self.item_size);
        self.head = (self.head + 1) % self.cap;
        self.count -= 1;
        true
    }
}

pub unsafe extern "C" fn queue_create_raw(queue_len: u32, item_size: u32) -> *mut c_void {
    let q = Box::new(IrqSpinLock::new(ConcurrentQueue::new(
        queue_len as usize,
        item_size as usize,
    )));
    Box::into_raw(q) as *mut c_void
}

pub unsafe extern "C" fn queue_delete(queue: *mut c_void) {
    if !queue.is_null() {
        drop(Box::from_raw(queue as *mut IrqSpinLock<ConcurrentQueue>));
    }
}

pub unsafe extern "C" fn queue_send(
    queue: *mut c_void,
    item: *mut c_void,
    block_time_tick: u32,
) -> i32 {
    if queue.is_null() || item.is_null() {
        return 0;
    }
    let lock = &*(queue as *const IrqSpinLock<ConcurrentQueue>);
    let deadline = ticks_to_deadline_us(block_time_tick);
    let ok = task::wait_event_until(deadline, || lock.lock().try_push_back(item as *const u8));
    if ok {
        task::notify_event();
        1
    } else {
        0
    }
}

pub unsafe extern "C" fn queue_send_to_front(
    queue: *mut c_void,
    item: *mut c_void,
    block_time_tick: u32,
) -> i32 {
    if queue.is_null() || item.is_null() {
        return 0;
    }
    let lock = &*(queue as *const IrqSpinLock<ConcurrentQueue>);
    let deadline = ticks_to_deadline_us(block_time_tick);
    let ok = task::wait_event_until(deadline, || lock.lock().try_push_front(item as *const u8));
    if ok {
        task::notify_event();
        1
    } else {
        0
    }
}

pub unsafe extern "C" fn queue_send_from_isr(
    queue: *mut c_void,
    item: *mut c_void,
    hptw: *mut c_void,
) -> i32 {
    if !hptw.is_null() {
        *(hptw as *mut i32) = 0;
    }
    if queue.is_null() || item.is_null() {
        return 0;
    }
    let lock = &*(queue as *const IrqSpinLock<ConcurrentQueue>);
    let ok = lock.lock().try_push_back(item as *const u8);
    if ok {
        if task::notify_event_from_irq() {
            if !hptw.is_null() {
                *(hptw as *mut i32) = 1;
            }
            request_isr_yield();
        }
        1
    } else {
        0
    }
}

pub unsafe extern "C" fn queue_recv(
    queue: *mut c_void,
    item: *mut c_void,
    block_time_tick: u32,
) -> i32 {
    if queue.is_null() || item.is_null() {
        return 0;
    }
    let lock = &*(queue as *const IrqSpinLock<ConcurrentQueue>);
    let deadline = ticks_to_deadline_us(block_time_tick);
    let ok = task::wait_event_until(deadline, || lock.lock().try_pop(item as *mut u8));
    if ok {
        task::notify_event();
        1
    } else {
        0
    }
}

pub unsafe extern "C" fn queue_recv_from_isr(
    queue: *mut c_void,
    item: *mut c_void,
    hptw: *mut c_void,
) -> i32 {
    if !hptw.is_null() {
        *(hptw as *mut i32) = 0;
    }
    if queue.is_null() || item.is_null() {
        return 0;
    }
    let lock = &*(queue as *const IrqSpinLock<ConcurrentQueue>);
    let ok = lock.lock().try_pop(item as *mut u8);
    if ok {
        if task::notify_event_from_irq() {
            if !hptw.is_null() {
                *(hptw as *mut i32) = 1;
            }
            request_isr_yield();
        }
        1
    } else {
        0
    }
}

pub unsafe extern "C" fn queue_msg_waiting(queue: *mut c_void) -> u32 {
    if queue.is_null() {
        return 0;
    }
    let lock = &*(queue as *const IrqSpinLock<ConcurrentQueue>);
    lock.lock().count as u32
}

// ---------------------------------------------------------------------------
// 7. Event Groups
// ---------------------------------------------------------------------------

pub unsafe extern "C" fn event_group_create() -> *mut c_void {
    Box::into_raw(Box::new(IrqSpinLock::new(0u32))) as *mut c_void
}

pub unsafe extern "C" fn event_group_delete(event: *mut c_void) {
    if !event.is_null() {
        drop(Box::from_raw(event as *mut IrqSpinLock<u32>));
    }
}

pub unsafe extern "C" fn event_group_set_bits(event: *mut c_void, bits: u32) -> u32 {
    if event.is_null() {
        return 0;
    }
    let lock = &*(event as *const IrqSpinLock<u32>);
    let val = {
        let mut g = lock.lock();
        *g |= bits;
        *g
    };
    task::notify_event();
    val
}

pub unsafe extern "C" fn event_group_clear_bits(event: *mut c_void, bits: u32) -> u32 {
    if event.is_null() {
        return 0;
    }
    let lock = &*(event as *const IrqSpinLock<u32>);
    let mut g = lock.lock();
    let old = *g;
    *g &= !bits;
    old
}

pub unsafe extern "C" fn event_group_wait_bits(
    event: *mut c_void,
    bits_to_wait_for: u32,
    clear_on_exit: c_int,
    wait_for_all_bits: c_int,
    block_time_tick: u32,
) -> u32 {
    if event.is_null() {
        return 0;
    }
    let lock = &*(event as *const IrqSpinLock<u32>);
    let deadline = ticks_to_deadline_us(block_time_tick);
    let mut result = 0u32;
    let _ = task::wait_event_until(deadline, || {
        let mut g = lock.lock();
        let matched = if wait_for_all_bits != 0 {
            (*g & bits_to_wait_for) == bits_to_wait_for
        } else {
            (*g & bits_to_wait_for) != 0
        };
        if matched {
            result = *g;
            if clear_on_exit != 0 {
                *g &= !bits_to_wait_for;
            }
            true
        } else {
            result = *g;
            false
        }
    });
    result
}

// ---------------------------------------------------------------------------
// 8. Per-Task Thread Semaphore Table
// ---------------------------------------------------------------------------

const MAX_THREAD_SEMS: usize = 24;
static THREAD_SEMS: IrqSpinLock<[(usize, usize); MAX_THREAD_SEMS]> =
    IrqSpinLock::new([(0, 0); MAX_THREAD_SEMS]);

pub unsafe extern "C" fn thread_semphr_get() -> *mut c_void {
    let tid = task::current_task_id().max(1);
    {
        let tbl = THREAD_SEMS.lock();
        for &(id, ptr) in tbl.iter() {
            if id == tid && ptr != 0 {
                return ptr as *mut c_void;
            }
        }
    }
    let sem = semphr_create(1, 0);
    let mut tbl = THREAD_SEMS.lock();
    for slot in tbl.iter_mut() {
        if slot.0 == 0 || slot.0 == tid {
            *slot = (tid, sem as usize);
            return sem;
        }
    }
    sem
}

pub fn cleanup_thread_semphrs() {
    let mut to_free = [0usize; MAX_THREAD_SEMS];
    let mut n = 0;
    {
        let mut tbl = THREAD_SEMS.lock();
        for slot in tbl.iter_mut() {
            if slot.1 != 0 {
                to_free[n] = slot.1;
                n += 1;
                *slot = (0, 0);
            }
        }
    }
    for &ptr in &to_free[..n] {
        unsafe { semphr_delete(ptr as *mut c_void) };
    }
}

// ---------------------------------------------------------------------------
// 9. Dedicated Software Timer Wheel (0%-CPU Event-Driven Background Task)
// ---------------------------------------------------------------------------

const MAX_SW_TIMERS: usize = 48;

#[derive(Clone, Copy)]
struct SwTimerSlot {
    ptr: usize,
    func: Option<unsafe extern "C" fn(*mut c_void)>,
    arg: usize,
    expire_us: u64,
    period_us: u64,
    active: bool,
}

impl SwTimerSlot {
    const fn empty() -> Self {
        Self {
            ptr: 0,
            func: None,
            arg: 0,
            expire_us: 0,
            period_us: 0,
            active: false,
        }
    }
}

struct TimerTable {
    slots: [SwTimerSlot; MAX_SW_TIMERS],
    generation: u32,
}

impl TimerTable {
    const fn new() -> Self {
        Self {
            slots: [SwTimerSlot::empty(); MAX_SW_TIMERS],
            generation: 0,
        }
    }
}

static SW_TIMERS: IrqSpinLock<TimerTable> = IrqSpinLock::new(TimerTable::new());
static TIMER_TASK_RUNNING: AtomicBool = AtomicBool::new(false);

pub fn ensure_timer_task(task_name: &'static str) {
    let saved = hal::irq_save_disable();
    let already = TIMER_TASK_RUNNING.load(Ordering::Acquire);
    if !already {
        TIMER_TASK_RUNNING.store(true, Ordering::Release);
    }
    hal::irq_restore(saved);
    if already {
        return;
    }
    let _ = task::spawn_fn(task_name, task::PRIO_REALTIME, 4096, || {
        loop {
            let now = hal::now_us();
            let mut due_fn: Option<(unsafe extern "C" fn(*mut c_void), usize)> = None;
            let mut next_wake = now.saturating_add(250_000);
            let seen_gen;

            {
                let mut tbl = SW_TIMERS.lock();
                seen_gen = tbl.generation;
                for slot in tbl.slots.iter_mut() {
                    if slot.ptr == 0 || !slot.active {
                        continue;
                    }
                    if slot.expire_us <= now {
                        if let Some(f) = slot.func {
                            due_fn = Some((f, slot.arg));
                        }
                        if slot.period_us > 0 {
                            slot.expire_us = now.saturating_add(slot.period_us);
                        } else {
                            slot.active = false;
                        }
                        break;
                    } else if slot.expire_us < next_wake {
                        next_wake = slot.expire_us;
                    }
                }
            }

            if let Some((f, arg)) = due_fn {
                // Execute callback strictly outside lock so re-entrant arm/disarm never deadlocks
                unsafe { f(arg as *mut c_void) };
                continue;
            }

            // Sleep with 0% CPU until next timer expires or any timer is armed/updated
            let _ = task::wait_event_until(next_wake, || {
                let tbl = SW_TIMERS.lock();
                tbl.generation != seen_gen
            });
        }
    });
}

pub fn disarm_all_timers() {
    let mut tbl = SW_TIMERS.lock();
    for slot in tbl.slots.iter_mut() {
        slot.active = false;
    }
    tbl.generation = tbl.generation.wrapping_add(1);
}

pub unsafe extern "C" fn sw_timer_setfn(
    ptimer: *mut c_void,
    pfunction: *mut c_void,
    parg: *mut c_void,
) {
    if ptimer.is_null() {
        return;
    }
    let key = ptimer as usize;
    let func: Option<unsafe extern "C" fn(*mut c_void)> = if pfunction.is_null() {
        None
    } else {
        Some(core::mem::transmute(pfunction))
    };

    let mut tbl = SW_TIMERS.lock();
    for slot in tbl.slots.iter_mut() {
        if slot.ptr == key {
            slot.func = func;
            slot.arg = parg as usize;
            return;
        }
    }
    for slot in tbl.slots.iter_mut() {
        if slot.ptr == 0 {
            *slot = SwTimerSlot {
                ptr: key,
                func,
                arg: parg as usize,
                expire_us: 0,
                period_us: 0,
                active: false,
            };
            return;
        }
    }
}

pub unsafe extern "C" fn sw_timer_arm_us(ptimer: *mut c_void, us: u32, repeat: bool) {
    if ptimer.is_null() {
        return;
    }
    let key = ptimer as usize;
    let delay = (us as u64).max(200);
    let now = hal::now_us();

    {
        let mut tbl = SW_TIMERS.lock();
        for slot in tbl.slots.iter_mut() {
            if slot.ptr == key {
                slot.expire_us = now.saturating_add(delay);
                slot.period_us = if repeat { delay } else { 0 };
                slot.active = true;
                tbl.generation = tbl.generation.wrapping_add(1);
                break;
            }
        }
    }
    let _ = task::notify_event_from_irq();
}

pub unsafe extern "C" fn sw_timer_arm_ms(ptimer: *mut c_void, tmout_ms: u32, repeat: bool) {
    sw_timer_arm_us(ptimer, tmout_ms.saturating_mul(1_000), repeat);
}

pub unsafe extern "C" fn sw_timer_disarm(ptimer: *mut c_void) {
    if ptimer.is_null() {
        return;
    }
    let key = ptimer as usize;
    let mut tbl = SW_TIMERS.lock();
    for slot in tbl.slots.iter_mut() {
        if slot.ptr == key {
            slot.active = false;
            tbl.generation = tbl.generation.wrapping_add(1);
            break;
        }
    }
}

pub unsafe extern "C" fn sw_timer_done(ptimer: *mut c_void) {
    if ptimer.is_null() {
        return;
    }
    let key = ptimer as usize;
    let mut tbl = SW_TIMERS.lock();
    for slot in tbl.slots.iter_mut() {
        if slot.ptr == key {
            *slot = SwTimerSlot::empty();
            tbl.generation = tbl.generation.wrapping_add(1);
            break;
        }
    }
}

// ---------------------------------------------------------------------------
// 10. C-ABI Task Spawn / Delete / Delay Helpers
// ---------------------------------------------------------------------------

pub unsafe extern "C" fn c_task_create(
    task_func: *mut c_void,
    name: *const c_char,
    stack_depth: u32,
    param: *mut c_void,
    _prio: u32,
    task_handle: *mut c_void,
) -> i32 {
    if task_func.is_null() {
        return 0;
    }
    let name_str = cstr_or(name, "c_task");
    let stack = (stack_depth as usize).clamp(4096, 10240);
    let entry: extern "C" fn(*mut c_void) = core::mem::transmute(task_func);
    match task::spawn_c(name_str, task::PRIO_REALTIME, stack, entry, param) {
        Ok(id) => {
            if !task_handle.is_null() {
                *(task_handle as *mut usize) = id;
            }
            1
        }
        Err(_) => 0,
    }
}

pub unsafe extern "C" fn c_task_create_pinned(
    task_func: *mut c_void,
    name: *const c_char,
    stack_depth: u32,
    param: *mut c_void,
    prio: u32,
    task_handle: *mut c_void,
    _core_id: u32,
) -> i32 {
    c_task_create(task_func, name, stack_depth, param, prio, task_handle)
}

pub unsafe extern "C" fn c_task_delete(task_handle: *mut c_void) {
    let id = task_handle as usize;
    task::delete_task(id);
}

pub unsafe extern "C" fn c_task_delay(ticks: u32) {
    if ticks == 0 {
        task::yield_now();
    } else {
        let wake = hal::now_us().saturating_add((ticks as u64).saturating_mul(1_000));
        task::sleep_until_us(wake);
    }
}

pub unsafe extern "C" fn c_task_ms_to_tick(ms: u32) -> i32 {
    ms as i32
}

pub unsafe extern "C" fn c_task_get_current() -> *mut c_void {
    task::current_task_id() as *mut c_void
}

pub unsafe extern "C" fn c_task_get_max_priority() -> i32 {
    25
}
