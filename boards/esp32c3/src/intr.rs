//! ESP32-C3 Interrupt Matrix (`INTERRUPT_CORE0`) routing & trap dispatcher.

use core::sync::atomic::{AtomicBool, Ordering};
use esp32c3::Interrupt;
use moly_arch_riscv32::TrapFrame;
use moly_core::println;
use moly_core::task::{self, ReschedReason};

use crate::{gpio, radio, timer, uart, uart1, usb_serial};

const CPU_IRQ_TIMER: usize = 1;
const CPU_IRQ_UART0: usize = 2;
const CPU_IRQ_UART1: usize = 3;
const CPU_IRQ_USB: usize = 4;
const CPU_IRQ_GPIO: usize = 5;
pub const CPU_IRQ_WIFI_MAC: usize = 6;
pub const CPU_IRQ_WIFI_PWR: usize = 7;
pub const CPU_IRQ_BT_MAC: usize = 8;
pub const CPU_IRQ_BT_BB: usize = 9;
pub const CPU_IRQ_BLE: usize = 10;

static IN_ISR: AtomicBool = AtomicBool::new(false);
static ISR_YIELD_PENDING: AtomicBool = AtomicBool::new(false);

#[inline(always)]
pub fn is_in_isr() -> bool {
    IN_ISR.load(Ordering::Relaxed)
}

#[inline(always)]
pub fn request_yield_from_isr() {
    ISR_YIELD_PENDING.store(true, Ordering::Relaxed);
}

pub fn init() {
    // 1. Install 256-byte-aligned vectored `mtvec` table in IRAM
    moly_arch_riscv32::install_trap_vector();

    unsafe {
        let ic = esp32c3::INTERRUPT_CORE0::steal();

        // 2. Map peripheral interrupt sources -> CPU interrupt lines 1..10
        ic.core_0_intr_map(Interrupt::SYSTIMER_TARGET0 as usize)
            .write(|w| w.map().bits(CPU_IRQ_TIMER as u8));
        ic.core_0_intr_map(Interrupt::UART0 as usize)
            .write(|w| w.map().bits(CPU_IRQ_UART0 as u8));
        ic.core_0_intr_map(Interrupt::UART1 as usize)
            .write(|w| w.map().bits(CPU_IRQ_UART1 as u8));
        ic.core_0_intr_map(Interrupt::USB_DEVICE as usize)
            .write(|w| w.map().bits(CPU_IRQ_USB as u8));
        ic.core_0_intr_map(Interrupt::GPIO as usize)
            .write(|w| w.map().bits(CPU_IRQ_GPIO as u8));

        // Radio peripheral interrupts (mapped now, enabled on-demand by Wi-Fi / BLE drivers)
        ic.core_0_intr_map(Interrupt::WIFI_MAC as usize)
            .write(|w| w.map().bits(CPU_IRQ_WIFI_MAC as u8));
        ic.core_0_intr_map(Interrupt::WIFI_PWR as usize)
            .write(|w| w.map().bits(CPU_IRQ_WIFI_PWR as u8));
        ic.core_0_intr_map(Interrupt::RWBT as usize)
            .write(|w| w.map().bits(CPU_IRQ_BT_MAC as u8));
        ic.core_0_intr_map(Interrupt::BT_BB as usize)
            .write(|w| w.map().bits(CPU_IRQ_BT_BB as u8));
        ic.core_0_intr_map(Interrupt::RWBLE as usize)
            .write(|w| w.map().bits(CPU_IRQ_BLE as u8));

        // 3. Configure all lines as level-triggered (bit = 0)
        let all_lines = (1u32 << CPU_IRQ_TIMER)
            | (1u32 << CPU_IRQ_UART0)
            | (1u32 << CPU_IRQ_UART1)
            | (1u32 << CPU_IRQ_USB)
            | (1u32 << CPU_IRQ_GPIO)
            | (1u32 << CPU_IRQ_WIFI_MAC)
            | (1u32 << CPU_IRQ_WIFI_PWR)
            | (1u32 << CPU_IRQ_BT_MAC)
            | (1u32 << CPU_IRQ_BT_BB)
            | (1u32 << CPU_IRQ_BLE);
        ic.cpu_int_type().modify(|r, w| w.bits(r.bits() & !all_lines));

        // 4. Assign priorities (1..15) strictly above threshold = 1
        ic.cpu_int_pri(CPU_IRQ_TIMER).write(|w| w.map().bits(3));
        ic.cpu_int_pri(CPU_IRQ_UART0).write(|w| w.map().bits(4));
        ic.cpu_int_pri(CPU_IRQ_UART1).write(|w| w.map().bits(4));
        ic.cpu_int_pri(CPU_IRQ_USB).write(|w| w.map().bits(4));
        ic.cpu_int_pri(CPU_IRQ_GPIO).write(|w| w.map().bits(4));
        ic.cpu_int_pri(CPU_IRQ_WIFI_MAC).write(|w| w.map().bits(2));
        ic.cpu_int_pri(CPU_IRQ_WIFI_PWR).write(|w| w.map().bits(2));
        ic.cpu_int_pri(CPU_IRQ_BT_MAC).write(|w| w.map().bits(2));
        ic.cpu_int_pri(CPU_IRQ_BT_BB).write(|w| w.map().bits(2));
        ic.cpu_int_pri(CPU_IRQ_BLE).write(|w| w.map().bits(2));
        ic.cpu_int_thresh().write(|w| w.cpu_int_thresh().bits(1));

        // 5. Enable base CPU interrupt lines 1..5 at boot (radio lines enabled lazily)
        let base_mask = (1u32 << CPU_IRQ_TIMER)
            | (1u32 << CPU_IRQ_UART0)
            | (1u32 << CPU_IRQ_UART1)
            | (1u32 << CPU_IRQ_USB)
            | (1u32 << CPU_IRQ_GPIO);
        ic.cpu_int_enable().write(|w| w.bits(base_mask));
    }
}

/// Enable a CPU interrupt line (`1..31`) in `INTERRUPT_CORE0`.
pub fn enable_cpu_irq(line: usize) {
    let saved = moly_arch_riscv32::irq_save_disable();
    unsafe {
        let ic = esp32c3::INTERRUPT_CORE0::steal();
        ic.cpu_int_enable().modify(|r, w| w.bits(r.bits() | (1u32 << line)));
    }
    moly_arch_riscv32::irq_restore(saved);
}

/// Disable a CPU interrupt line (`1..31`) in `INTERRUPT_CORE0`.
pub fn disable_cpu_irq(line: usize) {
    let saved = moly_arch_riscv32::irq_save_disable();
    unsafe {
        let ic = esp32c3::INTERRUPT_CORE0::steal();
        ic.cpu_int_enable().modify(|r, w| w.bits(r.bits() & !(1u32 << line)));
    }
    moly_arch_riscv32::irq_restore(saved);
}

/// Board-level trap dispatcher invoked from `moly-arch-riscv32` assembly (`__moly_trap_vector`).
///
/// Returns the `saved_sp` of the task to resume after `mret`.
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
        IN_ISR.store(true, Ordering::Relaxed);
        ISR_YIELD_PENDING.store(false, Ordering::Relaxed);

        let next_sp = match code {
            CPU_IRQ_TIMER => {
                timer::clear_tick_irq();
                task::schedule_from_trap(current_sp, ReschedReason::TimerTick)
            }
            CPU_IRQ_UART0 => {
                uart::clear_rx_irq();
                if moly_core::uart::on_rx_irq() {
                    task::schedule_from_trap(current_sp, ReschedReason::UartRx)
                } else {
                    current_sp
                }
            }
            CPU_IRQ_UART1 => {
                uart1::clear_rx_irq();
                moly_core::uart1::on_rx_irq();
                current_sp
            }
            CPU_IRQ_USB => {
                usb_serial::clear_rx_irq();
                if moly_core::uart::on_rx_irq() {
                    task::schedule_from_trap(current_sp, ReschedReason::UartRx)
                } else {
                    current_sp
                }
            }
            CPU_IRQ_GPIO => {
                let mask = gpio::on_gpio_irq();
                if moly_core::gpio::on_irq_mask(mask) {
                    task::schedule_from_trap(current_sp, ReschedReason::ExplicitYield)
                } else {
                    current_sp
                }
            }
            CPU_IRQ_WIFI_MAC | CPU_IRQ_WIFI_PWR => {
                radio::on_wifi_isr();
                if ISR_YIELD_PENDING.load(Ordering::Relaxed) {
                    ISR_YIELD_PENDING.store(false, Ordering::Relaxed);
                    task::schedule_from_trap(current_sp, ReschedReason::ExplicitYield)
                } else {
                    current_sp
                }
            }
            CPU_IRQ_BT_MAC | CPU_IRQ_BT_BB => {
                radio::on_bt_isr(5);
                if ISR_YIELD_PENDING.load(Ordering::Relaxed) {
                    ISR_YIELD_PENDING.store(false, Ordering::Relaxed);
                    task::schedule_from_trap(current_sp, ReschedReason::ExplicitYield)
                } else {
                    current_sp
                }
            }
            CPU_IRQ_BLE => {
                radio::on_bt_isr(8);
                if ISR_YIELD_PENDING.load(Ordering::Relaxed) {
                    ISR_YIELD_PENDING.store(false, Ordering::Relaxed);
                    task::schedule_from_trap(current_sp, ReschedReason::ExplicitYield)
                } else {
                    current_sp
                }
            }
            _ => current_sp,
        };

        IN_ISR.store(false, Ordering::Relaxed);
        next_sp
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
                println!("\n\x1b[1;31m=== MOLY OS ESP32-C3 FATAL EXCEPTION ===\x1b[0m");
                println!("  mcause  : 0x{:08x} (code {})", mcause, code);
                println!("  mepc    : 0x{:08x}", tf.mepc);
                println!("  mtval   : 0x{:08x}", mtval);
                println!("  mstatus : 0x{:08x}", tf.mstatus);
                println!("  ra      : 0x{:08x}   sp : 0x{:08x}", tf.regs[1], tf.regs[2]);
                loop {
                    moly_arch_riscv32::wait_for_event();
                }
            }
        }
    }
}
