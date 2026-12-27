//! RV64 vectored trap table & single-instruction preemptive context switch.

use core::arch::{asm, global_asm};

/// Full 64-bit M-mode register context saved on each task's own stack (288 bytes, 16B aligned).
#[repr(C)]
#[derive(Debug)]
pub struct TrapFrame {
    pub regs: [usize; 32], // x0..x31 (8 bytes each)
    pub mepc: usize,       // offset 32*8 = 256
    pub mstatus: usize,    // offset 33*8 = 264
    pub _pad: [usize; 2],  // pad to 36*8 = 288 bytes (16-byte ABI alignment)
}

pub const TRAP_FRAME_SIZE: usize = core::mem::size_of::<TrapFrame>();

// `MPP = 3` (M-Mode, bits 12:11) | `MPIE = 1` (bit 7) -> `mret` enters M-Mode with MIE=1
const INITIAL_MSTATUS: usize = (0b11 << 11) | (1 << 7);

extern "C" {
    fn __moly_rv64_vector_table();
    fn __moly_rv64_start_first_task(first_sp: usize) -> !;
    fn moly_task_exit_trampoline() -> !;
}

#[cfg(target_arch = "riscv64")]
global_asm!(
    r#"
    .section .iram.text, "ax"
    .balign 256
    .globl __moly_rv64_vector_table
__moly_rv64_vector_table:
    .option push
    .option norvc
    .rept 32
    j __moly_rv64_trap_vector
    .endr
    .option pop

    .balign 4
    .globl __moly_rv64_trap_vector
__moly_rv64_trap_vector:
    addi sp, sp, -288

    sd zero,  0*8(sp)
    sd x1,    1*8(sp)
    sd x3,    3*8(sp)
    sd x4,    4*8(sp)
    sd x5,    5*8(sp)
    sd x6,    6*8(sp)
    sd x7,    7*8(sp)
    sd x8,    8*8(sp)
    sd x9,    9*8(sp)
    sd x10,  10*8(sp)
    sd x11,  11*8(sp)
    sd x12,  12*8(sp)
    sd x13,  13*8(sp)
    sd x14,  14*8(sp)
    sd x15,  15*8(sp)
    sd x16,  16*8(sp)
    sd x17,  17*8(sp)
    sd x18,  18*8(sp)
    sd x19,  19*8(sp)
    sd x20,  20*8(sp)
    sd x21,  21*8(sp)
    sd x22,  22*8(sp)
    sd x23,  23*8(sp)
    sd x24,  24*8(sp)
    sd x25,  25*8(sp)
    sd x26,  26*8(sp)
    sd x27,  27*8(sp)
    sd x28,  28*8(sp)
    sd x29,  29*8(sp)
    sd x30,  30*8(sp)
    sd x31,  31*8(sp)

    # Save pre-trap sp into slot 2 for diagnostics
    addi t0, sp, 288
    sd t0,    2*8(sp)

    csrr t0, mepc
    sd t0,   32*8(sp)
    csrr t1, mstatus
    sd t1,   33*8(sp)

    # Invoke board trap dispatcher:
    # extern "C" fn __moly_board_trap_handler(current_sp: usize, mcause: usize, mtval: usize) -> usize
    mv a0, sp
    csrr a1, mcause
    csrr a2, mtval
    call __moly_board_trap_handler

    # Context switch: `a0` holds the TrapFrame sp of the next task to resume
    mv sp, a0

    .globl __moly_rv64_trap_restore
__moly_rv64_trap_restore:
    ld t0,   32*8(sp)
    csrw mepc, t0
    ld t1,   33*8(sp)
    csrw mstatus, t1

    ld x1,    1*8(sp)
    ld x3,    3*8(sp)
    ld x4,    4*8(sp)
    ld x5,    5*8(sp)
    ld x6,    6*8(sp)
    ld x7,    7*8(sp)
    ld x8,    8*8(sp)
    ld x9,    9*8(sp)
    ld x10,  10*8(sp)
    ld x11,  11*8(sp)
    ld x12,  12*8(sp)
    ld x13,  13*8(sp)
    ld x14,  14*8(sp)
    ld x15,  15*8(sp)
    ld x16,  16*8(sp)
    ld x17,  17*8(sp)
    ld x18,  18*8(sp)
    ld x19,  19*8(sp)
    ld x20,  20*8(sp)
    ld x21,  21*8(sp)
    ld x22,  22*8(sp)
    ld x23,  23*8(sp)
    ld x24,  24*8(sp)
    ld x25,  25*8(sp)
    ld x26,  26*8(sp)
    ld x27,  27*8(sp)
    ld x28,  28*8(sp)
    ld x29,  29*8(sp)
    ld x30,  30*8(sp)
    ld x31,  31*8(sp)

    addi sp, sp, 288
    mret

    .balign 4
    .globl __moly_rv64_start_first_task
__moly_rv64_start_first_task:
    mv sp, a0
    j __moly_rv64_trap_restore
"#
);

/// Install the 256-byte-aligned vectored `mtvec` table (`mode = 1`).
pub fn install_trap_vector() {
    #[cfg(target_arch = "riscv64")]
    {
        let base = __moly_rv64_vector_table as *const () as usize;
        debug_assert_eq!(base & 0xFF, 0, "mtvec base must be 256-byte aligned");
        unsafe {
            asm!("csrw mtvec, {}", in(reg) (base | 1), options(nomem, nostack));
        }
    }
}

/// Craft an initial 64-bit `TrapFrame` at the top of a newly allocated task stack.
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
        (*frame).regs[1] = moly_task_exit_trampoline as *const () as usize;
        (*frame).regs[2] = aligned_top;
        (*frame).regs[10] = arg;
    }
    frame_addr
}

/// Jump directly into the first task's `TrapFrame` via `mret` (enabling MIE).
pub fn start_first_task(first_sp: usize) -> ! {
    unsafe { __moly_rv64_start_first_task(first_sp) }
}
