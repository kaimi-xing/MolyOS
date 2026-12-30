//! ARM Cortex-M0/M0+ (ARMv6-M Thumb-1) architecture layer for Moly OS.
//!
//! Shared across all ARMv6-M microcontrollers (Raspberry Pi RP2040, STM32G0/C0/F0,
//! Nordic nRF51, NXP LPC11xx, etc.).
//!
//! Design:
//! - Pure 16-bit Thumb-1 context switch (`PendSV_Handler`) saving/restoring `r4-r11`
//!   without Thumb-2 `stmdb`/`ldmia` high-register forms.
//! - Zero atomic RMW (`ldrex`/`strex` absent on ARMv6-M); uses `PRIMASK` critical
//!   sections for monotonic tick & reschedule flag updates.
//! - Boot & exception handlers run on `MSP`; all Moly OS tasks run in Thread Mode on `PSP`.

#![no_std]

use core::arch::{asm, global_asm};
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{compiler_fence, AtomicBool, AtomicU32, Ordering};

use moly_core::task::{self, ReschedReason};

// Standard ARMv6-M System Control Space (SCS) registers (32-bit word access only!)
const SYST_CSR: usize = 0xE000_E010;
const SYST_RVR: usize = 0xE000_E014;
const SYST_CVR: usize = 0xE000_E018;
const SCB_ICSR: usize = 0xE000_ED04;
const SCB_AIRCR: usize = 0xE000_ED0C;
const SCB_SHPR3: usize = 0xE000_ED20;

const ICSR_PENDSVSET: u32 = 1 << 28;
const ICSR_PENDSTSET: u32 = 1 << 26;

static SYS_TICKS_MS: AtomicU32 = AtomicU32::new(0);
static SYSTICK_RELOAD: AtomicU32 = AtomicU32::new(124_999);
static SYSTICK_TICKS_PER_US: AtomicU32 = AtomicU32::new(125);

static PENDING_TIMER: AtomicBool = AtomicBool::new(false);
static PENDING_UART: AtomicBool = AtomicBool::new(false);
static PENDING_YIELD: AtomicBool = AtomicBool::new(false);

extern "C" {
    fn moly_task_exit_trampoline() -> !;
    fn __moly_arm0_start_first_task(first_sp: usize, msp_top: usize) -> !;
}

/// Full task context saved on each task's own `PSP` stack (64 bytes, 8-byte aligned).
#[repr(C)]
pub struct ContextFrame {
    // Software-saved callee registers (low r4-r7 first, then high r8-r11)
    pub r4: u32,
    pub r5: u32,
    pub r6: u32,
    pub r7: u32,
    pub r8: u32,
    pub r9: u32,
    pub r10: u32,
    pub r11: u32,
    // Hardware-stacked exception frame (popped automatically on `bx 0xFFFFFFFD`)
    pub r0: u32,
    pub r1: u32,
    pub r2: u32,
    pub r3: u32,
    pub r12: u32,
    pub lr: u32,
    pub pc: u32,
    pub xpsr: u32,
}

const CONTEXT_FRAME_SIZE: usize = size_of::<ContextFrame>();

#[cfg(target_arch = "arm")]
global_asm!(
    r#"
    .syntax unified
    .thumb

    .section .text.PendSV_Handler, "ax"
    .globl PendSV_Handler
    .type PendSV_Handler, %function
    .thumb_func
PendSV_Handler:
    cpsid i
    mrs r0, psp
    subs r0, r0, #32
    stmia r0!, {{r4-r7}}
    mov r4, r8
    mov r5, r9
    mov r6, r10
    mov r7, r11
    stmia r0!, {{r4-r7}}
    subs r0, r0, #32
    push {{r3, lr}}
    bl __moly_arm0_pendsv_schedule
    pop {{r3, r4}}
    mov lr, r4
    adds r0, r0, #16
    ldmia r0!, {{r4-r7}}
    mov r8, r4
    mov r9, r5
    mov r10, r6
    mov r11, r7
    subs r0, r0, #32
    ldmia r0!, {{r4-r7}}
    adds r0, r0, #16
    msr psp, r0
    cpsie i
    bx lr

    .section .text.__moly_arm0_start_first_task, "ax"
    .globl __moly_arm0_start_first_task
    .type __moly_arm0_start_first_task, %function
    .thumb_func
__moly_arm0_start_first_task:
    cpsid i
    msr msp, r1
    adds r0, r0, #16
    ldmia r0!, {{r4-r7}}
    mov r8, r4
    mov r9, r5
    mov r10, r6
    mov r11, r7
    subs r0, r0, #32
    ldmia r0!, {{r4-r7}}
    adds r0, r0, #16
    ldr r1, [r0, #0]
    ldr r2, [r0, #20]
    ldr r3, [r0, #24]
    adds r0, r0, #32
    msr psp, r0
    movs r0, #2
    msr control, r0
    isb
    mov r0, r1
    mov lr, r2
    movs r1, #1
    orrs r3, r3, r1
    cpsie i
    bx r3
"#
);

/// Invoked from `PendSV_Handler` with interrupts masked (`PRIMASK = 1`).
#[no_mangle]
pub extern "C" fn __moly_arm0_pendsv_schedule(current_psp: usize) -> usize {
    // Interrupts are masked (PRIMASK = 1), so plain load+store is atomic on single core.
    let reason = if PENDING_TIMER.load(Ordering::Relaxed) {
        PENDING_TIMER.store(false, Ordering::Relaxed);
        PENDING_YIELD.store(false, Ordering::Relaxed);
        PENDING_UART.store(false, Ordering::Relaxed);
        ReschedReason::TimerTick
    } else if PENDING_YIELD.load(Ordering::Relaxed) {
        PENDING_YIELD.store(false, Ordering::Relaxed);
        PENDING_UART.store(false, Ordering::Relaxed);
        ReschedReason::ExplicitYield
    } else if PENDING_UART.load(Ordering::Relaxed) {
        PENDING_UART.store(false, Ordering::Relaxed);
        ReschedReason::UartRx
    } else {
        ReschedReason::ExplicitYield
    };
    task::schedule_from_trap(current_psp, reason)
}

#[inline(always)]
fn pend_pendsv() {
    unsafe {
        write_volatile(SCB_ICSR as *mut u32, ICSR_PENDSVSET);
        #[cfg(target_arch = "arm")]
        asm!("dsb", "isb", options(nomem, nostack));
    }
}

/// Disable maskable interrupts (`PRIMASK = 1`) and return prior `PRIMASK`.
#[inline(always)]
pub fn irq_save_disable() -> usize {
    #[cfg(target_arch = "arm")]
    {
        let primask: usize;
        unsafe {
            asm!(
                "mrs {}, PRIMASK",
                "cpsid i",
                out(reg) primask,
                options(nostack)
            );
        }
        compiler_fence(Ordering::SeqCst);
        primask
    }
    #[cfg(not(target_arch = "arm"))]
    {
        0
    }
}

/// Restore `PRIMASK` interrupt enable state from prior `irq_save_disable()`.
#[inline(always)]
pub fn irq_restore(saved: usize) {
    #[cfg(target_arch = "arm")]
    if (saved & 1) == 0 {
        compiler_fence(Ordering::SeqCst);
        unsafe {
            asm!("cpsie i", options(nostack));
        }
    }
    #[cfg(not(target_arch = "arm"))]
    let _ = saved;
}

/// Low-power wait-for-interrupt instruction.
#[inline(always)]
pub fn wait_for_event() {
    #[cfg(target_arch = "arm")]
    unsafe {
        asm!("wfi", options(nomem, nostack));
    }
}

/// Request an immediate cooperative or blocking context switch via `PendSV`.
#[inline(always)]
pub fn trigger_yield() {
    let saved = irq_save_disable();
    PENDING_YIELD.store(true, Ordering::Relaxed);
    pend_pendsv();
    irq_restore(saved);
}

/// Called by board UART RX ISR when a waiting task was woken up.
#[inline(always)]
pub fn request_uart_rx_resched() {
    let saved = irq_save_disable();
    PENDING_UART.store(true, Ordering::Relaxed);
    pend_pendsv();
    irq_restore(saved);
}

/// Standard `SysTick_Handler` entry: increments monotonic ms clock and pends `PendSV`.
#[no_mangle]
pub extern "C" fn SysTick_Handler() {
    let saved = irq_save_disable();
    let next = SYS_TICKS_MS.load(Ordering::Relaxed).wrapping_add(1);
    SYS_TICKS_MS.store(next, Ordering::Relaxed);
    PENDING_TIMER.store(true, Ordering::Relaxed);
    pend_pendsv();
    irq_restore(saved);
}

/// Configure `PendSV` (lowest priority `0xC0`) and `SysTick` (`0x80`) and start 1000 Hz `SysTick`.
pub fn init_systick_1khz(sysclk_hz: u32) {
    let reload = (sysclk_hz / 1000).saturating_sub(1);
    let ticks_per_us = (sysclk_hz / 1_000_000).max(1);
    SYSTICK_RELOAD.store(reload, Ordering::Relaxed);
    SYSTICK_TICKS_PER_US.store(ticks_per_us, Ordering::Relaxed);

    unsafe {
        // ARMv6-M implements top 2 priority bits (0x00, 0x40, 0x80, 0xC0).
        // SHPR3 (word access only): SysTick [31:24] = 0x80, PendSV [23:16] = 0xC0 (lowest).
        let shpr3 = read_volatile(SCB_SHPR3 as *const u32);
        let updated = (shpr3 & 0x0000_FFFF) | (0x80 << 24) | (0xC0 << 16);
        write_volatile(SCB_SHPR3 as *mut u32, updated);

        write_volatile(SYST_CSR as *mut u32, 0);
        write_volatile(SYST_RVR as *mut u32, reload & 0x00FF_FFFF);
        write_volatile(SYST_CVR as *mut u32, 0);
        write_volatile(SYST_CSR as *mut u32, 0b111);
    }
}

/// Fallback monotonic microsecond clock derived from 1000 Hz `SysTick` + `SYST_CVR`.
pub fn systick_now_us() -> u64 {
    let reload = SYSTICK_RELOAD.load(Ordering::Relaxed);
    let tpu = SYSTICK_TICKS_PER_US.load(Ordering::Relaxed) as u64;

    let saved = irq_save_disable();
    let mut ms = SYS_TICKS_MS.load(Ordering::Relaxed) as u64;
    let cvr = unsafe { read_volatile(SYST_CVR as *const u32) } & 0x00FF_FFFF;
    let icsr = unsafe { read_volatile(SCB_ICSR as *const u32) };
    if (icsr & ICSR_PENDSTSET) != 0 && cvr > (reload / 2) {
        ms = ms.saturating_add(1);
    }
    irq_restore(saved);

    let elapsed_ticks = reload.saturating_sub(cvr) as u64;
    ms.saturating_mul(1_000).saturating_add(elapsed_ticks / tpu)
}

/// Craft an initial ARMv6-M `ContextFrame` at the top of a newly allocated task stack.
pub fn init_task_stack(stack_top: usize, entry: usize, arg: usize) -> usize {
    let aligned_top = stack_top & !0x7;
    let frame_addr = aligned_top - CONTEXT_FRAME_SIZE;
    let frame = frame_addr as *mut ContextFrame;
    unsafe {
        frame.write(ContextFrame {
            r4: 0,
            r5: 0,
            r6: 0,
            r7: 0,
            r8: 0,
            r9: 0,
            r10: 0,
            r11: 0,
            r0: arg as u32,
            r1: 0,
            r2: 0,
            r3: 0,
            r12: 0,
            lr: (moly_task_exit_trampoline as *const () as u32) | 1,
            pc: (entry as u32) & !1,
            xpsr: 0x0100_0000, // Thumb bit T = 1 (required on ARMv6-M)
        });
    }
    frame_addr
}

/// Launch the first task on `PSP` while resetting `MSP` to `msp_top`. Never returns.
pub fn start_first_task_with_msp(first_sp: usize, msp_top: usize) -> ! {
    unsafe { __moly_arm0_start_first_task(first_sp, msp_top) }
}

/// Trigger a standard ARMv6-M system reset via `SCB->AIRCR.SYSRESETREQ`.
pub fn aircr_system_reset() -> ! {
    unsafe {
        write_volatile(SCB_AIRCR as *mut u32, (0x05FA << 16) | (1 << 2));
    }
    loop {
        wait_for_event();
    }
}
