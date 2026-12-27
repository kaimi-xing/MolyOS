//! ESP32-C3 hardware I2C0 Master controller driver (`esp32c3::I2C0`, `0x6001_3000`).
//!
//! Routes `I2CEXT0_SCL` (signal 53) and `I2CEXT0_SDA` (signal 54) in open-drain +
//! internal pull-up mode to any safe GPIO pins, with strict hardware timeouts so
//! unresponsive buses or QEMU (which stubs I2C0) never hang the kernel.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

use moly_core::hal::{GpioMode, I2cStatus};

use crate::{gpio, timer};

const I2C0_SCL_IDX: u8 = 53;
const I2C0_SDA_IDX: u8 = 54;
const I2C_XTAL_HZ: u32 = 40_000_000;

// ESP32-C3 I2C hardware command opcodes
const OP_RSTART: u8 = 6;
const OP_WRITE: u8 = 1;
const OP_READ: u8 = 3;
const OP_STOP: u8 = 2;

static ENABLED: AtomicBool = AtomicBool::new(false);
static SDA_PIN: AtomicU8 = AtomicU8::new(5);
static SCL_PIN: AtomicU8 = AtomicU8::new(6);
static FREQ_HZ: AtomicU32 = AtomicU32::new(100_000);

fn validate_pin(pin: u8) -> Result<(), &'static str> {
    if pin >= gpio::GPIO_COUNT {
        return Err("I2C pin out of range (0..21)");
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

fn configure_open_drain_pin(pin: u8, sig_idx: u8) {
    let idx = pin as usize;
    let mask = 1u32 << pin;
    unsafe {
        let io_mux = esp32c3::IO_MUX::steal();
        let g = esp32c3::GPIO::steal();

        // GPIO function + input enable + internal pull-up
        io_mux.gpio(idx).modify(|_, w| {
            w.mcu_sel()
                .bits(1)
                .fun_ie()
                .set_bit()
                .fun_wpu()
                .set_bit()
                .fun_wpd()
                .clear_bit()
                .fun_drv()
                .bits(2)
        });
        // Open-drain mode (`pad_driver = 1`) + idle high
        g.pin(idx).modify(|_, w| w.pad_driver().set_bit());
        g.out_w1ts().write(|w| w.bits(mask));
        g.enable_w1ts().write(|w| w.bits(mask));
        // Bidirectional GPIO Matrix routing (both output and input on same signal ID)
        g.func_out_sel_cfg(idx)
            .write(|w| w.out_sel().bits(sig_idx).oen_sel().clear_bit());
        g.func_in_sel_cfg(sig_idx as usize)
            .write(|w| w.sel().set_bit().in_sel().bits(pin));
    }
}

pub fn on(sda: u8, scl: u8, freq_hz: u32) -> Result<I2cStatus, &'static str> {
    validate_pin(sda)?;
    validate_pin(scl)?;
    if sda == scl {
        return Err("I2C SDA and SCL pins must be different");
    }
    if !(10_000..=400_000).contains(&freq_hz) {
        return Err("I2C frequency must be 10000..=400000 Hz");
    }

    let saved = moly_arch_riscv32::irq_save_disable();
    unsafe {
        let sys = esp32c3::SYSTEM::steal();
        sys.perip_clk_en0().modify(|_, w| w.i2c_ext0_clk_en().set_bit());
        sys.perip_rst_en0().modify(|_, w| w.i2c_ext0_rst().set_bit());
        sys.perip_rst_en0().modify(|_, w| w.i2c_ext0_rst().clear_bit());

        configure_open_drain_pin(sda, I2C0_SDA_IDX);
        configure_open_drain_pin(scl, I2C0_SCL_IDX);

        let i2c = esp32c3::I2C0::steal();

        // Master mode, open-drain outputs, MSB first
        i2c.ctr().write(|w| {
            w.sda_force_out()
                .set_bit()
                .scl_force_out()
                .set_bit()
                .sample_scl_level()
                .clear_bit()
                .ms_mode()
                .set_bit()
                .tx_lsb_first()
                .clear_bit()
                .rx_lsb_first()
                .clear_bit()
                .clk_en()
                .set_bit()
        });

        // FIFO mode (nonfifo_en = 0), clear TX/RX FIFOs
        i2c.fifo_conf().write(|w| {
            w.nonfifo_en()
                .clear_bit()
                .rx_fifo_rst()
                .set_bit()
                .tx_fifo_rst()
                .set_bit()
        });
        i2c.fifo_conf()
            .modify(|_, w| w.rx_fifo_rst().clear_bit().tx_fifo_rst().clear_bit());

        // Clock source: 40 MHz XTAL (`sclk_sel = 0`)
        let half = ((I2C_XTAL_HZ / (2 * freq_hz)).clamp(10, 511)) as u16;
        let quarter = (half / 2).max(4);

        i2c.clk_conf().write(|w| {
            w.sclk_sel()
                .clear_bit()
                .sclk_div_num()
                .bits(0)
                .sclk_div_a()
                .bits(0)
                .sclk_div_b()
                .bits(0)
                .sclk_active()
                .set_bit()
        });
        i2c.scl_low_period().write(|w| w.scl_low_period().bits(half));
        i2c.scl_high_period()
            .write(|w| w.scl_high_period().bits(half).scl_wait_high_period().bits(2));
        i2c.scl_start_hold().write(|w| w.time().bits(quarter));
        i2c.scl_rstart_setup().write(|w| w.time().bits(quarter));
        i2c.scl_stop_hold().write(|w| w.time().bits(quarter));
        i2c.scl_stop_setup().write(|w| w.time().bits(quarter));
        i2c.sda_hold().write(|w| w.time().bits(quarter));
        i2c.sda_sample().write(|w| w.time().bits(quarter));
        // Configure generous bus timeout so slow clock-stretching sensors (e.g. DHT20) never fault
        i2c.to()
            .write(|w| w.time_out_en().set_bit().time_out_value().bits(0x1F));

        i2c.int_ena().write(|w| w.bits(0));
        i2c.int_clr().write(|w| w.bits(0xFFFF_FFFF));
        i2c.ctr().modify(|_, w| w.conf_upgate().set_bit());

        ENABLED.store(true, Ordering::Release);
        SDA_PIN.store(sda, Ordering::Relaxed);
        SCL_PIN.store(scl, Ordering::Relaxed);
        FREQ_HZ.store(freq_hz, Ordering::Relaxed);
    }
    moly_arch_riscv32::irq_restore(saved);

    Ok(status())
}

pub fn off() {
    let was = ENABLED.load(Ordering::Acquire);
    let sda = SDA_PIN.load(Ordering::Relaxed);
    let scl = SCL_PIN.load(Ordering::Relaxed);
    ENABLED.store(false, Ordering::Release);

    unsafe {
        let sys = esp32c3::SYSTEM::steal();
        sys.perip_rst_en0().modify(|_, w| w.i2c_ext0_rst().set_bit());
        sys.perip_clk_en0().modify(|_, w| w.i2c_ext0_clk_en().clear_bit());
    }
    if was {
        let _ = gpio::set_mode(sda, GpioMode::Input);
        let _ = gpio::set_mode(scl, GpioMode::Input);
    }
}

pub fn status() -> I2cStatus {
    I2cStatus {
        enabled: ENABLED.load(Ordering::Acquire),
        sda_pin: SDA_PIN.load(Ordering::Relaxed),
        scl_pin: SCL_PIN.load(Ordering::Relaxed),
        freq_hz: FREQ_HZ.load(Ordering::Relaxed),
    }
}

fn prepare_xfer() -> Result<(), &'static str> {
    if !ENABLED.load(Ordering::Acquire) {
        return Err("I2C is off (call i2c::on(sda, scl, freq) first)");
    }
    unsafe {
        let i2c = esp32c3::I2C0::steal();
        i2c.fifo_conf()
            .modify(|_, w| w.rx_fifo_rst().set_bit().tx_fifo_rst().set_bit());
        i2c.fifo_conf()
            .modify(|_, w| w.rx_fifo_rst().clear_bit().tx_fifo_rst().clear_bit());
        i2c.int_clr().write(|w| w.bits(0xFFFF_FFFF));
    }
    Ok(())
}

fn run_and_wait(timeout_us: u64) -> Result<(), &'static str> {
    let deadline = timer::now_us().saturating_add(timeout_us);
    unsafe {
        let i2c = esp32c3::I2C0::steal();
        i2c.ctr()
            .modify(|_, w| w.conf_upgate().set_bit().trans_start().set_bit());

        loop {
            let raw = i2c.int_raw().read();
            if raw.nack().bit_is_set() {
                // Reset I2C FSM & clear interrupts after NACK so subsequent probes in `i2c scan` start clean
                i2c.ctr().modify(|_, w| w.fsm_rst().set_bit());
                i2c.int_clr().write(|w| w.bits(0xFFFF_FFFF));
                return Err("I2C NACK (device did not acknowledge)");
            }
            if raw.arbitration_lost().bit_is_set() {
                i2c.ctr().modify(|_, w| w.fsm_rst().set_bit());
                return Err("I2C arbitration lost");
            }
            if raw.time_out().bit_is_set() {
                i2c.ctr().modify(|_, w| w.fsm_rst().set_bit());
                return Err("I2C bus timeout");
            }
            if raw.trans_complete().bit_is_set() {
                i2c.int_clr().write(|w| w.bits(0xFFFF_FFFF));
                return Ok(());
            }
            if timer::now_us() >= deadline {
                i2c.ctr().modify(|_, w| w.fsm_rst().set_bit());
                return Err("I2C transfer timeout (no bus response / unemulated in QEMU)");
            }
            core::hint::spin_loop();
        }
    }
}

pub fn probe(addr: u8) -> bool {
    if addr > 0x7F || prepare_xfer().is_err() {
        return false;
    }
    unsafe {
        let i2c = esp32c3::I2C0::steal();
        i2c.data().write(|w| w.fifo_rdata().bits(addr << 1));
        i2c.comd(0).write(|w| w.opcode().bits(OP_RSTART));
        i2c.comd(1).write(|w| {
            w.opcode()
                .bits(OP_WRITE)
                .byte_num()
                .bits(1)
                .ack_check_en()
                .set_bit()
                .ack_exp()
                .clear_bit()
        });
        i2c.comd(2).write(|w| w.opcode().bits(OP_STOP));
    }
    run_and_wait(1_500).is_ok()
}

pub fn write(addr: u8, data: &[u8]) -> Result<(), &'static str> {
    if addr > 0x7F {
        return Err("I2C 7-bit address must be 0x00..=0x7F");
    }
    if data.len() > 31 {
        return Err("I2C write max 31 bytes per FIFO transfer");
    }
    prepare_xfer()?;
    unsafe {
        let i2c = esp32c3::I2C0::steal();
        i2c.data().write(|w| w.fifo_rdata().bits(addr << 1));
        for &b in data {
            i2c.data().write(|w| w.fifo_rdata().bits(b));
        }
        i2c.comd(0).write(|w| w.opcode().bits(OP_RSTART));
        i2c.comd(1).write(|w| {
            w.opcode()
                .bits(OP_WRITE)
                .byte_num()
                .bits((1 + data.len()) as u8)
                .ack_check_en()
                .set_bit()
                .ack_exp()
                .clear_bit()
        });
        i2c.comd(2).write(|w| w.opcode().bits(OP_STOP));
    }
    run_and_wait(8_000)
}

pub fn read(addr: u8, buf: &mut [u8]) -> Result<(), &'static str> {
    if addr > 0x7F {
        return Err("I2C 7-bit address must be 0x00..=0x7F");
    }
    if buf.is_empty() || buf.len() > 32 {
        return Err("I2C read length must be 1..=32 bytes");
    }
    prepare_xfer()?;
    unsafe {
        let i2c = esp32c3::I2C0::steal();
        i2c.data().write(|w| w.fifo_rdata().bits((addr << 1) | 1));
        i2c.comd(0).write(|w| w.opcode().bits(OP_RSTART));
        i2c.comd(1).write(|w| {
            w.opcode()
                .bits(OP_WRITE)
                .byte_num()
                .bits(1)
                .ack_check_en()
                .set_bit()
                .ack_exp()
                .clear_bit()
        });
        let mut idx = 2usize;
        if buf.len() > 1 {
            i2c.comd(idx).write(|w| {
                w.opcode()
                    .bits(OP_READ)
                    .byte_num()
                    .bits((buf.len() - 1) as u8)
                    .ack_value()
                    .clear_bit() // ACK
            });
            idx += 1;
        }
        i2c.comd(idx).write(|w| {
            w.opcode()
                .bits(OP_READ)
                .byte_num()
                .bits(1)
                .ack_value()
                .set_bit() // NACK final byte
        });
        i2c.comd(idx + 1).write(|w| w.opcode().bits(OP_STOP));
    }
    run_and_wait(8_000)?;
    unsafe {
        let i2c = esp32c3::I2C0::steal();
        for slot in buf.iter_mut() {
            *slot = i2c.data().read().fifo_rdata().bits();
        }
    }
    Ok(())
}

pub fn write_read(addr: u8, tx: &[u8], rx: &mut [u8]) -> Result<(), &'static str> {
    if addr > 0x7F {
        return Err("I2C 7-bit address must be 0x00..=0x7F");
    }
    if tx.len() > 30 || rx.is_empty() || rx.len() > 32 {
        return Err("I2C write_read lengths out of range (tx<=30, rx 1..=32)");
    }
    prepare_xfer()?;
    unsafe {
        let i2c = esp32c3::I2C0::steal();
        i2c.data().write(|w| w.fifo_rdata().bits(addr << 1));
        for &b in tx {
            i2c.data().write(|w| w.fifo_rdata().bits(b));
        }
        i2c.data().write(|w| w.fifo_rdata().bits((addr << 1) | 1));

        let mut idx = 0usize;
        i2c.comd(idx).write(|w| w.opcode().bits(OP_RSTART));
        idx += 1;
        i2c.comd(idx).write(|w| {
            w.opcode()
                .bits(OP_WRITE)
                .byte_num()
                .bits((1 + tx.len()) as u8)
                .ack_check_en()
                .set_bit()
                .ack_exp()
                .clear_bit()
        });
        idx += 1;
        i2c.comd(idx).write(|w| w.opcode().bits(OP_RSTART));
        idx += 1;
        i2c.comd(idx).write(|w| {
            w.opcode()
                .bits(OP_WRITE)
                .byte_num()
                .bits(1)
                .ack_check_en()
                .set_bit()
                .ack_exp()
                .clear_bit()
        });
        idx += 1;
        if rx.len() > 1 {
            i2c.comd(idx).write(|w| {
                w.opcode()
                    .bits(OP_READ)
                    .byte_num()
                    .bits((rx.len() - 1) as u8)
                    .ack_value()
                    .clear_bit()
            });
            idx += 1;
        }
        i2c.comd(idx).write(|w| {
            w.opcode()
                .bits(OP_READ)
                .byte_num()
                .bits(1)
                .ack_value()
                .set_bit()
        });
        i2c.comd(idx + 1).write(|w| w.opcode().bits(OP_STOP));
    }
    run_and_wait(8_000)?;
    unsafe {
        let i2c = esp32c3::I2C0::steal();
        for slot in rx.iter_mut() {
            *slot = i2c.data().read().fifo_rdata().bits();
        }
    }
    Ok(())
}
