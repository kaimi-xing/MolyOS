//! ESP32-C3 12-bit SAR ADC1 one-shot hardware driver (`esp32c3::APB_SARADC`, GPIO0..4).
//!
//! Uses 11 dB attenuation (~0..3100 mV linear range) with:
//! - Automatic one-time ESP32-C3 silicon `REGI2C` (`I2C_SAR_ADC = 0x69`) zero-point
//!   self-calibration (`ADC_SAR1_ENCAL_GND` + binary search on `ADC_SAR1_INITIAL_CODE`),
//!   eliminating the ~1340 mV (~1770 raw) uncalibrated hardware DC offset on real chips.
//! - A strict 5 ms hardware conversion timeout BEFORE touching `REGI2C`, so calling ADC
//!   in QEMU (where `APB_SARADC` is unemulated) fails cleanly without hanging.

use core::sync::atomic::{AtomicBool, AtomicU16, Ordering};

use crate::timer;

/// ESP32-C3 ADC1 supports GPIO0 (CH0) through GPIO4 (CH4).
const ADC1_MAX_PIN: u8 = 4;
const ADC_FULL_SCALE_MV: u32 = 3100;

/// Internal disconnected channel used during `ENCAL_GND` self-calibration.
const ADC1_CAL_CHANNEL: u8 = 0x0F;
/// 11 dB attenuation (`0..~3100 mV`).
const ADC_ATTEN_11DB: u8 = 3;

/// ESP32-C3 internal analog I2C (REGI2C) slave & SAR1 register fields (`soc/regi2c_saradc.h`).
const I2C_SAR_ADC: u8 = 0x69;
const I2C_SAR_ADC_HOSTID: u8 = 0;

const ADC_SAR1_INITIAL_CODE_LOW_ADDR: u8 = 0x0;
const ADC_SAR1_INITIAL_CODE_LOW_MSB: u8 = 7;
const ADC_SAR1_INITIAL_CODE_LOW_LSB: u8 = 0;

const ADC_SAR1_INITIAL_CODE_HIGH_ADDR: u8 = 0x1;
const ADC_SAR1_INITIAL_CODE_HIGH_MSB: u8 = 3;
const ADC_SAR1_INITIAL_CODE_HIGH_LSB: u8 = 0;

const ADC_SAR1_SAMPLE_CYCLE_ADDR: u8 = 0x2;
const ADC_SAR1_SAMPLE_CYCLE_MSB: u8 = 2;
const ADC_SAR1_SAMPLE_CYCLE_LSB: u8 = 0;

const ADC_SAR1_DREF_ADDR: u8 = 0x2;
const ADC_SAR1_DREF_MSB: u8 = 6;
const ADC_SAR1_DREF_LSB: u8 = 4;

const ADC_SAR1_ENCAL_GND_ADDR: u8 = 0x7;
const ADC_SAR1_ENCAL_GND_MSB: u8 = 5;
const ADC_SAR1_ENCAL_GND_LSB: u8 = 5;

/// Internal Analog I2C Master (`I2C_ANA_MST0`) direct MMIO registers (`esp32c3` silicon).
///
/// We drive `I2C_ANA_MST0` directly instead of calling ROM `rom_i2c_writeReg_Mask` (`0x4000_1960`),
/// because the ROM wrapper dereferences a `g_phyFuns` pointer in DRAM `0x3FCD_F5B8` that is
/// uninitialized on bare-metal cold boot before Wi-Fi/BLE PHY initialization!
const I2C_ANA_MST0_CTRL: *mut u32 = 0x6000_E000 as *mut u32;
const I2C_MST_BUSY_BIT: u32 = 1 << 25;
const I2C_MST_CMD_READ: u32 = 0x0400_0000;
const I2C_MST_CMD_WRITE: u32 = 0x0500_0000;

/// Analog I2C SAR bus power & host-routing control registers (`soc/regi2c_defs.h`).
const ANA_CONFIG_REG: *mut u32 = 0x6000_E044 as *mut u32;
const ANA_I2C_SAR_FORCE_PD: u32 = 1 << 18;
const ANA_CONFIG2_REG: *mut u32 = 0x6000_E048 as *mut u32;
const ANA_I2C_SAR_FORCE_PU: u32 = 1 << 16;

/// Clock bits present at hardware reset (`0xFFFC_E030`) that radio PHY init/teardown clears
/// (`i2c_clk_en` bit 5 + common analog/modem clock bits 19..22).
const REGI2C_CLK_RESTORE_MASK: u32 = 0x0078_0020;

static CALIBRATED: AtomicBool = AtomicBool::new(false);
static CAL_INIT_CODE: AtomicU16 = AtomicU16::new(0);

#[inline(always)]
unsafe fn ensure_sar_i2c_power() {
    let rtc = esp32c3::RTC_CNTL::steal();
    rtc.sensor_ctrl()
        .modify(|_, w| w.force_xpd_sar().bits(3).sar2_pwdet_cct().bits(4));
    rtc.ana_conf().modify(|_, w| w.sar_i2c_pu().set_bit());

    let ana_cfg = core::ptr::read_volatile(ANA_CONFIG_REG);
    core::ptr::write_volatile(ANA_CONFIG_REG, ana_cfg & !ANA_I2C_SAR_FORCE_PD);
    let ana_cfg2 = core::ptr::read_volatile(ANA_CONFIG2_REG);
    core::ptr::write_volatile(ANA_CONFIG2_REG, ana_cfg2 | ANA_I2C_SAR_FORCE_PU);
}

#[inline(always)]
unsafe fn wait_i2c_mst0_idle() -> Result<(), &'static str> {
    let deadline = timer::now_us().saturating_add(2_000);
    while (core::ptr::read_volatile(I2C_ANA_MST0_CTRL) & I2C_MST_BUSY_BIT) != 0 {
        if timer::now_us() >= deadline {
            return Err("REGI2C master busy timeout");
        }
        core::hint::spin_loop();
    }
    Ok(())
}

/// Direct hardware MMIO read-modify-write on `I2C_SAR_ADC` (`block = 0x69`, `host_id = 0`).
/// Zero ROM function-pointer table dependencies; strictly bounded by 2 ms hardware timeouts.
unsafe fn regi2c_write_mask(
    block: u8,
    _host_id: u8,
    reg_add: u8,
    msb: u8,
    lsb: u8,
    data: u8,
) -> Result<(), &'static str> {
    let irq = moly_arch_riscv32::irq_save_disable();

    // Ensure REGI2C master clocks (active at reset, cleared by Wi-Fi/BLE PHY teardown) are live
    let apb = esp32c3::APB_CTRL::steal();
    let prev_wifi_clk = apb.wifi_clk_en().read().bits();
    let need_clk = (prev_wifi_clk & REGI2C_CLK_RESTORE_MASK) != REGI2C_CLK_RESTORE_MASK;
    if need_clk {
        apb.wifi_clk_en()
            .write(|w| w.bits(prev_wifi_clk | REGI2C_CLK_RESTORE_MASK));
    }

    let res: Result<(), &'static str> = (|| {
        wait_i2c_mst0_idle()?;

        // 1. Read existing 8-bit analog register value via I2C_ANA_MST0
        let read_cmd = I2C_MST_CMD_READ | ((reg_add as u32) << 8) | (block as u32);
        core::ptr::write_volatile(I2C_ANA_MST0_CTRL, read_cmd);
        wait_i2c_mst0_idle()?;
        let old_val = ((core::ptr::read_volatile(I2C_ANA_MST0_CTRL) >> 16) & 0xFF) as u8;

        // 2. Apply bitfield mask [msb..=lsb]
        let width = msb.saturating_sub(lsb).saturating_add(1).min(8);
        let field_mask: u8 = if width >= 8 {
            0xFF
        } else {
            ((1u8 << width) - 1) << lsb
        };
        let new_val = (old_val & !field_mask) | ((data << lsb) & field_mask);

        // 3. Write updated 8-bit analog register value via I2C_ANA_MST0
        let write_cmd =
            I2C_MST_CMD_WRITE | ((new_val as u32) << 16) | ((reg_add as u32) << 8) | (block as u32);
        core::ptr::write_volatile(I2C_ANA_MST0_CTRL, write_cmd);
        wait_i2c_mst0_idle()?;
        Ok(())
    })();

    if need_clk {
        apb.wifi_clk_en().write(|w| w.bits(prev_wifi_clk));
    }
    moly_arch_riscv32::irq_restore(irq);
    res
}

#[inline(always)]
fn busy_delay_us(us: u64) {
    let deadline = timer::now_us().saturating_add(us);
    while timer::now_us() < deadline {
        core::hint::spin_loop();
    }
}

unsafe fn set_sar1_init_code(code: u16) -> Result<(), &'static str> {
    let clamped = code.min(0x0FFF);
    let msb = ((clamped >> 8) & 0x0F) as u8;
    let lsb = (clamped & 0xFF) as u8;
    regi2c_write_mask(
        I2C_SAR_ADC,
        I2C_SAR_ADC_HOSTID,
        ADC_SAR1_INITIAL_CODE_HIGH_ADDR,
        ADC_SAR1_INITIAL_CODE_HIGH_MSB,
        ADC_SAR1_INITIAL_CODE_HIGH_LSB,
        msb,
    )?;
    regi2c_write_mask(
        I2C_SAR_ADC,
        I2C_SAR_ADC_HOSTID,
        ADC_SAR1_INITIAL_CODE_LOW_ADDR,
        ADC_SAR1_INITIAL_CODE_LOW_MSB,
        ADC_SAR1_INITIAL_CODE_LOW_LSB,
        lsb,
    )
}

/// Enable APB_SARADC peripheral clocks, FSM timing, and digital controller power.
unsafe fn ensure_adc_controller() {
    let sys = esp32c3::SYSTEM::steal();
    sys.perip_clk_en0()
        .modify(|_, w| w.apb_saradc_clk_en().set_bit());
    sys.perip_rst_en0()
        .modify(|_, w| w.apb_saradc_rst().clear_bit());

    let adc = esp32c3::APB_SARADC::steal();
    adc.clkm_conf().modify(|_, w| {
        w.clk_sel()
            .bits(2)
            .clkm_div_num()
            .bits(15)
            .clkm_div_b()
            .bits(1)
            .clkm_div_a()
            .bits(0)
            .clk_en()
            .set_bit()
    });
    adc.fsm_wait()
        .modify(|_, w| w.rstb_wait().bits(8).xpd_wait().bits(5).standby_wait().bits(100));
    adc.ctrl().modify(|_, w| {
        w.start_force()
            .set_bit()
            .start()
            .set_bit()
            .sar_clk_gated()
            .set_bit()
            .sar_clk_div()
            .bits(1)
            .xpd_sar_force()
            .bits(3)
    });
    adc.ctrl2()
        .modify(|_, w| w.meas_num_limit().clear_bit().timer_en().clear_bit());
}

/// Trigger a single 12-bit one-shot sample on `channel` (0..4 for external GPIO, 0x0F for internal).
unsafe fn sample_one_raw(channel: u8) -> Result<u16, &'static str> {
    let adc = esp32c3::APB_SARADC::steal();

    adc.int_clr().write(|w| w.adc1_done().clear_bit_by_one());
    adc.onetime_sample().write(|w| {
        w.saradc1_onetime_sample()
            .set_bit()
            .saradc2_onetime_sample()
            .clear_bit()
            .onetime_channel()
            .bits(channel)
            .onetime_atten()
            .bits(ADC_ATTEN_11DB)
            .onetime_start()
            .clear_bit()
    });
    // ESP32-C3 hardware requires >= 3 ADC digital clock cycles low before rising edge
    busy_delay_us(5);
    adc.onetime_sample()
        .modify(|_, w| w.onetime_start().set_bit());

    let deadline = timer::now_us().saturating_add(5_000);
    while !adc.int_raw().read().adc1_done().bit_is_set() {
        if timer::now_us() >= deadline {
            adc.onetime_sample()
                .modify(|_, w| w.onetime_start().clear_bit());
            return Err("ADC1 conversion timeout (unemulated in QEMU)");
        }
        core::hint::spin_loop();
    }

    let raw = (adc.sar1data_status().read().saradc1_data().bits() & 0x0FFF) as u16;
    adc.onetime_sample()
        .modify(|_, w| w.onetime_start().clear_bit());
    adc.int_clr().write(|w| w.adc1_done().clear_bit_by_one());
    Ok(raw)
}

/// Official ESP-IDF `adc_hal_self_calibration` for ESP32-C3 SAR ADC1 (11 dB attenuation).
///
/// Connects SAR1 internally to GND via `REGI2C` (`ADC_SAR1_ENCAL_GND = 1`), binary-searches
/// the 12-bit `ADC_SAR1_INITIAL_CODE` (`0..4096`) across 6 passes (trimming min & max) until
/// internal GND reads `0`, then restores normal external sampling with the calibrated code.
unsafe fn calibrate_sar1_once() -> Result<u16, &'static str> {
    // 1. Power up RTC SAR analog block and internal REGI2C SAR bus
    ensure_sar_i2c_power();

    // 2. Configure nominal SAR1 reference & sample cycles, then short SAR1 input to internal GND
    regi2c_write_mask(
        I2C_SAR_ADC,
        I2C_SAR_ADC_HOSTID,
        ADC_SAR1_DREF_ADDR,
        ADC_SAR1_DREF_MSB,
        ADC_SAR1_DREF_LSB,
        1,
    )?;
    regi2c_write_mask(
        I2C_SAR_ADC,
        I2C_SAR_ADC_HOSTID,
        ADC_SAR1_SAMPLE_CYCLE_ADDR,
        ADC_SAR1_SAMPLE_CYCLE_MSB,
        ADC_SAR1_SAMPLE_CYCLE_LSB,
        2,
    )?;
    regi2c_write_mask(
        I2C_SAR_ADC,
        I2C_SAR_ADC_HOSTID,
        ADC_SAR1_ENCAL_GND_ADDR,
        ADC_SAR1_ENCAL_GND_MSB,
        ADC_SAR1_ENCAL_GND_LSB,
        1,
    )?;

    // 3. Binary search for exact zero-offset init_code (6 passes, trim min/max -> average 4)
    const PASSES: usize = 6;
    let mut sum: u32 = 0;
    let mut min_code: u32 = u32::MAX;
    let mut max_code: u32 = 0;

    let res: Result<u16, &'static str> = (|| {
        for _ in 0..PASSES {
            let mut code_l: u32 = 0;
            let mut code_h: u32 = 4096;
            let mut chk: u32 = (code_l + code_h) / 2;
            set_sar1_init_code(chk as u16)?;
            busy_delay_us(5);
            let mut val = sample_one_raw(ADC1_CAL_CHANNEL)?;

            while code_h - code_l > 1 {
                if val == 0 {
                    code_h = chk;
                } else {
                    code_l = chk;
                }
                chk = (code_l + code_h) / 2;
                set_sar1_init_code(chk as u16)?;
                busy_delay_us(5);
                val = sample_one_raw(ADC1_CAL_CHANNEL)?;
                if code_h - code_l == 1 {
                    chk = (chk + 1).min(4095);
                    set_sar1_init_code(chk as u16)?;
                    busy_delay_us(5);
                    let _ = sample_one_raw(ADC1_CAL_CHANNEL)?;
                }
            }

            let c = chk.min(4095);
            sum += c;
            if c < min_code {
                min_code = c;
            }
            if c > max_code {
                max_code = c;
            }
        }
        let avg = (sum - min_code - max_code + 2) / ((PASSES - 2) as u32);
        Ok(avg.min(4095) as u16)
    })();

    // 4. Always disconnect internal GND even if an error occurred
    let _ = regi2c_write_mask(
        I2C_SAR_ADC,
        I2C_SAR_ADC_HOSTID,
        ADC_SAR1_ENCAL_GND_ADDR,
        ADC_SAR1_ENCAL_GND_MSB,
        ADC_SAR1_ENCAL_GND_LSB,
        0,
    );

    let init_code = res?;
    set_sar1_init_code(init_code)?;
    CAL_INIT_CODE.store(init_code, Ordering::Relaxed);
    CALIBRATED.store(true, Ordering::Release);
    Ok(init_code)
}

pub fn read_raw(pin: u8) -> Result<u16, &'static str> {
    if pin > ADC1_MAX_PIN {
        return Err("ESP32-C3 ADC1 supports GPIO0..4 only");
    }

    unsafe {
        ensure_adc_controller();

        // Switch pin to pure analog input (disconnect GPIO matrix output, disable digital & pulls)
        let io_mux = esp32c3::IO_MUX::steal();
        let g = esp32c3::GPIO::steal();
        g.enable_w1tc().write(|w| w.bits(1u32 << pin));
        g.func_out_sel_cfg(pin as usize)
            .write(|w| w.out_sel().bits(128));
        io_mux.gpio(pin as usize).modify(|_, w| {
            w.fun_ie()
                .clear_bit()
                .fun_wpu()
                .clear_bit()
                .fun_wpd()
                .clear_bit()
        });

        if !CALIBRATED.load(Ordering::Acquire) {
            // Probe hardware first so unemulated QEMU exits in 5 ms without touching REGI2C
            let _ = sample_one_raw(pin)?;
            let _ = calibrate_sar1_once()?;
        } else {
            // Re-ensure analog SAR I2C power & re-apply cached init code (Wi-Fi/BLE PHY may sleep it)
            ensure_sar_i2c_power();
            set_sar1_init_code(CAL_INIT_CODE.load(Ordering::Relaxed))?;
        }

        sample_one_raw(pin)
    }
}

pub fn read_mv(pin: u8) -> Result<u32, &'static str> {
    let raw = read_raw(pin)?;
    Ok(((raw as u32) * ADC_FULL_SCALE_MV) / 4095)
}
