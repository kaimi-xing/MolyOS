//! Hardware Abstraction Layer (HAL v1) boundary for `moly-core`.
//!
//! `moly-core` has ZERO hardware-specific dependencies. Each target board
//! registers a single static `BoardOps` table (stamped with `MOLY_HAL_ABI_V1`)
//! during early boot:
//! - 13 mandatory core hooks (CPU arch, timer, RNG, console UART0, reboot)
//! - 11 optional peripheral sub-tables (`Option<&'static ...Ops>`) so minimal
//!   boards (like `qemu-virt` or non-wireless MCUs) implement ONLY what their
//!   hardware actually has, while `moly-core` degrades gracefully with clean
//!   `"unsupported on this board"` diagnostics.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicPtr, Ordering};

/// Frozen HAL v1 ABI version (`major << 16 | minor`).
pub const MOLY_HAL_ABI_V1: u32 = 0x0001_0000;

/// Bitmask advertising which optional hardware subsystems a board supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BoardCaps(pub u32);

impl BoardCaps {
    pub const NONE: Self = Self(0);
    pub const GPIO: u32 = 1 << 0;
    pub const GPIO_EXTI: u32 = 1 << 1;
    pub const UART1: u32 = 1 << 2;
    pub const SPI: u32 = 1 << 3;
    pub const PWM: u32 = 1 << 4;
    pub const I2C: u32 = 1 << 5;
    pub const ADC: u32 = 1 << 6;
    pub const FLASH_KV: u32 = 1 << 7;
    pub const FLASH_FS: u32 = 1 << 8;
    pub const WDT: u32 = 1 << 9;
    pub const WIFI: u32 = 1 << 10;
    pub const NET: u32 = 1 << 11;
    pub const MQTT: u32 = 1 << 12;
    pub const BLE: u32 = 1 << 13;
    pub const POWER: u32 = 1 << 14;
    pub const OTA: u32 = 1 << 15;

    #[inline]
    pub const fn contains(self, flag: u32) -> bool {
        (self.0 & flag) == flag
    }

    /// Format a compact slash-separated capability summary for boot banners & `info`.
    pub fn format_summary(self) -> String {
        let mut parts: Vec<&'static str> = Vec::new();
        if self.contains(Self::WIFI) { parts.push("Wi-Fi"); }
        if self.contains(Self::MQTT) { parts.push("MQTT"); }
        if self.contains(Self::BLE) { parts.push("BLE"); }
        if self.contains(Self::GPIO) { parts.push("GPIO"); }
        if self.contains(Self::SPI) { parts.push("SPI"); }
        if self.contains(Self::I2C) { parts.push("I2C"); }
        if self.contains(Self::PWM) { parts.push("PWM"); }
        if self.contains(Self::ADC) { parts.push("ADC"); }
        if self.contains(Self::UART1) { parts.push("UART1"); }
        if self.contains(Self::WDT) { parts.push("WDT"); }
        if self.contains(Self::POWER) { parts.push("Power"); }
        if self.contains(Self::OTA) { parts.push("OTA-A/B"); }
        if self.contains(Self::FLASH_FS) { parts.push("MolyFS"); }
        if parts.is_empty() {
            String::from("Core-Only (UART0/Timer/Heap)")
        } else {
            parts.join("/")
        }
    }
}

/// Physical erase/program geometry of the board's on-chip Flash storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlashGeometry {
    pub sector_size: u32,
    pub write_align: u32,
    pub erased_byte: u8,
}

/// Static metadata describing the active hardware board.
#[derive(Debug, Clone, Copy)]
pub struct BoardInfo {
    pub board_name: &'static str,
    pub arch_name: &'static str,
    pub cpu_freq_mhz: u32,
    pub sram_total_kb: u32,
    pub tick_hz: u32,
    pub gpio_count: u8,
}

/// Direction & pull configuration for a GPIO pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpioMode {
    Input,
    Output,
    InputPullUp,
    InputPullDown,
}

/// Hardware external interrupt edge trigger mode for a GPIO pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpioEdge {
    Off,
    Rising,
    Falling,
    Any,
}

/// Live hardware status of the SPI master bus.
#[derive(Debug, Clone, Copy, Default)]
pub struct SpiStatus {
    pub enabled: bool,
    pub sck_pin: u8,
    pub mosi_pin: u8,
    pub miso_pin: u8,
    pub cs_pin: Option<u8>,
    pub freq_hz: u32,
    pub mode: u8,
    pub loopback: bool,
}

/// Live hardware status of the auxiliary peripheral UART (UART1).
#[derive(Debug, Clone, Copy, Default)]
pub struct UartExtStatus {
    pub enabled: bool,
    pub baud: u32,
    pub tx_pin: u8,
    pub rx_pin: u8,
    pub loopback: bool,
}

/// Live hardware status of a PWM output channel.
#[derive(Debug, Clone, Copy, Default)]
pub struct PwmStatus {
    pub channel: u8,
    pub enabled: bool,
    pub pin: u8,
    pub freq_hz: u32,
    pub duty_permille: u16, // 0..=1000
}

/// Live hardware status of the I2C master bus.
#[derive(Debug, Clone, Copy, Default)]
pub struct I2cStatus {
    pub enabled: bool,
    pub sda_pin: u8,
    pub scl_pin: u8,
    pub freq_hz: u32,
}

/// Discovered 2.4 GHz Wi-Fi Access Point from an active scan.
#[derive(Debug, Clone)]
pub struct WifiApInfo {
    pub ssid: String,
    pub bssid: [u8; 6],
    pub channel: u8,
    pub rssi: i8,
    pub auth: &'static str,
}

/// Live Wi-Fi station + IPv4 network status.
#[derive(Debug, Clone, Default)]
pub struct WifiStatus {
    pub radio_on: bool,
    pub connected: bool,
    pub mac: [u8; 6],
    pub ssid: String,
    pub bssid: [u8; 6],
    pub channel: u8,
    pub rssi: i8,
    pub ip: Option<[u8; 4]>,
    pub prefix_len: u8,
    pub gateway: Option<[u8; 4]>,
    pub dns: Option<[u8; 4]>,
}

/// Result of a synchronous HTTP/1.1 client request.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

/// Discovered Bluetooth Low Energy advertising peripheral.
#[derive(Debug, Clone)]
pub struct BleDevice {
    pub addr: [u8; 6],
    pub addr_type: u8,
    pub rssi: i8,
    pub name: String,
}

/// Live status of BLE 5.0 beacon advertising.
#[derive(Debug, Clone, Default)]
pub struct BleAdvStatus {
    pub active: bool,
    pub mac: [u8; 6],
    pub name: String,
    pub interval_ms: u16,
    pub mfg_len: usize,
}

/// Live status of the pure-Rust BLE GATT NUS wireless console & Wi-Fi provisioning server.
#[derive(Debug, Clone, Default)]
pub struct BleGattStatus {
    pub running: bool,
    pub connected: bool,
    pub notify_enabled: bool,
    pub name: String,
    pub mac: [u8; 6],
    pub rx_count: u32,
    pub tx_count: u32,
}

/// Live status of Dual-Slot A/B Kernel OTA partitions (`ota_0` / `ota_1` / `otadata`).
#[derive(Debug, Clone, Copy, Default)]
pub struct OtaStatus {
    pub active_slot: u8,
    pub active_offset: u32,
    pub inactive_slot: u8,
    pub inactive_offset: u32,
    pub slot_size: u32,
    pub ota_seq: u32,
    pub state: &'static str,
    pub pending_verify: bool,
    pub inactive_valid: bool,
}

/// Live status of hardware power management, reset cause, and sleep counters.
#[derive(Debug, Clone, Copy, Default)]
pub struct PowerStatus {
    pub cpu_freq_mhz: u32,
    pub reset_cause_code: u8,
    pub reset_cause: &'static str,
    pub light_sleep_supported: bool,
    pub deep_sleep_supported: bool,
    pub light_sleep_count: u32,
    pub light_sleep_total_ms: u64,
}

/// Live status of the built-in MQTT 3.1.1 client session.
#[derive(Debug, Clone, Default)]
pub struct MqttStatus {
    pub connected: bool,
    pub broker: String,
    pub port: u16,
    pub client_id: String,
    pub inbox_len: usize,
}

/// Live status of the hardware watchdog timer (WDT).
#[derive(Debug, Clone, Copy, Default)]
pub struct WdtStatus {
    pub enabled: bool,
    pub timeout_ms: u32,
}

// ---------------------------------------------------------------------------
// Optional Peripheral Sub-Tables (HAL v1)
// ---------------------------------------------------------------------------

pub struct GpioOps {
    pub set_mode: fn(pin: u8, mode: GpioMode) -> Result<(), &'static str>,
    pub write: fn(pin: u8, high: bool) -> Result<(), &'static str>,
    pub read: fn(pin: u8) -> Result<bool, &'static str>,
    pub toggle: fn(pin: u8) -> Result<bool, &'static str>,
    pub set_irq: fn(pin: u8, edge: GpioEdge) -> Result<(), &'static str>,
}

pub struct Uart1Ops {
    pub on: fn(baud: u32, tx_pin: Option<u8>, rx_pin: Option<u8>) -> Result<UartExtStatus, &'static str>,
    pub off: fn(),
    pub set_loopback: fn(enable: bool) -> Result<(), &'static str>,
    pub write_byte: fn(u8) -> Result<(), &'static str>,
    pub read_byte: fn() -> Option<u8>,
    pub status: fn() -> UartExtStatus,
}

pub struct SpiOps {
    pub on: fn(
        sck: u8,
        mosi: u8,
        miso: u8,
        cs: Option<u8>,
        freq_hz: u32,
        mode: u8,
    ) -> Result<SpiStatus, &'static str>,
    pub off: fn(),
    pub set_loopback: fn(enable: bool) -> Result<(), &'static str>,
    pub transfer: fn(tx: &[u8], rx: &mut [u8]) -> Result<(), &'static str>,
    pub status: fn() -> SpiStatus,
}

pub struct PwmOps {
    pub setup: fn(ch: u8, pin: u8, freq_hz: u32) -> Result<PwmStatus, &'static str>,
    pub set_duty_pm: fn(ch: u8, permille: u16) -> Result<(), &'static str>,
    pub off: fn(ch: u8) -> Result<(), &'static str>,
    pub status: fn(ch: u8) -> Option<PwmStatus>,
}

pub struct I2cOps {
    pub on: fn(sda: u8, scl: u8, freq_hz: u32) -> Result<I2cStatus, &'static str>,
    pub off: fn(),
    pub status: fn() -> I2cStatus,
    pub probe: fn(addr: u8) -> bool,
    pub write: fn(addr: u8, data: &[u8]) -> Result<(), &'static str>,
    pub read: fn(addr: u8, buf: &mut [u8]) -> Result<(), &'static str>,
    pub write_read: fn(addr: u8, tx: &[u8], rx: &mut [u8]) -> Result<(), &'static str>,
}

pub struct AdcOps {
    pub read_raw: fn(pin: u8) -> Result<u16, &'static str>,
    pub read_mv: fn(pin: u8) -> Result<u32, &'static str>,
}

pub struct FlashOps {
    pub geometry: fn() -> FlashGeometry,
    pub kv_region: fn() -> (u32, u32),
    pub fs_region: fn() -> (u32, u32),
    pub read: fn(offset: u32, buf: &mut [u8]) -> Result<(), &'static str>,
    pub erase_sector: fn(offset: u32) -> Result<(), &'static str>,
    pub write: fn(offset: u32, data: &[u8]) -> Result<(), &'static str>,
}

pub struct WdtOps {
    pub enable: fn(timeout_ms: u32) -> Result<WdtStatus, &'static str>,
    pub feed: fn(),
    pub disable: fn(),
    pub status: fn() -> WdtStatus,
}

pub struct WirelessOps {
    pub wifi_on: fn() -> Result<[u8; 6], &'static str>,
    pub wifi_off: fn() -> Result<(), &'static str>,
    pub wifi_scan: fn() -> Result<Vec<WifiApInfo>, &'static str>,
    pub wifi_connect: fn(ssid: &str, password: &str, timeout_ms: u32) -> Result<WifiStatus, &'static str>,
    pub wifi_disconnect: fn() -> Result<(), &'static str>,
    pub wifi_status: fn() -> WifiStatus,
    pub net_udp_send: fn(ip: [u8; 4], port: u16, payload: &[u8]) -> Result<usize, &'static str>,
    pub net_http_request: fn(
        method: &str,
        url: &str,
        body: Option<&str>,
        timeout_ms: u32,
    ) -> Result<HttpResponse, &'static str>,
    pub net_ntp_sync: fn(server: &str, timeout_ms: u32) -> Result<u64, &'static str>,
    pub mqtt_connect: fn(
        host: &str,
        port: u16,
        client_id: &str,
        user: Option<&str>,
        pass: Option<&str>,
        timeout_ms: u32,
    ) -> Result<(), &'static str>,
    pub mqtt_publish: fn(topic: &str, payload: &[u8], retain: bool) -> Result<(), &'static str>,
    pub mqtt_subscribe: fn(topic: &str) -> Result<(), &'static str>,
    pub mqtt_recv: fn(timeout_ms: u32) -> Result<Option<(String, String)>, &'static str>,
    pub mqtt_close: fn() -> Result<(), &'static str>,
    pub mqtt_status: fn() -> MqttStatus,
    pub ble_scan: fn(duration_ms: u32) -> Result<Vec<BleDevice>, &'static str>,
    pub ble_adv_start: fn(name: &str, interval_ms: u16, mfg_data: &[u8]) -> Result<BleAdvStatus, &'static str>,
    pub ble_adv_stop: fn() -> Result<(), &'static str>,
    pub ble_adv_status: fn() -> BleAdvStatus,
    pub ble_gatt_start: fn(name: &str) -> Result<BleGattStatus, &'static str>,
    pub ble_gatt_stop: fn() -> Result<(), &'static str>,
    pub ble_gatt_send: fn(data: &[u8]) -> Result<usize, &'static str>,
    pub ble_gatt_status: fn() -> BleGattStatus,
}

pub struct PowerOps {
    pub status: fn() -> PowerStatus,
    pub light_sleep_ms: fn(duration_ms: u32) -> Result<u64, &'static str>,
    pub deep_sleep_ms: fn(duration_ms: u32) -> Result<(), &'static str>,
}

pub struct OtaOps {
    pub status: fn() -> OtaStatus,
    pub clone_to_inactive: fn() -> Result<u32, &'static str>,
    pub stage_from_url: fn(url: &str) -> Result<u32, &'static str>,
    pub switch_slot: fn() -> Result<u8, &'static str>,
    pub confirm: fn() -> Result<u8, &'static str>,
    pub rollback: fn() -> Result<u8, &'static str>,
}

/// Top-level HAL v1 vtable implemented by every board support package (BSP).
pub struct BoardOps {
    /// Must equal `MOLY_HAL_ABI_V1`.
    pub abi_version: u32,
    /// Advertised capability bitmask.
    pub caps: BoardCaps,

    // --- 13 Mandatory Core Hooks ---
    pub info: fn() -> BoardInfo,
    pub heap_region: fn() -> (usize, usize),

    // CPU / architecture hooks
    pub irq_save_disable: fn() -> usize,
    pub irq_restore: fn(usize),
    pub wait_for_event: fn(),
    pub trigger_yield: fn(),
    pub init_task_stack: fn(stack_top: usize, entry: usize, arg: usize) -> usize,
    pub start_first_task: fn(first_sp: usize) -> !,

    // Monotonic hardware timer (microseconds) & RNG
    pub now_us: fn() -> u64,
    pub hw_rand_u32: fn() -> u32,

    // Primary console serial (UART0)
    pub uart_write_byte: fn(u8),
    pub uart_read_byte: fn() -> Option<u8>,

    // Power / reset control
    pub reboot: fn() -> !,

    // --- 11 Optional Peripheral Sub-Tables ---
    pub gpio: Option<&'static GpioOps>,
    pub uart1: Option<&'static Uart1Ops>,
    pub spi: Option<&'static SpiOps>,
    pub pwm: Option<&'static PwmOps>,
    pub i2c: Option<&'static I2cOps>,
    pub adc: Option<&'static AdcOps>,
    pub flash: Option<&'static FlashOps>,
    pub wdt: Option<&'static WdtOps>,
    pub wireless: Option<&'static WirelessOps>,
    pub power: Option<&'static PowerOps>,
    pub ota: Option<&'static OtaOps>,
}

static BOARD_PTR: AtomicPtr<BoardOps> = AtomicPtr::new(core::ptr::null_mut());

/// Register the active board HAL v1 table. Must be called once before `moly_core::start()`.
pub fn register_board(ops: &'static BoardOps) {
    assert_eq!(
        ops.abi_version, MOLY_HAL_ABI_V1,
        "HAL ABI version mismatch: expected MOLY_HAL_ABI_V1 (0x00010000)"
    );
    BOARD_PTR.store(ops as *const BoardOps as *mut BoardOps, Ordering::Release);
}

#[inline(always)]
pub fn board() -> &'static BoardOps {
    let ptr = BOARD_PTR.load(Ordering::Acquire);
    debug_assert!(!ptr.is_null(), "moly_core::hal::register_board() not called");
    unsafe { &*ptr }
}

#[inline(always)]
pub fn abi_version() -> u32 { board().abi_version }

#[inline(always)]
pub fn caps() -> BoardCaps { board().caps }

#[inline(always)]
pub fn info() -> BoardInfo { (board().info)() }

#[inline(always)]
pub fn heap_region() -> (usize, usize) { (board().heap_region)() }

#[inline(always)]
pub fn irq_save_disable() -> usize {
    let ptr = BOARD_PTR.load(Ordering::Acquire);
    if ptr.is_null() { return 0; }
    unsafe { ((*ptr).irq_save_disable)() }
}

#[inline(always)]
pub fn irq_restore(saved: usize) {
    let ptr = BOARD_PTR.load(Ordering::Acquire);
    if !ptr.is_null() { unsafe { ((*ptr).irq_restore)(saved) } }
}

#[inline(always)]
pub fn wait_for_event() { (board().wait_for_event)() }

#[inline(always)]
pub fn trigger_yield() { (board().trigger_yield)() }

#[inline(always)]
pub fn init_task_stack(stack_top: usize, entry: usize, arg: usize) -> usize {
    (board().init_task_stack)(stack_top, entry, arg)
}

#[inline(always)]
pub fn start_first_task(first_sp: usize) -> ! { (board().start_first_task)(first_sp) }

#[inline(always)]
pub fn now_us() -> u64 { (board().now_us)() }

#[inline(always)]
pub fn hw_rand_u32() -> u32 { (board().hw_rand_u32)() }

#[inline(always)]
pub fn uart_write_byte(b: u8) { (board().uart_write_byte)(b) }

#[inline(always)]
pub fn uart_write_str(s: &str) {
    let w = board().uart_write_byte;
    for &b in s.as_bytes() {
        if b == b'\n' { w(b'\r'); }
        w(b);
    }
}

#[inline(always)]
pub fn uart_read_byte() -> Option<u8> { (board().uart_read_byte)() }

#[inline(always)]
pub fn reboot() -> ! { (board().reboot)() }

// --- Optional Sub-Table Wrappers ---

#[inline(always)]
pub fn uart1_on(baud: u32, tx: Option<u8>, rx: Option<u8>) -> Result<UartExtStatus, &'static str> {
    let ops = board().uart1.ok_or("UART1 unsupported on this board")?;
    (ops.on)(baud, tx, rx)
}

#[inline(always)]
pub fn uart1_off() {
    if let Some(ops) = board().uart1 { (ops.off)(); }
}

#[inline(always)]
pub fn uart1_set_loopback(en: bool) -> Result<(), &'static str> {
    let ops = board().uart1.ok_or("UART1 unsupported on this board")?;
    (ops.set_loopback)(en)
}

#[inline(always)]
pub fn uart1_write_byte(b: u8) -> Result<(), &'static str> {
    let ops = board().uart1.ok_or("UART1 unsupported on this board")?;
    (ops.write_byte)(b)
}

#[inline(always)]
pub fn uart1_read_byte() -> Option<u8> {
    board().uart1.and_then(|ops| (ops.read_byte)())
}

#[inline(always)]
pub fn uart1_status() -> UartExtStatus {
    board().uart1.map(|ops| (ops.status)()).unwrap_or_default()
}

#[inline(always)]
pub fn gpio_set_mode(pin: u8, mode: GpioMode) -> Result<(), &'static str> {
    let ops = board().gpio.ok_or("GPIO unsupported on this board")?;
    (ops.set_mode)(pin, mode)
}

#[inline(always)]
pub fn gpio_write(pin: u8, high: bool) -> Result<(), &'static str> {
    let ops = board().gpio.ok_or("GPIO unsupported on this board")?;
    (ops.write)(pin, high)
}

#[inline(always)]
pub fn gpio_read(pin: u8) -> Result<bool, &'static str> {
    let ops = board().gpio.ok_or("GPIO unsupported on this board")?;
    (ops.read)(pin)
}

#[inline(always)]
pub fn gpio_toggle(pin: u8) -> Result<bool, &'static str> {
    let ops = board().gpio.ok_or("GPIO unsupported on this board")?;
    (ops.toggle)(pin)
}

#[inline(always)]
pub fn gpio_set_irq(pin: u8, edge: GpioEdge) -> Result<(), &'static str> {
    let ops = board().gpio.ok_or("GPIO EXTI unsupported on this board")?;
    (ops.set_irq)(pin, edge)
}

#[inline(always)]
pub fn spi_on(
    sck: u8,
    mosi: u8,
    miso: u8,
    cs: Option<u8>,
    freq_hz: u32,
    mode: u8,
) -> Result<SpiStatus, &'static str> {
    let ops = board().spi.ok_or("SPI unsupported on this board")?;
    (ops.on)(sck, mosi, miso, cs, freq_hz, mode)
}

#[inline(always)]
pub fn spi_off() {
    if let Some(ops) = board().spi { (ops.off)(); }
}

#[inline(always)]
pub fn spi_set_loopback(enable: bool) -> Result<(), &'static str> {
    let ops = board().spi.ok_or("SPI unsupported on this board")?;
    (ops.set_loopback)(enable)
}

#[inline(always)]
pub fn spi_transfer(tx: &[u8], rx: &mut [u8]) -> Result<(), &'static str> {
    let ops = board().spi.ok_or("SPI unsupported on this board")?;
    (ops.transfer)(tx, rx)
}

#[inline(always)]
pub fn spi_status() -> SpiStatus {
    board().spi.map(|ops| (ops.status)()).unwrap_or_default()
}

#[inline(always)]
pub fn pwm_setup(ch: u8, pin: u8, freq_hz: u32) -> Result<PwmStatus, &'static str> {
    let ops = board().pwm.ok_or("PWM unsupported on this board")?;
    (ops.setup)(ch, pin, freq_hz)
}

#[inline(always)]
pub fn pwm_set_duty_pm(ch: u8, permille: u16) -> Result<(), &'static str> {
    let ops = board().pwm.ok_or("PWM unsupported on this board")?;
    (ops.set_duty_pm)(ch, permille)
}

#[inline(always)]
pub fn pwm_off(ch: u8) -> Result<(), &'static str> {
    let ops = board().pwm.ok_or("PWM unsupported on this board")?;
    (ops.off)(ch)
}

#[inline(always)]
pub fn pwm_status(ch: u8) -> Option<PwmStatus> {
    board().pwm.and_then(|ops| (ops.status)(ch))
}

#[inline(always)]
pub fn i2c_on(sda: u8, scl: u8, freq_hz: u32) -> Result<I2cStatus, &'static str> {
    let ops = board().i2c.ok_or("I2C unsupported on this board")?;
    (ops.on)(sda, scl, freq_hz)
}

#[inline(always)]
pub fn i2c_off() {
    if let Some(ops) = board().i2c { (ops.off)(); }
}

#[inline(always)]
pub fn i2c_status() -> I2cStatus {
    board().i2c.map(|ops| (ops.status)()).unwrap_or_default()
}

#[inline(always)]
pub fn i2c_probe(addr: u8) -> bool {
    board().i2c.map(|ops| (ops.probe)(addr)).unwrap_or(false)
}

#[inline(always)]
pub fn i2c_write(addr: u8, data: &[u8]) -> Result<(), &'static str> {
    let ops = board().i2c.ok_or("I2C unsupported on this board")?;
    (ops.write)(addr, data)
}

#[inline(always)]
pub fn i2c_read(addr: u8, buf: &mut [u8]) -> Result<(), &'static str> {
    let ops = board().i2c.ok_or("I2C unsupported on this board")?;
    (ops.read)(addr, buf)
}

#[inline(always)]
pub fn i2c_write_read(addr: u8, tx: &[u8], rx: &mut [u8]) -> Result<(), &'static str> {
    let ops = board().i2c.ok_or("I2C unsupported on this board")?;
    (ops.write_read)(addr, tx, rx)
}

#[inline(always)]
pub fn adc_read_raw(pin: u8) -> Result<u16, &'static str> {
    let ops = board().adc.ok_or("ADC unsupported on this board")?;
    (ops.read_raw)(pin)
}

#[inline(always)]
pub fn adc_read_mv(pin: u8) -> Result<u32, &'static str> {
    let ops = board().adc.ok_or("ADC unsupported on this board")?;
    (ops.read_mv)(pin)
}

#[inline(always)]
pub fn flash_geometry() -> Option<FlashGeometry> {
    board().flash.map(|ops| (ops.geometry)())
}

#[inline(always)]
pub fn flash_kv_region() -> (u32, u32) {
    board().flash.map(|ops| (ops.kv_region)()).unwrap_or((0, 0))
}

#[inline(always)]
pub fn flash_fs_region() -> (u32, u32) {
    board().flash.map(|ops| (ops.fs_region)()).unwrap_or((0, 0))
}

#[inline(always)]
pub fn flash_read(offset: u32, buf: &mut [u8]) -> Result<(), &'static str> {
    let ops = board().flash.ok_or("Flash storage unsupported on this board")?;
    (ops.read)(offset, buf)
}

#[inline(always)]
pub fn flash_erase_sector(offset: u32) -> Result<(), &'static str> {
    let ops = board().flash.ok_or("Flash storage unsupported on this board")?;
    (ops.erase_sector)(offset)
}

#[inline(always)]
pub fn flash_write(offset: u32, data: &[u8]) -> Result<(), &'static str> {
    let ops = board().flash.ok_or("Flash storage unsupported on this board")?;
    (ops.write)(offset, data)
}

#[inline(always)]
pub fn wifi_on() -> Result<[u8; 6], &'static str> {
    let ops = board().wireless.ok_or("Wi-Fi unsupported on this board")?;
    (ops.wifi_on)()
}

#[inline(always)]
pub fn wifi_off() -> Result<(), &'static str> {
    let ops = board().wireless.ok_or("Wi-Fi unsupported on this board")?;
    (ops.wifi_off)()
}

#[inline(always)]
pub fn wifi_scan() -> Result<Vec<WifiApInfo>, &'static str> {
    let ops = board().wireless.ok_or("Wi-Fi unsupported on this board")?;
    (ops.wifi_scan)()
}

#[inline(always)]
pub fn wifi_connect(ssid: &str, password: &str, timeout_ms: u32) -> Result<WifiStatus, &'static str> {
    let ops = board().wireless.ok_or("Wi-Fi unsupported on this board")?;
    (ops.wifi_connect)(ssid, password, timeout_ms)
}

#[inline(always)]
pub fn wifi_disconnect() -> Result<(), &'static str> {
    let ops = board().wireless.ok_or("Wi-Fi unsupported on this board")?;
    (ops.wifi_disconnect)()
}

#[inline(always)]
pub fn wifi_status() -> WifiStatus {
    board().wireless.map(|ops| (ops.wifi_status)()).unwrap_or_default()
}

#[inline(always)]
pub fn net_udp_send(ip: [u8; 4], port: u16, payload: &[u8]) -> Result<usize, &'static str> {
    let ops = board().wireless.ok_or("Networking unsupported on this board")?;
    (ops.net_udp_send)(ip, port, payload)
}

#[inline(always)]
pub fn net_http_request(
    method: &str,
    url: &str,
    body: Option<&str>,
    timeout_ms: u32,
) -> Result<HttpResponse, &'static str> {
    let ops = board().wireless.ok_or("Networking unsupported on this board")?;
    (ops.net_http_request)(method, url, body, timeout_ms)
}

#[inline(always)]
pub fn net_ntp_sync(server: &str, timeout_ms: u32) -> Result<u64, &'static str> {
    let ops = board().wireless.ok_or("Networking unsupported on this board")?;
    (ops.net_ntp_sync)(server, timeout_ms)
}

#[inline(always)]
pub fn mqtt_connect(
    host: &str,
    port: u16,
    client_id: &str,
    user: Option<&str>,
    pass: Option<&str>,
    timeout_ms: u32,
) -> Result<(), &'static str> {
    let ops = board().wireless.ok_or("MQTT unsupported on this board")?;
    (ops.mqtt_connect)(host, port, client_id, user, pass, timeout_ms)
}

#[inline(always)]
pub fn mqtt_publish(topic: &str, payload: &[u8], retain: bool) -> Result<(), &'static str> {
    let ops = board().wireless.ok_or("MQTT unsupported on this board")?;
    (ops.mqtt_publish)(topic, payload, retain)
}

#[inline(always)]
pub fn mqtt_subscribe(topic: &str) -> Result<(), &'static str> {
    let ops = board().wireless.ok_or("MQTT unsupported on this board")?;
    (ops.mqtt_subscribe)(topic)
}

#[inline(always)]
pub fn mqtt_recv(timeout_ms: u32) -> Result<Option<(String, String)>, &'static str> {
    let ops = board().wireless.ok_or("MQTT unsupported on this board")?;
    (ops.mqtt_recv)(timeout_ms)
}

#[inline(always)]
pub fn mqtt_close() -> Result<(), &'static str> {
    let ops = board().wireless.ok_or("MQTT unsupported on this board")?;
    (ops.mqtt_close)()
}

#[inline(always)]
pub fn mqtt_status() -> MqttStatus {
    board().wireless.map(|ops| (ops.mqtt_status)()).unwrap_or_default()
}

#[inline(always)]
pub fn ble_scan(duration_ms: u32) -> Result<Vec<BleDevice>, &'static str> {
    let ops = board().wireless.ok_or("BLE unsupported on this board")?;
    (ops.ble_scan)(duration_ms)
}

#[inline(always)]
pub fn ble_adv_start(
    name: &str,
    interval_ms: u16,
    mfg_data: &[u8],
) -> Result<BleAdvStatus, &'static str> {
    let ops = board().wireless.ok_or("BLE unsupported on this board")?;
    (ops.ble_adv_start)(name, interval_ms, mfg_data)
}

#[inline(always)]
pub fn ble_adv_stop() -> Result<(), &'static str> {
    let ops = board().wireless.ok_or("BLE unsupported on this board")?;
    (ops.ble_adv_stop)()
}

#[inline(always)]
pub fn ble_adv_status() -> BleAdvStatus {
    board()
        .wireless
        .map(|ops| (ops.ble_adv_status)())
        .unwrap_or_default()
}

#[inline(always)]
pub fn ble_gatt_start(name: &str) -> Result<BleGattStatus, &'static str> {
    let ops = board().wireless.ok_or("BLE GATT unsupported on this board")?;
    (ops.ble_gatt_start)(name)
}

#[inline(always)]
pub fn ble_gatt_stop() -> Result<(), &'static str> {
    let ops = board().wireless.ok_or("BLE GATT unsupported on this board")?;
    (ops.ble_gatt_stop)()
}

#[inline(always)]
pub fn ble_gatt_send(data: &[u8]) -> Result<usize, &'static str> {
    let ops = board().wireless.ok_or("BLE GATT unsupported on this board")?;
    (ops.ble_gatt_send)(data)
}

#[inline(always)]
pub fn ble_gatt_status() -> BleGattStatus {
    board()
        .wireless
        .map(|ops| (ops.ble_gatt_status)())
        .unwrap_or_default()
}

#[inline(always)]
pub fn wdt_enable(timeout_ms: u32) -> Result<WdtStatus, &'static str> {
    let ops = board().wdt.ok_or("Hardware WDT unsupported on this board")?;
    (ops.enable)(timeout_ms)
}

#[inline(always)]
pub fn wdt_feed() {
    if let Some(ops) = board().wdt { (ops.feed)(); }
}

#[inline(always)]
pub fn wdt_disable() {
    if let Some(ops) = board().wdt { (ops.disable)(); }
}

#[inline(always)]
pub fn wdt_status() -> WdtStatus {
    board().wdt.map(|ops| (ops.status)()).unwrap_or_default()
}

#[inline(always)]
pub fn power_status() -> Option<PowerStatus> {
    board().power.map(|ops| (ops.status)())
}

#[inline(always)]
pub fn power_light_sleep_ms(duration_ms: u32) -> Result<u64, &'static str> {
    let ops = board()
        .power
        .ok_or("Hardware power management unsupported on this board")?;
    (ops.light_sleep_ms)(duration_ms)
}

#[inline(always)]
pub fn power_deep_sleep_ms(duration_ms: u32) -> Result<(), &'static str> {
    let ops = board()
        .power
        .ok_or("Hardware power management unsupported on this board")?;
    (ops.deep_sleep_ms)(duration_ms)
}

#[inline(always)]
pub fn ota_status() -> Option<OtaStatus> {
    board().ota.map(|ops| (ops.status)())
}

#[inline(always)]
pub fn ota_clone_to_inactive() -> Result<u32, &'static str> {
    let ops = board().ota.ok_or("Dual-slot kernel OTA unsupported on this board")?;
    (ops.clone_to_inactive)()
}

#[inline(always)]
pub fn ota_stage_from_url(url: &str) -> Result<u32, &'static str> {
    let ops = board().ota.ok_or("Dual-slot kernel OTA unsupported on this board")?;
    (ops.stage_from_url)(url)
}

#[inline(always)]
pub fn ota_switch_slot() -> Result<u8, &'static str> {
    let ops = board().ota.ok_or("Dual-slot kernel OTA unsupported on this board")?;
    (ops.switch_slot)()
}

#[inline(always)]
pub fn ota_confirm() -> Result<u8, &'static str> {
    let ops = board().ota.ok_or("Dual-slot kernel OTA unsupported on this board")?;
    (ops.confirm)()
}

#[inline(always)]
pub fn ota_rollback() -> Result<u8, &'static str> {
    let ops = board().ota.ok_or("Dual-slot kernel OTA unsupported on this board")?;
    (ops.rollback)()
}
