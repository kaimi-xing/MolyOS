/* Linker script for Seeed Studio XIAO BLE nRF52840 (102010448)
 *
 * Compatible with stock Seeed / Adafruit nRF52 UF2 Bootloader + SoftDevice S140 v7.3.0:
 *   0x0000_0000 .. 0x0002_6FFF : MBR + SoftDevice S140 (untouched, never overwritten!)
 *   0x0002_7000 .. 0x000E_BFFF : Moly OS Application Flash (788 KiB)
 *   0x000F_4000 .. 0x000F_FFFF : Adafruit UF2 Bootloader & settings (untouched!)
 *   0x2000_0000 .. 0x2003_FFFF : 256 KiB SRAM (SoftDevice stays disabled, full SRAM free)
 */
ENTRY(Reset_Handler)

MEMORY {
    FLASH (rx)  : ORIGIN = 0x00027000, LENGTH = 788K
    RAM   (rwx) : ORIGIN = 0x20000008, LENGTH = 256K - 8
}

SECTIONS {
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
        . += 16K;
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
