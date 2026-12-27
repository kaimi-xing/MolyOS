//! Thin Espressif-specific OSI glue layer for ESP32-C3 radio blobs (`esp-wifi-sys`).
//!
//! All generic C-RTOS primitives (heap shims, semaphores, recursive mutexes, queues,
//! event groups, software timer wheel, and C-ABI tasks) live in the chip-agnostic
//! `crates/moly-osal` crate. This file contains ONLY Espressif-named symbol exports,
//! Espressif SDK quirks, and wiring `intr::request_yield_from_isr`.

use alloc::boxed::Box;
use core::ffi::{c_int, c_void};

use crate::{intr, rng, timer};

// Re-export all chip-agnostic C-RTOS OSAL primitives for `wifi_ll.rs` and `ble.rs`.
pub use moly_osal::{
    c_task_create, c_task_create_pinned, c_task_delay, c_task_delete, c_task_get_current,
    c_task_get_max_priority, c_task_ms_to_tick, calloc, cleanup_thread_semphrs, disarm_all_timers,
    event_group_clear_bits, event_group_create, event_group_delete, event_group_set_bits,
    event_group_wait_bits, free, gettimeofday, malloc, malloc_u32, mutex_create, mutex_delete,
    mutex_lock, mutex_unlock, queue_create_raw, queue_delete, queue_msg_waiting, queue_recv,
    queue_recv_from_isr, queue_send, queue_send_from_isr, queue_send_to_front, realloc,
    recursive_mutex_create, semphr_create, semphr_delete, semphr_give, semphr_give_from_isr,
    semphr_take, semphr_take_from_isr, thread_semphr_get as wifi_thread_semphr_get, zalloc, TimeVal,
};

/// Wire ESP32-C3's deferred ISR yield hook into `moly-osal`.
pub fn init_osal() {
    moly_osal::register_isr_yield_hook(intr::request_yield_from_isr);
}

pub fn ensure_timer_task() {
    init_osal();
    moly_osal::ensure_timer_task("wifi_timer");
}

// ---------------------------------------------------------------------------
// Espressif-Named C Symbol Exports Expected by `libpp.a` / `libphy.a` / `libbtdm_app.a`
// ---------------------------------------------------------------------------

#[no_mangle]
pub unsafe extern "C" fn esp_timer_get_time() -> i64 {
    timer::now_us() as i64
}

#[no_mangle]
pub unsafe extern "C" fn esp_random() -> u32 {
    rng::read_u32()
}

#[no_mangle]
pub unsafe extern "C" fn esp_fill_random(buf: *mut c_void, len: usize) {
    moly_osal::fill_random(buf, len);
}

#[no_mangle]
pub unsafe extern "C" fn ets_timer_setfn(
    ptimer: *mut c_void,
    pfunction: *mut c_void,
    parg: *mut c_void,
) {
    moly_osal::sw_timer_setfn(ptimer, pfunction, parg);
}

#[no_mangle]
pub unsafe extern "C" fn ets_timer_arm_us(ptimer: *mut c_void, us: u32, repeat: bool) {
    moly_osal::sw_timer_arm_us(ptimer, us, repeat);
}

#[no_mangle]
pub unsafe extern "C" fn ets_timer_arm(ptimer: *mut c_void, tmout_ms: u32, repeat: bool) {
    moly_osal::sw_timer_arm_ms(ptimer, tmout_ms, repeat);
}

#[no_mangle]
pub unsafe extern "C" fn ets_timer_disarm(ptimer: *mut c_void) {
    moly_osal::sw_timer_disarm(ptimer);
}

#[no_mangle]
pub unsafe extern "C" fn ets_timer_done(ptimer: *mut c_void) {
    moly_osal::sw_timer_done(ptimer);
}

// ---------------------------------------------------------------------------
// Espressif-Specific Queue Quirks
// ---------------------------------------------------------------------------

pub unsafe extern "C" fn queue_create(queue_len: u32, item_size: u32) -> *mut c_void {
    // Espressif JIRA WIFI-6676: esp_supplicant creates (3, 4) but passes 8-byte items
    let (len, sz) = if queue_len == 3 && item_size == 4 {
        (3, 8)
    } else {
        (queue_len, item_size)
    };
    moly_osal::queue_create_raw(len, sz)
}

pub unsafe extern "C" fn wifi_create_queue(queue_len: c_int, item_size: c_int) -> *mut c_void {
    // Espressif Wi-Fi expects a double-pointer (`wifi_static_queue_t` whose first word is QueueHandle_t)
    let inner = moly_osal::queue_create_raw(queue_len.max(1) as u32, item_size.max(1) as u32);
    let wrapper = Box::new(inner);
    Box::into_raw(wrapper) as *mut c_void
}

pub unsafe extern "C" fn wifi_delete_queue(queue: *mut c_void) {
    if !queue.is_null() {
        let wrapper = Box::from_raw(queue as *mut *mut c_void);
        moly_osal::queue_delete(*wrapper);
    }
}
