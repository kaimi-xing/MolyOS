//! ESP32-C3 dual-channel console driver (`UART0` + native `USB-Serial/JTAG`, IRQ-driven RX).
//!
//! Mirrors output simultaneously to `UART0` (QEMU / Wokwi / external USB-UART boards)
//! and `USB_DEVICE` (single-cable USB-C boards such as Seeed Studio XIAO ESP32-C3),
//! while accepting IRQ-driven input seamlessly from either channel.

pub fn init() {
    unsafe {
        let sys = esp32c3::SYSTEM::steal();
        sys.perip_clk_en0()
            .modify(|_, w| w.uart_clk_en().set_bit().uart_mem_clk_en().set_bit());

        let uart0 = esp32c3::UART0::steal();
        // Fire RX interrupt on every single incoming byte (threshold = 1)
        uart0.conf1().modify(|_, w| {
            w.rxfifo_full_thrhd()
                .bits(1)
                .rx_tout_en()
                .clear_bit()
        });
        // Clear pending interrupts and enable RX FIFO full interrupt
        uart0.int_clr().write(|w| w.bits(0xFFFF_FFFF));
        uart0.int_ena().write(|w| w.rxfifo_full().set_bit());
    }
}

pub fn write_byte(byte: u8) {
    unsafe {
        let uart0 = esp32c3::UART0::steal();
        while uart0.status().read().txfifo_cnt().bits() >= 120 {
            core::hint::spin_loop();
        }
        uart0.fifo().write(|w| w.rxfifo_rd_byte().bits(byte));
    }
    crate::usb_serial::write_byte(byte);
}

pub fn read_byte() -> Option<u8> {
    unsafe {
        let uart0 = esp32c3::UART0::steal();
        if uart0.status().read().rxfifo_cnt().bits() > 0 {
            return Some(uart0.fifo().read().rxfifo_rd_byte().bits());
        }
    }
    crate::usb_serial::read_byte()
}

pub fn clear_rx_irq() {
    unsafe {
        let uart0 = esp32c3::UART0::steal();
        uart0.int_clr().write(|w| {
            w.rxfifo_full()
                .clear_bit_by_one()
                .rxfifo_tout()
                .clear_bit_by_one()
                .rxfifo_ovf()
                .clear_bit_by_one()
        });
    }
}
