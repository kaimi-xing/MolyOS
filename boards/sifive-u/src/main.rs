//! 64-bit SiFive Freedom U540 (`sifive_u`, `riscv64imac-unknown-none-elf`) BSP
//! for Moly OS.
//!
//! Proves 32-bit -> 64-bit cross-width portability AND non-Espressif hardware
//! peripheral sub-tables (`GpioOps`) under frozen `HAL v1` (`MOLY_HAL_ABI_V1`):
//! - CPU: 64-bit SiFive E51 Hart 0 (`RV64IMAC`, secondary U54 harts parked in WFI)
//! - Console: SiFive UART0 @ `0x1001_0000` (PLIC Context 0, IRQ 4)
//! - Hardware GPIO: SiFive GPIO0 @ `0x1006_0000` (16 real pins: `GpioOps` sub-table!)
//! - Clock/Tick: SiFive CLINT 1 MHz `mtime` / `mtimecmp` (1000 Hz preemption, 1 us tick)

#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use core::panic::PanicInfo;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use moly_arch_riscv64::TrapFrame;
use moly_core::hal::{
    self, BoardCaps, BoardInfo, BoardOps, GpioEdge, GpioMode, GpioOps, Uart1Ops, UartExtStatus,
    MOLY_HAL_ABI_V1,
};
use moly_core::println;
use moly_core::task::{self, ReschedReason};

// SiFive Freedom U540 MMIO map (`hw/riscv/sifive_u.c`)
const CLINT_MTIMECMP0: usize = 0x0200_4000;
const CLINT_MTIME: usize = 0x0200_BFF8;
const PLIC_BASE: usize = 0x0C00_0000;
const PLIC_M_ENABLE0: usize = 0x0C00_2000; // Context 0 (Hart 0 M-mode)
const PLIC_M_THRESHOLD0: usize = 0x0C20_0000;
const PLIC_M_CLAIM0: usize = 0x0C20_0004;

const UART0_BASE: usize = 0x1001_0000;
const UART0_TXDATA: usize = UART0_BASE + 0x00;
const UART0_RXDATA: usize = UART0_BASE + 0x04;
const UART0_TXCTRL: usize = UART0_BASE + 0x08;
const UART0_RXCTRL: usize = UART0_BASE + 0x0C;
const UART0_IE: usize = UART0_BASE + 0x10;
const UART0_DIV: usize = UART0_BASE + 0x18;

const UART1_BASE: usize = 0x1001_1000;
const UART1_TXDATA: usize = UART1_BASE + 0x00;
const UART1_RXDATA: usize = UART1_BASE + 0x04;
const UART1_TXCTRL: usize = UART1_BASE + 0x08;
const UART1_RXCTRL: usize = UART1_BASE + 0x0C;
const UART1_IE: usize = UART1_BASE + 0x10;
const UART1_DIV: usize = UART1_BASE + 0x18;

const GPIO0_BASE: usize = 0x1006_0000;
const GPIO_VALUE: usize = GPIO0_BASE + 0x00;
const GPIO_INPUT_EN: usize = GPIO0_BASE + 0x04;
const GPIO_OUTPUT_EN: usize = GPIO0_BASE + 0x08;
const GPIO_PORT: usize = GPIO0_BASE + 0x0C;
const GPIO_PUE: usize = GPIO0_BASE + 0x10;
const GPIO_RISE_IE: usize = GPIO0_BASE + 0x18;
const GPIO_FALL_IE: usize = GPIO0_BASE + 0x20;

const UART0_IRQ: u32 = 4;
const UART1_IRQ: u32 = 5;
const GPIO_COUNT: u8 = 16;
const TICK_HZ: u32 = 1000;
const TICK_CYCLES: u64 = 1_000; // 1 ms @ 1 MHz CLINT RTC

extern "C" {
    static _bss_start: u8;
    static _bss_end: u8;
    static _boot_stack_top: u8;
    static _heap_start: u8;
    static _heap_end: u8;
}

global_asm!(
    r#"
    .section .text.entry, "ax"
    .globl _start
_start:
    # Mask all interrupts immediately on every hart
    csrw mstatus, zero
    csrw mie, zero

    # Park secondary U54 harts (hartid != 0) quietly in WFI; Hart 0 (E51) boots Moly OS
    csrr t0, mhartid
    bnez t0, 9f

    # Initialize early 64-bit boot stack in DRAM
    la sp, _boot_stack_top

    # Zero-initialize .bss (8-byte aligned)
    la t0, _bss_start
    la t1, _bss_end
1:
    bgeu t0, t1, 2f
    sd zero, 0(t0)
    addi t0, t0, 8
    j 1b
2:
    call sifive_u_boot
9:
    wfi
    j 9b
"#
);

// ---------------------------------------------------------------------------
// 1. SiFive UART0 Console Driver (`0x1001_0000`, PLIC IRQ 4)
// ---------------------------------------------------------------------------

fn uart_init() {
    unsafe {
        write_volatile(UART0_DIV as *mut u32, 16);
        write_volatile(UART0_TXCTRL as *mut u32, 0x01); // txen = 1
        write_volatile(UART0_RXCTRL as *mut u32, 0x01); // rxen = 1, rxcnt = 0
        write_volatile(UART0_IE as *mut u32, 0x02);     // rxwm = 1
    }
}

fn uart_write_byte(b: u8) {
    unsafe {
        let mut spins = 0u32;
        while (read_volatile(UART0_TXDATA as *const u32) & 0x8000_0000) != 0 {
            spins += 1;
            if spins >= 1_000_000 {
                return;
            }
            core::hint::spin_loop();
        }
        write_volatile(UART0_TXDATA as *mut u32, b as u32);
    }
}

fn uart_read_byte() -> Option<u8> {
    unsafe {
        let v = read_volatile(UART0_RXDATA as *const u32);
        if (v & 0x8000_0000) == 0 {
            Some((v & 0xFF) as u8)
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// 1b. SiFive UART1 Auxiliary Driver (`0x1001_1000`, PLIC IRQ 5) — MolyLink Bus
// ---------------------------------------------------------------------------

static UART1_ENABLED: AtomicBool = AtomicBool::new(false);
static UART1_BAUD: AtomicU32 = AtomicU32::new(115_200);

fn uart1_on(baud: u32, _tx: Option<u8>, _rx: Option<u8>) -> Result<UartExtStatus, &'static str> {
    let b = baud.clamp(1_200, 2_000_000);
    unsafe {
        write_volatile(UART1_DIV as *mut u32, 16);
        write_volatile(UART1_TXCTRL as *mut u32, 0x01);
        write_volatile(UART1_RXCTRL as *mut u32, 0x01);
        write_volatile(UART1_IE as *mut u32, 0x02);
    }
    UART1_BAUD.store(b, Ordering::Release);
    UART1_ENABLED.store(true, Ordering::Release);
    Ok(uart1_status())
}

fn uart1_off() {
    UART1_ENABLED.store(false, Ordering::Release);
    unsafe {
        write_volatile(UART1_IE as *mut u32, 0);
        write_volatile(UART1_TXCTRL as *mut u32, 0);
        write_volatile(UART1_RXCTRL as *mut u32, 0);
    }
}

fn uart1_set_loopback(_enable: bool) -> Result<(), &'static str> {
    Err("SiFive UART1 hardware loopback not supported")
}

fn uart1_write_byte(b: u8) -> Result<(), &'static str> {
    if !UART1_ENABLED.load(Ordering::Acquire) {
        return Err("UART1 is off");
    }
    // Bounded wait: prevents indefinite hang if UART1 TX FIFO stays latched FULL
    // (e.g., peer stalled or QEMU >= 9 `sifive_uart` with an unconnected serial1 backend).
    let deadline = now_us().saturating_add(5_000);
    unsafe {
        let mut spins = 0u32;
        while (read_volatile(UART1_TXDATA as *const u32) & 0x8000_0000) != 0 {
            spins += 1;
            if spins >= 200_000 || now_us() >= deadline {
                return Err("SiFive UART1 TX FIFO timeout");
            }
            core::hint::spin_loop();
        }
        write_volatile(UART1_TXDATA as *mut u32, b as u32);
    }
    Ok(())
}

fn uart1_read_byte() -> Option<u8> {
    if !UART1_ENABLED.load(Ordering::Acquire) {
        return None;
    }
    unsafe {
        let v = read_volatile(UART1_RXDATA as *const u32);
        if (v & 0x8000_0000) == 0 {
            Some((v & 0xFF) as u8)
        } else {
            None
        }
    }
}

fn uart1_status() -> UartExtStatus {
    UartExtStatus {
        enabled: UART1_ENABLED.load(Ordering::Acquire),
        baud: UART1_BAUD.load(Ordering::Acquire),
        tx_pin: 0,
        rx_pin: 1,
        loopback: false,
    }
}

static SIFIVE_U_UART1: Uart1Ops = Uart1Ops {
    on: uart1_on,
    off: uart1_off,
    set_loopback: uart1_set_loopback,
    write_byte: uart1_write_byte,
    read_byte: uart1_read_byte,
    status: uart1_status,
};

// ---------------------------------------------------------------------------
// 2. SiFive GPIO0 Hardware Driver (`0x1006_0000`, 16 Pins)
// ---------------------------------------------------------------------------

fn gpio_set_mode(pin: u8, mode: GpioMode) -> Result<(), &'static str> {
    if pin >= GPIO_COUNT {
        return Err("SiFive FU540 GPIO pin must be 0..15");
    }
    let bit = 1u32 << pin;
    let saved = moly_arch_riscv64::irq_save_disable();
    unsafe {
        let mut in_en = read_volatile(GPIO_INPUT_EN as *const u32);
        let mut out_en = read_volatile(GPIO_OUTPUT_EN as *const u32);
        let mut pue = read_volatile(GPIO_PUE as *const u32);
        match mode {
            GpioMode::Output => {
                out_en |= bit;
                in_en |= bit;
                pue &= !bit;
            }
            GpioMode::Input => {
                out_en &= !bit;
                in_en |= bit;
                pue &= !bit;
            }
            GpioMode::InputPullUp => {
                out_en &= !bit;
                in_en |= bit;
                pue |= bit;
            }
            GpioMode::InputPullDown => {
                out_en &= !bit;
                in_en |= bit;
                pue &= !bit;
            }
        }
        write_volatile(GPIO_INPUT_EN as *mut u32, in_en);
        write_volatile(GPIO_OUTPUT_EN as *mut u32, out_en);
        write_volatile(GPIO_PUE as *mut u32, pue);
    }
    moly_arch_riscv64::irq_restore(saved);
    Ok(())
}

fn gpio_write(pin: u8, high: bool) -> Result<(), &'static str> {
    if pin >= GPIO_COUNT {
        return Err("SiFive FU540 GPIO pin must be 0..15");
    }
    let bit = 1u32 << pin;
    let saved = moly_arch_riscv64::irq_save_disable();
    unsafe {
        let mut port = read_volatile(GPIO_PORT as *const u32);
        if high {
            port |= bit;
        } else {
            port &= !bit;
        }
        write_volatile(GPIO_PORT as *mut u32, port);
    }
    moly_arch_riscv64::irq_restore(saved);
    Ok(())
}

fn gpio_read(pin: u8) -> Result<bool, &'static str> {
    if pin >= GPIO_COUNT {
        return Err("SiFive FU540 GPIO pin must be 0..15");
    }
    let bit = 1u32 << pin;
    unsafe {
        let out_en = read_volatile(GPIO_OUTPUT_EN as *const u32);
        if (out_en & bit) != 0 {
            Ok((read_volatile(GPIO_PORT as *const u32) & bit) != 0)
        } else {
            Ok((read_volatile(GPIO_VALUE as *const u32) & bit) != 0)
        }
    }
}

fn gpio_toggle(pin: u8) -> Result<bool, &'static str> {
    if pin >= GPIO_COUNT {
        return Err("SiFive FU540 GPIO pin must be 0..15");
    }
    let bit = 1u32 << pin;
    let saved = moly_arch_riscv64::irq_save_disable();
    let next = unsafe {
        let port = read_volatile(GPIO_PORT as *const u32) ^ bit;
        write_volatile(GPIO_PORT as *mut u32, port);
        (port & bit) != 0
    };
    moly_arch_riscv64::irq_restore(saved);
    Ok(next)
}

fn gpio_set_irq(pin: u8, edge: GpioEdge) -> Result<(), &'static str> {
    if pin >= GPIO_COUNT {
        return Err("SiFive FU540 GPIO pin must be 0..15");
    }
    let bit = 1u32 << pin;
    let saved = moly_arch_riscv64::irq_save_disable();
    unsafe {
        let mut rise = read_volatile(GPIO_RISE_IE as *const u32);
        let mut fall = read_volatile(GPIO_FALL_IE as *const u32);
        match edge {
            GpioEdge::Off => {
                rise &= !bit;
                fall &= !bit;
            }
            GpioEdge::Rising => {
                rise |= bit;
                fall &= !bit;
            }
            GpioEdge::Falling => {
                rise &= !bit;
                fall |= bit;
            }
            GpioEdge::Any => {
                rise |= bit;
                fall |= bit;
            }
        }
        write_volatile(GPIO_RISE_IE as *mut u32, rise);
        write_volatile(GPIO_FALL_IE as *mut u32, fall);
    }
    moly_arch_riscv64::irq_restore(saved);
    Ok(())
}

// ---------------------------------------------------------------------------
// 3. SiFive CLINT 1 MHz Timer & PLIC (Context 0, UART0 IRQ 4)
// ---------------------------------------------------------------------------

#[link_section = ".iram.text"]
fn read_mtime() -> u64 {
    unsafe { read_volatile(CLINT_MTIME as *const u64) }
}

#[link_section = ".iram.text"]
fn now_us() -> u64 {
    read_mtime() // CLINT ticks at exactly 1 MHz (1 tick == 1 us)
}

#[link_section = ".iram.text"]
fn arm_next_tick() {
    unsafe {
        write_volatile(CLINT_MTIMECMP0 as *mut u64, read_mtime().saturating_add(TICK_CYCLES));
    }
}

fn intr_init() {
    moly_arch_riscv64::install_trap_vector();

    unsafe {
        // Enable UART0 (IRQ 4) and UART1 (IRQ 5) in PLIC for Hart 0 M-mode (Context 0)
        write_volatile((PLIC_BASE + (UART0_IRQ as usize) * 4) as *mut u32, 1);
        write_volatile((PLIC_BASE + (UART1_IRQ as usize) * 4) as *mut u32, 1);
        write_volatile(
            PLIC_M_ENABLE0 as *mut u32,
            (1u32 << UART0_IRQ) | (1u32 << UART1_IRQ),
        );
        write_volatile(PLIC_M_THRESHOLD0 as *mut u32, 0);

        // Arm first 1 ms CLINT timer tick before enabling MTIE + MEIE
        arm_next_tick();
        let mie_mask: usize = (1 << 7) | (1 << 11);
        asm!("csrw mie, {}", in(reg) mie_mask, options(nomem, nostack));
    }
}

#[no_mangle]
#[link_section = ".iram.text"]
pub extern "C" fn __moly_board_trap_handler(
    current_sp: usize,
    mcause: usize,
    mtval: usize,
) -> usize {
    let is_interrupt = (mcause >> (usize::BITS - 1)) != 0;
    let code = mcause & !(1usize << (usize::BITS - 1));

    if is_interrupt {
        match code {
            // Machine Timer Interrupt (CLINT): clear MTIP before scheduling and re-arm after,
            // preventing timer-storm livelock on heavily loaded QEMU CI runners.
            7 => {
                unsafe {
                    write_volatile(CLINT_MTIMECMP0 as *mut u64, u64::MAX);
                }
                let next_sp = task::schedule_from_trap(current_sp, ReschedReason::TimerTick);
                arm_next_tick();
                next_sp
            }
            // Machine External Interrupt (PLIC)
            11 => {
                let irq = unsafe { read_volatile(PLIC_M_CLAIM0 as *const u32) };
                let woke = if irq == UART0_IRQ {
                    moly_core::uart::on_rx_irq()
                } else if irq == UART1_IRQ {
                    moly_core::uart1::on_rx_irq();
                    false
                } else {
                    false
                };
                if irq != 0 {
                    unsafe { write_volatile(PLIC_M_CLAIM0 as *mut u32, irq) };
                }
                if woke {
                    task::schedule_from_trap(current_sp, ReschedReason::UartRx)
                } else {
                    current_sp
                }
            }
            _ => current_sp,
        }
    } else {
        match code {
            // M-mode `ecall` (11): synchronous yield / blocking sleep / UART wait
            11 => {
                unsafe {
                    let tf = &mut *(current_sp as *mut TrapFrame);
                    tf.mepc = tf.mepc.wrapping_add(4);
                }
                task::schedule_from_trap(current_sp, ReschedReason::ExplicitYield)
            }
            _ => {
                let tf = unsafe { &*(current_sp as *const TrapFrame) };
                moly_core::console::enter_emergency_mode();
                println!("\n\x1b[1;31m=== MOLY OS SIFIVE-U FATAL EXCEPTION ===\x1b[0m");
                println!("  mcause  : 0x{:016x} (code {})", mcause, code);
                println!("  mepc    : 0x{:016x}", tf.mepc);
                println!("  mtval   : 0x{:016x}", mtval);
                println!("  ra      : 0x{:016x}   sp : 0x{:016x}", tf.regs[1], tf.regs[2]);
                loop {
                    moly_arch_riscv64::wait_for_event();
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 4. Software PRNG & HAL v1 Board Registration (with Real Hardware GpioOps!)
// ---------------------------------------------------------------------------

static PRNG_STATE: AtomicU32 = AtomicU32::new(0x4D4F_4C59);

fn prng_u32() -> u32 {
    let saved = moly_arch_riscv64::irq_save_disable();
    let mut x = PRNG_STATE.load(Ordering::Relaxed) ^ (read_mtime() as u32);
    if x == 0 {
        x = 0x2468_ACE1;
    }
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    PRNG_STATE.store(x, Ordering::Relaxed);
    moly_arch_riscv64::irq_restore(saved);
    x
}

fn software_halt() -> ! {
    let _ = moly_arch_riscv64::irq_save_disable();
    loop {
        moly_arch_riscv64::wait_for_event();
    }
}

fn board_info() -> BoardInfo {
    BoardInfo {
        board_name: "SiFive Freedom U540 (HiFive Unleashed)",
        arch_name: "riscv64imac (64-bit M-Mode)",
        cpu_freq_mhz: 1000,
        sram_total_kb: 2048,
        tick_hz: TICK_HZ,
        gpio_count: GPIO_COUNT,
    }
}

fn heap_region() -> (usize, usize) {
    let start = unsafe { &_heap_start as *const u8 as usize };
    let end = unsafe { &_heap_end as *const u8 as usize };
    (start, end.saturating_sub(start))
}

static SIFIVE_U_GPIO: GpioOps = GpioOps {
    set_mode: gpio_set_mode,
    write: gpio_write,
    read: gpio_read,
    toggle: gpio_toggle,
    set_irq: gpio_set_irq,
};

static SIFIVE_U_BOARD: BoardOps = BoardOps {
    abi_version: MOLY_HAL_ABI_V1,
    caps: BoardCaps(BoardCaps::GPIO | BoardCaps::UART1),
    info: board_info,
    heap_region,
    irq_save_disable: moly_arch_riscv64::irq_save_disable,
    irq_restore: moly_arch_riscv64::irq_restore,
    wait_for_event: moly_arch_riscv64::wait_for_event,
    trigger_yield: moly_arch_riscv64::trigger_yield,
    init_task_stack: moly_arch_riscv64::init_task_stack,
    start_first_task: moly_arch_riscv64::start_first_task,
    now_us,
    hw_rand_u32: prng_u32,
    uart_write_byte,
    uart_read_byte,
    reboot: software_halt,
    gpio: Some(&SIFIVE_U_GPIO),
    uart1: Some(&SIFIVE_U_UART1),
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

#[no_mangle]
pub extern "C" fn sifive_u_boot() -> ! {
    uart_init();
    intr_init();
    hal::register_board(&SIFIVE_U_BOARD);
    moly_core::start(moly_app::init)
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    let _ = moly_arch_riscv64::irq_save_disable();
    moly_core::console::enter_emergency_mode();
    println!("\n\x1b[1;31m=== MOLY OS KERNEL PANIC ===\x1b[0m");
    println!("{}", info);
    println!("System halted.");
    loop {
        moly_arch_riscv64::wait_for_event();
    }
}
