//! ESP32-C3 2.4 GHz RF PHY power domain, clocks, calibration, and USB-JTAG clock preservation.
//!
//! Critical XIAO ESP32-C3 requirement: calls `phy_bbpll_en_usb(true)` before `register_chipv7_phy`
//! so the native USB-Serial/JTAG console never disconnects when the 2.4 GHz BBPLL calibrates!

use alloc::boxed::Box;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use esp_wifi_sys::include::{
    esp_phy_calibration_data_t, esp_phy_calibration_mode_t_PHY_RF_CAL_FULL, esp_phy_init_data_t,
    phy_close_rf, phy_dig_reg_backup, phy_wakeup_init, phy_xpd_tsens, register_chipv7_phy,
};

extern "C" {
    fn phy_bbpll_en_usb(param: bool);
    fn coex_pti_v2();
}

const SYSTEM_WIFI_CLK_EN: u32 = 0x00FB_9FCF;
const SYSTEM_WIFI_CLK_WIFI_BT_COMMON_M: u32 = 0x0078_078F;
const WIFI_BT_SDIO_CLK: u32 = (1 << 5) | (1 << 12);

const SYSTEM_WIFIBB_RST: u32 = 1 << 0;
const SYSTEM_FE_RST: u32 = 1 << 1;
const SYSTEM_WIFIMAC_RST: u32 = 1 << 2;
const SYSTEM_BTBB_RST: u32 = 1 << 3;
const SYSTEM_BTMAC_RST: u32 = 1 << 4;
const SYSTEM_RW_BTMAC_RST: u32 = 1 << 9;
const SYSTEM_RW_BTMAC_REG_RST: u32 = 1 << 11;
const SYSTEM_BTBB_REG_RST: u32 = 1 << 13;

const MODEM_RESET_FIELD_WHEN_PU: u32 = SYSTEM_WIFIBB_RST
    | SYSTEM_FE_RST
    | SYSTEM_WIFIMAC_RST
    | SYSTEM_BTBB_RST
    | SYSTEM_BTMAC_RST
    | SYSTEM_RW_BTMAC_RST
    | SYSTEM_RW_BTMAC_REG_RST
    | SYSTEM_BTBB_REG_RST;

/// Default ESP32-C3 128-byte RF PHY initialization table (max TX power = 20 dBm, Espressif IDF v5.2).
static PHY_INIT_DATA_DEFAULT: esp_phy_init_data_t = esp_phy_init_data_t {
    params: [
        0x00, 0x00, 0x50, 0x50, 0x50, 0x4c, 0x4c, 0x48, 0x4c, 0x48, 0x48, 0x44, 0x4a, 0x46, 0x46,
        0x42, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0x74, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ],
};

const SOC_PHY_DIG_REGS_WORDS: usize = 21;
static mut SOC_PHY_DIG_REGS_MEM: [u32; SOC_PHY_DIG_REGS_WORDS] = [0u32; SOC_PHY_DIG_REGS_WORDS];
static PHY_CALIBRATED: AtomicBool = AtomicBool::new(false);
static PHY_REG_STORED: AtomicBool = AtomicBool::new(false);
static PHY_POWER_INIT: AtomicBool = AtomicBool::new(false);
static PHY_ACCESS_REF: AtomicU32 = AtomicU32::new(0);

/// Power up the ESP32-C3 Wi-Fi/BT modem power domain and release isolation.
pub fn enable_power_domain() {
    let saved = moly_arch_riscv32::irq_save_disable();
    if PHY_POWER_INIT.load(Ordering::Acquire) {
        moly_arch_riscv32::irq_restore(saved);
        return;
    }
    PHY_POWER_INIT.store(true, Ordering::Release);
    unsafe {
        let rtc = esp32c3::RTC_CNTL::steal();
        let apb = esp32c3::APB_CTRL::steal();

        rtc.dig_pwc().modify(|_, w| w.wifi_force_pd().clear_bit());

        apb.wifi_rst_en()
            .modify(|r, w| w.bits(r.bits() | MODEM_RESET_FIELD_WHEN_PU));
        apb.wifi_rst_en()
            .modify(|r, w| w.bits(r.bits() & !MODEM_RESET_FIELD_WHEN_PU));

        rtc.dig_iso().modify(|_, w| w.wifi_force_iso().clear_bit());

        // Enable Wi-Fi & BT base peripheral clocks
        apb.wifi_clk_en()
            .modify(|r, w| w.bits((r.bits() & !WIFI_BT_SDIO_CLK) | SYSTEM_WIFI_CLK_EN));
    }
    moly_arch_riscv32::irq_restore(saved);
}

pub fn wifi_clock_enable() {
    let saved = moly_arch_riscv32::irq_save_disable();
    unsafe {
        let apb = esp32c3::APB_CTRL::steal();
        apb.wifi_clk_en()
            .modify(|r, w| w.bits((r.bits() & !WIFI_BT_SDIO_CLK) | SYSTEM_WIFI_CLK_EN));
    }
    moly_arch_riscv32::irq_restore(saved);
}

pub fn wifi_clock_disable() {
    // Keep common clocks enabled while hardware RNG is used by the kernel
}

pub fn wifi_reset_mac() {
    let saved = moly_arch_riscv32::irq_save_disable();
    unsafe {
        let apb = esp32c3::APB_CTRL::steal();
        apb.wifi_rst_en()
            .modify(|r, w| w.bits(r.bits() | SYSTEM_WIFIMAC_RST));
        apb.wifi_rst_en()
            .modify(|r, w| w.bits(r.bits() & !SYSTEM_WIFIMAC_RST));
    }
    moly_arch_riscv32::irq_restore(saved);
}

pub fn wifi_rtc_enable_iso() {
    let saved = moly_arch_riscv32::irq_save_disable();
    unsafe {
        esp32c3::RTC_CNTL::steal()
            .dig_iso()
            .modify(|_, w| w.wifi_force_iso().set_bit());
    }
    moly_arch_riscv32::irq_restore(saved);
}

pub fn wifi_rtc_disable_iso() {
    let saved = moly_arch_riscv32::irq_save_disable();
    unsafe {
        esp32c3::RTC_CNTL::steal()
            .dig_iso()
            .modify(|_, w| w.wifi_force_iso().clear_bit());
    }
    moly_arch_riscv32::irq_restore(saved);
}

fn phy_enable_clock() {
    unsafe {
        esp32c3::APB_CTRL::steal()
            .wifi_clk_en()
            .modify(|r, w| w.bits(r.bits() | SYSTEM_WIFI_CLK_WIFI_BT_COMMON_M));
    }
}

fn phy_disable_clock() {
    unsafe {
        esp32c3::APB_CTRL::steal()
            .wifi_clk_en()
            .modify(|r, w| w.bits(r.bits() & !SYSTEM_WIFI_CLK_WIFI_BT_COMMON_M));
    }
}

fn phy_calibrate_once() {
    // Heap-allocate the 1904-byte calibration scratch struct so we never blow task stack
    let mut cal_data: Box<esp_phy_calibration_data_t> = Box::new(esp_phy_calibration_data_t {
        version: [0; 4],
        mac: [0; 6],
        opaque: [0; 1894],
    });
    unsafe {
        // Keep native USB-Serial/JTAG BBPLL clock alive during RF calibration!
        phy_bbpll_en_usb(true);
        let _ = register_chipv7_phy(
            &PHY_INIT_DATA_DEFAULT,
            cal_data.as_mut(),
            esp_phy_calibration_mode_t_PHY_RF_CAL_FULL,
        );
    }
}

/// Reference-counted RF PHY enable (called by `wifi_osi_funcs._phy_enable` and BLE init).
pub fn phy_enable() {
    enable_power_domain();
    let saved = moly_arch_riscv32::irq_save_disable();
    let prev = PHY_ACCESS_REF.load(Ordering::Acquire);
    PHY_ACCESS_REF.store(prev + 1, Ordering::Release);
    if prev == 0 {
        phy_enable_clock();
        if !PHY_CALIBRATED.load(Ordering::Acquire) {
            // Restore IRQs? No, phy calibration touches REGI2C/RF regs atomically
            phy_calibrate_once();
            PHY_CALIBRATED.store(true, Ordering::Release);
        } else {
            unsafe {
                phy_wakeup_init();
                if PHY_REG_STORED.load(Ordering::Acquire) {
                    phy_dig_reg_backup(false, core::ptr::addr_of_mut!(SOC_PHY_DIG_REGS_MEM).cast());
                }
            }
        }
        unsafe {
            coex_pti_v2();
        }
    }
    moly_arch_riscv32::irq_restore(saved);
}

/// Reference-counted RF PHY disable (backs up digital regs, powers down RF front-end).
pub fn phy_disable() {
    let saved = moly_arch_riscv32::irq_save_disable();
    let prev = PHY_ACCESS_REF.load(Ordering::Acquire);
    if prev == 0 {
        moly_arch_riscv32::irq_restore(saved);
        return;
    }
    PHY_ACCESS_REF.store(prev - 1, Ordering::Release);
    if prev == 1 {
        unsafe {
            phy_dig_reg_backup(true, core::ptr::addr_of_mut!(SOC_PHY_DIG_REGS_MEM).cast());
            PHY_REG_STORED.store(true, Ordering::Release);
            phy_close_rf();
            phy_xpd_tsens();
        }
        phy_disable_clock();
    }
    moly_arch_riscv32::irq_restore(saved);
}

#[no_mangle]
pub extern "C" fn esp_wifi_bt_power_domain_on() {
    enable_power_domain();
}

#[no_mangle]
pub extern "C" fn esp_wifi_bt_power_domain_off() {
    // Kept powered while radio may be toggled between Wi-Fi and BLE
}
