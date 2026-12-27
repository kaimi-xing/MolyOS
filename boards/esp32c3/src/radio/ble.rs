//! Native ESP32-C3 Bluetooth Low Energy (BLE 5.0) HCI Scanner via Espressif BTDM Controller.
//!
//! Runs directly on Moly OS's 1000 Hz preemptive scheduler (`libbtdm_app.a` + `libbtbb.a`)
//! in mutually exclusive radio mode with Wi-Fi so both share the 2.4 GHz PHY cleanly within
//! 400 KiB SRAM. Sends raw standard HCI commands over VHCI (`Reset`, `LE Set Event Mask`,
//! `LE Set Scan Parameters`, `LE Set Scan Enable`) and decodes both legacy (`0x02`) and
//! extended (`0x0D`) LE Advertising Reports into `(MAC, RSSI, Local Name)`.

use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, Ordering};

use esp_wifi_sys::c_types::{c_char, c_int};
use esp_wifi_sys::include::esp_bt_controller_config_t;
use moly_core::hal::BleDevice;
use moly_core::sync::IrqSpinLock;
use moly_core::task;
use moly_core::uart;

use crate::radio::{self, compat, phy, RadioMode};
use crate::{intr, rng, timer};

// ---------------------------------------------------------------------------
// 1. Espressif ESP32-C3 BTDM OS Adapter (`osi_funcs_s`, magic=0xfadebead, ver=0x00010009)
// ---------------------------------------------------------------------------

#[repr(C)]
struct BtdmOsiFuncs {
    magic: u32,
    version: u32,
    interrupt_alloc: Option<
        unsafe extern "C" fn(i32, i32, extern "C" fn(*const ()), *const (), *mut *const ()) -> i32,
    >,
    interrupt_free: Option<unsafe extern "C" fn(*const ()) -> i32>,
    interrupt_handler_set: Option<unsafe extern "C" fn(i32, extern "C" fn(*const ()), *const ())>,
    interrupt_disable: Option<unsafe extern "C" fn()>,
    interrupt_restore: Option<unsafe extern "C" fn()>,
    task_yield: Option<unsafe extern "C" fn()>,
    task_yield_from_isr: Option<unsafe extern "C" fn()>,
    semphr_create: Option<unsafe extern "C" fn(u32, u32) -> *const ()>,
    semphr_delete: Option<unsafe extern "C" fn(*const ())>,
    semphr_take_from_isr: Option<unsafe extern "C" fn(*const (), *const ()) -> i32>,
    semphr_give_from_isr: Option<unsafe extern "C" fn(*const (), *const ()) -> i32>,
    semphr_take: Option<unsafe extern "C" fn(*const (), u32) -> i32>,
    semphr_give: Option<unsafe extern "C" fn(*const ()) -> i32>,
    mutex_create: Option<unsafe extern "C" fn() -> *const ()>,
    mutex_delete: Option<unsafe extern "C" fn(*const ())>,
    mutex_lock: Option<unsafe extern "C" fn(*const ()) -> i32>,
    mutex_unlock: Option<unsafe extern "C" fn(*const ()) -> i32>,
    queue_create: Option<unsafe extern "C" fn(u32, u32) -> *const ()>,
    queue_delete: Option<unsafe extern "C" fn(*const ())>,
    queue_send: Option<unsafe extern "C" fn(*const (), *const (), u32) -> i32>,
    queue_send_from_isr: Option<unsafe extern "C" fn(*const (), *const (), *const ()) -> i32>,
    queue_recv: Option<unsafe extern "C" fn(*const (), *const (), u32) -> i32>,
    queue_recv_from_isr: Option<unsafe extern "C" fn(*const (), *const (), *const ()) -> i32>,
    task_create: Option<
        unsafe extern "C" fn(
            *mut c_void,
            *const c_char,
            u32,
            *mut c_void,
            u32,
            *mut c_void,
            u32,
        ) -> i32,
    >,
    task_delete: Option<unsafe extern "C" fn(*const ())>,
    is_in_isr: Option<unsafe extern "C" fn() -> i32>,
    cause_sw_intr_to_core: Option<unsafe extern "C" fn(i32, i32) -> i32>,
    malloc: Option<unsafe extern "C" fn(u32) -> *mut c_void>,
    malloc_internal: Option<unsafe extern "C" fn(u32) -> *mut c_void>,
    free: Option<unsafe extern "C" fn(*mut c_void)>,
    read_efuse_mac: Option<unsafe extern "C" fn(*const ()) -> i32>,
    srand: Option<unsafe extern "C" fn(u32)>,
    rand: Option<unsafe extern "C" fn() -> i32>,
    btdm_lpcycles_2_hus: Option<unsafe extern "C" fn(u32, u32) -> u32>,
    btdm_hus_2_lpcycles: Option<unsafe extern "C" fn(u32) -> u32>,
    btdm_sleep_check_duration: Option<unsafe extern "C" fn(i32) -> i32>,
    btdm_sleep_enter_phase1: Option<unsafe extern "C" fn(i32)>,
    btdm_sleep_enter_phase2: Option<unsafe extern "C" fn()>,
    btdm_sleep_exit_phase1: Option<unsafe extern "C" fn()>,
    btdm_sleep_exit_phase2: Option<unsafe extern "C" fn()>,
    btdm_sleep_exit_phase3: Option<unsafe extern "C" fn()>,
    coex_wifi_sleep_set: Option<unsafe extern "C" fn(i32)>,
    coex_core_ble_conn_dyn_prio_get: Option<unsafe extern "C" fn(*mut i32, *mut i32) -> i32>,
    coex_schm_register_btdm_callback: Option<unsafe extern "C" fn(*const ()) -> i32>,
    coex_schm_status_bit_set: Option<unsafe extern "C" fn(i32, i32)>,
    coex_schm_status_bit_clear: Option<unsafe extern "C" fn(i32, i32)>,
    coex_schm_interval_get: Option<unsafe extern "C" fn() -> i32>,
    coex_schm_curr_period_get: Option<unsafe extern "C" fn() -> u8>,
    coex_schm_curr_phase_get: Option<unsafe extern "C" fn() -> *const ()>,
    interrupt_on: Option<unsafe extern "C" fn(i32) -> i32>,
    interrupt_off: Option<unsafe extern "C" fn(i32) -> i32>,
    esp_hw_power_down: Option<unsafe extern "C" fn()>,
    esp_hw_power_up: Option<unsafe extern "C" fn()>,
    ets_backup_dma_copy: Option<unsafe extern "C" fn(u32, u32, u32, i32)>,
    ets_delay_us: Option<unsafe extern "C" fn(u32)>,
    btdm_rom_table_ready: Option<unsafe extern "C" fn()>,
    coex_bt_wakeup_request: Option<unsafe extern "C" fn()>,
    coex_bt_wakeup_request_end: Option<unsafe extern "C" fn()>,
}

#[repr(C)]
struct VhciHostCallbacks {
    notify_host_send_available: extern "C" fn(),
    notify_host_recv: extern "C" fn(*mut u8, u16) -> c_int,
}

extern "C" {
    fn btdm_controller_rom_data_init() -> i32;
    fn btdm_osi_funcs_register(osi_funcs: *const BtdmOsiFuncs) -> i32;
    fn btdm_controller_init(config_opts: *const esp_bt_controller_config_t) -> i32;
    fn btdm_controller_enable(mode: u32);
    fn btdm_controller_disable();
    fn btdm_controller_deinit();
    fn btdm_wakeup_request();
    fn btdm_in_wakeup_requesting_set(set: bool);
    fn API_vhci_host_check_send_available() -> bool;
    fn API_vhci_host_send_packet(data: *const u8, len: u16);
    fn API_vhci_host_register_callback(cb: *const VhciHostCallbacks) -> i32;
    fn ets_delay_us(us: u32);
}

// Nested IRQ disable stack used by BTDM critical sections
const BT_IRQ_STACK_LEN: usize = 12;
static mut BT_IRQ_STACK: [usize; BT_IRQ_STACK_LEN] = [0; BT_IRQ_STACK_LEN];
static mut BT_IRQ_DEPTH: usize = 0;

#[link_section = ".iram.text"]
unsafe extern "C" fn bt_interrupt_disable() {
    let saved = moly_arch_riscv32::irq_save_disable();
    if BT_IRQ_DEPTH < BT_IRQ_STACK_LEN {
        BT_IRQ_STACK[BT_IRQ_DEPTH] = saved;
        BT_IRQ_DEPTH += 1;
    }
}

#[link_section = ".iram.text"]
unsafe extern "C" fn bt_interrupt_restore() {
    if BT_IRQ_DEPTH > 0 {
        BT_IRQ_DEPTH -= 1;
        let saved = BT_IRQ_STACK[BT_IRQ_DEPTH];
        moly_arch_riscv32::irq_restore(saved);
    }
}

unsafe extern "C" fn bt_interrupt_handler_set(
    intr_no: i32,
    handler: extern "C" fn(*const ()),
    arg: *const (),
) {
    // ESP32-C3 BTDM uses interrupt numbers 5 (RWBT/BT_BB) and 8 (RWBLE)
    match intr_no {
        5 => {
            radio::register_bt_isr(5, handler as usize, arg as usize);
            intr::enable_cpu_irq(intr::CPU_IRQ_BT_MAC);
            intr::enable_cpu_irq(intr::CPU_IRQ_BT_BB);
        }
        8 => {
            radio::register_bt_isr(8, handler as usize, arg as usize);
            intr::enable_cpu_irq(intr::CPU_IRQ_BLE);
        }
        _ => {}
    }
}

unsafe extern "C" fn bt_interrupt_alloc(
    _cpu_no: i32,
    intr_source: i32,
    handler: extern "C" fn(*const ()),
    arg: *const (),
    ret_handle: *mut *const (),
) -> i32 {
    bt_interrupt_handler_set(intr_source, handler, arg);
    if !ret_handle.is_null() {
        *ret_handle = intr_source as *const ();
    }
    0
}

unsafe extern "C" fn bt_interrupt_free(_handle: *const ()) -> i32 {
    0
}

unsafe extern "C" fn bt_interrupt_on(_intr_num: i32) -> i32 {
    0
}

unsafe extern "C" fn bt_interrupt_off(_intr_num: i32) -> i32 {
    0
}

unsafe extern "C" fn bt_task_yield() {
    task::yield_now();
}

unsafe extern "C" fn bt_task_yield_from_isr() {
    intr::request_yield_from_isr();
}

unsafe extern "C" fn bt_semphr_create(max: u32, init: u32) -> *const () {
    compat::semphr_create(max, init) as *const ()
}

unsafe extern "C" fn bt_semphr_delete(sem: *const ()) {
    compat::semphr_delete(sem as *mut c_void);
}

unsafe extern "C" fn bt_semphr_take(sem: *const (), block_ms: u32) -> i32 {
    compat::semphr_take(sem as *mut c_void, block_ms)
}

unsafe extern "C" fn bt_semphr_give(sem: *const ()) -> i32 {
    compat::semphr_give(sem as *mut c_void)
}

unsafe extern "C" fn bt_semphr_take_from_isr(sem: *const (), hptw: *const ()) -> i32 {
    compat::semphr_take_from_isr(sem as *mut c_void, hptw as *mut c_void)
}

unsafe extern "C" fn bt_semphr_give_from_isr(sem: *const (), hptw: *const ()) -> i32 {
    compat::semphr_give_from_isr(sem as *mut c_void, hptw as *mut c_void)
}

unsafe extern "C" fn bt_mutex_create() -> *const () {
    compat::mutex_create() as *const ()
}

unsafe extern "C" fn bt_mutex_delete(m: *const ()) {
    compat::mutex_delete(m as *mut c_void);
}

unsafe extern "C" fn bt_mutex_lock(m: *const ()) -> i32 {
    compat::mutex_lock(m as *mut c_void)
}

unsafe extern "C" fn bt_mutex_unlock(m: *const ()) -> i32 {
    compat::mutex_unlock(m as *mut c_void)
}

unsafe extern "C" fn bt_queue_create(len: u32, item_size: u32) -> *const () {
    compat::queue_create_raw(len, item_size) as *const ()
}

unsafe extern "C" fn bt_queue_delete(q: *const ()) {
    compat::queue_delete(q as *mut c_void);
}

unsafe extern "C" fn bt_queue_send(q: *const (), item: *const (), block_ms: u32) -> i32 {
    compat::queue_send(q as *mut c_void, item as *mut c_void, block_ms)
}

unsafe extern "C" fn bt_queue_send_from_isr(q: *const (), item: *const (), hptw: *const ()) -> i32 {
    compat::queue_send_from_isr(q as *mut c_void, item as *mut c_void, hptw as *mut c_void)
}

unsafe extern "C" fn bt_queue_recv(q: *const (), item: *const (), block_ms: u32) -> i32 {
    compat::queue_recv(q as *mut c_void, item as *mut c_void, block_ms)
}

unsafe extern "C" fn bt_queue_recv_from_isr(q: *const (), item: *const (), hptw: *const ()) -> i32 {
    compat::queue_recv_from_isr(q as *mut c_void, item as *mut c_void, hptw as *mut c_void)
}

unsafe extern "C" fn bt_task_delete(handle: *const ()) {
    compat::c_task_delete(handle as *mut c_void);
}

unsafe extern "C" fn bt_is_in_isr() -> i32 {
    intr::is_in_isr() as i32
}

unsafe extern "C" fn bt_cause_sw_intr(_core: i32, _intr: i32) -> i32 {
    0
}

unsafe extern "C" fn bt_read_efuse_mac(mac: *const ()) -> i32 {
    if mac.is_null() {
        return -1;
    }
    let bytes = radio::read_mac(2); // BT MAC = base + 2
    core::ptr::copy_nonoverlapping(bytes.as_ptr(), mac as *mut u8, 6);
    0
}

unsafe extern "C" fn bt_srand(_seed: u32) {}

unsafe extern "C" fn bt_rand() -> i32 {
    (rng::read_u32() & 0x7FFF_FFFF) as i32
}

unsafe extern "C" fn bt_lpcycles_2_hus(cycles: u32, _err: u32) -> u32 {
    cycles.saturating_mul(625)
}

unsafe extern "C" fn bt_hus_2_lpcycles(hus: u32) -> u32 {
    hus / 625
}

unsafe extern "C" fn bt_sleep_check_duration(slot_cnt: i32) -> i32 {
    slot_cnt
}

unsafe extern "C" fn bt_noop_i32(_x: i32) {}
unsafe extern "C" fn bt_noop() {}
unsafe extern "C" fn bt_coex_dyn_prio(_low: *mut i32, _high: *mut i32) -> i32 { 0 }
unsafe extern "C" fn bt_coex_reg_cb(_cb: *const ()) -> i32 { 0 }
unsafe extern "C" fn bt_coex_bit(_a: i32, _b: i32) {}
unsafe extern "C" fn bt_coex_interval() -> i32 { 0 }
unsafe extern "C" fn bt_coex_period() -> u8 { 0 }
unsafe extern "C" fn bt_coex_phase() -> *const () { core::ptr::null() }
unsafe extern "C" fn bt_dma_copy(_a: u32, _b: u32, _c: u32, _d: i32) {}

unsafe extern "C" fn bt_delay_us(us: u32) {
    ets_delay_us(us);
}

unsafe extern "C" fn bt_wakeup_req() {
    btdm_wakeup_request();
}

unsafe extern "C" fn bt_wakeup_req_end() {
    btdm_in_wakeup_requesting_set(false);
}

static G_BT_OSI_FUNCS: BtdmOsiFuncs = BtdmOsiFuncs {
    magic: 0xFADE_BEAD,
    version: 0x0001_0009,
    interrupt_alloc: Some(bt_interrupt_alloc),
    interrupt_free: Some(bt_interrupt_free),
    interrupt_handler_set: Some(bt_interrupt_handler_set),
    interrupt_disable: Some(bt_interrupt_disable),
    interrupt_restore: Some(bt_interrupt_restore),
    task_yield: Some(bt_task_yield),
    task_yield_from_isr: Some(bt_task_yield_from_isr),
    semphr_create: Some(bt_semphr_create),
    semphr_delete: Some(bt_semphr_delete),
    semphr_take_from_isr: Some(bt_semphr_take_from_isr),
    semphr_give_from_isr: Some(bt_semphr_give_from_isr),
    semphr_take: Some(bt_semphr_take),
    semphr_give: Some(bt_semphr_give),
    mutex_create: Some(bt_mutex_create),
    mutex_delete: Some(bt_mutex_delete),
    mutex_lock: Some(bt_mutex_lock),
    mutex_unlock: Some(bt_mutex_unlock),
    queue_create: Some(bt_queue_create),
    queue_delete: Some(bt_queue_delete),
    queue_send: Some(bt_queue_send),
    queue_send_from_isr: Some(bt_queue_send_from_isr),
    queue_recv: Some(bt_queue_recv),
    queue_recv_from_isr: Some(bt_queue_recv_from_isr),
    task_create: Some(compat::c_task_create_pinned),
    task_delete: Some(bt_task_delete),
    is_in_isr: Some(bt_is_in_isr),
    cause_sw_intr_to_core: Some(bt_cause_sw_intr),
    malloc: Some(compat::malloc_u32),
    malloc_internal: Some(compat::malloc_u32),
    free: Some(compat::free),
    read_efuse_mac: Some(bt_read_efuse_mac),
    srand: Some(bt_srand),
    rand: Some(bt_rand),
    btdm_lpcycles_2_hus: Some(bt_lpcycles_2_hus),
    btdm_hus_2_lpcycles: Some(bt_hus_2_lpcycles),
    btdm_sleep_check_duration: Some(bt_sleep_check_duration),
    btdm_sleep_enter_phase1: Some(bt_noop_i32),
    btdm_sleep_enter_phase2: Some(bt_noop),
    btdm_sleep_exit_phase1: Some(bt_noop),
    btdm_sleep_exit_phase2: Some(bt_noop),
    btdm_sleep_exit_phase3: Some(bt_noop),
    coex_wifi_sleep_set: Some(bt_noop_i32),
    coex_core_ble_conn_dyn_prio_get: Some(bt_coex_dyn_prio),
    coex_schm_register_btdm_callback: Some(bt_coex_reg_cb),
    coex_schm_status_bit_set: Some(bt_coex_bit),
    coex_schm_status_bit_clear: Some(bt_coex_bit),
    coex_schm_interval_get: Some(bt_coex_interval),
    coex_schm_curr_period_get: Some(bt_coex_period),
    coex_schm_curr_phase_get: Some(bt_coex_phase),
    interrupt_on: Some(bt_interrupt_on),
    interrupt_off: Some(bt_interrupt_off),
    esp_hw_power_down: Some(bt_noop),
    esp_hw_power_up: Some(bt_noop),
    ets_backup_dma_copy: Some(bt_dma_copy),
    ets_delay_us: Some(bt_delay_us),
    btdm_rom_table_ready: Some(bt_noop),
    coex_bt_wakeup_request: Some(bt_wakeup_req),
    coex_bt_wakeup_request_end: Some(bt_wakeup_req_end),
};

// ---------------------------------------------------------------------------
// 2. VHCI Event Collector & BLE Advertising Report Decoder
// ---------------------------------------------------------------------------

static VHCI_TX_READY: AtomicBool = AtomicBool::new(true);
static BT_ROM_INIT: AtomicBool = AtomicBool::new(false);
static SCAN_RESULTS: IrqSpinLock<Vec<BleDevice>> = IrqSpinLock::new(Vec::new());
const MAX_BLE_DEVICES: usize = 32;

extern "C" fn vhci_notify_send_available() {
    VHCI_TX_READY.store(true, Ordering::Release);
    let _ = task::notify_event_from_irq();
}

fn parse_ad_name(ad: &[u8]) -> Option<String> {
    let mut i = 0;
    while i < ad.len() {
        let len = ad[i] as usize;
        if len == 0 || i + len >= ad.len() {
            break;
        }
        let ad_type = ad[i + 1];
        // 0x09 = Complete Local Name, 0x08 = Shortened Local Name
        if ad_type == 0x09 || ad_type == 0x08 {
            let name_bytes = &ad[i + 2..i + 1 + len];
            if let Ok(s) = core::str::from_utf8(name_bytes) {
                let trimmed = s.trim_matches('\0').trim();
                if !trimmed.is_empty() {
                    return Some(String::from(trimmed));
                }
            }
        }
        i += 1 + len;
    }
    None
}

fn upsert_ble_device(addr_le: &[u8], addr_type: u8, rssi: i8, name: Option<String>) {
    if addr_le.len() < 6 {
        return;
    }
    // Reverse little-endian BLE address to standard MSB-first display order
    let addr = [
        addr_le[5], addr_le[4], addr_le[3], addr_le[2], addr_le[1], addr_le[0],
    ];
    let mut list = SCAN_RESULTS.lock();
    for dev in list.iter_mut() {
        if dev.addr == addr {
            if rssi > dev.rssi {
                dev.rssi = rssi;
            }
            if dev.name.is_empty() {
                if let Some(n) = name {
                    dev.name = n;
                }
            }
            return;
        }
    }
    if list.len() < MAX_BLE_DEVICES {
        list.push(BleDevice {
            addr,
            addr_type,
            rssi,
            name: name.unwrap_or_default(),
        });
    }
}

extern "C" fn vhci_notify_recv(data: *mut u8, len: u16) -> c_int {
    if data.is_null() || len < 4 {
        return 0;
    }
    let pkt = unsafe { core::slice::from_raw_parts(data, len as usize) };
    // HCI Event packet = 0x04, Event Code = 0x3E (LE Meta Event)
    if pkt[0] == 0x04 && pkt[1] == 0x3E && pkt.len() >= 5 {
        let subevent = pkt[3];
        if subevent == 0x02 {
            // Legacy HCI LE Advertising Report
            let num_reports = pkt[4] as usize;
            let mut off = 5usize;
            for _ in 0..num_reports {
                if off + 10 > pkt.len() {
                    break;
                }
                let _evt_type = pkt[off];
                let addr_type = pkt[off + 1];
                let addr_le = &pkt[off + 2..off + 8];
                let data_len = pkt[off + 8] as usize;
                let ad_start = off + 9;
                let rssi_idx = ad_start + data_len;
                if rssi_idx >= pkt.len() {
                    break;
                }
                let name = parse_ad_name(&pkt[ad_start..rssi_idx]);
                let rssi = pkt[rssi_idx] as i8;
                upsert_ble_device(addr_le, addr_type, rssi, name);
                off = rssi_idx + 1;
            }
        } else if subevent == 0x0D {
            // BLE 5.0 HCI LE Extended Advertising Report
            let num_reports = pkt[4] as usize;
            let mut off = 5usize;
            for _ in 0..num_reports {
                if off + 24 > pkt.len() {
                    break;
                }
                let addr_type = pkt[off + 2];
                let addr_le = &pkt[off + 3..off + 9];
                let rssi = pkt[off + 14] as i8;
                let data_len = pkt[off + 23] as usize;
                let ad_start = off + 24;
                if ad_start + data_len > pkt.len() {
                    break;
                }
                let name = parse_ad_name(&pkt[ad_start..ad_start + data_len]);
                upsert_ble_device(addr_le, addr_type, rssi, name);
                off = ad_start + data_len;
            }
        }
    }
    0
}

static VHCI_CB: VhciHostCallbacks = VhciHostCallbacks {
    notify_host_send_available: vhci_notify_send_available,
    notify_host_recv: vhci_notify_recv,
};

fn send_hci_cmd(cmd: &[u8]) -> Result<(), &'static str> {
    let deadline = timer::now_us().saturating_add(1_000_000);
    while timer::now_us() < deadline {
        if unsafe { API_vhci_host_check_send_available() } {
            VHCI_TX_READY.store(false, Ordering::Release);
            unsafe {
                API_vhci_host_send_packet(cmd.as_ptr(), cmd.len() as u16);
            }
            return Ok(());
        }
        task::sleep_until_us(timer::now_us().saturating_add(5_000));
    }
    Err("BLE VHCI send timeout")
}

fn default_bt_config() -> esp_bt_controller_config_t {
    esp_bt_controller_config_t {
        magic: 0x5A5A_A5A5,
        version: 0x0240_4010,
        controller_task_stack_size: 8192,
        controller_task_prio: 200,
        controller_task_run_cpu: 0,
        bluetooth_mode: 1, // ESP_BT_MODE_BLE
        ble_max_act: 6,
        sleep_mode: 0,
        sleep_clock: 0,
        ble_st_acl_tx_buf_nb: 0,
        ble_hw_cca_check: 0,
        ble_adv_dup_filt_max: 30,
        coex_param_en: false,
        ce_len_type: 0,
        coex_use_hooks: false,
        hci_tl_type: 1, // VHCI
        hci_tl_funcs: core::ptr::null_mut(),
        txant_dft: 0,
        rxant_dft: 0,
        txpwr_dft: 9,
        cfg_mask: 1,
        scan_duplicate_mode: 0,
        scan_duplicate_type: 0,
        normal_adv_size: 20,
        mesh_adv_size: 0,
        coex_phy_coded_tx_rx_time_limit: 0,
        hw_target_code: 0x0101_0000,
        slave_ce_len_min: 5,
        hw_recorrect_en: 1 << 0,
        cca_thresh: 20,
        dup_list_refresh_period: 0,
        scan_backoff_upperlimitmax: 0,
        ble_50_feat_supp: false, // Legacy LE Adv Reports (0x02) for widest BLE device compatibility
        ble_cca_mode: 0,
        ble_chan_ass_en: 0,
        ble_data_lenth_zero_aux: 0,
        ble_ping_en: 0,
    }
}

// ---------------------------------------------------------------------------
// 3. Public `ble_scan(duration_ms)` Entry Point
// ---------------------------------------------------------------------------

pub fn ble_scan(duration_ms: u32) -> Result<Vec<BleDevice>, &'static str> {
    if radio::is_qemu_env() {
        return Err("2.4 GHz BLE radio PHY not emulated in QEMU (run on real ESP32-C3 hardware)");
    }
    if radio::mode() == RadioMode::Wifi {
        return Err("Wi-Fi is active; run 'wifi off' before BLE scan (shared 2.4 GHz radio)");
    }

    SCAN_RESULTS.lock().clear();
    radio::set_mode(RadioMode::Ble);

    phy::enable_power_domain();
    phy::phy_enable();

    let init_res: Result<(), &'static str> = (|| unsafe {
        if !BT_ROM_INIT.load(Ordering::Acquire) {
            let _ = btdm_controller_rom_data_init();
            BT_ROM_INIT.store(true, Ordering::Release);
        }
        if btdm_osi_funcs_register(&G_BT_OSI_FUNCS) != 0 {
            return Err("btdm_osi_funcs_register failed");
        }
        let cfg = default_bt_config();
        if btdm_controller_init(&cfg) != 0 {
            return Err("btdm_controller_init failed");
        }
        btdm_controller_enable(1); // ESP_BT_MODE_BLE
        if API_vhci_host_register_callback(&VHCI_CB) != 0 {
            return Err("API_vhci_host_register_callback failed");
        }
        Ok(())
    })();

    let scan_res: Result<(), &'static str> = match init_res {
        Ok(()) => (|| {
            // Give BTDM task 50 ms to finish controller startup
            task::sleep_until_us(timer::now_us().saturating_add(50_000));

            // 1. HCI Reset (OGF=0x03, OCF=0x0003)
            send_hci_cmd(&[0x01, 0x03, 0x0C, 0x00])?;
            task::sleep_until_us(timer::now_us().saturating_add(50_000));

            // 2. HCI Set Event Mask (enable LE Meta Event bit 61 -> byte 7 = 0x20)
            send_hci_cmd(&[0x01, 0x01, 0x0C, 0x08, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x3F])?;
            task::sleep_until_us(timer::now_us().saturating_add(20_000));

            // 3. HCI LE Set Event Mask (enable LE Advertising Report)
            send_hci_cmd(&[0x01, 0x01, 0x20, 0x08, 0xFF, 0x1F, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00])?;
            task::sleep_until_us(timer::now_us().saturating_add(20_000));

            // 4. HCI LE Set Scan Parameters: Active (0x01), interval 60ms (0x0060), window 30ms (0x0030)
            send_hci_cmd(&[0x01, 0x0B, 0x20, 0x07, 0x01, 0x60, 0x00, 0x30, 0x00, 0x00, 0x00])?;
            task::sleep_until_us(timer::now_us().saturating_add(20_000));

            // 5. HCI LE Set Scan Enable: Enable = 1, Filter Duplicates = 0 (captures Scan Responses!)
            send_hci_cmd(&[0x01, 0x0C, 0x20, 0x02, 0x01, 0x00])?;

            // Collect advertising reports for `duration_ms` (Ctrl+C abortable)
            let deadline = timer::now_us().saturating_add((duration_ms as u64) * 1_000);
            while timer::now_us() < deadline {
                if uart::take_ctrl_c() {
                    break;
                }
                task::sleep_until_us(timer::now_us().saturating_add(25_000));
            }

            // 6. HCI LE Set Scan Enable: Disable = 0
            let _ = send_hci_cmd(&[0x01, 0x0C, 0x20, 0x02, 0x00, 0x00]);
            task::sleep_until_us(timer::now_us().saturating_add(30_000));
            Ok(())
        })(),
        Err(e) => Err(e),
    };

    // Always cleanly tear down BTDM controller & release 2.4 GHz PHY for Wi-Fi reuse
    unsafe {
        btdm_controller_disable();
        btdm_controller_deinit();
    }
    intr::disable_cpu_irq(intr::CPU_IRQ_BT_MAC);
    intr::disable_cpu_irq(intr::CPU_IRQ_BT_BB);
    intr::disable_cpu_irq(intr::CPU_IRQ_BLE);
    phy::phy_disable();
    radio::set_mode(RadioMode::Off);

    scan_res?;

    let mut out = SCAN_RESULTS.lock().clone();
    out.sort_by(|a, b| b.rssi.cmp(&a.rssi));
    Ok(out)
}
