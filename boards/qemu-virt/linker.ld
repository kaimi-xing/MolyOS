/* Linker script for generic RISC-V 32 QEMU `virt` machine (`-bios none -kernel ...`) */
ENTRY(_start)

MEMORY {
    RAM (rwx) : ORIGIN = 0x80000000, LENGTH = 1M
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

    .rodata : ALIGN(4) {
        *(.rodata .rodata.* .srodata .srodata.*)
    } > RAM

    .data : ALIGN(4) {
        *(.data .data.* .sdata .sdata.*)
    } > RAM

    .bss (NOLOAD) : ALIGN(4) {
        _bss_start = .;
        *(.bss .bss.* .sbss .sbss.* COMMON)
        . = ALIGN(4);
        _bss_end = .;
    } > RAM

    .boot_stack (NOLOAD) : ALIGN(16) {
        . += 16K;
        _boot_stack_top = .;
    } > RAM

    .heap (NOLOAD) : ALIGN(16) {
        _heap_start = .;
        . += 256K;
        _heap_end = .;
    } > RAM

    /DISCARD/ : {
        *(.eh_frame .eh_frame.*)
        *(.comment)
    }
}
