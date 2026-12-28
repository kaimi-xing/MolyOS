//! ARM Cortex-M3 (`V2M-MPS2 AN385`, `thumbv7m-none-eabi`) Board Support Package
//! for Moly OS v1.0.0.
//!
//! Proves true cross-ISA portability of `moly-core` + `moly-app` across completely
//! different CPU architectures (RISC-V 32 -> ARM Thumb-2 Cortex-M3) using `HAL v1`:
//! - CPU / Exception Model: ARM Cortex-M3 NVIC + 1000 Hz SysTick + PendSV (`moly-arch-arm-cm`)
//! - Console: ARM CMSDK APB UART0 @ `0x4000_4000` (IRQ-driven RX on NVIC IRQ 0)
//! - Clock: 25 MHz SYSCLK -> 1000 Hz SysTick with 1 us sub-tick resolution
//! - Power/Reset: ARMv7-M `SCB->AIRCR.SYSRESETREQ`

#![no_std]
#![no_main]

extern crate alloc;

use core::panic::PanicInfo;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU32, Ordering};

use moly_core::hal::{self, BoardCaps, BoardInfo, BoardOps, MOLY_HAL_ABI_V1};
use moly_core::println;

// ARM V2M-MPS2 AN385 hardware definitions
const SYSCLK_HZ: u32 = 25_000_000;
const UART0_BASE: usize = 0x4000_4000;
const UART0_DATA: usize = UART0_BASE + 0x00;
const UART0_STATE: usize = UART0_BASE + 0x04;
const UART0_CTRL: usize = UART0_BASE + 0x08;
const UART0_INTCLEAR: usize = UART0_BASE + 0x0C;
const UART0_BAUDDIV: usize = UART0_BASE + 0x10;

// ARMv7-M NVIC registers
const NVIC_ISER0: usize = 0xE000_E100;
const NVIC_IPR0: usize = 0xE000_E400;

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

#[repr(C)]
pub union VectorEntry {
    handler: unsafe extern "C" fn(),
    reserved: usize,
}

#[used]
#[link_section = ".vector_table"]
pub static VECTOR_TABLE: [VectorEntry; 47] = [
    // Exception #1..#15 (word 0 = _boot_stack_top is emitted at 0x0000_0000 by linker.ld)
    VectorEntry { handler: Reset_Handler },       // #1  Reset        (0x04)
    VectorEntry { handler: Default_Handler },     // #2  NMI          (0x08)
    VectorEntry { handler: HardFault_Handler },   // #3  HardFault    (0x0C)
    VectorEntry { handler: Default_Handler },     // #4  MemManage    (0x10)
    VectorEntry { handler: Default_Handler },     // #5  BusFault     (0x14)
    VectorEntry { handler: Default_Handler },     // #6  UsageFault   (0x18)
    VectorEntry { reserved: 0 },                  // #7  Reserved     (0x1C)
    VectorEntry { reserved: 0 },                  // #8  Reserved     (0x20)
    VectorEntry { reserved: 0 },                  // #9  Reserved     (0x24)
    VectorEntry { reserved: 0 },                  // #10 Reserved     (0x28)
    VectorEntry { handler: Default_Handler },     // #11 SVCall       (0x2C)
    VectorEntry { handler: Default_Handler },     // #12 DebugMonitor (0x30)
    VectorEntry { reserved: 0 },                  // #13 Reserved     (0x34)
    VectorEntry { handler: PendSV_Handler },      // #14 PendSV       (0x38)
    VectorEntry { handler: SysTick_Handler },     // #15 SysTick      (0x3C)
    // External NVIC IRQs 0..31 (UART0 RX = IRQ 0 @ 0x40, UART0 TX = IRQ 1 @ 0x44)
    VectorEntry { handler: UART0_IRQHandler },
    VectorEntry { handler: UART0_IRQHandler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
    VectorEntry { handler: Default_Handler },
];

#[no_mangle]
pub unsafe extern "C" fn Reset_Handler() {
    // Copy .data from FLASH (_sidata) to RAM (_sdata.._edata)
    let mut src = core::ptr::addr_of!(_sidata);
    let mut dst = core::ptr::addr_of_mut!(_sdata);
    let edata = core::ptr::addr_of_mut!(_edata);
    while dst < edata {
        write_volatile(dst, read_volatile(src));
        src = src.add(1);
        dst = dst.add(1);
    }

    // Zero .bss (_sbss.._ebss)
    let mut bss = core::ptr::addr_of_mut!(_sbss);
    let ebss = core::ptr::addr_of_mut!(_ebss);
    while bss < ebss {
        write_volatile(bss, 0);
        bss = bss.add(1);
    }

    mps2_boot();
}

#[no_mangle]
pub unsafe extern "C" fn HardFault_Handler() {
    let _ = moly_arch_arm_cm::irq_save_disable();
    for &b in b"\r\n=== MOLY OS ARM CORTEX-M3 HARDFAULT ===\r\n" {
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
// 1. ARM CMSDK APB UART0 Console Driver (IRQ-Driven RX)
// ---------------------------------------------------------------------------

fn uart_init() {
    unsafe {
        // Program BAUDDIV >= 16 before enabling TX/RX (25 MHz / 115200 = 217)
        write_volatile(UART0_CTRL as *mut u32, 0);
        write_volatile(UART0_BAUDDIV as *mut u32, SYSCLK_HZ / 115_200);
        write_volatile(UART0_INTCLEAR as *mut u32, 0x0F);
        // Enable TX (bit 0), RX (bit 1), and RX Interrupt (bit 3)
        write_volatile(UART0_CTRL as *mut u32, (1 << 0) | (1 << 1) | (1 << 3));

        // Set NVIC priority 0x40 (higher than SysTick 0x80 & PendSV 0xFF) for IRQ 0 & 1
        let ipr0 = read_volatile(NVIC_IPR0 as *const u32);
        write_volatile(NVIC_IPR0 as *mut u32, (ipr0 & 0xFFFF_0000) | (0x40 << 8) | 0x40);
        // Enable NVIC IRQ 0 (UART0 RX) & IRQ 1 (UART0 TX)
        write_volatile(NVIC_ISER0 as *mut u32, (1 << 0) | (1 << 1));
    }
}

fn uart_write_byte(b: u8) {
    unsafe {
        while (read_volatile(UART0_STATE as *const u32) & 0x01) != 0 {}
        write_volatile(UART0_DATA as *mut u32, b as u32);
    }
}

fn uart_read_byte() -> Option<u8> {
    unsafe {
        if (read_volatile(UART0_STATE as *const u32) & 0x02) != 0 {
            Some((read_volatile(UART0_DATA as *const u32) & 0xFF) as u8)
        } else {
            None
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn UART0_IRQHandler() {
    let mut woke = false;
    loop {
        // Clear RX / TX / overrun W1C interrupt flags and drain hardware RX buffer
        write_volatile(UART0_INTCLEAR as *mut u32, 0x0F);
        if moly_core::uart::on_rx_irq() {
            woke = true;
        }
        if (read_volatile(UART0_STATE as *const u32) & 0x02) == 0 {
            break;
        }
    }
    if woke {
        moly_arch_arm_cm::request_uart_rx_resched();
    }
}

// ---------------------------------------------------------------------------
// 2. Software PRNG & HAL v1 Board Registration
// ---------------------------------------------------------------------------

static PRNG_STATE: AtomicU32 = AtomicU32::new(0x4D4F_4C59);

fn prng_u32() -> u32 {
    let saved = moly_arch_arm_cm::irq_save_disable();
    let mut x = PRNG_STATE.load(Ordering::Relaxed) ^ (moly_arch_arm_cm::systick_now_us() as u32);
    if x == 0 {
        x = 0x2468_ACE1;
    }
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    PRNG_STATE.store(x, Ordering::Relaxed);
    moly_arch_arm_cm::irq_restore(saved);
    x
}

fn board_info() -> BoardInfo {
    BoardInfo {
        board_name: "ARM V2M-MPS2 AN385 (Cortex-M3)",
        arch_name: "thumbv7m (ARM Cortex-M3)",
        cpu_freq_mhz: SYSCLK_HZ / 1_000_000,
        sram_total_kb: 4096,
        tick_hz: 1000,
        gpio_count: 0,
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

static MPS2_AN385_BOARD: BoardOps = BoardOps {
    abi_version: MOLY_HAL_ABI_V1,
    caps: BoardCaps::NONE,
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
    gpio: None,
    uart1: None,
    spi: None,
    pwm: None,
    i2c: None,
    adc: None,
    flash: None,
    wdt: None,
    wireless: None,
    power: None,
};

fn mps2_boot() -> ! {
    let _ = moly_arch_arm_cm::irq_save_disable();
    uart_init();
    moly_arch_arm_cm::init_systick_1khz(SYSCLK_HZ);
    hal::register_board(&MPS2_AN385_BOARD);
    moly_core::start(moly_app::init)
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    let _ = moly_arch_arm_cm::irq_save_disable();
    println!("\n\x1b[1;31m=== MOLY OS KERNEL PANIC ===\x1b[0m");
    println!("{}", info);
    println!("System halted.");
    loop {
        moly_arch_arm_cm::wait_for_event();
    }
}
