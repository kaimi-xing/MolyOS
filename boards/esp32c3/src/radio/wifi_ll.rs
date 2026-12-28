//! Low-level ESP32-C3 Wi-Fi 802.11 MAC + WPA2/WPA3 Supplicant Driver (`esp-wifi-sys`).
//!
//! Exports `g_wifi_osi_funcs`, `g_wifi_feature_caps`, and `WIFI_EVENT`, hooks hardware
//! `WIFI_MAC`/`WIFI_PWR` interrupts, manages STA scanning/connecting/disconnecting, and
//! bridges raw 802.3 Ethernet frames between `libnet80211.a` and `smoltcp`.

#![allow(non_upper_case_globals)]

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};

use esp_wifi_sys::c_types::{c_char, c_int, c_uint, c_ulong};
use esp_wifi_sys::include::*;
use moly_core::mm;
use moly_core::sync::IrqSpinLock;
use moly_core::task;

use crate::radio::{self, compat, phy, RadioMode};
use crate::{intr, rng, timer};

// ---------------------------------------------------------------------------
// 1. Global Symbols Required by `libnet80211.a`, `libpp.a`, `libwpa_supplicant.a`
// ---------------------------------------------------------------------------

#[repr(transparent)]
pub struct SyncCStr(pub *const c_char);
unsafe impl Sync for SyncCStr {}

#[no_mangle]
pub static WIFI_EVENT: SyncCStr = SyncCStr(b"WIFI_EVENT\0".as_ptr() as *const c_char);

const WIFI_ENABLE_WPA3_SAE: u64 = 1 << 0;
const WIFI_FEATURE_CAPS: u64 = WIFI_ENABLE_WPA3_SAE;

#[no_mangle]
pub static mut g_wifi_feature_caps: u64 = WIFI_FEATURE_CAPS;

// ---------------------------------------------------------------------------
// 2. Wi-Fi Link State & RX Ethernet Frame Queue
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum LinkState {
    Off = 0,
    Started = 1,
    Connecting = 2,
    Connected = 3,
}

static LINK_STATE: AtomicU8 = AtomicU8::new(LinkState::Off as u8);
static SCAN_DONE: AtomicBool = AtomicBool::new(false);
static LAST_DISCONNECT_REASON: AtomicI32 = AtomicI32::new(0);
static WIFI_INITIALIZED: AtomicBool = AtomicBool::new(false);

const MAX_RX_FRAMES: usize = 16;

/// Raw Ethernet frame copied out of `esp_wifi` RX callback; `eb` is freed OUTSIDE IRQ lock.
static RX_QUEUE: IrqSpinLock<VecDeque<Vec<u8>>> = IrqSpinLock::new(VecDeque::new());

/// Connected AP info captured at connect time.
#[derive(Clone, Default)]
pub struct ConnectedApInfo {
    pub ssid: String,
    pub bssid: [u8; 6],
    pub channel: u8,
    pub rssi: i8,
}

static CONNECTED_INFO: IrqSpinLock<ConnectedApInfo> = IrqSpinLock::new(ConnectedApInfo {
    ssid: String::new(),
    bssid: [0; 6],
    channel: 0,
    rssi: 0,
});

#[derive(Debug, Clone)]
pub struct ScannedAp {
    pub ssid: String,
    pub bssid: [u8; 6],
    pub channel: u8,
    pub rssi: i8,
    pub auth_name: &'static str,
}

pub fn link_state() -> LinkState {
    match LINK_STATE.load(Ordering::Acquire) {
        1 => LinkState::Started,
        2 => LinkState::Connecting,
        3 => LinkState::Connected,
        _ => LinkState::Off,
    }
}

pub fn connected_info() -> ConnectedApInfo {
    let mut info = CONNECTED_INFO.lock().clone();
    if link_state() == LinkState::Connected {
        // Refresh live RSSI from Wi-Fi driver
        let mut ap: wifi_ap_record_t = unsafe { core::mem::zeroed() };
        if unsafe { esp_wifi_sta_get_ap_info(&mut ap) } == 0 {
            info.rssi = ap.rssi;
            info.channel = ap.primary;
            info.bssid = ap.bssid;
        }
    }
    info
}

pub fn last_disconnect_reason() -> i32 {
    LAST_DISCONNECT_REASON.load(Ordering::Acquire)
}

/// Pop the next received Ethernet frame for `smoltcp`.
pub fn pop_rx_frame() -> Option<Vec<u8>> {
    RX_QUEUE.lock().pop_front()
}

/// Transmit an Ethernet frame from `smoltcp` over Wi-Fi STA.
pub fn tx_frame(frame: &[u8]) -> Result<(), &'static str> {
    if link_state() != LinkState::Connected {
        return Err("wifi not connected");
    }
    if frame.is_empty() || frame.len() > 1600 {
        return Err("invalid ethernet frame length");
    }
    let rc = unsafe {
        esp_wifi_internal_tx(
            wifi_interface_t_WIFI_IF_STA,
            frame.as_ptr() as *mut c_void,
            frame.len() as u16,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err("esp_wifi_internal_tx failed")
    }
}

/// Invoked by `libnet80211.a` whenever an 802.3 frame arrives on STA interface.
///
/// CRITICAL: `esp_wifi_internal_free_rx_buffer(eb)` MUST be called OUTSIDE any IRQ-disabled
/// critical section so Wi-Fi's internal buffer locks never deadlock!
unsafe extern "C" fn recv_cb_sta(
    buffer: *mut c_void,
    len: u16,
    eb: *mut c_void,
) -> esp_err_t {
    if !buffer.is_null() && len > 0 && (len as usize) <= 1600 {
        let slice = core::slice::from_raw_parts(buffer as *const u8, len as usize);
        let frame = slice.to_vec();
        {
            let mut q = RX_QUEUE.lock();
            if q.len() >= MAX_RX_FRAMES {
                q.pop_front();
            }
            q.push_back(frame);
        }
        task::notify_event();
    }
    if !eb.is_null() {
        esp_wifi_internal_free_rx_buffer(eb);
    }
    0
}

// ---------------------------------------------------------------------------
// 3. `wifi_osi_funcs_t` Callbacks
// ---------------------------------------------------------------------------

unsafe extern "C" fn env_is_chip() -> bool {
    true
}

unsafe extern "C" fn set_intr(_cpu_no: i32, _intr_source: u32, _intr_num: u32, _intr_prio: i32) {
    // Already mapped statically in `intr::init()`
}

unsafe extern "C" fn clear_intr(_intr_source: u32, _intr_num: u32) {}

unsafe extern "C" fn set_isr(n: i32, f: *mut c_void, arg: *mut c_void) {
    if n == 0 || n == 1 {
        radio::register_wifi_isr(f as usize, arg as usize);
        intr::enable_cpu_irq(intr::CPU_IRQ_WIFI_MAC);
        intr::enable_cpu_irq(intr::CPU_IRQ_WIFI_PWR);
    }
}

unsafe extern "C" fn ints_on(_mask: u32) {
    intr::enable_cpu_irq(intr::CPU_IRQ_WIFI_MAC);
    intr::enable_cpu_irq(intr::CPU_IRQ_WIFI_PWR);
}

unsafe extern "C" fn ints_off(_mask: u32) {
    intr::disable_cpu_irq(intr::CPU_IRQ_WIFI_MAC);
    intr::disable_cpu_irq(intr::CPU_IRQ_WIFI_PWR);
}

unsafe extern "C" fn is_from_isr() -> bool {
    intr::is_in_isr()
}

unsafe extern "C" fn spin_lock_create() -> *mut c_void {
    compat::calloc(1, 4)
}

unsafe extern "C" fn spin_lock_delete(lock: *mut c_void) {
    compat::free(lock);
}

unsafe extern "C" fn wifi_int_disable(_mux: *mut c_void) -> u32 {
    moly_arch_riscv32::irq_save_disable() as u32
}

unsafe extern "C" fn wifi_int_restore(_mux: *mut c_void, tmp: u32) {
    moly_arch_riscv32::irq_restore(tmp as usize);
}

unsafe extern "C" fn task_yield_from_isr() {
    intr::request_yield_from_isr();
}

unsafe extern "C" fn event_post(
    _event_base: *const c_char,
    event_id: i32,
    event_data: *mut c_void,
    event_data_size: usize,
    _ticks_to_wait: u32,
) -> i32 {
    match event_id as u32 {
        wifi_event_t_WIFI_EVENT_STA_START => {
            LINK_STATE.store(LinkState::Started as u8, Ordering::Release);
            task::notify_event();
        }
        wifi_event_t_WIFI_EVENT_STA_STOP => {
            LINK_STATE.store(LinkState::Off as u8, Ordering::Release);
            task::notify_event();
        }
        wifi_event_t_WIFI_EVENT_SCAN_DONE => {
            SCAN_DONE.store(true, Ordering::Release);
            task::notify_event();
        }
        wifi_event_t_WIFI_EVENT_STA_CONNECTED => {
            if !event_data.is_null()
                && event_data_size >= core::mem::size_of::<wifi_event_sta_connected_t>()
            {
                let ev = &*(event_data as *const wifi_event_sta_connected_t);
                let slen = (ev.ssid_len as usize).min(32);
                let ssid = core::str::from_utf8(&ev.ssid[..slen]).unwrap_or("");
                let mut info = CONNECTED_INFO.lock();
                info.ssid = String::from(ssid);
                info.bssid = ev.bssid;
                info.channel = ev.channel;
            }
            LINK_STATE.store(LinkState::Connected as u8, Ordering::Release);
            task::notify_event();
        }
        wifi_event_t_WIFI_EVENT_STA_DISCONNECTED => {
            if !event_data.is_null()
                && event_data_size >= core::mem::size_of::<wifi_event_sta_disconnected_t>()
            {
                let ev = &*(event_data as *const wifi_event_sta_disconnected_t);
                LAST_DISCONNECT_REASON.store(ev.reason as i32, Ordering::Release);
            }
            if LINK_STATE.load(Ordering::Acquire) != LinkState::Off as u8 {
                LINK_STATE.store(LinkState::Started as u8, Ordering::Release);
            }
            task::notify_event();
        }
        _ => {}
    }
    0
}

unsafe extern "C" fn get_free_heap_size() -> u32 {
    mm::stats().free_bytes as u32
}

unsafe extern "C" fn os_rand() -> u32 {
    rng::read_u32()
}

unsafe extern "C" fn os_random_ulong() -> c_ulong {
    rng::read_u32() as c_ulong
}

unsafe extern "C" fn os_get_random(buf: *mut u8, len: usize) -> c_int {
    compat::esp_fill_random(buf as *mut c_void, len);
    0
}

unsafe extern "C" fn os_get_time(t: *mut c_void) -> c_int {
    compat::gettimeofday(t as *mut compat::TimeVal, core::ptr::null_mut())
}

unsafe extern "C" fn noop_void() {}

unsafe extern "C" fn phy_enable_cb() {
    phy::phy_enable();
}

unsafe extern "C" fn phy_disable_cb() {
    phy::phy_disable();
}

unsafe extern "C" fn phy_update_country_info(_country: *const c_char) -> c_int {
    0
}

unsafe extern "C" fn read_mac_cb(mac: *mut u8, type_: c_uint) -> c_int {
    if mac.is_null() {
        return -1;
    }
    let bytes = radio::read_mac(type_);
    core::ptr::copy_nonoverlapping(bytes.as_ptr(), mac, 6);
    0
}

unsafe extern "C" fn wifi_reset_mac_cb() {
    phy::wifi_reset_mac();
}

unsafe extern "C" fn wifi_clock_enable_cb() {
    phy::wifi_clock_enable();
}

unsafe extern "C" fn wifi_clock_disable_cb() {
    phy::wifi_clock_disable();
}

unsafe extern "C" fn wifi_rtc_enable_iso_cb() {
    phy::wifi_rtc_enable_iso();
}

unsafe extern "C" fn wifi_rtc_disable_iso_cb() {
    phy::wifi_rtc_disable_iso();
}

unsafe extern "C" fn slowclk_cal_get() -> u32 {
    28639
}

unsafe extern "C" fn log_timestamp() -> u32 {
    (timer::now_us() / 1_000) as u32
}

unsafe extern "C" fn log_writev(
    _level: c_uint,
    _tag: *const c_char,
    _format: *const c_char,
    _args: va_list,
) {
}

// NVS stubs (nvs_enable = 0 in G_CONFIG)
const ESP_ERR_NVS_NOT_FOUND: c_int = 0x1102;
unsafe extern "C" fn nvs_open(_n: *const c_char, _m: c_uint, _h: *mut u32) -> c_int {
    ESP_ERR_NVS_NOT_FOUND
}
unsafe extern "C" fn nvs_close(_h: u32) {}
unsafe extern "C" fn nvs_commit(_h: u32) -> c_int { 0 }
unsafe extern "C" fn nvs_set_i8(_h: u32, _k: *const c_char, _v: i8) -> c_int { 0 }
unsafe extern "C" fn nvs_get_i8(_h: u32, _k: *const c_char, _o: *mut i8) -> c_int { ESP_ERR_NVS_NOT_FOUND }
unsafe extern "C" fn nvs_set_u8(_h: u32, _k: *const c_char, _v: u8) -> c_int { 0 }
unsafe extern "C" fn nvs_get_u8(_h: u32, _k: *const c_char, _o: *mut u8) -> c_int { ESP_ERR_NVS_NOT_FOUND }
unsafe extern "C" fn nvs_set_u16(_h: u32, _k: *const c_char, _v: u16) -> c_int { 0 }
unsafe extern "C" fn nvs_get_u16(_h: u32, _k: *const c_char, _o: *mut u16) -> c_int { ESP_ERR_NVS_NOT_FOUND }
unsafe extern "C" fn nvs_set_blob(_h: u32, _k: *const c_char, _v: *const c_void, _l: usize) -> c_int { 0 }
unsafe extern "C" fn nvs_get_blob(_h: u32, _k: *const c_char, _o: *mut c_void, _l: *mut usize) -> c_int { ESP_ERR_NVS_NOT_FOUND }
unsafe extern "C" fn nvs_erase_key(_h: u32, _k: *const c_char) -> c_int { 0 }

// Coex no-op stubs (Wi-Fi and BLE operate in mutually exclusive radio modes)
unsafe extern "C" fn coex_ret_zero() -> c_int { 0 }
unsafe extern "C" fn coex_ret_u32_zero() -> u32 { 0 }
unsafe extern "C" fn coex_ret_u8_zero() -> u8 { 0 }
unsafe extern "C" fn coex_ret_null() -> *mut c_void { core::ptr::null_mut() }
unsafe extern "C" fn coex_wifi_req(_e: u32, _l: u32, _d: u32) -> c_int { 0 }
unsafe extern "C" fn coex_wifi_rel(_e: u32) -> c_int { 0 }
unsafe extern "C" fn coex_wifi_ch(_p: u8, _s: u8) -> c_int { 0 }
unsafe extern "C" fn coex_evt_dur(_e: u32, _d: *mut u32) -> c_int { 0 }
unsafe extern "C" fn coex_pti(_e: u32, _p: *mut u8) -> c_int { 0 }
unsafe extern "C" fn coex_bit(_t: u32, _s: u32) {}
unsafe extern "C" fn coex_interval_set(_i: u32) -> c_int { 0 }
unsafe extern "C" fn coex_reg_cb(_a: c_int, _cb: Option<unsafe extern "C" fn(c_int) -> c_int>) -> c_int { 0 }
unsafe extern "C" fn coex_reg_start(_cb: Option<unsafe extern "C" fn() -> c_int>) -> c_int { 0 }
unsafe extern "C" fn coex_flex_set(_a: u8) -> c_int { 0 }

#[no_mangle]
pub static g_wifi_osi_funcs: wifi_osi_funcs_t = wifi_osi_funcs_t {
    _version: ESP_WIFI_OS_ADAPTER_VERSION as i32,
    _env_is_chip: Some(env_is_chip),
    _set_intr: Some(set_intr),
    _clear_intr: Some(clear_intr),
    _set_isr: Some(set_isr),
    _ints_on: Some(ints_on),
    _ints_off: Some(ints_off),
    _is_from_isr: Some(is_from_isr),
    _spin_lock_create: Some(spin_lock_create),
    _spin_lock_delete: Some(spin_lock_delete),
    _wifi_int_disable: Some(wifi_int_disable),
    _wifi_int_restore: Some(wifi_int_restore),
    _task_yield_from_isr: Some(task_yield_from_isr),
    _semphr_create: Some(compat::semphr_create),
    _semphr_delete: Some(compat::semphr_delete),
    _semphr_take: Some(compat::semphr_take),
    _semphr_give: Some(compat::semphr_give),
    _wifi_thread_semphr_get: Some(compat::wifi_thread_semphr_get),
    _mutex_create: Some(compat::mutex_create),
    _recursive_mutex_create: Some(compat::recursive_mutex_create),
    _mutex_delete: Some(compat::mutex_delete),
    _mutex_lock: Some(compat::mutex_lock),
    _mutex_unlock: Some(compat::mutex_unlock),
    _queue_create: Some(compat::queue_create),
    _queue_delete: Some(compat::queue_delete),
    _queue_send: Some(compat::queue_send),
    _queue_send_from_isr: Some(compat::queue_send_from_isr),
    _queue_send_to_back: Some(compat::queue_send),
    _queue_send_to_front: Some(compat::queue_send_to_front),
    _queue_recv: Some(compat::queue_recv),
    _queue_msg_waiting: Some(compat::queue_msg_waiting),
    _event_group_create: Some(compat::event_group_create),
    _event_group_delete: Some(compat::event_group_delete),
    _event_group_set_bits: Some(compat::event_group_set_bits),
    _event_group_clear_bits: Some(compat::event_group_clear_bits),
    _event_group_wait_bits: Some(compat::event_group_wait_bits),
    _task_create_pinned_to_core: Some(compat::c_task_create_pinned),
    _task_create: Some(compat::c_task_create),
    _task_delete: Some(compat::c_task_delete),
    _task_delay: Some(compat::c_task_delay),
    _task_ms_to_tick: Some(compat::c_task_ms_to_tick),
    _task_get_current_task: Some(compat::c_task_get_current),
    _task_get_max_priority: Some(compat::c_task_get_max_priority),
    _malloc: Some(compat::malloc),
    _free: Some(compat::free),
    _event_post: Some(event_post),
    _get_free_heap_size: Some(get_free_heap_size),
    _rand: Some(os_rand),
    _dport_access_stall_other_cpu_start_wrap: Some(noop_void),
    _dport_access_stall_other_cpu_end_wrap: Some(noop_void),
    _wifi_apb80m_request: Some(noop_void),
    _wifi_apb80m_release: Some(noop_void),
    _phy_disable: Some(phy_disable_cb),
    _phy_enable: Some(phy_enable_cb),
    _phy_update_country_info: Some(phy_update_country_info),
    _read_mac: Some(read_mac_cb),
    _timer_arm: Some(compat::ets_timer_arm),
    _timer_disarm: Some(compat::ets_timer_disarm),
    _timer_done: Some(compat::ets_timer_done),
    _timer_setfn: Some(compat::ets_timer_setfn),
    _timer_arm_us: Some(compat::ets_timer_arm_us),
    _wifi_reset_mac: Some(wifi_reset_mac_cb),
    _wifi_clock_enable: Some(wifi_clock_enable_cb),
    _wifi_clock_disable: Some(wifi_clock_disable_cb),
    _wifi_rtc_enable_iso: Some(wifi_rtc_enable_iso_cb),
    _wifi_rtc_disable_iso: Some(wifi_rtc_disable_iso_cb),
    _esp_timer_get_time: Some(compat::esp_timer_get_time),
    _nvs_set_i8: Some(nvs_set_i8),
    _nvs_get_i8: Some(nvs_get_i8),
    _nvs_set_u8: Some(nvs_set_u8),
    _nvs_get_u8: Some(nvs_get_u8),
    _nvs_set_u16: Some(nvs_set_u16),
    _nvs_get_u16: Some(nvs_get_u16),
    _nvs_open: Some(nvs_open),
    _nvs_close: Some(nvs_close),
    _nvs_commit: Some(nvs_commit),
    _nvs_set_blob: Some(nvs_set_blob),
    _nvs_get_blob: Some(nvs_get_blob),
    _nvs_erase_key: Some(nvs_erase_key),
    _get_random: Some(os_get_random),
    _get_time: Some(os_get_time),
    _random: Some(os_random_ulong),
    _slowclk_cal_get: Some(slowclk_cal_get),
    _log_write: None,
    _log_writev: Some(log_writev),
    _log_timestamp: Some(log_timestamp),
    _malloc_internal: Some(compat::malloc),
    _realloc_internal: Some(compat::realloc),
    _calloc_internal: Some(compat::calloc),
    _zalloc_internal: Some(compat::zalloc),
    _wifi_malloc: Some(compat::malloc),
    _wifi_realloc: Some(compat::realloc),
    _wifi_calloc: Some(compat::calloc),
    _wifi_zalloc: Some(compat::zalloc),
    _wifi_create_queue: Some(compat::wifi_create_queue),
    _wifi_delete_queue: Some(compat::wifi_delete_queue),
    _coex_init: Some(coex_ret_zero),
    _coex_deinit: Some(noop_void),
    _coex_enable: Some(coex_ret_zero),
    _coex_disable: Some(noop_void),
    _coex_status_get: Some(coex_ret_u32_zero),
    _coex_condition_set: None,
    _coex_wifi_request: Some(coex_wifi_req),
    _coex_wifi_release: Some(coex_wifi_rel),
    _coex_wifi_channel_set: Some(coex_wifi_ch),
    _coex_event_duration_get: Some(coex_evt_dur),
    _coex_pti_get: Some(coex_pti),
    _coex_schm_status_bit_clear: Some(coex_bit),
    _coex_schm_status_bit_set: Some(coex_bit),
    _coex_schm_interval_set: Some(coex_interval_set),
    _coex_schm_interval_get: Some(coex_ret_u32_zero),
    _coex_schm_curr_period_get: Some(coex_ret_u8_zero),
    _coex_schm_curr_phase_get: Some(coex_ret_null),
    _coex_schm_process_restart: Some(coex_ret_zero),
    _coex_schm_register_cb: Some(coex_reg_cb),
    _coex_register_start_cb: Some(coex_reg_start),
    _coex_schm_flexible_period_set: Some(coex_flex_set),
    _coex_schm_flexible_period_get: Some(coex_ret_u8_zero),
    _magic: ESP_WIFI_OS_ADAPTER_MAGIC as i32,
};

static mut G_CONFIG: wifi_init_config_t = wifi_init_config_t {
    osi_funcs: core::ptr::addr_of!(g_wifi_osi_funcs).cast_mut(),
    wpa_crypto_funcs: wpa_crypto_funcs_t {
        size: 0,
        version: 1,
        aes_wrap: None,
        aes_unwrap: None,
        hmac_sha256_vector: None,
        sha256_prf: None,
        hmac_md5: None,
        hamc_md5_vector: None,
        hmac_sha1: None,
        hmac_sha1_vector: None,
        sha1_prf: None,
        sha1_vector: None,
        pbkdf2_sha1: None,
        rc4_skip: None,
        md5_vector: None,
        aes_encrypt: None,
        aes_encrypt_init: None,
        aes_encrypt_deinit: None,
        aes_decrypt: None,
        aes_decrypt_init: None,
        aes_decrypt_deinit: None,
        aes_128_encrypt: None,
        aes_128_decrypt: None,
        omac1_aes_128: None,
        ccmp_decrypt: None,
        ccmp_encrypt: None,
        aes_gmac: None,
        sha256_vector: None,
        crc32: None,
    },
    static_rx_buf_num: 6,
    dynamic_rx_buf_num: 16,
    tx_buf_type: CONFIG_ESP_WIFI_TX_BUFFER_TYPE as i32,
    static_tx_buf_num: 0,
    dynamic_tx_buf_num: 16,
    rx_mgmt_buf_type: CONFIG_ESP_WIFI_DYNAMIC_RX_MGMT_BUF as i32,
    rx_mgmt_buf_num: 5,
    cache_tx_buf_num: 0,
    csi_enable: 0,
    ampdu_rx_enable: 1,
    ampdu_tx_enable: 1,
    amsdu_tx_enable: 0,
    nvs_enable: 0,
    nano_enable: 0,
    rx_ba_win: 6,
    wifi_task_core_id: 0,
    beacon_max_len: WIFI_SOFTAP_BEACON_MAX_LEN as i32,
    mgmt_sbuf_num: 12,
    feature_caps: WIFI_FEATURE_CAPS,
    sta_disconnected_pm: false,
    espnow_max_encrypt_num: 0,
    tx_hetb_queue_num: 1,
    dump_hesigb_enable: false,
    magic: WIFI_INIT_CONFIG_MAGIC as i32,
};

// ---------------------------------------------------------------------------
// 4. High-Level Wi-Fi STA Control API
// ---------------------------------------------------------------------------

pub fn wifi_on() -> Result<[u8; 6], &'static str> {
    if radio::is_qemu_env() {
        return Err("2.4 GHz radio PHY not emulated in QEMU (run on real ESP32-C3 hardware)");
    }
    match radio::mode() {
        RadioMode::Wifi => return Ok(radio::read_mac(0)),
        RadioMode::Ble => {
            if radio::ble::is_adv_active() {
                let _ = radio::ble::ble_adv_stop();
            } else {
                return Err("BLE radio active; stop BLE before enabling Wi-Fi");
            }
        }
        RadioMode::Off => {}
    }

    compat::ensure_timer_task();
    phy::enable_power_domain();

    unsafe {
        if !WIFI_INITIALIZED.load(Ordering::Acquire) {
            G_CONFIG.wpa_crypto_funcs = g_wifi_default_wpa_crypto_funcs;
            G_CONFIG.feature_caps = g_wifi_feature_caps;

            let rc = esp_wifi_init_internal(core::ptr::addr_of!(G_CONFIG));
            if rc != 0 {
                return Err("esp_wifi_init_internal failed");
            }
            let _ = esp_wifi_set_mode(wifi_mode_t_WIFI_MODE_NULL);
            let rc = esp_supplicant_init();
            if rc != 0 {
                let _ = esp_wifi_deinit_internal();
                return Err("esp_supplicant_init failed");
            }
            let _ = esp_wifi_internal_reg_rxcb(
                wifi_interface_t_WIFI_IF_STA,
                Some(recv_cb_sta),
            );
            WIFI_INITIALIZED.store(true, Ordering::Release);
        }

        let rc = esp_wifi_set_mode(wifi_mode_t_WIFI_MODE_STA);
        if rc != 0 {
            return Err("esp_wifi_set_mode(STA) failed");
        }
        // Enable Japan/Worldwide channels 1..13 cleanly
        let country = wifi_country_t {
            cc: [b'J' as c_char, b'P' as c_char, b' ' as c_char],
            schan: 1,
            nchan: 13,
            max_tx_power: 20,
            policy: wifi_country_policy_t_WIFI_COUNTRY_POLICY_AUTO,
        };
        let _ = esp_wifi_set_country(&country);

        let rc = esp_wifi_start();
        if rc != 0 {
            return Err("esp_wifi_start failed");
        }
        let _ = esp_wifi_set_ps(wifi_ps_type_t_WIFI_PS_NONE);
    }

    // Wait up to 2 s for WIFI_EVENT_STA_START
    let deadline = timer::now_us().saturating_add(2_000_000);
    let _ = task::wait_event_until(deadline, || link_state() != LinkState::Off);
    if link_state() == LinkState::Off {
        LINK_STATE.store(LinkState::Started as u8, Ordering::Release);
    }

    radio::set_mode(RadioMode::Wifi);
    Ok(radio::read_mac(0))
}

pub fn wifi_off() -> Result<(), &'static str> {
    if radio::mode() != RadioMode::Wifi {
        return Ok(());
    }
    unsafe {
        let _ = esp_wifi_disconnect();
        let _ = esp_wifi_stop();
        let was_init = WIFI_INITIALIZED.load(Ordering::Acquire);
        WIFI_INITIALIZED.store(false, Ordering::Release);
        if was_init {
            let _ = esp_supplicant_deinit();
            let _ = esp_wifi_deinit_internal();
        }
    }
    intr::disable_cpu_irq(intr::CPU_IRQ_WIFI_MAC);
    intr::disable_cpu_irq(intr::CPU_IRQ_WIFI_PWR);
    compat::disarm_all_timers();
    compat::cleanup_thread_semphrs();
    RX_QUEUE.lock().clear();
    *CONNECTED_INFO.lock() = ConnectedApInfo::default();
    LINK_STATE.store(LinkState::Off as u8, Ordering::Release);
    radio::set_mode(RadioMode::Off);
    Ok(())
}

fn auth_mode_str(mode: wifi_auth_mode_t) -> &'static str {
    match mode {
        wifi_auth_mode_t_WIFI_AUTH_OPEN => "OPEN",
        wifi_auth_mode_t_WIFI_AUTH_WEP => "WEP",
        wifi_auth_mode_t_WIFI_AUTH_WPA_PSK => "WPA",
        wifi_auth_mode_t_WIFI_AUTH_WPA2_PSK => "WPA2",
        wifi_auth_mode_t_WIFI_AUTH_WPA_WPA2_PSK => "WPA/WPA2",
        wifi_auth_mode_t_WIFI_AUTH_WPA3_PSK => "WPA3",
        wifi_auth_mode_t_WIFI_AUTH_WPA2_WPA3_PSK => "WPA2/WPA3",
        _ => "OTHER",
    }
}

pub fn wifi_scan() -> Result<Vec<ScannedAp>, &'static str> {
    if radio::mode() != RadioMode::Wifi {
        wifi_on()?;
    }

    SCAN_DONE.store(false, Ordering::Release);
    let mut cfg: wifi_scan_config_t = unsafe { core::mem::zeroed() };
    cfg.show_hidden = false;
    cfg.scan_type = wifi_scan_type_t_WIFI_SCAN_TYPE_ACTIVE;
    cfg.scan_time.active.min = 60;
    cfg.scan_time.active.max = 120;

    let rc = unsafe { esp_wifi_scan_start(&cfg, false) };
    if rc != 0 {
        return Err("esp_wifi_scan_start failed");
    }

    // Wait up to 8 seconds for WIFI_EVENT_SCAN_DONE
    let deadline = timer::now_us().saturating_add(8_000_000);
    let ok = task::wait_event_until(deadline, || SCAN_DONE.load(Ordering::Acquire));
    if !ok {
        return Err("wifi scan timeout");
    }

    let mut count: u16 = 0;
    let rc = unsafe { esp_wifi_scan_get_ap_num(&mut count) };
    if rc != 0 {
        return Err("esp_wifi_scan_get_ap_num failed");
    }
    let mut take = count.min(20);
    if take == 0 {
        return Ok(Vec::new());
    }

    let mut raw: Vec<wifi_ap_record_t> = Vec::with_capacity(take as usize);
    for _ in 0..take {
        raw.push(unsafe { core::mem::zeroed() });
    }
    let rc = unsafe { esp_wifi_scan_get_ap_records(&mut take, raw.as_mut_ptr()) };
    if rc != 0 {
        return Err("esp_wifi_scan_get_ap_records failed");
    }

    let mut aps = Vec::with_capacity(take as usize);
    for rec in raw.iter().take(take as usize) {
        let slen = rec.ssid.iter().position(|&b| b == 0).unwrap_or(32);
        let ssid = core::str::from_utf8(&rec.ssid[..slen]).unwrap_or("<non-utf8>");
        aps.push(ScannedAp {
            ssid: String::from(ssid),
            bssid: rec.bssid,
            channel: rec.primary,
            rssi: rec.rssi,
            auth_name: auth_mode_str(rec.authmode),
        });
    }
    // Strongest signal first (in-place insertion sort avoids driftsort's 4 KiB stack scratch!)
    for i in 1..aps.len() {
        let mut j = i;
        while j > 0 && aps[j].rssi > aps[j - 1].rssi {
            aps.swap(j, j - 1);
            j -= 1;
        }
    }
    Ok(aps)
}

pub fn wifi_connect(ssid: &str, password: &str, timeout_ms: u32) -> Result<ConnectedApInfo, &'static str> {
    if ssid.is_empty() || ssid.len() > 32 {
        return Err("SSID must be 1..32 bytes");
    }
    if password.len() > 63 {
        return Err("password must be 0..63 bytes");
    }
    if radio::mode() != RadioMode::Wifi {
        wifi_on()?;
    }

    if link_state() == LinkState::Connected {
        let _ = wifi_disconnect();
    }

    let mut cfg: wifi_config_t = unsafe { core::mem::zeroed() };
    unsafe {
        cfg.sta.ssid[..ssid.len()].copy_from_slice(ssid.as_bytes());
        cfg.sta.password[..password.len()].copy_from_slice(password.as_bytes());
        cfg.sta.scan_method = wifi_scan_method_t_WIFI_ALL_CHANNEL_SCAN;
        cfg.sta.sort_method = wifi_sort_method_t_WIFI_CONNECT_AP_BY_SIGNAL;
        cfg.sta.threshold.authmode = if password.is_empty() {
            wifi_auth_mode_t_WIFI_AUTH_OPEN
        } else {
            wifi_auth_mode_t_WIFI_AUTH_WPA_PSK
        };
        cfg.sta.pmf_cfg.capable = true;
        cfg.sta.pmf_cfg.required = false;
        cfg.sta.failure_retry_cnt = 3;

        let rc = esp_wifi_set_config(wifi_interface_t_WIFI_IF_STA, &mut cfg);
        if rc != 0 {
            return Err("esp_wifi_set_config failed");
        }
    }

    LAST_DISCONNECT_REASON.store(0, Ordering::Release);
    LINK_STATE.store(LinkState::Connecting as u8, Ordering::Release);

    let rc = unsafe { esp_wifi_connect() };
    if rc != 0 {
        LINK_STATE.store(LinkState::Started as u8, Ordering::Release);
        return Err("esp_wifi_connect failed");
    }

    let deadline = timer::now_us().saturating_add((timeout_ms.max(3000) as u64) * 1_000);
    let _ = task::wait_event_until(deadline, || {
        let st = link_state();
        st == LinkState::Connected || (st == LinkState::Started && last_disconnect_reason() != 0)
    });

    if link_state() == LinkState::Connected {
        Ok(connected_info())
    } else {
        unsafe {
            let _ = esp_wifi_disconnect();
        }
        LINK_STATE.store(LinkState::Started as u8, Ordering::Release);
        if last_disconnect_reason() != 0 {
            Err("wifi authentication/association failed (check SSID/password/2.4GHz)")
        } else {
            Err("wifi connect timeout")
        }
    }
}

pub fn wifi_disconnect() -> Result<(), &'static str> {
    if radio::mode() != RadioMode::Wifi {
        return Ok(());
    }
    unsafe {
        let _ = esp_wifi_disconnect();
    }
    RX_QUEUE.lock().clear();
    *CONNECTED_INFO.lock() = ConnectedApInfo::default();
    LINK_STATE.store(LinkState::Started as u8, Ordering::Release);
    Ok(())
}
