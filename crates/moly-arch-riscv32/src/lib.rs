//! 32-bit RISC-V (RV32IMC) Machine-Mode architecture layer for Moly OS.
//!
//! Shared across all 32-bit RISC-V MCUs (ESP32-C3, ESP32-C6, ESP32-H2, ESP32-P4,
//! CH32V307, GD32VF103, QEMU virt-rv32).

#![no_std]

pub mod trap;

use core::arch::asm;
use core::sync::atomic::{compiler_fence, Ordering};

pub use trap::{init_task_stack, install_trap_vector, start_first_task, TrapFrame};

/// Disable M-mode global interrupts (`mstatus.MIE`, bit 3) and return prior `mstatus`.
#[inline(always)]
pub fn irq_save_disable() -> usize {
    let mstatus: usize;
    unsafe {
        asm!("csrrci {}, mstatus, 8", out(reg) mstatus, options(nostack));
    }
    compiler_fence(Ordering::SeqCst);
    mstatus
}

/// Restore M-mode interrupt enable bit from prior `mstatus`.
#[inline(always)]
pub fn irq_restore(saved: usize) {
    if (saved & 0x8) != 0 {
        compiler_fence(Ordering::SeqCst);
        unsafe {
            asm!("csrsi mstatus, 8", options(nostack));
        }
    }
}

/// Trigger a synchronous M-mode `ecall` trap to invoke the scheduler cleanly.
#[inline(always)]
pub fn trigger_yield() {
    unsafe {
        asm!("ecall", options(nomem, nostack));
    }
}

/// Low-power wait-for-interrupt instruction.
#[inline(always)]
pub fn wait_for_event() {
    unsafe {
        asm!("wfi", options(nomem, nostack));
    }
}
