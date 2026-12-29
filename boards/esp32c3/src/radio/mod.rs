//! Native ESP32-C3 2.4 GHz Radio Subsystem (Wi-Fi 802.11b/g/n + BLE 5.0) for Moly OS.
//!
//! Directly bridges Espressif's precompiled ESP32-C3 PHY / 802.11 MAC / WPA2-WPA3 supplicant /
//! BTDM controller libraries (`esp-wifi-sys`) onto Moly OS's own 1000 Hz preemptive RISC-V
//! scheduler, interrupt matrix, and kernel heap — zero FreeRTOS, zero ESP-IDF runtime.
//!
//! Wi-Fi and BLE operate in mutually exclusive radio modes to fit comfortably inside
//! ESP32-C3's 400 KiB internal SRAM while leaving >150 KiB free for user scripts & `smoltcp`.

pub mod ble;
pub mod ble_gatt;
pub mod compat;
pub mod net;
pub mod phy;
pub mod wifi_ll;

use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

/// Active 2.4 GHz radio ownership mode (mutually exclusive).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RadioMode {
    Off = 0,
    Wifi = 1,
    Ble = 2,
}

static RADIO_MODE: AtomicU8 = AtomicU8::new(RadioMode::Off as u8);

/// Registered Wi-Fi hardware ISR `(fn_ptr, arg_ptr)` invoked by `WIFI_MAC` / `WIFI_PWR`.
static WIFI_ISR_FN: AtomicUsize = AtomicUsize::new(0);
static WIFI_ISR_ARG: AtomicUsize = AtomicUsize::new(0);

/// Registered BTDM hardware ISRs: slot 5 (`RWBT`/`BT_BB`) and slot 8 (`RWBLE`).
static BT_ISR5_FN: AtomicUsize = AtomicUsize::new(0);
static BT_ISR5_ARG: AtomicUsize = AtomicUsize::new(0);
static BT_ISR8_FN: AtomicUsize = AtomicUsize::new(0);
static BT_ISR8_ARG: AtomicUsize = AtomicUsize::new(0);

pub fn mode() -> RadioMode {
    match RADIO_MODE.load(Ordering::Acquire) {
        1 => RadioMode::Wifi,
        2 => RadioMode::Ble,
        _ => RadioMode::Off,
    }
}

pub fn set_mode(m: RadioMode) {
    RADIO_MODE.store(m as u8, Ordering::Release);
}

/// Read the factory-burned 6-byte base MAC address from ESP32-C3 `EFUSE_BLK1`.
///
/// On real silicon, every ESP32-C3 has a unique non-zero Espressif OUI MAC.
/// On Espressif QEMU without an eFuse image, `EFUSE_BLK1` reads all zeros.
pub fn read_base_mac() -> [u8; 6] {
    unsafe {
        let efuse = esp32c3::EFUSE::steal();
        let mac0 = efuse.rd_mac_spi_sys_0().read().bits();
        let mac1 = efuse.rd_mac_spi_sys_1().read().bits();
        [
            ((mac1 >> 8) & 0xFF) as u8,
            (mac1 & 0xFF) as u8,
            ((mac0 >> 24) & 0xFF) as u8,
            ((mac0 >> 16) & 0xFF) as u8,
            ((mac0 >> 8) & 0xFF) as u8,
            (mac0 & 0xFF) as u8,
        ]
    }
}

/// Derive interface-specific MAC address (`0=STA`, `1=SoftAP`, `2=BT`, `3=ETH`).
pub fn read_mac(mac_type: u32) -> [u8; 6] {
    let mut mac = read_base_mac();
    if mac == [0; 6] {
        // Fallback locally administered MAC (only used if eFuse is unprogrammed)
        mac = [0x02, 0x4D, 0x4F, 0x4C, 0x59, 0x00];
    }
    match mac_type {
        1 => mac[5] = mac[5].wrapping_add(1),
        2 => mac[5] = mac[5].wrapping_add(2),
        3 => mac[5] = mac[5].wrapping_add(3),
        _ => {}
    }
    mac
}

/// Returns `true` when running inside unemulated QEMU (no physical 2.4 GHz radio / blank eFuse).
pub fn is_qemu_env() -> bool {
    let mac = read_base_mac();
    mac == [0; 6] || mac == [0xFF; 6]
}

pub fn register_wifi_isr(fn_ptr: usize, arg_ptr: usize) {
    WIFI_ISR_ARG.store(arg_ptr, Ordering::Relaxed);
    WIFI_ISR_FN.store(fn_ptr, Ordering::Release);
}

pub fn register_bt_isr(slot: i32, fn_ptr: usize, arg_ptr: usize) {
    match slot {
        5 => {
            BT_ISR5_ARG.store(arg_ptr, Ordering::Relaxed);
            BT_ISR5_FN.store(fn_ptr, Ordering::Release);
        }
        8 => {
            BT_ISR8_ARG.store(arg_ptr, Ordering::Relaxed);
            BT_ISR8_FN.store(fn_ptr, Ordering::Release);
        }
        _ => {}
    }
}

/// Invoked from `__moly_board_trap_handler` (IRAM) on `WIFI_MAC` / `WIFI_PWR` IRQ.
#[link_section = ".iram.text"]
pub fn on_wifi_isr() {
    let f = WIFI_ISR_FN.load(Ordering::Acquire);
    if f != 0 {
        let arg = WIFI_ISR_ARG.load(Ordering::Relaxed) as *mut core::ffi::c_void;
        let handler: unsafe extern "C" fn(*mut core::ffi::c_void) =
            unsafe { core::mem::transmute(f) };
        unsafe { handler(arg) };
    }
}

/// Invoked from `__moly_board_trap_handler` (IRAM) on `RWBT`/`BT_BB` (slot 5) or `RWBLE` (slot 8).
#[link_section = ".iram.text"]
pub fn on_bt_isr(slot: i32) {
    let (f, arg) = match slot {
        5 => (
            BT_ISR5_FN.load(Ordering::Acquire),
            BT_ISR5_ARG.load(Ordering::Relaxed),
        ),
        8 => (
            BT_ISR8_FN.load(Ordering::Acquire),
            BT_ISR8_ARG.load(Ordering::Relaxed),
        ),
        _ => (0, 0),
    };
    if f != 0 {
        let handler: unsafe extern "C" fn(*mut core::ffi::c_void) =
            unsafe { core::mem::transmute(f) };
        unsafe { handler(arg as *mut core::ffi::c_void) };
    }
}
