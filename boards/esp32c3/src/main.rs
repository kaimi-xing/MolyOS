//! ESP32-C3 Board Support Package (BSP) entry point for Moly OS v1.6.3.
//!
//! Connects ESP32-C3 real hardware peripherals (`esp32c3` PAC), `moly-arch-riscv32`,
//! `moly-net`, and `moly-osal` into the hardware-agnostic `moly-core` HAL v1 kernel.

#![no_std]
#![no_main]

extern crate alloc;

mod adc;
mod flash;
mod gpio;
mod i2c;
mod intr;
mod ota;
mod power;
mod pwm;
mod radio;
mod rng;
mod spi;
mod timer;
mod uart;
mod uart1;
mod usb_serial;
mod wdt;

use core::arch::global_asm;
use core::panic::PanicInfo;

use moly_core::hal::{
    self, AdcOps, BoardCaps, BoardInfo, BoardOps, FlashOps, GpioOps, I2cOps, OtaOps, PowerOps,
    PwmOps, SpiOps, Uart1Ops, WdtOps, WirelessOps, MOLY_HAL_ABI_V1,
};
use moly_core::println;

extern "C" {
    static _heap_start: u8;
    static _heap_end: u8;
}

const fn fixed_str<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && i < N - 1 {
        out[i] = bytes[i];
        i += 1;
    }
    out
}

/// Standard 256-byte ESP-IDF application descriptor placed at DROM offset 0 (`0x3C00_0020`).
/// Required by `espflash` and ESP32-C3 2nd-stage bootloader so the exact same image runs on
/// Espressif QEMU, Wokwi, and physical ESP32-C3 boards.
#[repr(C)]
struct EspAppDesc {
    magic_word: u32,
    secure_version: u32,
    reserv1: [u32; 2],
    version: [u8; 32],
    project_name: [u8; 32],
    time: [u8; 16],
    date: [u8; 16],
    idf_ver: [u8; 32],
    app_elf_sha256: [u8; 32],
    min_efuse_blk_rev_full: u16,
    max_efuse_blk_rev_full: u16,
    mmu_page_size: u8,
    reserv3: [u8; 3],
    reserv2: [u32; 18],
}

#[used]
#[no_mangle]
#[link_section = ".rodata_desc"]
static ESP_APP_DESC: EspAppDesc = EspAppDesc {
    magic_word: 0xABCD_5432,
    secure_version: 0,
    reserv1: [0; 2],
    version: fixed_str(env!("CARGO_PKG_VERSION")),
    project_name: fixed_str("Moly OS"),
    time: fixed_str("00:00:00"),
    date: fixed_str("2026-12-29"),
    idf_ver: fixed_str("moly-bare-metal"),
    app_elf_sha256: [0; 32],
    min_efuse_blk_rev_full: 0,
    max_efuse_blk_rev_full: 0xFFFF,
    mmu_page_size: 0,
    reserv3: [0; 3],
    reserv2: [0; 18],
};

global_asm!(
    r#"
    .section .iram.entry, "ax"
    .globl _start
_start:
    # Mask interrupts during early board initialization
    csrw mstatus, zero

    # Initialize early boot stack in DRAM
    la sp, _boot_stack_top

    # Zero-initialize .bss
    la t0, _bss_start
    la t1, _bss_end
1:
    bgeu t0, t1, 2f
    sw zero, 0(t0)
    addi t0, t0, 4
    j 1b
2:
    call esp32c3_boot
3:
    wfi
    j 3b
"#
);

fn board_info() -> BoardInfo {
    BoardInfo {
        board_name: "ESP32-C3 (RISC-V IoT MCU)",
        arch_name: "riscv32imc (M-Mode)",
        cpu_freq_mhz: 160,
        sram_total_kb: 400,
        tick_hz: timer::TICK_HZ,
        gpio_count: gpio::GPIO_COUNT,
    }
}

fn heap_region() -> (usize, usize) {
    let start = unsafe { &_heap_start as *const u8 as usize };
    let end = unsafe { &_heap_end as *const u8 as usize };
    (start, end.saturating_sub(start))
}

static ESP32C3_GPIO: GpioOps = GpioOps {
    set_mode: gpio::set_mode,
    write: gpio::write,
    read: gpio::read,
    toggle: gpio::toggle,
    set_irq: gpio::set_irq,
};

static ESP32C3_UART1: Uart1Ops = Uart1Ops {
    on: uart1::on,
    off: uart1::off,
    set_loopback: uart1::set_loopback,
    write_byte: uart1::write_byte,
    read_byte: uart1::read_byte,
    status: uart1::status,
};

static ESP32C3_SPI: SpiOps = SpiOps {
    on: spi::on,
    off: spi::off,
    set_loopback: spi::set_loopback,
    transfer: spi::transfer,
    status: spi::status,
};

static ESP32C3_PWM: PwmOps = PwmOps {
    setup: pwm::setup,
    set_duty_pm: pwm::set_duty_pm,
    off: pwm::off,
    status: pwm::status,
};

static ESP32C3_I2C: I2cOps = I2cOps {
    on: i2c::on,
    off: i2c::off,
    status: i2c::status,
    probe: i2c::probe,
    write: i2c::write,
    read: i2c::read,
    write_read: i2c::write_read,
};

static ESP32C3_ADC: AdcOps = AdcOps {
    read_raw: adc::read_raw,
    read_mv: adc::read_mv,
};

static ESP32C3_FLASH: FlashOps = FlashOps {
    geometry: flash::geometry,
    kv_region: flash::kv_region,
    fs_region: flash::fs_region,
    read: flash::read,
    erase_sector: flash::erase_sector,
    write: flash::write,
};

static ESP32C3_WDT: WdtOps = WdtOps {
    enable: wdt::enable,
    feed: wdt::feed,
    disable: wdt::disable,
    status: wdt::status,
};

static ESP32C3_WIRELESS: WirelessOps = WirelessOps {
    wifi_on: radio::net::wifi_on,
    wifi_off: radio::net::wifi_off,
    wifi_scan: radio::net::wifi_scan,
    wifi_connect: radio::net::wifi_connect,
    wifi_disconnect: radio::net::wifi_disconnect,
    wifi_status: radio::net::wifi_status,
    net_udp_send: radio::net::net_udp_send,
    net_http_request: radio::net::net_http_request,
    net_ntp_sync: radio::net::net_ntp_sync,
    mqtt_connect: radio::net::mqtt_connect,
    mqtt_publish: radio::net::mqtt_publish,
    mqtt_subscribe: radio::net::mqtt_subscribe,
    mqtt_recv: radio::net::mqtt_recv,
    mqtt_close: radio::net::mqtt_close,
    mqtt_status: radio::net::mqtt_status,
    ble_scan: radio::ble::ble_scan,
    ble_adv_start: radio::ble::ble_adv_start,
    ble_adv_stop: radio::ble::ble_adv_stop,
    ble_adv_status: radio::ble::ble_adv_status,
    ble_gatt_start: radio::ble_gatt::ble_gatt_start,
    ble_gatt_stop: radio::ble_gatt::ble_gatt_stop,
    ble_gatt_send: radio::ble_gatt::ble_gatt_send,
    ble_gatt_status: radio::ble_gatt::ble_gatt_status,
};

static ESP32C3_POWER: PowerOps = PowerOps {
    status: power::status,
    light_sleep_ms: power::light_sleep_ms,
    deep_sleep_ms: power::deep_sleep_ms,
};

static ESP32C3_OTA: OtaOps = OtaOps {
    status: ota::status,
    clone_to_inactive: ota::clone_to_inactive,
    stage_from_url: ota::stage_from_url,
    switch_slot: ota::switch_slot,
    confirm: ota::confirm,
    rollback: ota::rollback,
};

static ESP32C3_BOARD: BoardOps = BoardOps {
    abi_version: MOLY_HAL_ABI_V1,
    caps: BoardCaps(
        BoardCaps::GPIO
            | BoardCaps::GPIO_EXTI
            | BoardCaps::UART1
            | BoardCaps::SPI
            | BoardCaps::PWM
            | BoardCaps::I2C
            | BoardCaps::ADC
            | BoardCaps::FLASH_KV
            | BoardCaps::FLASH_FS
            | BoardCaps::WDT
            | BoardCaps::WIFI
            | BoardCaps::NET
            | BoardCaps::MQTT
            | BoardCaps::BLE
            | BoardCaps::POWER
            | BoardCaps::OTA,
    ),
    info: board_info,
    heap_region,
    irq_save_disable: moly_arch_riscv32::irq_save_disable,
    irq_restore: moly_arch_riscv32::irq_restore,
    wait_for_event: moly_arch_riscv32::wait_for_event,
    trigger_yield: moly_arch_riscv32::trigger_yield,
    init_task_stack: moly_arch_riscv32::init_task_stack,
    start_first_task: moly_arch_riscv32::start_first_task,
    now_us: timer::now_us,
    hw_rand_u32: rng::read_u32,
    uart_write_byte: uart::write_byte,
    uart_read_byte: uart::read_byte,
    reboot: wdt::software_reset,
    gpio: Some(&ESP32C3_GPIO),
    uart1: Some(&ESP32C3_UART1),
    spi: Some(&ESP32C3_SPI),
    pwm: Some(&ESP32C3_PWM),
    i2c: Some(&ESP32C3_I2C),
    adc: Some(&ESP32C3_ADC),
    flash: Some(&ESP32C3_FLASH),
    wdt: Some(&ESP32C3_WDT),
    wireless: Some(&ESP32C3_WIRELESS),
    power: Some(&ESP32C3_POWER),
    ota: Some(&ESP32C3_OTA),
};

#[no_mangle]
pub extern "C" fn esp32c3_boot() -> ! {
    // 1. Disarm ROM-enabled hardware watchdogs immediately
    wdt::disable_all();
    power::init();

    // 2. Initialize real ESP32-C3 peripherals (dual UART0 + native USB-Serial/JTAG console)
    uart::init();
    usb_serial::init();
    timer::init();
    intr::init();
    radio::compat::init_osal();

    // 3. Register ESP32-C3 HAL v1 table and hand over to platform-independent `moly-core`
    hal::register_board(&ESP32C3_BOARD);
    moly_core::start(moly_app::init)
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    let _ = moly_arch_riscv32::irq_save_disable();
    moly_core::console::enter_emergency_mode();
    println!("\n\x1b[1;31m=== MOLY OS KERNEL PANIC ===\x1b[0m");
    println!("{}", info);
    println!("System halted.");
    loop {
        moly_arch_riscv32::wait_for_event();
    }
}
