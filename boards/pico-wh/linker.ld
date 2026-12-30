/* Linker script for Raspberry Pi Pico WH (RP2040 — 2 MiB XIP Flash @ 0x10000000, 264 KiB SRAM) */
ENTRY(Reset_Handler)

MEMORY {
    BOOT2 (rx)  : ORIGIN = 0x10000000, LENGTH = 256
    FLASH (rx)  : ORIGIN = 0x10000100, LENGTH = 2048K - 256
    RAM   (rwx) : ORIGIN = 0x20000000, LENGTH = 256K
}

SECTIONS {
    /* RP2040 BootROM loads 256-byte boot2 with MPEG-2 CRC32 at bytes [252..256] */
    .boot2 ORIGIN(BOOT2) : {
        KEEP(*(.boot2))
        . = ORIGIN(BOOT2) + 252;
        LONG(0);
    } > BOOT2 =0x00

    .vector_table ORIGIN(FLASH) : {
        LONG(_boot_stack_top);
        KEEP(*(.vector_table))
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
        . += 12K;
        . = ALIGN(8);
        _boot_stack_top = .;
    } > RAM

    .heap (NOLOAD) : ALIGN(16) {
        _heap_start = .;
        . += 192K;
        _heap_end = .;
    } > RAM

    /DISCARD/ : {
        *(.ARM.exidx .ARM.exidx.*)
        *(.eh_frame .eh_frame.*)
        *(.comment)
    }
}
