/* Linker script for 64-bit SiFive Freedom U540 (HiFive Unleashed, DRAM @ 0x8000_0000) */
ENTRY(_start)

MEMORY {
    RAM (rwx) : ORIGIN = 0x80000000, LENGTH = 2M
}

SECTIONS {
    .text.entry : {
        KEEP(*(.text.entry .text.entry.*))
    } > RAM

    .iram.text : ALIGN(256) {
        KEEP(*(.iram.text .iram.text.*))
    } > RAM

    .text : ALIGN(4) {
        *(.text .text.*)
    } > RAM

    .rodata : ALIGN(8) {
        *(.rodata .rodata.* .srodata .srodata.*)
    } > RAM

    .data : ALIGN(8) {
        *(.data .data.* .sdata .sdata.*)
    } > RAM

    .bss (NOLOAD) : ALIGN(8) {
        _bss_start = .;
        *(.bss .bss.* .sbss .sbss.* COMMON)
        . = ALIGN(8);
        _bss_end = .;
    } > RAM

    .boot_stack (NOLOAD) : ALIGN(16) {
        . += 32K;
        . = ALIGN(16);
        _boot_stack_top = .;
    } > RAM

    .heap (NOLOAD) : ALIGN(16) {
        _heap_start = .;
        . += 512K;
        _heap_end = .;
    } > RAM

    /DISCARD/ : {
        *(.eh_frame .eh_frame.*)
        *(.comment)
    }
}
