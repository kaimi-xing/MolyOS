//! STM32 Nucleo-64 (`STM32F401RE` / `STM32F411RE` / `STM32F446RE`) BSP for Moly OS.
//!
//! Zero external HAL crate dependencies — directly drives real STM32F4 silicon registers
//! on top of `moly-arch-arm-cm` (`SysTick` 1000 Hz + `PendSV`) and frozen `HAL v1`:
//! - Clock   : 16 MHz internal HSI (boots identically across all STM32F4 Nucleo-64 variants)
//! - Console : `USART2` (`PA2` TX / `PA3` RX, AF7 -> onboard ST-LINK VCP USB serial @ 115200)
//! - MolyLink: `USART1` (`PA9` TX / `PA10` RX, AF7 -> Arduino D8/D2) via `Uart1Ops`
//! - GPIO    : `GPIOA` (0..15, onboard LD2 = pin 5 / `PA5`), `GPIOB` (16..31),
//!             `GPIOC` (32..47, onboard B1 button = pin 45 / `PC13`)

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

const SYSCLK_HZ: u32 = 16_000_000;

// STM32F4 peripheral base addresses (RM0368 / RM0383)
const RCC_BASE: usize = 0x4002_3800;
const RCC_AHB1ENR: usize = RCC_BASE + 0x30;
const RCC_APB1ENR: usize = RCC_BASE + 0x40;
const RCC_APB2ENR: usize = RCC_BASE + 0x44;

const GPIOA_BASE: usize = 0x4002_0000;
const GPIOB_BASE: usize = 0x4002_0400;
const GPIOC_BASE: usize = 0x4002_0800;

const USART1_BASE: usize = 0x4001_1000; // APB2, NVIC IRQ 37 (PA9 TX / PA10 RX, AF7)
const USART2_BASE: usize = 0x4000_4400; // APB1, NVIC IRQ 38 (PA2 TX / PA3 RX, AF7 ST-LINK VCP)

const USART_SR: usize = 0x00;
const USART_DR: usize = 0x04;
const USART_BRR: usize = 0x08;
const USART_CR1: usize = 0x0C;

const NVIC_ISER1: usize = 0xE000_E104; // IRQs 32..63
const NVIC_IPR_BASE: usize = 0xE000_E400;

const IRQ_USART1: usize = 37;
const IRQ_USART2: usize = 38;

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

#[derive(Copy, Clone)]
#[repr(C)]
pub union VectorEntry {
    handler: unsafe extern "C" fn(),
    reserved: usize,
}

#[used]
#[link_section = ".vector_table"]
pub static VECTOR_TABLE: [VectorEntry; 15 + 64] = {
    let mut tbl = [VectorEntry { handler: Default_Handler }; 15 + 64];
    tbl[0] = VectorEntry { handler: Reset_Handler };
    tbl[2] = VectorEntry { handler: HardFault_Handler };
    tbl[6] = VectorEntry { reserved: 0 };
    tbl[7] = VectorEntry { reserved: 0 };
    tbl[8] = VectorEntry { reserved: 0 };
    tbl[9] = VectorEntry { reserved: 0 };
    tbl[12] = VectorEntry { reserved: 0 };
    tbl[13] = VectorEntry { handler: PendSV_Handler };
    tbl[14] = VectorEntry { handler: SysTick_Handler };
    tbl[15 + IRQ_USART1] = VectorEntry { handler: USART1_IRQHandler };
    tbl[15 + IRQ_USART2] = VectorEntry { handler: USART2_IRQHandler };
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
    stm32_boot();
}

#[no_mangle]
pub unsafe extern "C" fn HardFault_Handler() {
    let _ = moly_arch_arm_cm::irq_save_disable();
    for &b in b"\r\n=== MOLY OS STM32F4 HARDFAULT ===\r\n" {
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
// 1. GPIO Helper & HAL v1 `GpioOps` (`GPIOA` 0..15, `GPIOB` 16..31, `GPIOC` 32..47)
// ---------------------------------------------------------------------------

fn port_and_pin(pin: u8) -> Result<(usize, u32), &'static str> {
    match pin {
        0..=15 => Ok((GPIOA_BASE, pin as u32)),
        16..=31 => Ok((GPIOB_BASE, (pin - 16) as u32)),
        32..=47 => Ok((GPIOC_BASE, (pin - 32) as u32)),
        _ => Err("STM32F4 Nucleo GPIO pin must be 0..47 (PA0..15, PB0..15, PC0..15)"),
    }
}

unsafe fn gpio_set_af(base: usize, pin: u32, af: u32) {
    let moder = (base + 0x00) as *mut u32;
    let m = (read_volatile(moder) & !(0b11 << (pin * 2))) | (0b10 << (pin * 2));
    write_volatile(moder, m);

    let afr_reg = if pin < 8 { base + 0x20 } else { base + 0x24 } as *mut u32;
    let shift = (pin & 7) * 4;
    let a = (read_volatile(afr_reg) & !(0xF << shift)) | ((af & 0xF) << shift);
    write_volatile(afr_reg, a);
}

fn gpio_set_mode(pin: u8, mode: GpioMode) -> Result<(), &'static str> {
    // Protect ST-LINK VCP console (PA2/PA3) and SWD debug (PA13/PA14)
    if matches!(pin, 2 | 3 | 13 | 14) {
        return Err("Pin reserved for ST-LINK console (PA2/PA3) or SWD debug (PA13/PA14)");
    }
    let (base, p) = port_and_pin(pin)?;
    let saved = moly_arch_arm_cm::irq_save_disable();
    unsafe {
        let moder = (base + 0x00) as *mut u32;
        let pupdr = (base + 0x0C) as *mut u32;
        let (m_bits, pu_bits) = match mode {
            GpioMode::Output => (0b01u32, 0b00u32),
            GpioMode::Input => (0b00, 0b00),
            GpioMode::InputPullUp => (0b00, 0b01),
            GpioMode::InputPullDown => (0b00, 0b10),
        };
        let m = (read_volatile(moder) & !(0b11 << (p * 2))) | (m_bits << (p * 2));
        let pu = (read_volatile(pupdr) & !(0b11 << (p * 2))) | (pu_bits << (p * 2));
        write_volatile(moder, m);
        write_volatile(pupdr, pu);
    }
    moly_arch_arm_cm::irq_restore(saved);
    Ok(())
}

fn gpio_write(pin: u8, high: bool) -> Result<(), &'static str> {
    let (base, p) = port_and_pin(pin)?;
    let bsrr = (base + 0x18) as *mut u32;
    unsafe {
        write_volatile(bsrr, if high { 1u32 << p } else { 1u32 << (p + 16) });
    }
    Ok(())
}

fn gpio_read(pin: u8) -> Result<bool, &'static str> {
    let (base, p) = port_and_pin(pin)?;
    let idr = (base + 0x10) as *const u32;
    Ok(unsafe { (read_volatile(idr) & (1u32 << p)) != 0 })
}

fn gpio_toggle(pin: u8) -> Result<bool, &'static str> {
    let (base, p) = port_and_pin(pin)?;
    let saved = moly_arch_arm_cm::irq_save_disable();
    let next = unsafe {
        let odr = (base + 0x14) as *mut u32;
        let v = read_volatile(odr) ^ (1u32 << p);
        write_volatile(odr, v);
        (v & (1u32 << p)) != 0
    };
    moly_arch_arm_cm::irq_restore(saved);
    Ok(next)
}

fn gpio_set_irq(_pin: u8, _edge: GpioEdge) -> Result<(), &'static str> {
    Err("STM32F4 EXTI edge IRQ hook not yet mapped")
}

// ---------------------------------------------------------------------------
// 2. USART2 Console (PA2/PA3 ST-LINK VCP) & USART1 MolyLink (PA9/PA10)
// ---------------------------------------------------------------------------

unsafe fn nvic_enable_irq(irq: usize, prio: u8) {
    write_volatile((NVIC_IPR_BASE + irq) as *mut u8, prio);
    if irq >= 32 && irq < 64 {
        write_volatile(NVIC_ISER1 as *mut u32, 1u32 << (irq - 32));
    }
}

fn clocks_and_console_init() {
    unsafe {
        // Enable GPIOA (0), GPIOB (1), GPIOC (2) on AHB1; USART2 (17) on APB1
        let ahb1 = read_volatile(RCC_AHB1ENR as *const u32) | 0b111;
        write_volatile(RCC_AHB1ENR as *mut u32, ahb1);
        let apb1 = read_volatile(RCC_APB1ENR as *const u32) | (1 << 17);
        write_volatile(RCC_APB1ENR as *mut u32, apb1);

        // PA2 (TX) & PA3 (RX) -> AF7 (USART2)
        gpio_set_af(GPIOA_BASE, 2, 7);
        gpio_set_af(GPIOA_BASE, 3, 7);

        // 16 MHz / 115200 = 138.89 -> BRR = 139
        write_volatile((USART2_BASE + USART_CR1) as *mut u32, 0);
        write_volatile((USART2_BASE + USART_BRR) as *mut u32, (SYSCLK_HZ + 57_600) / 115_200);
        // UE (13) | RXNEIE (5) | TE (3) | RE (2)
        write_volatile(
            (USART2_BASE + USART_CR1) as *mut u32,
            (1 << 13) | (1 << 5) | (1 << 3) | (1 << 2),
        );
        nvic_enable_irq(IRQ_USART2, 0x40);
    }
}

fn uart_write_byte(b: u8) {
    unsafe {
        while (read_volatile((USART2_BASE + USART_SR) as *const u32) & (1 << 7)) == 0 {}
        write_volatile((USART2_BASE + USART_DR) as *mut u32, b as u32);
    }
}

fn uart_read_byte() -> Option<u8> {
    unsafe {
        if (read_volatile((USART2_BASE + USART_SR) as *const u32) & (1 << 5)) != 0 {
            Some((read_volatile((USART2_BASE + USART_DR) as *const u32) & 0xFF) as u8)
        } else {
            None
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn USART2_IRQHandler() {
    if moly_core::uart::on_rx_irq() {
        moly_arch_arm_cm::request_uart_rx_resched();
    }
}

static UART1_ON: AtomicBool = AtomicBool::new(false);
static UART1_BAUD: AtomicU32 = AtomicU32::new(115_200);

fn uart1_on(baud: u32, _tx: Option<u8>, _rx: Option<u8>) -> Result<UartExtStatus, &'static str> {
    let b = baud.clamp(1_200, 1_000_000);
    unsafe {
        let apb2 = read_volatile(RCC_APB2ENR as *const u32) | (1 << 4);
        write_volatile(RCC_APB2ENR as *mut u32, apb2);
        // PA9 (TX, Arduino D8) & PA10 (RX, Arduino D2) -> AF7 (USART1)
        gpio_set_af(GPIOA_BASE, 9, 7);
        gpio_set_af(GPIOA_BASE, 10, 7);
        write_volatile((USART1_BASE + USART_CR1) as *mut u32, 0);
        write_volatile((USART1_BASE + USART_BRR) as *mut u32, (SYSCLK_HZ + b / 2) / b);
        write_volatile(
            (USART1_BASE + USART_CR1) as *mut u32,
            (1 << 13) | (1 << 5) | (1 << 3) | (1 << 2),
        );
        nvic_enable_irq(IRQ_USART1, 0x40);
    }
    UART1_BAUD.store(b, Ordering::Release);
    UART1_ON.store(true, Ordering::Release);
    Ok(uart1_status())
}

fn uart1_off() {
    UART1_ON.store(false, Ordering::Release);
    unsafe {
        write_volatile((USART1_BASE + USART_CR1) as *mut u32, 0);
    }
}

fn uart1_set_loopback(_en: bool) -> Result<(), &'static str> {
    Err("STM32 USART1 loopback requires external PA9<->PA10 jumper")
}

fn uart1_write_byte(b: u8) -> Result<(), &'static str> {
    if !UART1_ON.load(Ordering::Acquire) {
        return Err("UART1 is off");
    }
    unsafe {
        while (read_volatile((USART1_BASE + USART_SR) as *const u32) & (1 << 7)) == 0 {}
        write_volatile((USART1_BASE + USART_DR) as *mut u32, b as u32);
    }
    Ok(())
}

fn uart1_read_byte() -> Option<u8> {
    if !UART1_ON.load(Ordering::Acquire) {
        return None;
    }
    unsafe {
        if (read_volatile((USART1_BASE + USART_SR) as *const u32) & (1 << 5)) != 0 {
            Some((read_volatile((USART1_BASE + USART_DR) as *const u32) & 0xFF) as u8)
        } else {
            None
        }
    }
}

fn uart1_status() -> UartExtStatus {
    UartExtStatus {
        enabled: UART1_ON.load(Ordering::Acquire),
        baud: UART1_BAUD.load(Ordering::Acquire),
        tx_pin: 9,  // PA9
        rx_pin: 10, // PA10
        loopback: false,
    }
}

#[no_mangle]
pub unsafe extern "C" fn USART1_IRQHandler() {
    moly_core::uart1::on_rx_irq();
}

// ---------------------------------------------------------------------------
// 3. HAL v1 Board Registration
// ---------------------------------------------------------------------------

static PRNG_STATE: AtomicU32 = AtomicU32::new(0x5354_4D34);

fn prng_u32() -> u32 {
    let saved = moly_arch_arm_cm::irq_save_disable();
    let mut x = PRNG_STATE.load(Ordering::Relaxed) ^ (moly_arch_arm_cm::systick_now_us() as u32);
    if x == 0 { x = 0x1357_9BDF; }
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    PRNG_STATE.store(x, Ordering::Relaxed);
    moly_arch_arm_cm::irq_restore(saved);
    x
}

fn board_info() -> BoardInfo {
    BoardInfo {
        board_name: "STM32F4 Nucleo-64 (Cortex-M4)",
        arch_name: "thumbv7m (ARM Cortex-M4)",
        cpu_freq_mhz: SYSCLK_HZ / 1_000_000,
        sram_total_kb: 96,
        tick_hz: 1000,
        gpio_count: 48,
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

static STM32_GPIO: GpioOps = GpioOps {
    set_mode: gpio_set_mode,
    write: gpio_write,
    read: gpio_read,
    toggle: gpio_toggle,
    set_irq: gpio_set_irq,
};

static STM32_UART1: Uart1Ops = Uart1Ops {
    on: uart1_on,
    off: uart1_off,
    set_loopback: uart1_set_loopback,
    write_byte: uart1_write_byte,
    read_byte: uart1_read_byte,
    status: uart1_status,
};

static STM32F4_NUCLEO_BOARD: BoardOps = BoardOps {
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
    gpio: Some(&STM32_GPIO),
    uart1: Some(&STM32_UART1),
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

fn stm32_boot() -> ! {
    let _ = moly_arch_arm_cm::irq_save_disable();
    clocks_and_console_init();
    moly_arch_arm_cm::init_systick_1khz(SYSCLK_HZ);
    hal::register_board(&STM32F4_NUCLEO_BOARD);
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
