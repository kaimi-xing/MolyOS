OUTPUT_ARCH(riscv)
ENTRY(_start)

/*
 * ESP32-C3 Real Hardware Memory Map (400 KiB internal SRAM + 4 MiB SPI Flash):
 * - SRAM0 (0x4037C000..0x40380000, 16 KiB): Flash XIP Instruction Cache
 * - SRAM1 (384 KiB shared between IRAM 0x40380000.. and DRAM 0x3FC80000..):
 *     * IRAM : 0x40380000 .. 0x40394000 (80 KiB: _start, traps, Wi-Fi/PHY/BT IRAM ISRs)
 *     * DRAM : 0x3FC94000 .. 0x3FCDA000 (280 KiB: .data, .dram1, .bss, boot stack, auto-sized heap)
 *     * Top SRAM (0x3FCDA000..0x3FCDFFFF, 24 KiB): untouched for ESP32-C3 ROM & BTDM ROM data
 * - IROM (Flash XIP code)   : 0x42000020 ..
 * - DROM (Flash XIP rodata) : 0x3C000020 ..
 */
MEMORY
{
    IRAM (RWX) : ORIGIN = 0x40380000, LENGTH = 80K
    DRAM (RW)  : ORIGIN = 0x3FC94000, LENGTH = 280K
    IROM (RX)  : ORIGIN = 0x42000020, LENGTH = 4M - 0x20
    DROM (R)   : ORIGIN = 0x3C000020, LENGTH = 4M - 0x20
}

SECTIONS
{
    /* Boot entry, 256-byte aligned trap vector, and radio zero-wait-state IRAM ISRs */
    .iram.text : ALIGN(4) {
        _iram_start = .;
        KEEP(*(.iram.entry))
        *(.iram.text .iram.text.*)
        *(.iram1 .iram1.*)
        *(.wifi0iram .wifi0iram.*)
        *(.wifirxiram .wifirxiram.*)
        *(.wifislpiram .wifislpiram.*)
        *(.wifislprxiram .wifislprxiram.*)
        *(.wifiextrairam .wifiextrairam.*)
        *(.wifiorslpiram .wifiorslpiram.*)
        *(.coexiram .coexiram.*)
        . = ALIGN(4);
        _iram_end = .;
    } > IRAM

    /* ESP-IDF 256-byte App Descriptor (distinct .rodata_desc section for espflash) */
    .rodata_desc : ALIGN(4) {
        KEEP(*(.rodata_desc))
    } > DROM

    /* Read-only constants, string literals & Espressif radio log strings in Flash XIP (DROM) */
    .rodata : ALIGN(4) {
        _rodata_start = .;
        *(.rodata .rodata.*)
        *(.srodata .srodata.*)
        *(.rodata_wlog_error .rodata_wlog_error.*)
        *(.rodata_wlog_warning .rodata_wlog_warning.*)
        *(.rodata_wlog_info .rodata_wlog_info.*)
        *(.rodata_wlog_debug .rodata_wlog_debug.*)
        *(.rodata_wlog_verbose .rodata_wlog_verbose.*)
        . = ALIGN(4);
        _rodata_end = .;
    } > DROM

    /*
     * ESP32-C3 shares ONE 64 KiB-page MMU table between DROM (0x3C00_0000) and
     * IROM (0x4200_0000). Place .text starting at the next free 64 KiB MMU slot
     * (+0x20 header offset) so IROM never overwrites DROM's MMU mapping!
     */
    .text (ALIGN(0x42000000 + (_rodata_end - 0x3C000000), 0x10000) + 0x20) : {
        _text_start = .;
        *(.text .text.*)
        . = ALIGN(4);
        _text_end = .;
    } > IROM

    /* Initialized RAM data (loaded into DRAM by ESP32-C3 2nd-stage bootloader) */
    .data : ALIGN(4) {
        _data_start = .;
        *(.data .data.*)
        *(.sdata .sdata.*)
        *(.dram1 .dram1.*)
        . = ALIGN(4);
        _data_end = .;
    } > DRAM

    /* Zero-initialized RAM data (cleared by _start) */
    .bss (NOLOAD) : ALIGN(4) {
        _bss_start = .;
        *(.sbss .sbss.*)
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(8);
        _bss_end = .;
    } > DRAM

    /* Early boot stack (8 KiB) before scheduler enters first task */
    .boot_stack (NOLOAD) : ALIGN(16) {
        _boot_stack_bottom = .;
        . += 8K;
        . = ALIGN(16);
        _boot_stack_top = .;
    } > DRAM

    /* Dynamic kernel heap: claims all remaining DRAM up to 0x3FCDA000 (~220+ KiB) */
    .heap (NOLOAD) : ALIGN(16) {
        _heap_start = .;
        . = ORIGIN(DRAM) + LENGTH(DRAM);
        _heap_end = .;
    } > DRAM

    ASSERT(_heap_end - _heap_start >= 144K, "Insufficient DRAM left for Moly OS kernel + radio heap!")

    /DISCARD/ : {
        *(.eh_frame)
        *(.eh_frame_hdr)
    }
}
