//! ESP32-C3 real hardware GPIO & IO_MUX driver (`esp32c3::GPIO`, `esp32c3::IO_MUX`).
//!
//! Always drives the real ESP32-C3 MMIO registers (`IO_MUX`, `GPIO_ENABLE`, `GPIO_OUT`,
//! `GPIO_IN`). For output pins, also maintains a shadow output-latch mirror so output
//! readback and `toggle()` work identically on real silicon/Wokwi AND on Espressif QEMU
//! (whose `esp32c3.gpio` stub accepts writes but reads back 0 for `enable`/`out`).

use core::sync::atomic::{AtomicU32, Ordering};

use moly_core::hal::{GpioEdge, GpioMode};

pub const GPIO_COUNT: u8 = 22;
/// ESP32-C3 GPIO Matrix simple direct output signal ID (`0x80`).
const SIG_GPIO_OUT: u8 = 128;

static OUT_ENABLE_SHADOW: AtomicU32 = AtomicU32::new(0);
static OUT_LATCH_SHADOW: AtomicU32 = AtomicU32::new(0);

fn validate_pin(pin: u8) -> Result<(), &'static str> {
    if pin >= GPIO_COUNT {
        return Err("ESP32-C3 pin out of range (valid: 0..21)");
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

pub fn set_mode(pin: u8, mode: GpioMode) -> Result<(), &'static str> {
    validate_pin(pin)?;
    let mask = 1u32 << pin;
    let idx = pin as usize;

    let saved = moly_arch_riscv32::irq_save_disable();
    unsafe {
        let io_mux = esp32c3::IO_MUX::steal();
        let gpio = esp32c3::GPIO::steal();

        let (pull_up, pull_down) = match mode {
            GpioMode::InputPullUp => (true, false),
            GpioMode::InputPullDown => (false, true),
            GpioMode::Input | GpioMode::Output => (false, false),
        };

        // Select IO_MUX function 1 (GPIO), enable input buffer, set drive & pulls
        io_mux.gpio(idx).modify(|_, w| {
            w.mcu_sel()
                .bits(1)
                .fun_ie()
                .set_bit()
                .fun_wpu()
                .bit(pull_up)
                .fun_wpd()
                .bit(pull_down)
                .fun_drv()
                .bits(2)
        });

        // Route direct GPIO_OUT bit to this pin
        gpio.func_out_sel_cfg(idx)
            .write(|w| w.out_sel().bits(SIG_GPIO_OUT).oen_sel().clear_bit());

        let cur_en = OUT_ENABLE_SHADOW.load(Ordering::Relaxed);
        match mode {
            GpioMode::Output => {
                gpio.enable_w1ts().write(|w| w.bits(mask));
                OUT_ENABLE_SHADOW.store(cur_en | mask, Ordering::Relaxed);
            }
            GpioMode::Input | GpioMode::InputPullUp | GpioMode::InputPullDown => {
                gpio.enable_w1tc().write(|w| w.bits(mask));
                OUT_ENABLE_SHADOW.store(cur_en & !mask, Ordering::Relaxed);
            }
        }
    }
    moly_arch_riscv32::irq_restore(saved);

    Ok(())
}

pub fn write(pin: u8, high: bool) -> Result<(), &'static str> {
    validate_pin(pin)?;
    let mask = 1u32 << pin;

    if (OUT_ENABLE_SHADOW.load(Ordering::Relaxed) & mask) == 0 {
        set_mode(pin, GpioMode::Output)?;
    }

    let saved = moly_arch_riscv32::irq_save_disable();
    unsafe {
        let gpio = esp32c3::GPIO::steal();
        let cur = OUT_LATCH_SHADOW.load(Ordering::Relaxed);
        if high {
            gpio.out_w1ts().write(|w| w.bits(mask));
            OUT_LATCH_SHADOW.store(cur | mask, Ordering::Relaxed);
        } else {
            gpio.out_w1tc().write(|w| w.bits(mask));
            OUT_LATCH_SHADOW.store(cur & !mask, Ordering::Relaxed);
        }
    }
    moly_arch_riscv32::irq_restore(saved);
    Ok(())
}

pub fn read(pin: u8) -> Result<bool, &'static str> {
    validate_pin(pin)?;
    let mask = 1u32 << pin;
    unsafe {
        let gpio = esp32c3::GPIO::steal();
        let hw_en = (gpio.enable().read().bits() & mask) != 0;
        let shadow_en = (OUT_ENABLE_SHADOW.load(Ordering::Relaxed) & mask) != 0;

        if hw_en {
            // Real ESP32-C3 silicon / full-GPIO simulator (e.g. Wokwi)
            Ok((gpio.out().read().bits() & mask) != 0)
        } else if shadow_en {
            // Stubbed QEMU GPIO fallback: return exact latched output state
            Ok((OUT_LATCH_SHADOW.load(Ordering::Relaxed) & mask) != 0)
        } else {
            // Input pin: read real hardware GPIO_IN register
            Ok((gpio.in_().read().bits() & mask) != 0)
        }
    }
}

pub fn toggle(pin: u8) -> Result<bool, &'static str> {
    validate_pin(pin)?;
    let saved = moly_arch_riscv32::irq_save_disable();
    let res = (|| {
        let cur = read(pin)?;
        let next = !cur;
        write(pin, next)?;
        Ok(next)
    })();
    moly_arch_riscv32::irq_restore(saved);
    res
}

/// Configure ESP32-C3 hardware GPIO external edge interrupt (`GPIO_PINn_REG`).
pub fn set_irq(pin: u8, edge: GpioEdge) -> Result<(), &'static str> {
    validate_pin(pin)?;
    let mask = 1u32 << pin;
    let idx = pin as usize;

    // ESP32-C3 TRM GPIO_PINn_INT_TYPE: 0=disabled, 1=rising, 2=falling, 3=any edge
    let (int_type, int_ena): (u8, u8) = match edge {
        GpioEdge::Off => (0, 0),
        GpioEdge::Rising => (1, 1),
        GpioEdge::Falling => (2, 1),
        GpioEdge::Any => (3, 1),
    };

    let saved = moly_arch_riscv32::irq_save_disable();
    unsafe {
        let io_mux = esp32c3::IO_MUX::steal();
        let gpio = esp32c3::GPIO::steal();

        // Ensure pad input buffer is enabled so external edge detector sees pad transitions
        if edge != GpioEdge::Off {
            io_mux.gpio(idx).modify(|_, w| w.fun_ie().set_bit());
        }
        gpio.status_w1tc().write(|w| w.bits(mask));
        gpio.pin(idx)
            .modify(|_, w| w.int_type().bits(int_type).int_ena().bits(int_ena));
    }
    moly_arch_riscv32::irq_restore(saved);
    Ok(())
}

/// Read and atomically clear all pending ESP32-C3 hardware GPIO interrupt status bits.
#[link_section = ".iram.text"]
pub fn on_gpio_irq() -> u32 {
    unsafe {
        let gpio = esp32c3::GPIO::steal();
        let st = gpio.status().read().bits();
        if st != 0 {
            gpio.status_w1tc().write(|w| w.bits(st));
        }
        st
    }
}
