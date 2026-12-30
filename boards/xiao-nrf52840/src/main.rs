//! Seeed Studio XIAO BLE nRF52840 (`102010448`, ARM Cortex-M4F / ARMv7-M) Board
//! Support Package for Moly OS.
//!
//! 100% zero external dependencies! Compatible with stock Seeed / Adafruit nRF52
//! UF2 Bootloader + SoftDevice S140 v7.3.0 (linked at `0x0002_7000`, SoftDevice
//! disabled, `SCB->VTOR = 0x0002_7000`):
//! - Clock   : 64 MHz HFXO (`HFCLKSTAT` poll — safe even when Bootloader left HFXO active)
//! - Timer   : True 1.000 MHz 32-bit `TIMER0` extended to 64-bit `now_us()` for `MolyTrace`
//! - Console : Pure `no_std` Rust bare-metal `USBD` (`0x4002_7000`) USB 2.0 CDC-ACM
//!             driven by a dedicated `usb_cdc` preemptive Moly OS task
//!             + automatic 1200-baud UF2 bootloader reboot (`GPREGRET = 0x57`)
//! - RNG     : True hardware thermal-noise `NRF_RNG` (`0x4000_D000`)
//! - GPIO    : `P0.00..P0.31` (0..31) & `P1.00..P1.15` (32..47) — onboard RGB LEDs at
//!             `P0.26` (Red), `P0.30` (Green), `P0.06` (Blue) [active LOW]

#![no_std]
#![no_main]

mod usb;

use core::panic::PanicInfo;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use moly_core::hal::{self, BoardCaps, BoardInfo, BoardOps, GpioEdge, GpioMode, GpioOps, MOLY_HAL_ABI_V1};
use moly_core::println;
use moly_core::sync::{IrqSpinLock, RingBuffer};
use moly_core::task;

const SYSCLK_HZ: u32 = 64_000_000;
const APP_FLASH_BASE: u32 = 0x0002_7000;

const SCB_ICSR: usize = 0xE000_ED04;
const SCB_VTOR: usize = 0xE000_ED08;
const SCB_SHPR3: usize = 0xE000_ED20;
const SCB_CPACR: usize = 0xE000_ED88;
const NVIC_ISER0: usize = 0xE000_E100;
const NVIC_ICER_BASE: usize = 0xE000_E180;
const NVIC_ICPR_BASE: usize = 0xE000_E280;
const NVIC_IPR_BASE: usize = 0xE000_E400;
const SYST_CSR: usize = 0xE000_E010;

const TIMER1_IRQ: usize = 9;
const TIMER1_BASE: usize = 0x4000_9000;
const TIMER1_TASKS_START: usize = TIMER1_BASE + 0x000;
const TIMER1_TASKS_STOP: usize = TIMER1_BASE + 0x004;
const TIMER1_TASKS_CLEAR: usize = TIMER1_BASE + 0x00C;
const TIMER1_EVENTS_COMPARE0: usize = TIMER1_BASE + 0x140;
const TIMER1_SHORTS: usize = TIMER1_BASE + 0x200;
const TIMER1_INTENSET: usize = TIMER1_BASE + 0x304;
const TIMER1_INTENCLR: usize = TIMER1_BASE + 0x308;
const TIMER1_MODE: usize = TIMER1_BASE + 0x504;
const TIMER1_BITMODE: usize = TIMER1_BASE + 0x508;
const TIMER1_PRESCALER: usize = TIMER1_BASE + 0x510;
const TIMER1_CC0: usize = TIMER1_BASE + 0x540;

const CLOCK_BASE: usize = 0x4000_0000;
const CLOCK_TASKS_HFCLKSTART: usize = CLOCK_BASE + 0x000;
const CLOCK_HFCLKSTAT: usize = CLOCK_BASE + 0x40C;

const POWER_GPREGRET: usize = 0x4000_051C;
const DFU_MAGIC_UF2_RESET: u32 = 0x57;
const USBD_USBPULLUP: usize = 0x4002_7504;

const TIMER0_BASE: usize = 0x4000_8000;
const TIMER0_TASKS_START: usize = TIMER0_BASE + 0x000;
const TIMER0_TASKS_CLEAR: usize = TIMER0_BASE + 0x00C;
const TIMER0_TASKS_CAPTURE0: usize = TIMER0_BASE + 0x040;
const TIMER0_MODE: usize = TIMER0_BASE + 0x504;
const TIMER0_BITMODE: usize = TIMER0_BASE + 0x508;
const TIMER0_PRESCALER: usize = TIMER0_BASE + 0x510;
const TIMER0_CC0: usize = TIMER0_BASE + 0x540;

const RNG_BASE: usize = 0x4000_D000;
const RNG_TASKS_START: usize = RNG_BASE + 0x000;
const RNG_EVENTS_VALRDY: usize = RNG_BASE + 0x100;
const RNG_CONFIG: usize = RNG_BASE + 0x504;
const RNG_VALUE: usize = RNG_BASE + 0x508;

const P0_BASE: usize = 0x5000_0000;
const P1_BASE: usize = 0x5000_0300;
const GPIO_OUT: usize = 0x504;
const GPIO_OUTSET: usize = 0x508;
const GPIO_OUTCLR: usize = 0x50C;
const GPIO_IN: usize = 0x510;
const GPIO_PIN_CNF: usize = 0x700;

const LED_RED_PIN: u8 = 26;   // P0.26 (active LOW)
const LED_GREEN_PIN: u8 = 30; // P0.30 (active LOW)
const LED_BLUE_PIN: u8 = 6;   // P0.06 (active LOW)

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
pub static VECTOR_TABLE: [VectorEntry; 15 + 48] = {
    let mut tbl = [VectorEntry { handler: Default_Handler }; 15 + 48];
    tbl[0] = VectorEntry { handler: Reset_Handler };
    tbl[2] = VectorEntry { handler: HardFault_Handler };
    tbl[6] = VectorEntry { reserved: 0 };
    tbl[7] = VectorEntry { reserved: 0 };
    tbl[8] = VectorEntry { reserved: 0 };
    tbl[9] = VectorEntry { reserved: 0 };
    tbl[12] = VectorEntry { reserved: 0 };
    tbl[13] = VectorEntry { handler: PendSV_Handler };
    tbl[14] = VectorEntry { handler: SysTick_Handler };
    tbl[15 + TIMER1_IRQ] = VectorEntry { handler: TIMER1_IRQHandler };
    tbl
};

#[no_mangle]
pub unsafe extern "C" fn Reset_Handler() {
    let _ = moly_arch_arm_cm::irq_save_disable();
    core::arch::asm!(
        "movs r0, #0",
        "msr basepri, r0",
        "msr faultmask, r0",
        out("r0") _,
        options(nomem, nostack)
    );
    // Quiesce any NVIC IRQs, SysTick, or FPU state left active by Adafruit UF2 Bootloader
    write_volatile(SYST_CSR as *mut u32, 0);
    for i in 0..8usize {
        write_volatile((NVIC_ICER_BASE + i * 4) as *mut u32, 0xFFFF_FFFF);
        write_volatile((NVIC_ICPR_BASE + i * 4) as *mut u32, 0xFFFF_FFFF);
    }
    write_volatile(SCB_ICSR as *mut u32, (1 << 27) | (1 << 25)); // Clear PENDSTCLR + PENDSVCLR
    write_volatile(SCB_CPACR as *mut u32, 0); // Disable FPU (pure soft-float basic stack frames)
    write_volatile(SCB_VTOR as *mut u32, APP_FLASH_BASE);
    core::arch::asm!("dsb", "isb", options(nomem, nostack));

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
    xiao_nrf52840_boot();
}

#[no_mangle]
pub unsafe extern "C" fn HardFault_Handler() {
    let _ = moly_arch_arm_cm::irq_save_disable();
    set_rgb(true, false, false);
    loop {
        moly_arch_arm_cm::wait_for_event();
    }
}

/// Hardware 1000 Hz OS tick via `TIMER1` (`COMPARE0_CLEAR`).
///
/// On real Nordic nRF52840 silicon, `WFI` gates the CPU clock feeding ARM `SysTick`,
/// so `SysTick` stops counting during `idle`'s `WFI`. Using peripheral `TIMER1` keeps
/// the 1000 Hz preemptive tick running with crystal accuracy across `WFI` sleep!
#[no_mangle]
pub unsafe extern "C" fn TIMER1_IRQHandler() {
    write_volatile(TIMER1_EVENTS_COMPARE0 as *mut u32, 0);
    let _ = read_volatile(TIMER1_EVENTS_COMPARE0 as *const u32);
    moly_arch_arm_cm::SysTick_Handler();
}

unsafe fn init_tick_timer1_1khz() {
    // Configure PendSV at lowest exception priority (0xFF)
    let shpr3 = read_volatile(SCB_SHPR3 as *const u32);
    write_volatile(
        SCB_SHPR3 as *mut u32,
        (shpr3 & 0x0000_FFFF) | (0x80 << 24) | (0xFF << 16),
    );
    // Keep ARM SysTick disabled (TIMER1 drives the 1000 Hz OS tick across WFI)
    write_volatile(SYST_CSR as *mut u32, 0);

    // TIMER1: 1 MHz (16 MHz / 2^4), 32-bit, auto-clear on CC[0] == 1000 (1000 Hz)
    write_volatile(TIMER1_TASKS_STOP as *mut u32, 1);
    write_volatile(TIMER1_INTENCLR as *mut u32, 0xFFFF_FFFF);
    write_volatile(TIMER1_MODE as *mut u32, 0);
    write_volatile(TIMER1_BITMODE as *mut u32, 3);
    write_volatile(TIMER1_PRESCALER as *mut u32, 4);
    write_volatile(TIMER1_CC0 as *mut u32, 1_000);
    write_volatile(TIMER1_SHORTS as *mut u32, 1 << 0); // COMPARE0_CLEAR
    write_volatile(TIMER1_EVENTS_COMPARE0 as *mut u32, 0);
    write_volatile(TIMER1_TASKS_CLEAR as *mut u32, 1);
    write_volatile(TIMER1_INTENSET as *mut u32, 1 << 16); // COMPARE0 IRQ

    // Enable NVIC IRQ #9 (TIMER1) at priority 0x80 (higher priority than PendSV 0xFF)
    write_volatile((NVIC_IPR_BASE + TIMER1_IRQ) as *mut u8, 0x80);
    write_volatile(NVIC_ISER0 as *mut u32, 1u32 << TIMER1_IRQ);
    write_volatile(TIMER1_TASKS_START as *mut u32, 1);
}

#[no_mangle]
pub unsafe extern "C" fn Default_Handler() {
    let _ = moly_arch_arm_cm::irq_save_disable();
    // Solid Yellow (Red + Green) distinguishes unexpected IRQ from HardFault (Red)
    set_rgb(true, true, false);
    loop {
        moly_arch_arm_cm::wait_for_event();
    }
}

fn set_rgb(r: bool, g: bool, b: bool) {
    let _ = gpio_write(LED_RED_PIN, !r);
    let _ = gpio_write(LED_GREEN_PIN, !g);
    let _ = gpio_write(LED_BLUE_PIN, !b);
}

// ---------------------------------------------------------------------------
// 1. 64 MHz HFXO, 1 MHz Hardware TIMER0 (64-bit wrap-safe), and True HW RNG
// ---------------------------------------------------------------------------

unsafe fn init_clocks_timer_rng() {
    write_volatile(CLOCK_TASKS_HFCLKSTART as *mut u32, 1);
    while (read_volatile(CLOCK_HFCLKSTAT as *const u32) & 0x0001_0001) != 0x0001_0001 {}

    write_volatile(TIMER0_MODE as *mut u32, 0);
    write_volatile(TIMER0_BITMODE as *mut u32, 3);
    write_volatile(TIMER0_PRESCALER as *mut u32, 4);
    write_volatile(TIMER0_TASKS_CLEAR as *mut u32, 1);
    write_volatile(TIMER0_TASKS_START as *mut u32, 1);

    write_volatile(RNG_CONFIG as *mut u32, 1);
    write_volatile(RNG_EVENTS_VALRDY as *mut u32, 0);
    write_volatile(RNG_TASKS_START as *mut u32, 1);
}

static TIMER0_LAST_LO: AtomicU32 = AtomicU32::new(0);
static TIMER0_HI: AtomicU32 = AtomicU32::new(0);

fn hw_timer_now_us() -> u64 {
    let saved = moly_arch_arm_cm::irq_save_disable();
    let lo = unsafe {
        write_volatile(TIMER0_TASKS_CAPTURE0 as *mut u32, 1);
        read_volatile(TIMER0_CC0 as *const u32)
    };
    let prev = TIMER0_LAST_LO.load(Ordering::Relaxed);
    let mut hi = TIMER0_HI.load(Ordering::Relaxed);
    if lo < prev {
        hi = hi.wrapping_add(1);
        TIMER0_HI.store(hi, Ordering::Relaxed);
    }
    TIMER0_LAST_LO.store(lo, Ordering::Relaxed);
    moly_arch_arm_cm::irq_restore(saved);
    ((hi as u64) << 32) | (lo as u64)
}

fn delay_us(us: u64) {
    let target = hw_timer_now_us().saturating_add(us);
    while hw_timer_now_us() < target {}
}

fn hw_rand_u32() -> u32 {
    let mut val: u32 = 0;
    for _ in 0..4 {
        let mut spins = 0u32;
        unsafe {
            while read_volatile(RNG_EVENTS_VALRDY as *const u32) == 0 && spins < 50_000 {
                spins += 1;
            }
            let b = (read_volatile(RNG_VALUE as *const u32) & 0xFF) as u32;
            write_volatile(RNG_EVENTS_VALRDY as *mut u32, 0);
            val = (val << 8) | b;
        }
    }
    val ^ (hw_timer_now_us() as u32)
}

// ---------------------------------------------------------------------------
// 2. Pure `no_std` Rust USB-CDC Console Daemon
// ---------------------------------------------------------------------------

static mut USB_CDC: usb::NrfUsbCdc = usb::NrfUsbCdc::new();
static USB_RX_BUF: IrqSpinLock<RingBuffer<1024>> = IrqSpinLock::new(RingBuffer::new());
static USB_TX_BUF: IrqSpinLock<RingBuffer<4096>> = IrqSpinLock::new(RingBuffer::new());
static USB_DTR_ACTIVE: AtomicBool = AtomicBool::new(false);
static USB_TASK_RUNNING: AtomicBool = AtomicBool::new(false);

fn jump_to_uf2_bootloader() -> ! {
    unsafe {
        write_volatile(USBD_USBPULLUP as *mut u32, 0);
        write_volatile(POWER_GPREGRET as *mut u32, DFU_MAGIC_UF2_RESET);
    }
    delay_us(5_000);
    moly_arch_arm_cm::aircr_system_reset()
}

fn usb_poll_once() -> (bool, bool) {
    let cdc = unsafe { &mut *core::ptr::addr_of_mut!(USB_CDC) };
    let (rx_any, want_uf2) = unsafe {
        cdc.poll(
            |bytes| {
                let mut rx = USB_RX_BUF.lock();
                for &b in bytes {
                    rx.push(b);
                }
            },
            |dst| {
                let mut tx = USB_TX_BUF.lock();
                let mut n = 0usize;
                while n < dst.len() {
                    if let Some(b) = tx.pop() {
                        dst[n] = b;
                        n += 1;
                    } else {
                        break;
                    }
                }
                n
            },
        )
    };
    if want_uf2 {
        jump_to_uf2_bootloader();
    }
    USB_DTR_ACTIVE.store(cdc.configured && cdc.dtr, Ordering::Relaxed);
    if cdc.configured && !USB_TASK_RUNNING.load(Ordering::Relaxed) {
        // Pure Blue LED = USB-CDC Enumerated during boot
        set_rgb(false, false, true);
    }
    (cdc.configured, rx_any)
}

fn usb_cdc_init_and_enumerate() {
    let cdc = unsafe { &mut *core::ptr::addr_of_mut!(USB_CDC) };
    unsafe {
        cdc.init(delay_us, hw_timer_now_us);
    }
    // Tightly poll USB enumeration in boot (~100-500 ms) so Windows gets zero-jitter EP0 replies
    let deadline = hw_timer_now_us().saturating_add(3_000_000);
    while hw_timer_now_us() < deadline {
        let (configured, _) = usb_poll_once();
        if configured {
            let settle = hw_timer_now_us().saturating_add(80_000);
            while hw_timer_now_us() < settle {
                let _ = usb_poll_once();
            }
            return;
        }
    }
}

fn usb_cdc_task_entry(_arg: usize) {
    USB_TASK_RUNNING.store(true, Ordering::Release);
    let mut last_hb_us = hw_timer_now_us();
    let mut hb_cyan = true;
    set_rgb(false, true, true); // Cyan = Moly OS scheduler & usb_cdc task LIVE!
    loop {
        let (configured, rx_any) = usb_poll_once();
        if rx_any {
            let _ = moly_core::uart::on_rx_irq();
        }
        let now = hw_timer_now_us();
        if configured && now.wrapping_sub(last_hb_us) >= 500_000 {
            last_hb_us = now;
            hb_cyan = !hb_cyan;
            set_rgb(false, hb_cyan, true); // Gentle Blue <-> Cyan heartbeat
        }
        let dtr = USB_DTR_ACTIVE.load(Ordering::Relaxed);
        let has_more_tx = dtr && USB_TX_BUF.lock().len() > 0;
        if has_more_tx || rx_any {
            task::yield_now();
        } else {
            task::sleep_until_us(now.saturating_add(1_000));
        }
    }
}

fn uart_write_byte(b: u8) {
    let deadline = hw_timer_now_us().saturating_add(60_000);
    loop {
        {
            let mut tx = USB_TX_BUF.lock();
            if tx.len() < 4000 {
                tx.push(b);
                break;
            }
        }
        if !USB_DTR_ACTIVE.load(Ordering::Relaxed) || hw_timer_now_us() >= deadline {
            let mut tx = USB_TX_BUF.lock();
            let _ = tx.pop();
            tx.push(b);
            break;
        }
        if USB_TASK_RUNNING.load(Ordering::Acquire) {
            task::yield_now();
        } else {
            let _ = usb_poll_once();
        }
    }
}

fn uart_read_byte() -> Option<u8> {
    USB_RX_BUF.lock().pop()
}

// ---------------------------------------------------------------------------
// 3. nRF52840 GPIO (`P0.00..P0.31` = 0..31, `P1.00..P1.15` = 32..47)
// ---------------------------------------------------------------------------

fn gpio_port_pin(pin: u8) -> Result<(usize, u8), &'static str> {
    if pin < 32 {
        Ok((P0_BASE, pin))
    } else if pin < 48 {
        Ok((P1_BASE, pin - 32))
    } else {
        Err("nRF52840 GPIO pin must be 0..47 (P0.0..P1.15)")
    }
}

fn gpio_set_mode(pin: u8, mode: GpioMode) -> Result<(), &'static str> {
    let (base, p) = gpio_port_pin(pin)?;
    let cnf: u32 = match mode {
        GpioMode::Output => 0x0000_0001,
        GpioMode::Input => 0x0000_0000,
        GpioMode::InputPullUp => 0x0000_000C,
        GpioMode::InputPullDown => 0x0000_0004,
    };
    unsafe {
        write_volatile((base + GPIO_PIN_CNF + (p as usize) * 4) as *mut u32, cnf);
    }
    Ok(())
}

fn gpio_write(pin: u8, high: bool) -> Result<(), &'static str> {
    let (base, p) = gpio_port_pin(pin)?;
    let bit = 1u32 << p;
    unsafe {
        if high {
            write_volatile((base + GPIO_OUTSET) as *mut u32, bit);
        } else {
            write_volatile((base + GPIO_OUTCLR) as *mut u32, bit);
        }
    }
    Ok(())
}

fn gpio_read(pin: u8) -> Result<bool, &'static str> {
    let (base, p) = gpio_port_pin(pin)?;
    Ok(unsafe { (read_volatile((base + GPIO_IN) as *const u32) & (1u32 << p)) != 0 })
}

fn gpio_toggle(pin: u8) -> Result<bool, &'static str> {
    let (base, p) = gpio_port_pin(pin)?;
    let bit = 1u32 << p;
    let saved = moly_arch_arm_cm::irq_save_disable();
    let next = unsafe {
        let cur = (read_volatile((base + GPIO_OUT) as *const u32) & bit) != 0;
        if cur {
            write_volatile((base + GPIO_OUTCLR) as *mut u32, bit);
            false
        } else {
            write_volatile((base + GPIO_OUTSET) as *mut u32, bit);
            true
        }
    };
    moly_arch_arm_cm::irq_restore(saved);
    Ok(next)
}

fn gpio_set_irq(_pin: u8, _edge: GpioEdge) -> Result<(), &'static str> {
    Err("nRF52840 GPIOTE edge IRQ hook not yet mapped")
}

// ---------------------------------------------------------------------------
// 4. HAL v1 Board Registration
// ---------------------------------------------------------------------------

fn board_info() -> BoardInfo {
    BoardInfo {
        board_name: "Seeed XIAO BLE nRF52840",
        arch_name: "thumbv7m (ARM Cortex-M4F)",
        cpu_freq_mhz: SYSCLK_HZ / 1_000_000,
        sram_total_kb: 256,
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

static NRF52840_GPIO: GpioOps = GpioOps {
    set_mode: gpio_set_mode,
    write: gpio_write,
    read: gpio_read,
    toggle: gpio_toggle,
    set_irq: gpio_set_irq,
};

static XIAO_NRF52840_BOARD: BoardOps = BoardOps {
    abi_version: MOLY_HAL_ABI_V1,
    caps: BoardCaps(BoardCaps::GPIO),
    info: board_info,
    heap_region,
    irq_save_disable: moly_arch_arm_cm::irq_save_disable,
    irq_restore: moly_arch_arm_cm::irq_restore,
    wait_for_event: moly_arch_arm_cm::wait_for_event,
    trigger_yield: moly_arch_arm_cm::trigger_yield,
    init_task_stack: moly_arch_arm_cm::init_task_stack,
    start_first_task,
    now_us: hw_timer_now_us,
    hw_rand_u32,
    uart_write_byte,
    uart_read_byte,
    reboot: moly_arch_arm_cm::aircr_system_reset,
    gpio: Some(&NRF52840_GPIO),
    uart1: None,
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

fn xiao_init_apps() {
    moly_app::init();
    let _ = task::spawn("usb_cdc", task::PRIO_HIGH, 4096, usb_cdc_task_entry, 0);
}

fn xiao_nrf52840_boot() -> ! {
    let _ = gpio_set_mode(LED_RED_PIN, GpioMode::Output);
    let _ = gpio_set_mode(LED_GREEN_PIN, GpioMode::Output);
    let _ = gpio_set_mode(LED_BLUE_PIN, GpioMode::Output);
    set_rgb(false, true, false); // Green = booting

    unsafe {
        init_clocks_timer_rng();
    }
    usb_cdc_init_and_enumerate();
    unsafe {
        init_tick_timer1_1khz();
    }
    hal::register_board(&XIAO_NRF52840_BOARD);

    moly_core::start(xiao_init_apps)
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    set_rgb(true, false, false);
    moly_core::console::enter_emergency_mode();
    println!("\n\x1b[1;31m=== MOLY OS KERNEL PANIC ===\x1b[0m");
    println!("{}", info);
    loop {
        moly_arch_arm_cm::wait_for_event();
    }
}
