//! Raspberry Pi Pico WH (`RP2040` ARM Cortex-M0+ / ARMv6-M) Board Support Package for Moly OS.
//!
//! Zero external HAL crate dependencies — embeds a position-independent RP2040
//! `boot2_generic_03h` stage-2 bootloader (`tools/elf2uf2.py` stamps its MPEG-2 CRC32),
//! runs on `moly-arch-arm-cm0` (`SysTick` 1000 Hz + Thumb-1 `PendSV`), and implements
//! frozen `HAL v1` (`MOLY_HAL_ABI_V1`):
//! - Clock   : 12 MHz XOSC -> 125 MHz `PLL_SYS` (`clk_sys` & `clk_peri`)
//! - Timer   : True 1.000 MHz 64-bit hardware `TIMER` (exact 1 us `now_us()` for `MolyTrace`)
//! - Console : PL011 `UART0` (`GP0` TX / `GP1` RX, NVIC IRQ 20 @ 115200 baud via FTDI)
//! - MolyLink: PL011 `UART1` (`GP4` TX / `GP5` RX, NVIC IRQ 21) via `Uart1Ops`
//! - GPIO    : `GPIO0..28` via `IO_BANK0` + `PADS_BANK0` + `SIO`

#![no_std]
#![no_main]

use core::arch::global_asm;
use core::panic::PanicInfo;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use moly_core::hal::{
    self, BoardCaps, BoardInfo, BoardOps, GpioEdge, GpioMode, GpioOps, Uart1Ops, UartExtStatus,
    MOLY_HAL_ABI_V1,
};
use moly_core::println;

const SYSCLK_HZ: u32 = 125_000_000; // 12 MHz XOSC -> PLL_SYS 125 MHz

// RP2040 peripheral base addresses (RP2040 Datasheet)
const CLOCKS_BASE: usize = 0x4000_8000;
const CLK_REF_CTRL: usize = CLOCKS_BASE + 0x30;
const CLK_REF_SELECTED: usize = CLOCKS_BASE + 0x38;
const CLK_SYS_CTRL: usize = CLOCKS_BASE + 0x3C;
const CLK_SYS_SELECTED: usize = CLOCKS_BASE + 0x44;
const CLK_PERI_CTRL: usize = CLOCKS_BASE + 0x48;

const RESETS_BASE: usize = 0x4000_C000;
const RESETS_RESET: usize = RESETS_BASE + 0x00;
const RESETS_DONE: usize = RESETS_BASE + 0x08;

const IO_BANK0_BASE: usize = 0x4001_4000;
const PADS_BANK0_BASE: usize = 0x4001_C000;

const XOSC_BASE: usize = 0x4002_4000;
const XOSC_CTRL: usize = XOSC_BASE + 0x00;
const XOSC_STATUS: usize = XOSC_BASE + 0x04;
const XOSC_STARTUP: usize = XOSC_BASE + 0x0C;

const PLL_SYS_BASE: usize = 0x4002_8000;
const PLL_CS: usize = PLL_SYS_BASE + 0x00;
const PLL_PWR: usize = PLL_SYS_BASE + 0x04;
const PLL_FBDIV_INT: usize = PLL_SYS_BASE + 0x08;
const PLL_PRIM: usize = PLL_SYS_BASE + 0x0C;

const UART0_BASE: usize = 0x4003_4000; // PL011 UART0 (GP0 TX / GP1 RX, IRQ 20)
const UART1_BASE: usize = 0x4003_8000; // PL011 UART1 (GP4 TX / GP5 RX, IRQ 21)

const UART_DR: usize = 0x00;
const UART_FR: usize = 0x18;
const UART_IBRD: usize = 0x24;
const UART_FBRD: usize = 0x28;
const UART_LCR_H: usize = 0x2C;
const UART_CR: usize = 0x30;
const UART_IMSC: usize = 0x38;
const UART_ICR: usize = 0x44;

const TIMER_BASE: usize = 0x4005_4000;
const TIMER_TIMERAWH: usize = TIMER_BASE + 0x24;
const TIMER_TIMERAWL: usize = TIMER_BASE + 0x28;

const WATCHDOG_TICK: usize = 0x4005_802C;
const ROSC_RANDOMBIT: usize = 0x4006_001C;

const SIO_BASE: usize = 0xD000_0000;
const SIO_GPIO_IN: usize = SIO_BASE + 0x004;
const SIO_GPIO_OUT: usize = SIO_BASE + 0x010;
const SIO_GPIO_OUT_SET: usize = SIO_BASE + 0x014;
const SIO_GPIO_OUT_CLR: usize = SIO_BASE + 0x018;
const SIO_GPIO_OUT_XOR: usize = SIO_BASE + 0x01C;
const SIO_GPIO_OE_SET: usize = SIO_BASE + 0x024;
const SIO_GPIO_OE_CLR: usize = SIO_BASE + 0x028;

const NVIC_ISER: usize = 0xE000_E100;
const NVIC_IPR_BASE: usize = 0xE000_E400;

const IRQ_UART0: usize = 20;
const IRQ_UART1: usize = 21;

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

// Position-independent RP2040 stage-2 bootloader (`boot2_generic_03h`):
// Configures XIP SSI for universal 0x03 continuous read at BAUDR=4, sets VTOR=0x10000100,
// loads initial MSP and jumps to Reset_Handler. `tools/elf2uf2.py` stamps the MPEG-2 CRC32
// into bytes [252..256] when packaging the `.uf2` image.
#[cfg(target_arch = "arm")]
global_asm!(
    r#"
    .section .boot2, "ax"
    .syntax unified
    .thumb
    .align 2
    .globl _boot2_start
    .thumb_func
_boot2_start:
    ldr r3, =0x18000000
    movs r0, #0
    str r0, [r3, #0x08]
    movs r0, #4
    str r0, [r3, #0x14]
    ldr r1, =0x001f0300
    str r1, [r3, #0x00]
    movs r1, #0
    str r1, [r3, #0x04]
    ldr r1, =0x03000218
    ldr r2, =0x180000f4
    str r1, [r2, #0]
    movs r0, #1
    str r0, [r3, #0x08]

    ldr r0, =0x10000100
    ldr r1, =0xe000ed08
    str r0, [r1, #0]
    ldmia r0!, {{r1, r2}}
    msr msp, r1
    bx r2
    .ltorg
"#
);

#[derive(Copy, Clone)]
#[repr(C)]
pub union VectorEntry {
    handler: unsafe extern "C" fn(),
    reserved: usize,
}

#[used]
#[link_section = ".vector_table"]
pub static VECTOR_TABLE: [VectorEntry; 15 + 32] = {
    let mut tbl = [VectorEntry { handler: Default_Handler }; 15 + 32];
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
    pico_wh_boot();
}

#[no_mangle]
pub unsafe extern "C" fn HardFault_Handler() {
    let _ = moly_arch_arm_cm0::irq_save_disable();
    for &b in b"\r\n=== MOLY OS RP2040 HARDFAULT ===\r\n" {
        uart_write_byte(b);
    }
    loop {
        moly_arch_arm_cm0::wait_for_event();
    }
}

#[no_mangle]
pub unsafe extern "C" fn Default_Handler() {
    loop {
        moly_arch_arm_cm0::wait_for_event();
    }
}

// ---------------------------------------------------------------------------
// 1. RP2040 Clocks (12 MHz XOSC -> 125 MHz PLL_SYS), 1 MHz Timer & Resets
// ---------------------------------------------------------------------------

unsafe fn init_clocks_and_resets() {
    // 1. Start 12 MHz crystal oscillator (XOSC)
    write_volatile(XOSC_STARTUP as *mut u32, 47); // ~1 ms stabilization
    write_volatile(XOSC_CTRL as *mut u32, 0x00FA_BAA0); // ENABLE | 1_15MHZ
    while (read_volatile(XOSC_STATUS as *const u32) & (1 << 31)) == 0 {}

    // 2. Route clk_ref -> XOSC (src=2) and temporarily park clk_sys -> clk_ref (src=0)
    write_volatile(CLK_REF_CTRL as *mut u32, 0x02);
    while (read_volatile(CLK_REF_SELECTED as *const u32) & (1 << 2)) == 0 {}
    write_volatile(CLK_SYS_CTRL as *mut u32, 0x00);
    while (read_volatile(CLK_SYS_SELECTED as *const u32) & (1 << 0)) == 0 {}

    // 3. Reset and release PLL_SYS (bit 12)
    let r0 = read_volatile(RESETS_RESET as *const u32);
    write_volatile(RESETS_RESET as *mut u32, r0 | (1 << 12));
    write_volatile(RESETS_RESET as *mut u32, r0 & !(1 << 12));
    while (read_volatile(RESETS_DONE as *const u32) & (1 << 12)) == 0 {}

    // 4. Configure PLL_SYS: 12 MHz / 1 * 125 = 1500 MHz VCO -> /6 /2 = 125 MHz
    write_volatile(PLL_CS as *mut u32, 1); // REFDIV = 1
    write_volatile(PLL_FBDIV_INT as *mut u32, 125);
    write_volatile(PLL_PWR as *mut u32, (1 << 3) | (1 << 2)); // power on VCO, keep POSTDIVPD & DSMPD
    while (read_volatile(PLL_CS as *const u32) & (1 << 31)) == 0 {}
    write_volatile(PLL_PRIM as *mut u32, (6 << 16) | (2 << 12)); // POSTDIV1=6, POSTDIV2=2
    write_volatile(PLL_PWR as *mut u32, 1 << 2); // enable post dividers

    // 5. Switch clk_sys -> AUX (PLL_SYS 125 MHz) & enable clk_peri -> clk_sys
    write_volatile(CLK_SYS_CTRL as *mut u32, 0x01); // AUXSRC=0 (PLL_SYS), SRC=1 (AUX)
    while (read_volatile(CLK_SYS_SELECTED as *const u32) & (1 << 1)) == 0 {}
    write_volatile(CLK_PERI_CTRL as *mut u32, 1 << 11); // ENABLE | AUXSRC=0 (clk_sys)

    // 6. Start 1.000 MHz hardware tick generator (12 MHz clk_ref / 12) for 64-bit TIMER
    write_volatile(WATCHDOG_TICK as *mut u32, (1 << 9) | 12);

    // 7. Release IO_BANK0 (5), PADS_BANK0 (8), TIMER (21), UART0 (22), UART1 (23)
    let mask = (1u32 << 5) | (1u32 << 8) | (1u32 << 21) | (1u32 << 22) | (1u32 << 23);
    let r = read_volatile(RESETS_RESET as *const u32) & !mask;
    write_volatile(RESETS_RESET as *mut u32, r);
    while (read_volatile(RESETS_DONE as *const u32) & mask) != mask {}
}

fn hw_timer_now_us() -> u64 {
    unsafe {
        loop {
            let hi1 = read_volatile(TIMER_TIMERAWH as *const u32);
            let lo = read_volatile(TIMER_TIMERAWL as *const u32);
            let hi2 = read_volatile(TIMER_TIMERAWH as *const u32);
            if hi1 == hi2 {
                return ((hi1 as u64) << 32) | (lo as u64);
            }
        }
    }
}

unsafe fn set_pin_func(pin: u8, funcsel: u32, pad_bits: u32) {
    let pad_reg = (PADS_BANK0_BASE + 0x04 + (pin as usize) * 4) as *mut u32;
    write_volatile(pad_reg, pad_bits);
    let ctrl_reg = (IO_BANK0_BASE + 0x04 + (pin as usize) * 8) as *mut u32;
    write_volatile(ctrl_reg, funcsel & 0x1F);
}

unsafe fn nvic_enable_irq(irq: usize, prio: u8) {
    // ARMv6-M NVIC_IPR requires 32-bit word-aligned read-modify-write!
    let word_addr = (NVIC_IPR_BASE + (irq & !3)) as *mut u32;
    let shift = (irq & 3) * 8;
    let cur = read_volatile(word_addr);
    let next = (cur & !(0xFFu32 << shift)) | (((prio & 0xC0) as u32) << shift);
    write_volatile(word_addr, next);
    write_volatile(NVIC_ISER as *mut u32, 1u32 << irq);
}

// ---------------------------------------------------------------------------
// 2. PL011 UART0 Console (`GP0`/`GP1` -> FTDI) & UART1 MolyLink (`GP4`/`GP5`)
// ---------------------------------------------------------------------------

unsafe fn pl011_configure(base: usize, baud: u32) {
    write_volatile((base + UART_CR) as *mut u32, 0);
    // Baud divisor = round((clk_peri * 4) / baud) = (IBRD << 6) | FBRD
    let div64 = ((SYSCLK_HZ as u64) * 4 + (baud as u64) / 2) / (baud as u64);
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
        // GP0 = UART0 TX (funcsel 2), GP1 = UART0 RX (funcsel 2, pull-up)
        set_pin_func(0, 2, (1 << 6) | (1 << 4));
        set_pin_func(1, 2, (1 << 6) | (1 << 3));
        pl011_configure(UART0_BASE, 115_200);
        nvic_enable_irq(IRQ_UART0, 0x40);
    }
}

fn uart_write_byte(b: u8) {
    unsafe {
        let mut spins = 0u32;
        while (read_volatile((UART0_BASE + UART_FR) as *const u32) & (1 << 5)) != 0 {
            spins += 1;
            if spins >= 1_000_000 {
                return;
            }
            core::hint::spin_loop();
        }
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
        moly_arch_arm_cm0::request_uart_rx_resched();
    }
}

static UART1_ON: AtomicBool = AtomicBool::new(false);
static UART1_BAUD: AtomicU32 = AtomicU32::new(115_200);

fn uart1_on(baud: u32, _tx: Option<u8>, _rx: Option<u8>) -> Result<UartExtStatus, &'static str> {
    let b = baud.clamp(1_200, 921_600);
    unsafe {
        // GP4 = UART1 TX (funcsel 2), GP5 = UART1 RX (funcsel 2, pull-up)
        set_pin_func(4, 2, (1 << 6) | (1 << 4));
        set_pin_func(5, 2, (1 << 6) | (1 << 3));
        pl011_configure(UART1_BASE, b);
        nvic_enable_irq(IRQ_UART1, 0x40);
    }
    UART1_BAUD.store(b, Ordering::Relaxed);
    UART1_ON.store(true, Ordering::Relaxed);
    Ok(uart1_status())
}

fn uart1_off() {
    UART1_ON.store(false, Ordering::Relaxed);
    unsafe {
        write_volatile((UART1_BASE + UART_CR) as *mut u32, 0);
    }
}

fn uart1_set_loopback(_en: bool) -> Result<(), &'static str> {
    Err("RP2040 UART1 loopback requires external GP4<->GP5 jumper")
}

fn uart1_write_byte(b: u8) -> Result<(), &'static str> {
    if !UART1_ON.load(Ordering::Relaxed) {
        return Err("UART1 is off");
    }
    let deadline = hw_timer_now_us().saturating_add(5_000);
    unsafe {
        let mut spins = 0u32;
        while (read_volatile((UART1_BASE + UART_FR) as *const u32) & (1 << 5)) != 0 {
            spins += 1;
            if spins >= 200_000 || hw_timer_now_us() >= deadline {
                return Err("RP2040 UART1 TX FIFO timeout");
            }
            core::hint::spin_loop();
        }
        write_volatile((UART1_BASE + UART_DR) as *mut u32, b as u32);
    }
    Ok(())
}

fn uart1_read_byte() -> Option<u8> {
    if !UART1_ON.load(Ordering::Relaxed) {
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
        enabled: UART1_ON.load(Ordering::Relaxed),
        baud: UART1_BAUD.load(Ordering::Relaxed),
        tx_pin: 4, // GP4 (Pin 6)
        rx_pin: 5, // GP5 (Pin 7)
        loopback: false,
    }
}

#[no_mangle]
pub unsafe extern "C" fn UART1_IRQHandler() {
    write_volatile((UART1_BASE + UART_ICR) as *mut u32, 0x7FF);
    moly_core::uart1::on_rx_irq();
}

// ---------------------------------------------------------------------------
// 3. RP2040 SIO GPIO0..28 (`GP0`/`GP1` reserved for UART0 console)
// ---------------------------------------------------------------------------

fn gpio_set_mode(pin: u8, mode: GpioMode) -> Result<(), &'static str> {
    if pin >= 29 {
        return Err("RP2040 Pico WH GPIO pin must be 0..28");
    }
    if pin <= 1 {
        return Err("GP0/GP1 reserved for UART0 FTDI console");
    }
    let bit = 1u32 << pin;
    let saved = moly_arch_arm_cm0::irq_save_disable();
    unsafe {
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
    moly_arch_arm_cm0::irq_restore(saved);
    Ok(())
}

fn gpio_write(pin: u8, high: bool) -> Result<(), &'static str> {
    if pin >= 29 {
        return Err("RP2040 Pico WH GPIO pin must be 0..28");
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
    if pin >= 29 {
        return Err("RP2040 Pico WH GPIO pin must be 0..28");
    }
    Ok(unsafe { (read_volatile(SIO_GPIO_IN as *const u32) & (1u32 << pin)) != 0 })
}

fn gpio_toggle(pin: u8) -> Result<bool, &'static str> {
    if pin >= 29 {
        return Err("RP2040 Pico WH GPIO pin must be 0..28");
    }
    let bit = 1u32 << pin;
    unsafe {
        write_volatile(SIO_GPIO_OUT_XOR as *mut u32, bit);
        Ok((read_volatile(SIO_GPIO_OUT as *const u32) & bit) != 0)
    }
}

fn gpio_set_irq(_pin: u8, _edge: GpioEdge) -> Result<(), &'static str> {
    Err("RP2040 IO_BANK0 edge IRQ hook not yet mapped")
}

// ---------------------------------------------------------------------------
// 4. Hardware ROSC-seeded RNG & HAL v1 Board Registration
// ---------------------------------------------------------------------------

static PRNG_STATE: AtomicU32 = AtomicU32::new(0x5250_2040);

fn hw_rand_u32() -> u32 {
    let saved = moly_arch_arm_cm0::irq_save_disable();
    let mut rosc_bits: u32 = 0;
    for _ in 0..8 {
        let b = unsafe { read_volatile(ROSC_RANDOMBIT as *const u32) } & 1;
        rosc_bits = (rosc_bits << 1) | b;
    }
    let mut x = PRNG_STATE.load(Ordering::Relaxed) ^ (hw_timer_now_us() as u32) ^ rosc_bits;
    if x == 0 {
        x = 0x2040_CAFE;
    }
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    PRNG_STATE.store(x, Ordering::Relaxed);
    moly_arch_arm_cm0::irq_restore(saved);
    x
}

fn board_info() -> BoardInfo {
    BoardInfo {
        board_name: "Raspberry Pi Pico WH (RP2040)",
        arch_name: "thumbv6m (ARM Cortex-M0+)",
        cpu_freq_mhz: SYSCLK_HZ / 1_000_000,
        sram_total_kb: 264,
        tick_hz: 1000,
        gpio_count: 29,
    }
}

fn heap_region() -> (usize, usize) {
    let start = unsafe { &_heap_start as *const u8 as usize };
    let end = unsafe { &_heap_end as *const u8 as usize };
    (start, end.saturating_sub(start))
}

fn start_first_task(first_sp: usize) -> ! {
    let msp_top = unsafe { &_boot_stack_top as *const u8 as usize };
    moly_arch_arm_cm0::start_first_task_with_msp(first_sp, msp_top)
}

static RP2040_GPIO: GpioOps = GpioOps {
    set_mode: gpio_set_mode,
    write: gpio_write,
    read: gpio_read,
    toggle: gpio_toggle,
    set_irq: gpio_set_irq,
};

static RP2040_UART1: Uart1Ops = Uart1Ops {
    on: uart1_on,
    off: uart1_off,
    set_loopback: uart1_set_loopback,
    write_byte: uart1_write_byte,
    read_byte: uart1_read_byte,
    status: uart1_status,
};

static PICO_WH_BOARD: BoardOps = BoardOps {
    abi_version: MOLY_HAL_ABI_V1,
    caps: BoardCaps(BoardCaps::GPIO | BoardCaps::UART1),
    info: board_info,
    heap_region,
    irq_save_disable: moly_arch_arm_cm0::irq_save_disable,
    irq_restore: moly_arch_arm_cm0::irq_restore,
    wait_for_event: moly_arch_arm_cm0::wait_for_event,
    trigger_yield: moly_arch_arm_cm0::trigger_yield,
    init_task_stack: moly_arch_arm_cm0::init_task_stack,
    start_first_task,
    now_us: hw_timer_now_us,
    hw_rand_u32,
    uart_write_byte,
    uart_read_byte,
    reboot: moly_arch_arm_cm0::aircr_system_reset,
    gpio: Some(&RP2040_GPIO),
    uart1: Some(&RP2040_UART1),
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

fn pico_wh_boot() -> ! {
    let _ = moly_arch_arm_cm0::irq_save_disable();
    unsafe {
        init_clocks_and_resets();
    }
    uart0_init();
    moly_arch_arm_cm0::init_systick_1khz(SYSCLK_HZ);
    hal::register_board(&PICO_WH_BOARD);
    moly_core::start(moly_app::init)
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    let _ = moly_arch_arm_cm0::irq_save_disable();
    moly_core::console::enter_emergency_mode();
    println!("\n\x1b[1;31m=== MOLY OS KERNEL PANIC ===\x1b[0m");
    println!("{}", info);
    loop {
        moly_arch_arm_cm0::wait_for_event();
    }
}
