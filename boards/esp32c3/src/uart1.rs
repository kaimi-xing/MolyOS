//! ESP32-C3 real hardware UART1 driver (`esp32c3::UART1`, `0x6001_0000`).
//!
//! Supports genuine peripheral-level clock enable & reset gating (`on`/`off`),
//! dynamic baud rate programming (40 MHz XTAL clock), arbitrary safe TX/RX GPIO
//! Matrix routing (default TX=GPIO6, RX=GPIO7), and hardware internal loopback.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

use moly_core::hal::{GpioMode, UartExtStatus};

use crate::gpio;

/// Default safe auxiliary UART1 pins on ESP32-C3 (away from Flash 12..17 & UART0 20..21).
pub const DEFAULT_TX_PIN: u8 = 6;
pub const DEFAULT_RX_PIN: u8 = 7;

/// ESP32-C3 GPIO Matrix signal indices for UART1 (`soc/gpio_sig_map.h`).
const U1TXD_OUT_IDX: u8 = 9;
const U1RXD_IN_IDX: u8 = 9;
const UART_XTAL_HZ: u64 = 40_000_000;

static ENABLED: AtomicBool = AtomicBool::new(false);
static LOOPBACK: AtomicBool = AtomicBool::new(false);
static BAUD: AtomicU32 = AtomicU32::new(115_200);
static TX_PIN: AtomicU8 = AtomicU8::new(DEFAULT_TX_PIN);
static RX_PIN: AtomicU8 = AtomicU8::new(DEFAULT_RX_PIN);

fn validate_uart_pin(pin: u8) -> Result<(), &'static str> {
    if pin >= gpio::GPIO_COUNT {
        return Err("UART1 pin out of range (valid: 0..21)");
    }
    if (12..=17).contains(&pin) {
        return Err("GPIO12..17 are reserved for internal SPI Flash");
    }
    if pin == 18 || pin == 19 {
        return Err("GPIO18/19 are reserved for native USB-Serial/JTAG console");
    }
    if pin == 20 || pin == 21 {
        return Err("GPIO20/21 are reserved for UART0 console");
    }
    Ok(())
}

pub fn on(baud: u32, tx_opt: Option<u8>, rx_opt: Option<u8>) -> Result<UartExtStatus, &'static str> {
    if !(300..=5_000_000).contains(&baud) {
        return Err("baud rate out of range (300..5000000)");
    }
    let tx = tx_opt.unwrap_or(DEFAULT_TX_PIN);
    let rx = rx_opt.unwrap_or(DEFAULT_RX_PIN);
    validate_uart_pin(tx)?;
    validate_uart_pin(rx)?;
    if tx == rx {
        return Err("UART1 TX and RX pins must be different");
    }

    let saved = moly_arch_riscv32::irq_save_disable();
    unsafe {
        let sys = esp32c3::SYSTEM::steal();
        let io_mux = esp32c3::IO_MUX::steal();
        let gpio_reg = esp32c3::GPIO::steal();
        let u1 = esp32c3::UART1::steal();

        // 1. Power/clock on UART1 peripheral and pulse hardware reset cleanly
        sys.perip_clk_en0()
            .modify(|_, w| w.uart1_clk_en().set_bit().uart_mem_clk_en().set_bit());
        sys.perip_rst_en0().modify(|_, w| w.uart1_rst().set_bit());
        sys.perip_rst_en0().modify(|_, w| w.uart1_rst().clear_bit());

        // 2. Route TX and RX pins via IO_MUX + GPIO Matrix (signal ID 9)
        io_mux.gpio(tx as usize).modify(|_, w| {
            w.mcu_sel().bits(1).fun_ie().set_bit().fun_drv().bits(2)
        });
        gpio_reg
            .func_out_sel_cfg(tx as usize)
            .write(|w| w.out_sel().bits(U1TXD_OUT_IDX).oen_sel().clear_bit());
        gpio_reg.enable_w1ts().write(|w| w.bits(1u32 << tx));

        io_mux.gpio(rx as usize).modify(|_, w| {
            w.mcu_sel()
                .bits(1)
                .fun_ie()
                .set_bit()
                .fun_wpu()
                .set_bit()
                .fun_wpd()
                .clear_bit()
        });
        gpio_reg.enable_w1tc().write(|w| w.bits(1u32 << rx));
        gpio_reg
            .func_in_sel_cfg(U1RXD_IN_IDX as usize)
            .write(|w| w.sel().set_bit().in_sel().bits(rx));

        // 3. Select 40 MHz XTAL clock & compute integer + 4-bit fractional baud divider
        u1.clk_conf().modify(|_, w| {
            w.sclk_sel()
                .bits(3) // XTAL 40 MHz
                .sclk_div_num()
                .bits(0)
                .sclk_div_a()
                .bits(0)
                .sclk_div_b()
                .bits(0)
                .sclk_en()
                .set_bit()
                .tx_sclk_en()
                .set_bit()
                .rx_sclk_en()
                .set_bit()
        });

        let div_x16 = (UART_XTAL_HZ * 16) / (baud as u64);
        let clkdiv = ((div_x16 / 16) as u16).min(0x0FFF);
        let frag = (div_x16 % 16) as u8;
        u1.clkdiv()
            .write(|w| w.clkdiv().bits(clkdiv).frag().bits(frag));

        // 4. Configure 8N1 frame format and reset RX/TX FIFOs
        let lb = LOOPBACK.load(Ordering::Relaxed);
        u1.conf0().modify(|_, w| {
            w.bit_num()
                .bits(3) // 8 data bits
                .stop_bit_num()
                .bits(1) // 1 stop bit
                .parity_en()
                .clear_bit()
                .loopback()
                .bit(lb)
                .rxfifo_rst()
                .set_bit()
                .txfifo_rst()
                .set_bit()
        });
        u1.conf0()
            .modify(|_, w| w.rxfifo_rst().clear_bit().txfifo_rst().clear_bit());

        // 5. Enable RX FIFO interrupt on every single incoming byte
        u1.conf1().modify(|_, w| {
            w.rxfifo_full_thrhd()
                .bits(1)
                .rx_tout_en()
                .clear_bit()
        });
        u1.int_clr().write(|w| w.bits(0xFFFF_FFFF));
        u1.int_ena().write(|w| w.rxfifo_full().set_bit());

        ENABLED.store(true, Ordering::Release);
        BAUD.store(baud, Ordering::Relaxed);
        TX_PIN.store(tx, Ordering::Relaxed);
        RX_PIN.store(rx, Ordering::Relaxed);
    }
    moly_arch_riscv32::irq_restore(saved);

    Ok(status())
}

pub fn off() {
    let saved = moly_arch_riscv32::irq_save_disable();
    let was_enabled = ENABLED.load(Ordering::Acquire);
    let tx = TX_PIN.load(Ordering::Relaxed);
    let rx = RX_PIN.load(Ordering::Relaxed);
    ENABLED.store(false, Ordering::Release);

    unsafe {
        let u1 = esp32c3::UART1::steal();
        u1.int_ena().write(|w| w.bits(0));
        u1.int_clr().write(|w| w.bits(0xFFFF_FFFF));

        // Assert peripheral reset and gate UART1 clock (genuine module power-down)
        let sys = esp32c3::SYSTEM::steal();
        sys.perip_rst_en0().modify(|_, w| w.uart1_rst().set_bit());
        sys.perip_clk_en0().modify(|_, w| w.uart1_clk_en().clear_bit());
    }
    moly_arch_riscv32::irq_restore(saved);

    if was_enabled {
        let _ = gpio::set_mode(tx, GpioMode::Input);
        let _ = gpio::set_mode(rx, GpioMode::Input);
    }
}

pub fn set_loopback(enable: bool) -> Result<(), &'static str> {
    LOOPBACK.store(enable, Ordering::Relaxed);
    if ENABLED.load(Ordering::Acquire) {
        unsafe {
            let u1 = esp32c3::UART1::steal();
            u1.conf0().modify(|_, w| w.loopback().bit(enable));
        }
    }
    Ok(())
}

pub fn write_byte(byte: u8) -> Result<(), &'static str> {
    if !ENABLED.load(Ordering::Acquire) {
        return Err("uart1 is off (call uart1::on(baud) first)");
    }
    unsafe {
        let u1 = esp32c3::UART1::steal();
        let mut spins = 0u32;
        while u1.status().read().txfifo_cnt().bits() >= 120 {
            core::hint::spin_loop();
            spins += 1;
            if spins > 200_000 {
                return Err("uart1 TX timeout");
            }
        }
        u1.fifo().write(|w| w.rxfifo_rd_byte().bits(byte));
    }
    Ok(())
}

pub fn read_byte() -> Option<u8> {
    if !ENABLED.load(Ordering::Acquire) {
        return None;
    }
    unsafe {
        let u1 = esp32c3::UART1::steal();
        if u1.status().read().rxfifo_cnt().bits() > 0 {
            Some(u1.fifo().read().rxfifo_rd_byte().bits())
        } else {
            None
        }
    }
}

pub fn clear_rx_irq() {
    if !ENABLED.load(Ordering::Acquire) {
        return;
    }
    unsafe {
        let u1 = esp32c3::UART1::steal();
        u1.int_clr().write(|w| {
            w.rxfifo_full()
                .clear_bit_by_one()
                .rxfifo_tout()
                .clear_bit_by_one()
                .rxfifo_ovf()
                .clear_bit_by_one()
        });
    }
}

pub fn status() -> UartExtStatus {
    UartExtStatus {
        enabled: ENABLED.load(Ordering::Acquire),
        baud: BAUD.load(Ordering::Relaxed),
        tx_pin: TX_PIN.load(Ordering::Relaxed),
        rx_pin: RX_PIN.load(Ordering::Relaxed),
        loopback: LOOPBACK.load(Ordering::Relaxed),
    }
}
