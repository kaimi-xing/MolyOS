//! Platform-independent I2C Master API with bus scanner & known-sensor lookup.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::hal::{self, I2cStatus};
use crate::uart1::parse_hex_bytes;

pub fn on(sda: u8, scl: u8, freq_hz: u32) -> Result<I2cStatus, &'static str> {
    hal::i2c_on(sda, scl, freq_hz)
}

pub fn off() {
    hal::i2c_off();
}

pub fn status() -> I2cStatus {
    hal::i2c_status()
}

pub fn write(addr: u8, data: &[u8]) -> Result<(), &'static str> {
    hal::i2c_write(addr, data)
}

pub fn read(addr: u8, buf: &mut [u8]) -> Result<(), &'static str> {
    hal::i2c_read(addr, buf)
}

pub fn write_read(addr: u8, tx: &[u8], rx: &mut [u8]) -> Result<(), &'static str> {
    hal::i2c_write_read(addr, tx, rx)
}

pub fn write_hex(addr: u8, hex_str: &str) -> Result<usize, &'static str> {
    let bytes = parse_hex_bytes(hex_str)?;
    hal::i2c_write(addr, &bytes)?;
    Ok(bytes.len())
}

pub fn read_hex(addr: u8, len: usize) -> Result<String, &'static str> {
    if len == 0 || len > 64 {
        return Err("I2C read length must be 1..64 bytes");
    }
    let mut buf = vec![0u8; len];
    hal::i2c_read(addr, &mut buf)?;
    Ok(format_hex(&buf))
}

pub fn write_read_hex(addr: u8, tx_hex: &str, rx_len: usize) -> Result<String, &'static str> {
    if rx_len == 0 || rx_len > 64 {
        return Err("I2C read length must be 1..64 bytes");
    }
    let tx = parse_hex_bytes(tx_hex)?;
    let mut rx = vec![0u8; rx_len];
    hal::i2c_write_read(addr, &tx, &mut rx)?;
    Ok(format_hex(&rx))
}

/// Scan standard 7-bit I2C addresses (`0x08..=0x77`) and return responding devices.
pub fn scan() -> Result<Vec<u8>, &'static str> {
    if !hal::i2c_status().enabled {
        return Err("I2C is off (call i2c::on(sda, scl, freq) first)");
    }
    let mut found = Vec::new();
    for addr in 0x08u8..=0x77u8 {
        if hal::i2c_probe(addr) {
            found.push(addr);
        }
    }
    Ok(found)
}

/// Friendly hint for common IoT I2C sensors & displays.
pub fn known_device_hint(addr: u8) -> &'static str {
    match addr {
        0x23 => "BH1750 Light Sensor",
        0x27 | 0x3F => "PCF8574 LCD Backpack",
        0x38 => "AHT10/AHT20/DHT20 Temp & Humidity",
        0x3C | 0x3D => "SSD1306/SH1106 OLED Display",
        0x40 => "INA219 / Si7021 / PCA9685",
        0x44 | 0x45 => "SHT30/SHT31 Temp & Humidity",
        0x48..=0x4B => "ADS1115 ADC / TMP102",
        0x50..=0x57 => "AT24Cxx EEPROM",
        0x68 | 0x69 => "MPU6050 IMU / DS3231 RTC",
        0x76 | 0x77 => "BMP280/BME280 Pressure & Temp",
        _ => "Unknown I2C Device",
    }
}

fn format_hex(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        use core::fmt::Write;
        let _ = write!(out, "{:02X}", b);
    }
    out
}
