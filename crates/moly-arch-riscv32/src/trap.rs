//! RV32IMC vectored trap table & single-instruction preemptive context switch.
//!
//! Placed in `.iram.text` so trap handling runs at full zero-wait-state RAM speed
//! on Flash-XIP microcontrollers like ESP32-C3.

use core::arch::{asm, global_asm};

/// Full M-mode register context saved on each task's own stack (144 bytes, 16B aligned).
#[repr(C)]
#[derive(Debug)]
pub struct TrapFrame {
    pub regs: [usize; 32], // x0..x31
    pub mepc: usize,       // offset 32*4 = 128
    pub mstatus: usize,    // offset 33*4 = 132
    pub _pad: [usize; 2],  // pad to 36*4 = 144 bytes (16-byte ABI alignment)
}

pub const TRAP_FRAME_SIZE: usize = core::mem::size_of::<TrapFrame>();

// `MPP = 3` (M-Mode, bits 12:11) | `MPIE = 1` (bit 7) -> `mret` enters M-Mode with MIE=1
const INITIAL_MSTATUS: usize = (0b11 << 11) | (1 << 7);

extern "C" {
    fn __moly_vector_table();
    fn __moly_start_first_task(first_sp: usize) -> !;
    fn moly_task_exit_trampoline() -> !;
}

global_asm!(
    r#"
    .section .iram.text, "ax"
    .balign 256
    .globl __moly_vector_table
__moly_vector_table:
    .option push
    .option norvc
    .rept 32
    j __moly_trap_vector
    .endr
    .option pop

    .balign 4
    .globl __moly_trap_vector
__moly_trap_vector:
    addi sp, sp, -144

    sw zero,  0*4(sp)
    sw x1,    1*4(sp)
    sw x3,    3*4(sp)
    sw x4,    4*4(sp)
    sw x5,    5*4(sp)
    sw x6,    6*4(sp)
    sw x7,    7*4(sp)
    sw x8,    8*4(sp)
    sw x9,    9*4(sp)
    sw x10,  10*4(sp)
    sw x11,  11*4(sp)
    sw x12,  12*4(sp)
    sw x13,  13*4(sp)
    sw x14,  14*4(sp)
    sw x15,  15*4(sp)
    sw x16,  16*4(sp)
    sw x17,  17*4(sp)
    sw x18,  18*4(sp)
    sw x19,  19*4(sp)
    sw x20,  20*4(sp)
    sw x21,  21*4(sp)
    sw x22,  22*4(sp)
    sw x23,  23*4(sp)
    sw x24,  24*4(sp)
    sw x25,  25*4(sp)
    sw x26,  26*4(sp)
    sw x27,  27*4(sp)
    sw x28,  28*4(sp)
    sw x29,  29*4(sp)
    sw x30,  30*4(sp)
    sw x31,  31*4(sp)

    # Save pre-trap sp into slot 2 for diagnostics
    addi t0, sp, 144
    sw t0,    2*4(sp)

    csrr t0, mepc
    sw t0,   32*4(sp)
    csrr t1, mstatus
    sw t1,   33*4(sp)

    # Invoke board trap dispatcher:
    # extern "C" fn __moly_board_trap_handler(current_sp: usize, mcause: usize, mtval: usize) -> usize
    mv a0, sp
    csrr a1, mcause
    csrr a2, mtval
    call __moly_board_trap_handler

    # Context switch: `a0` holds the TrapFrame sp of the next task to resume!
    mv sp, a0

    .globl __moly_trap_restore
__moly_trap_restore:
    lw t0,   32*4(sp)
    csrw mepc, t0
    lw t1,   33*4(sp)
    csrw mstatus, t1

    lw x1,    1*4(sp)
    lw x3,    3*4(sp)
    lw x4,    4*4(sp)
    lw x5,    5*4(sp)
    lw x6,    6*4(sp)
    lw x7,    7*4(sp)
    lw x8,    8*4(sp)
    lw x9,    9*4(sp)
    lw x10,  10*4(sp)
    lw x11,  11*4(sp)
    lw x12,  12*4(sp)
    lw x13,  13*4(sp)
    lw x14,  14*4(sp)
    lw x15,  15*4(sp)
    lw x16,  16*4(sp)
    lw x17,  17*4(sp)
    lw x18,  18*4(sp)
    lw x19,  19*4(sp)
    lw x20,  20*4(sp)
    lw x21,  21*4(sp)
    lw x22,  22*4(sp)
    lw x23,  23*4(sp)
    lw x24,  24*4(sp)
    lw x25,  25*4(sp)
    lw x26,  26*4(sp)
    lw x27,  27*4(sp)
    lw x28,  28*4(sp)
    lw x29,  29*4(sp)
    lw x30,  30*4(sp)
    lw x31,  31*4(sp)

    addi sp, sp, 144
    mret

    .balign 4
    .globl __moly_start_first_task
__moly_start_first_task:
    mv sp, a0
    j __moly_trap_restore
"#
);

/// Install the 256-byte-aligned vectored `mtvec` table (`mode = 1`).
pub fn install_trap_vector() {
    let base = __moly_vector_table as *const () as usize;
    debug_assert_eq!(base & 0xFF, 0, "mtvec base must be 256-byte aligned");
    unsafe {
        asm!("csrw mtvec, {}", in(reg) (base | 1), options(nomem, nostack));
    }
}

/// Craft an initial `TrapFrame` at the top of a newly allocated task stack.
pub fn init_task_stack(stack_top: usize, entry: usize, arg: usize) -> usize {
    let aligned_top = stack_top & !0xF;
    let frame_addr = aligned_top - TRAP_FRAME_SIZE;
    let frame = frame_addr as *mut TrapFrame;
    unsafe {
        frame.write(TrapFrame {
            regs: [0; 32],
            mepc: entry,
            mstatus: INITIAL_MSTATUS,
            _pad: [0; 2],
        });
        // x1 (ra): clean task exit trampoline if `entry(arg)` ever returns
        (*frame).regs[1] = moly_task_exit_trampoline as *const () as usize;
        // x2 (sp): stack top upon entry
        (*frame).regs[2] = aligned_top;
        // x10 (a0): first argument to `entry(arg)`
        (*frame).regs[10] = arg;
    }
    frame_addr
}

/// Jump directly into the first task's `TrapFrame` via `mret` (enabling MIE).
pub fn start_first_task(first_sp: usize) -> ! {
    unsafe { __moly_start_first_task(first_sp) }
}
