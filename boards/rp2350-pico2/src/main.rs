//! Raspberry Pi Pico 2 (`RP2350` ARM Cortex-M33) Board Support Package for Moly OS.
//!
//! Zero external HAL crate dependencies — includes the native RP2350 `PICOBIN IMAGE_DEF`
//! boot metadata block within the first 4 KiB of XIP Flash (`0x1000_0000`), runs on
//! `moly-arch-arm-cm` (`SysTick` 1000 Hz + `PendSV`), and implements frozen `HAL v1`:
//! - Clock   : 12 MHz XOSC -> deterministic `clk_sys` & `clk_peri` (115200 baud exact)
//! - Console : PL011 `UART0` (`GP0` TX / `GP1` RX, NVIC IRQ 33 @ 115200)
//! - MolyLink: PL011 `UART1` (`GP4` TX / `GP5` RX, NVIC IRQ 34) via `Uart1Ops`
//! - GPIO    : `GPIO0..29` via `IO_BANK0` + `PADS_BANK0` + `SIO` (onboard LED = `GP25`!)

#![no_std]
#![no_main]

use core::panic::PanicInfo;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use moly_core::hal::{
    self, BoardCaps, BoardInfo, BoardOps, GpioEdge, GpioMode, GpioOps, Uart1Ops, UartExtStatus,
    MOLY_HAL_ABI_V1,
};
use moly_core::println;

const SYSCLK_HZ: u32 = 12_000_000; // 12 MHz crystal oscillator (XOSC)

// RP2350 peripheral base addresses (RP2350 Datasheet)
const CLOCKS_BASE: usize = 0x4001_0000;
const CLK_REF_CTRL: usize = CLOCKS_BASE + 0x30;
const CLK_SYS_CTRL: usize = CLOCKS_BASE + 0x3C;
const CLK_PERI_CTRL: usize = CLOCKS_BASE + 0x48;

const RESETS_BASE: usize = 0x4002_0000;
const RESETS_RESET: usize = RESETS_BASE + 0x00;
const RESETS_DONE: usize = RESETS_BASE + 0x08;

const IO_BANK0_BASE: usize = 0x4002_8000;
const PADS_BANK0_BASE: usize = 0x4003_8000;

const XOSC_BASE: usize = 0x4004_8000;
const XOSC_CTRL: usize = XOSC_BASE + 0x00;
const XOSC_STATUS: usize = XOSC_BASE + 0x04;
const XOSC_STARTUP: usize = XOSC_BASE + 0x0C;

const UART0_BASE: usize = 0x4007_0000; // PL011 UART0 (GP0 TX / GP1 RX, IRQ 33)
const UART1_BASE: usize = 0x4007_8000; // PL011 UART1 (GP4 TX / GP5 RX, IRQ 34)

const UART_DR: usize = 0x00;
const UART_FR: usize = 0x18;
const UART_IBRD: usize = 0x24;
const UART_FBRD: usize = 0x28;
const UART_LCR_H: usize = 0x2C;
const UART_CR: usize = 0x30;
const UART_IMSC: usize = 0x38;
const UART_ICR: usize = 0x44;

const SIO_BASE: usize = 0xD000_0000;
const SIO_GPIO_IN: usize = SIO_BASE + 0x004;
const SIO_GPIO_OUT: usize = SIO_BASE + 0x010;
const SIO_GPIO_OUT_SET: usize = SIO_BASE + 0x018;
const SIO_GPIO_OUT_CLR: usize = SIO_BASE + 0x020;
const SIO_GPIO_OUT_XOR: usize = SIO_BASE + 0x028;
const SIO_GPIO_OE_SET: usize = SIO_BASE + 0x038;
const SIO_GPIO_OE_CLR: usize = SIO_BASE + 0x040;

const NVIC_ISER1: usize = 0xE000_E104;
const NVIC_IPR_BASE: usize = 0xE000_E400;

const IRQ_UART0: usize = 33;
const IRQ_UART1: usize = 34;

extern "C" {
    static _sidata: u32;
    static mut _sdata: u32;
    static mut _edata: u32;
    static mut _sbss: u32;
    static mut _ebss: u32;
    static _boot_stack_top: u8;
    static _heap_start: u8;
    static _heap_end: u8;

    fn PendSV_Handler();
    fn SysTick_Handler();
}

/// Official RP2350 ROM `PICOBIN IMAGE_DEF` block (ARM Cortex-M33 Secure Executable).
#[used]
#[link_section = ".start_block"]
pub static RP2350_IMAGE_DEF: [u32; 5] = [
    0xFFFF_DED3, // PICOBIN_BLOCK_MARKER_START
    0x1021_0142, // IMAGE_TYPE: EXE | CPU=ARM | CHIP=RP2350 | SECURITY=SECURE
    0x0000_01FF, // PICOBIN_BLOCK_ITEM_2BS_LAST (1 word)
    0x0000_0000, // Relative link to self (single-block loop)
    0xAB12_3579, // PICOBIN_BLOCK_MARKER_END
];

#[derive(Copy, Clone)]
#[repr(C)]
pub union VectorEntry {
    handler: unsafe extern "C" fn(),
    reserved: usize,
}

#[used]
#[link_section = ".vector_table"]
pub static VECTOR_TABLE: [VectorEntry; 15 + 52] = {
    let mut tbl = [VectorEntry { handler: Default_Handler }; 15 + 52];
    tbl[0] = VectorEntry { handler: Reset_Handler };
    tbl[2] = VectorEntry { handler: HardFault_Handler };
    tbl[6] = VectorEntry { reserved: 0 };
    tbl[7] = VectorEntry { reserved: 0 };
    tbl[8] = VectorEntry { reserved: 0 };
    tbl[9] = VectorEntry { reserved: 0 };
    tbl[12] = VectorEntry { reserved: 0 };
    tbl[13] = VectorEntry { handler: PendSV_Handler };
    tbl[14] = VectorEntry { handler: SysTick_Handler };
    tbl[15 + IRQ_UART0] = VectorEntry { handler: UART0_IRQHandler };
    tbl[15 + IRQ_UART1] = VectorEntry { handler: UART1_IRQHandler };
    tbl
};

#[no_mangle]
pub unsafe extern "C" fn Reset_Handler() {
    let mut src = core::ptr::addr_of!(_sidata);
    let mut dst = core::ptr::addr_of_mut!(_sdata);
    let edata = core::ptr::addr_of_mut!(_edata);
    while dst < edata {
        write_volatile(dst, read_volatile(src));
        src = src.add(1);
        dst = dst.add(1);
    }
    let mut bss = core::ptr::addr_of_mut!(_sbss);
    let ebss = core::ptr::addr_of_mut!(_ebss);
    while bss < ebss {
        write_volatile(bss, 0);
        bss = bss.add(1);
    }
    pico2_boot();
}

#[no_mangle]
pub unsafe extern "C" fn HardFault_Handler() {
    let _ = moly_arch_arm_cm::irq_save_disable();
    for &b in b"\r\n=== MOLY OS RP2350 HARDFAULT ===\r\n" {
        uart_write_byte(b);
    }
    loop {
        moly_arch_arm_cm::wait_for_event();
    }
}

#[no_mangle]
pub unsafe extern "C" fn Default_Handler() {
    loop {
        moly_arch_arm_cm::wait_for_event();
    }
}

// ---------------------------------------------------------------------------
// 1. RP2350 XOSC 12 MHz Clock, Resets & Pad Control
// ---------------------------------------------------------------------------

unsafe fn init_clocks_and_resets() {
    // Start 12 MHz XOSC
    write_volatile(XOSC_STARTUP as *mut u32, 47); // ~1 ms startup delay
    write_volatile(XOSC_CTRL as *mut u32, 0x00FA_BAA0); // ENABLE (0xFAB) | 1_15MHZ (0xAA0)
    while (read_volatile(XOSC_STATUS as *const u32) & (1 << 31)) == 0 {}

    // Route clk_ref -> XOSC (src=2), clk_sys -> clk_ref (0), clk_peri -> enabled (clk_sys)
    write_volatile(CLK_REF_CTRL as *mut u32, 0x02);
    write_volatile(CLK_SYS_CTRL as *mut u32, 0x00);
    write_volatile(CLK_PERI_CTRL as *mut u32, 1 << 11);

    // Release IO_BANK0 (bit 6), PADS_BANK0 (bit 9), UART0 (bit 26), UART1 (bit 27)
    let mask = (1u32 << 6) | (1u32 << 9) | (1u32 << 26) | (1u32 << 27);
    let r = read_volatile(RESETS_RESET as *const u32) & !mask;
    write_volatile(RESETS_RESET as *mut u32, r);
    while (read_volatile(RESETS_DONE as *const u32) & mask) != mask {}
}

unsafe fn set_pin_func(pin: u8, funcsel: u32, pad_bits: u32) {
    // RP2350 pad register: clear ISO (bit 8) so pin is active, enable IE (bit 6)
    let pad_reg = (PADS_BANK0_BASE + 0x04 + (pin as usize) * 4) as *mut u32;
    write_volatile(pad_reg, pad_bits);
    let ctrl_reg = (IO_BANK0_BASE + 0x04 + (pin as usize) * 8) as *mut u32;
    write_volatile(ctrl_reg, funcsel & 0x1F);
}

unsafe fn nvic_enable_irq(irq: usize, prio: u8) {
    write_volatile((NVIC_IPR_BASE + irq) as *mut u8, prio);
    if irq >= 32 && irq < 64 {
        write_volatile(NVIC_ISER1 as *mut u32, 1u32 << (irq - 32));
    }
}

// ---------------------------------------------------------------------------
// 2. PL011 UART0 Console (`GP0`/`GP1`) & UART1 MolyLink (`GP4`/`GP5`)
// ---------------------------------------------------------------------------

unsafe fn pl011_configure(base: usize, baud: u32) {
    write_volatile((base + UART_CR) as *mut u32, 0);
    // Baud divisor = (12_000_000 * 4) / baud = (IBRD << 6) | FBRD
    let div64 = (SYSCLK_HZ as u64 * 4) / (baud as u64);
    let ibrd = ((div64 >> 6) as u32).max(1);
    let fbrd = (div64 & 0x3F) as u32;
    write_volatile((base + UART_IBRD) as *mut u32, ibrd);
    write_volatile((base + UART_FBRD) as *mut u32, fbrd);
    // 8N1 + FIFO enabled (WLEN=3 << 5 | FEN=1 << 4)
    write_volatile((base + UART_LCR_H) as *mut u32, (0b11 << 5) | (1 << 4));
    write_volatile((base + UART_ICR) as *mut u32, 0x7FF);
    // Enable RXIM (bit 4) + RTIM (bit 6)
    write_volatile((base + UART_IMSC) as *mut u32, (1 << 4) | (1 << 6));
    // UARTEN (0) | TXE (8) | RXE (9)
    write_volatile((base + UART_CR) as *mut u32, (1 << 0) | (1 << 8) | (1 << 9));
}

fn uart0_init() {
    unsafe {
        // GP0 = UART0 TX (funcsel 2), GP1 = UART0 RX (funcsel 2)
        set_pin_func(0, 2, (1 << 6) | (1 << 4));
        set_pin_func(1, 2, (1 << 6) | (1 << 3));
        pl011_configure(UART0_BASE, 115_200);
        nvic_enable_irq(IRQ_UART0, 0x40);
    }
}

fn uart_write_byte(b: u8) {
    unsafe {
        while (read_volatile((UART0_BASE + UART_FR) as *const u32) & (1 << 5)) != 0 {}
        write_volatile((UART0_BASE + UART_DR) as *mut u32, b as u32);
    }
}

fn uart_read_byte() -> Option<u8> {
    unsafe {
        if (read_volatile((UART0_BASE + UART_FR) as *const u32) & (1 << 4)) == 0 {
            Some((read_volatile((UART0_BASE + UART_DR) as *const u32) & 0xFF) as u8)
        } else {
            None
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn UART0_IRQHandler() {
    write_volatile((UART0_BASE + UART_ICR) as *mut u32, 0x7FF);
    if moly_core::uart::on_rx_irq() {
        moly_arch_arm_cm::request_uart_rx_resched();
    }
}

static UART1_ON: AtomicBool = AtomicBool::new(false);
static UART1_BAUD: AtomicU32 = AtomicU32::new(115_200);

fn uart1_on(baud: u32, _tx: Option<u8>, _rx: Option<u8>) -> Result<UartExtStatus, &'static str> {
    let b = baud.clamp(1_200, 921_600);
    unsafe {
        // GP4 = UART1 TX (funcsel 2), GP5 = UART1 RX (funcsel 2)
        set_pin_func(4, 2, (1 << 6) | (1 << 4));
        set_pin_func(5, 2, (1 << 6) | (1 << 3));
        pl011_configure(UART1_BASE, b);
        nvic_enable_irq(IRQ_UART1, 0x40);
    }
    UART1_BAUD.store(b, Ordering::Release);
    UART1_ON.store(true, Ordering::Release);
    Ok(uart1_status())
}

fn uart1_off() {
    UART1_ON.store(false, Ordering::Release);
    unsafe {
        write_volatile((UART1_BASE + UART_CR) as *mut u32, 0);
    }
}

fn uart1_set_loopback(_en: bool) -> Result<(), &'static str> {
    Err("RP2350 UART1 loopback requires external GP4<->GP5 jumper")
}

fn uart1_write_byte(b: u8) -> Result<(), &'static str> {
    if !UART1_ON.load(Ordering::Acquire) {
        return Err("UART1 is off");
    }
    unsafe {
        while (read_volatile((UART1_BASE + UART_FR) as *const u32) & (1 << 5)) != 0 {}
        write_volatile((UART1_BASE + UART_DR) as *mut u32, b as u32);
    }
    Ok(())
}

fn uart1_read_byte() -> Option<u8> {
    if !UART1_ON.load(Ordering::Acquire) {
        return None;
    }
    unsafe {
        if (read_volatile((UART1_BASE + UART_FR) as *const u32) & (1 << 4)) == 0 {
            Some((read_volatile((UART1_BASE + UART_DR) as *const u32) & 0xFF) as u8)
        } else {
            None
        }
    }
}

fn uart1_status() -> UartExtStatus {
    UartExtStatus {
        enabled: UART1_ON.load(Ordering::Acquire),
        baud: UART1_BAUD.load(Ordering::Acquire),
        tx_pin: 4, // GP4
        rx_pin: 5, // GP5
        loopback: false,
    }
}

#[no_mangle]
pub unsafe extern "C" fn UART1_IRQHandler() {
    write_volatile((UART1_BASE + UART_ICR) as *mut u32, 0x7FF);
    moly_core::uart1::on_rx_irq();
}

// ---------------------------------------------------------------------------
// 3. RP2350 SIO GPIO0..29 (`GP25` = Onboard Green LED)
// ---------------------------------------------------------------------------

fn gpio_set_mode(pin: u8, mode: GpioMode) -> Result<(), &'static str> {
    if pin >= 30 {
        return Err("RP2350 Pico 2 GPIO pin must be 0..29");
    }
    if pin <= 1 {
        return Err("GP0/GP1 reserved for UART0 console");
    }
    let bit = 1u32 << pin;
    let saved = moly_arch_arm_cm::irq_save_disable();
    unsafe {
        // Funcsel 5 = SIO; pad bit 6 = IE, bit 3 = PUE, bit 2 = PDE, bit 4 = DRIVE 4mA
        let pad = match mode {
            GpioMode::Output => (1 << 6) | (1 << 4),
            GpioMode::Input => 1 << 6,
            GpioMode::InputPullUp => (1 << 6) | (1 << 3),
            GpioMode::InputPullDown => (1 << 6) | (1 << 2),
        };
        set_pin_func(pin, 5, pad);
        if mode == GpioMode::Output {
            write_volatile(SIO_GPIO_OE_SET as *mut u32, bit);
        } else {
            write_volatile(SIO_GPIO_OE_CLR as *mut u32, bit);
        }
    }
    moly_arch_arm_cm::irq_restore(saved);
    Ok(())
}

fn gpio_write(pin: u8, high: bool) -> Result<(), &'static str> {
    if pin >= 30 {
        return Err("RP2350 Pico 2 GPIO pin must be 0..29");
    }
    let bit = 1u32 << pin;
    unsafe {
        if high {
            write_volatile(SIO_GPIO_OUT_SET as *mut u32, bit);
        } else {
            write_volatile(SIO_GPIO_OUT_CLR as *mut u32, bit);
        }
    }
    Ok(())
}

fn gpio_read(pin: u8) -> Result<bool, &'static str> {
    if pin >= 30 {
        return Err("RP2350 Pico 2 GPIO pin must be 0..29");
    }
    Ok(unsafe { (read_volatile(SIO_GPIO_IN as *const u32) & (1u32 << pin)) != 0 })
}

fn gpio_toggle(pin: u8) -> Result<bool, &'static str> {
    if pin >= 30 {
        return Err("RP2350 Pico 2 GPIO pin must be 0..29");
    }
    let bit = 1u32 << pin;
    unsafe {
        write_volatile(SIO_GPIO_OUT_XOR as *mut u32, bit);
        Ok((read_volatile(SIO_GPIO_OUT as *const u32) & bit) != 0)
    }
}

fn gpio_set_irq(_pin: u8, _edge: GpioEdge) -> Result<(), &'static str> {
    Err("RP2350 IO_BANK0 edge IRQ hook not yet mapped")
}

// ---------------------------------------------------------------------------
// 4. HAL v1 Board Registration
// ---------------------------------------------------------------------------

static PRNG_STATE: AtomicU32 = AtomicU32::new(0x5250_2350);

fn prng_u32() -> u32 {
    let saved = moly_arch_arm_cm::irq_save_disable();
    let mut x = PRNG_STATE.load(Ordering::Relaxed) ^ (moly_arch_arm_cm::systick_now_us() as u32);
    if x == 0 { x = 0x2350_CAFE; }
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    PRNG_STATE.store(x, Ordering::Relaxed);
    moly_arch_arm_cm::irq_restore(saved);
    x
}

fn board_info() -> BoardInfo {
    BoardInfo {
        board_name: "Raspberry Pi Pico 2 (RP2350)",
        arch_name: "thumbv7m (ARM Cortex-M33)",
        cpu_freq_mhz: SYSCLK_HZ / 1_000_000,
        sram_total_kb: 512,
        tick_hz: 1000,
        gpio_count: 30,
    }
}

fn heap_region() -> (usize, usize) {
    let start = unsafe { &_heap_start as *const u8 as usize };
    let end = unsafe { &_heap_end as *const u8 as usize };
    (start, end.saturating_sub(start))
}

fn start_first_task(first_sp: usize) -> ! {
    let msp_top = unsafe { &_boot_stack_top as *const u8 as usize };
    moly_arch_arm_cm::start_first_task_with_msp(first_sp, msp_top)
}

static RP2350_GPIO: GpioOps = GpioOps {
    set_mode: gpio_set_mode,
    write: gpio_write,
    read: gpio_read,
    toggle: gpio_toggle,
    set_irq: gpio_set_irq,
};

static RP2350_UART1: Uart1Ops = Uart1Ops {
    on: uart1_on,
    off: uart1_off,
    set_loopback: uart1_set_loopback,
    write_byte: uart1_write_byte,
    read_byte: uart1_read_byte,
    status: uart1_status,
};

static RP2350_PICO2_BOARD: BoardOps = BoardOps {
    abi_version: MOLY_HAL_ABI_V1,
    caps: BoardCaps(BoardCaps::GPIO | BoardCaps::UART1),
    info: board_info,
    heap_region,
    irq_save_disable: moly_arch_arm_cm::irq_save_disable,
    irq_restore: moly_arch_arm_cm::irq_restore,
    wait_for_event: moly_arch_arm_cm::wait_for_event,
    trigger_yield: moly_arch_arm_cm::trigger_yield,
    init_task_stack: moly_arch_arm_cm::init_task_stack,
    start_first_task,
    now_us: moly_arch_arm_cm::systick_now_us,
    hw_rand_u32: prng_u32,
    uart_write_byte,
    uart_read_byte,
    reboot: moly_arch_arm_cm::aircr_system_reset,
    gpio: Some(&RP2350_GPIO),
    uart1: Some(&RP2350_UART1),
    spi: None,
    pwm: None,
    i2c: None,
    adc: None,
    flash: None,
    wdt: None,
    wireless: None,
    power: None,
    ota: None,
};

fn pico2_boot() -> ! {
    let _ = moly_arch_arm_cm::irq_save_disable();
    unsafe {
        init_clocks_and_resets();
    }
    uart0_init();
    moly_arch_arm_cm::init_systick_1khz(SYSCLK_HZ);
    hal::register_board(&RP2350_PICO2_BOARD);
    moly_core::start(moly_app::init)
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    let _ = moly_arch_arm_cm::irq_save_disable();
    moly_core::console::enter_emergency_mode();
    println!("\n\x1b[1;31m=== MOLY OS KERNEL PANIC ===\x1b[0m");
    println!("{}", info);
    loop {
        moly_arch_arm_cm::wait_for_event();
    }
}
