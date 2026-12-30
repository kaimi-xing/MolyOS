//! Generic RISC-V 32 QEMU `virt` Board Support Package (BSP) for Moly OS.
//!
//! Zero Espressif dependencies — demonstrates true cross-chip portability of
//! `moly-core` + `moly-arch-riscv32` + `moly-app` using the frozen `HAL v1`
//! contract (`MOLY_HAL_ABI_V1`) with all 9 optional peripheral sub-tables set to `None`:
//! - Console: NS16550A UART0 @ `0x1000_0000` (IRQ 10 via PLIC)
//! - Tick/Clock: SiFive CLINT 10 MHz `mtime` / `mtimecmp` (1000 Hz preemption)
//! - Interrupt Controller: Standard RISC-V PLIC @ `0x0C00_0000`
//! - Power/Reset: SiFive Test Finisher @ `0x0010_0000`

#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use core::panic::PanicInfo;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU32, Ordering};

use moly_arch_riscv32::TrapFrame;
use moly_core::hal::{self, BoardCaps, BoardInfo, BoardOps, MOLY_HAL_ABI_V1};
use moly_core::println;
use moly_core::task::{self, ReschedReason};

// Standard QEMU `virt` RISC-V 32 MMIO map
const UART0_BASE: usize = 0x1000_0000;
const CLINT_MTIMECMP_LO: usize = 0x0200_4000;
const CLINT_MTIMECMP_HI: usize = 0x0200_4004;
const CLINT_MTIME_LO: usize = 0x0200_BFF8;
const CLINT_MTIME_HI: usize = 0x0200_BFFC;
const PLIC_BASE: usize = 0x0C00_0000;
const PLIC_M_ENABLE: usize = 0x0C00_2000;
const PLIC_M_THRESHOLD: usize = 0x0C20_0000;
const PLIC_M_CLAIM: usize = 0x0C20_0004;
const SIFIVE_TEST_FINISHER: usize = 0x0010_0000;

const UART0_IRQ: u32 = 10;
const CLINT_TICKS_PER_US: u64 = 10; // QEMU virt CLINT runs at 10 MHz
const TICK_HZ: u32 = 1000;
const TICK_CYCLES: u64 = 10_000; // 1 ms @ 10 MHz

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
    # Mask interrupts during early board initialization
    csrw mstatus, zero
    csrw mie, zero

    # Initialize early boot stack in RAM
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
    call qemu_virt_boot
3:
    wfi
    j 3b
"#
);

// ---------------------------------------------------------------------------
// 1. NS16550A UART0 Console Driver (IRQ-driven RX)
// ---------------------------------------------------------------------------

fn uart_init() {
    unsafe {
        // 8N1, enable & clear FIFO, enable Received Data Available Interrupt (ERBFI)
        write_volatile((UART0_BASE + 3) as *mut u8, 0x03);
        write_volatile((UART0_BASE + 2) as *mut u8, 0x07);
        write_volatile((UART0_BASE + 1) as *mut u8, 0x01);
    }
}

fn uart_write_byte(b: u8) {
    unsafe {
        while (read_volatile((UART0_BASE + 5) as *const u8) & 0x20) == 0 {}
        write_volatile(UART0_BASE as *mut u8, b);
    }
}

fn uart_read_byte() -> Option<u8> {
    unsafe {
        if (read_volatile((UART0_BASE + 5) as *const u8) & 0x01) != 0 {
            Some(read_volatile(UART0_BASE as *const u8))
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// 2. SiFive CLINT 10 MHz Timer (1000 Hz Preemptive Tick)
// ---------------------------------------------------------------------------

#[link_section = ".iram.text"]
fn read_mtime() -> u64 {
    unsafe {
        loop {
            let hi1 = read_volatile(CLINT_MTIME_HI as *const u32);
            let lo = read_volatile(CLINT_MTIME_LO as *const u32);
            let hi2 = read_volatile(CLINT_MTIME_HI as *const u32);
            if hi1 == hi2 {
                return ((hi1 as u64) << 32) | (lo as u64);
            }
        }
    }
}

#[link_section = ".iram.text"]
fn write_mtimecmp(val: u64) {
    unsafe {
        // Standard RV32 race-free 64-bit write sequence
        write_volatile(CLINT_MTIMECMP_LO as *mut u32, u32::MAX);
        write_volatile(CLINT_MTIMECMP_HI as *mut u32, (val >> 32) as u32);
        write_volatile(CLINT_MTIMECMP_LO as *mut u32, val as u32);
    }
}

fn now_us() -> u64 {
    read_mtime() / CLINT_TICKS_PER_US
}

#[link_section = ".iram.text"]
fn arm_next_tick() {
    write_mtimecmp(read_mtime().saturating_add(TICK_CYCLES));
}

// ---------------------------------------------------------------------------
// 3. PLIC & RISC-V Machine-Mode Trap Dispatcher
// ---------------------------------------------------------------------------

fn intr_init() {
    moly_arch_riscv32::install_trap_vector();

    unsafe {
        // Enable UART0 (IRQ 10) in PLIC for M-mode hart 0
        write_volatile((PLIC_BASE + (UART0_IRQ as usize) * 4) as *mut u32, 1);
        write_volatile(PLIC_M_ENABLE as *mut u32, 1u32 << UART0_IRQ);
        write_volatile(PLIC_M_THRESHOLD as *mut u32, 0);

        // Arm first 1 ms CLINT timer tick before enabling MTIE + MEIE
        arm_next_tick();
        let mie_mask: usize = (1 << 7) | (1 << 11); // MTIE | MEIE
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
    let is_interrupt = (mcause >> 31) != 0;
    let code = mcause & 0x7FFF_FFFF;

    if is_interrupt {
        match code {
            // Standard RISC-V Machine Timer Interrupt (CLINT): clear MTIP before scheduling and re-arm after
            7 => {
                write_mtimecmp(u64::MAX);
                let next_sp = task::schedule_from_trap(current_sp, ReschedReason::TimerTick);
                arm_next_tick();
                next_sp
            }
            // Standard RISC-V Machine External Interrupt (PLIC)
            11 => {
                let irq = unsafe { read_volatile(PLIC_M_CLAIM as *const u32) };
                let woke = if irq == UART0_IRQ {
                    moly_core::uart::on_rx_irq()
                } else {
                    false
                };
                if irq != 0 {
                    unsafe { write_volatile(PLIC_M_CLAIM as *mut u32, irq) };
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
                println!("\n\x1b[1;31m=== MOLY OS QEMU-VIRT FATAL EXCEPTION ===\x1b[0m");
                println!("  mcause  : 0x{:08x} (code {})", mcause, code);
                println!("  mepc    : 0x{:08x}", tf.mepc);
                println!("  mtval   : 0x{:08x}", mtval);
                println!("  ra      : 0x{:08x}   sp : 0x{:08x}", tf.regs[1], tf.regs[2]);
                loop {
                    moly_arch_riscv32::wait_for_event();
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 4. Software PRNG, Power Control & Minimal HAL v1 Registration
// ---------------------------------------------------------------------------

static PRNG_STATE: AtomicU32 = AtomicU32::new(0x4D4F_4C59);

fn prng_u32() -> u32 {
    let saved = moly_arch_riscv32::irq_save_disable();
    let mut x = PRNG_STATE.load(Ordering::Relaxed) ^ (read_mtime() as u32);
    if x == 0 {
        x = 0x2468_ACE1;
    }
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    PRNG_STATE.store(x, Ordering::Relaxed);
    moly_arch_riscv32::irq_restore(saved);
    x
}

fn software_reset() -> ! {
    unsafe {
        // SiFive Test Finisher: 0x7777 = system reset
        write_volatile(SIFIVE_TEST_FINISHER as *mut u32, 0x7777);
    }
    loop {
        moly_arch_riscv32::wait_for_event();
    }
}

fn board_info() -> BoardInfo {
    BoardInfo {
        board_name: "QEMU RISC-V 32 virt (Generic RV32)",
        arch_name: "riscv32imc (M-Mode)",
        cpu_freq_mhz: 10,
        sram_total_kb: 1024,
        tick_hz: TICK_HZ,
        gpio_count: 0,
    }
}

fn heap_region() -> (usize, usize) {
    let start = unsafe { &_heap_start as *const u8 as usize };
    let end = unsafe { &_heap_end as *const u8 as usize };
    (start, end.saturating_sub(start))
}

static QEMU_VIRT_BOARD: BoardOps = BoardOps {
    abi_version: MOLY_HAL_ABI_V1,
    caps: BoardCaps::NONE,
    info: board_info,
    heap_region,
    irq_save_disable: moly_arch_riscv32::irq_save_disable,
    irq_restore: moly_arch_riscv32::irq_restore,
    wait_for_event: moly_arch_riscv32::wait_for_event,
    trigger_yield: moly_arch_riscv32::trigger_yield,
    init_task_stack: moly_arch_riscv32::init_task_stack,
    start_first_task: moly_arch_riscv32::start_first_task,
    now_us,
    hw_rand_u32: prng_u32,
    uart_write_byte,
    uart_read_byte,
    reboot: software_reset,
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
    ota: None,
};

#[no_mangle]
pub extern "C" fn qemu_virt_boot() -> ! {
    uart_init();
    intr_init();
    hal::register_board(&QEMU_VIRT_BOARD);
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
