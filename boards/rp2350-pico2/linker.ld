/* Linker script for Raspberry Pi Pico 2 (RP2350 — 4 MiB XIP Flash @ 0x10000000, 512 KiB SRAM) */
ENTRY(Reset_Handler)

MEMORY {
    FLASH (rx)  : ORIGIN = 0x10000000, LENGTH = 4M
    RAM   (rwx) : ORIGIN = 0x20000000, LENGTH = 512K
}

SECTIONS {
    .vector_table ORIGIN(FLASH) : {
        LONG(_boot_stack_top);
        KEEP(*(.vector_table))
    } > FLASH

    /* RP2350 ROM requires PICOBIN IMAGE_DEF block within the first 4 KiB of Flash */
    .start_block : ALIGN(4) {
        KEEP(*(.start_block))
    } > FLASH

    .text : ALIGN(4) {
        *(.text .text.*)
    } > FLASH

    .rodata : ALIGN(4) {
        *(.rodata .rodata.*)
    } > FLASH

    . = ALIGN(4);
    _sidata = LOADADDR(.data);

    .data : ALIGN(4) {
        _sdata = .;
        *(.data .data.*)
        . = ALIGN(4);
        _edata = .;
    } > RAM AT > FLASH

    .bss (NOLOAD) : ALIGN(4) {
        _sbss = .;
        *(.bss .bss.* COMMON)
        . = ALIGN(4);
        _ebss = .;
    } > RAM

    .boot_stack (NOLOAD) : ALIGN(8) {
        . += 16K;
        . = ALIGN(8);
        _boot_stack_top = .;
    } > RAM

    .heap (NOLOAD) : ALIGN(16) {
        _heap_start = .;
        . += 256K;
        _heap_end = .;
    } > RAM

    /DISCARD/ : {
        *(.ARM.exidx .ARM.exidx.*)
        *(.eh_frame .eh_frame.*)
        *(.comment)
    }
}
