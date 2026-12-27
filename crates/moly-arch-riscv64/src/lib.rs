//! 64-bit RISC-V (RV64) Machine-Mode architecture layer for Moly OS.
//!
//! Shared across all 64-bit RISC-V SoCs & MCUs (SiFive FU540/FU740, Kendryte K210,
//! Allwinner D1 / Nezha, StarFive JH7110, Sophgo SG2000/CV1800B, QEMU virt-rv64).

#![no_std]

pub mod trap;

use core::arch::asm;
use core::sync::atomic::{compiler_fence, Ordering};

pub use trap::{init_task_stack, install_trap_vector, start_first_task, TrapFrame};

/// Disable M-mode global interrupts (`mstatus.MIE`, bit 3) and return prior `mstatus`.
#[inline(always)]
pub fn irq_save_disable() -> usize {
    #[cfg(target_arch = "riscv64")]
    {
        let mstatus: usize;
        unsafe {
            asm!("csrrci {}, mstatus, 8", out(reg) mstatus, options(nostack));
        }
        compiler_fence(Ordering::SeqCst);
        mstatus
    }
    #[cfg(not(target_arch = "riscv64"))]
    {
        0
    }
}

/// Restore M-mode interrupt enable bit from prior `mstatus`.
#[inline(always)]
pub fn irq_restore(saved: usize) {
    #[cfg(target_arch = "riscv64")]
    if (saved & 0x8) != 0 {
        compiler_fence(Ordering::SeqCst);
        unsafe {
            asm!("csrsi mstatus, 8", options(nostack));
        }
    }
    #[cfg(not(target_arch = "riscv64"))]
    let _ = saved;
}

/// Trigger a synchronous M-mode `ecall` trap to invoke the scheduler cleanly.
#[inline(always)]
pub fn trigger_yield() {
    #[cfg(target_arch = "riscv64")]
    unsafe {
        asm!("ecall", options(nomem, nostack));
    }
}

/// Low-power wait-for-interrupt instruction.
#[inline(always)]
pub fn wait_for_event() {
    #[cfg(target_arch = "riscv64")]
    unsafe {
        asm!("wfi", options(nomem, nostack));
    }
}
