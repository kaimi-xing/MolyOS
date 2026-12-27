//! Platform-independent SPI Master API (full-duplex HEX & binary transfers).

use alloc::string::String;
use alloc::vec;

use crate::hal::{self, SpiStatus};
use crate::uart1::parse_hex_bytes;

const MAX_TRANSFER_BYTES: usize = 256;

pub fn on(
    sck: u8,
    mosi: u8,
    miso: u8,
    cs: Option<u8>,
    freq_hz: u32,
    mode: u8,
) -> Result<SpiStatus, &'static str> {
    if mode > 3 {
        return Err("SPI mode must be 0, 1, 2, or 3");
    }
    if !(10_000..=40_000_000).contains(&freq_hz) {
        return Err("SPI frequency must be 10 kHz..40 MHz");
    }
    hal::spi_on(sck, mosi, miso, cs, freq_hz, mode)
}

pub fn off() {
    hal::spi_off();
}

pub fn status() -> SpiStatus {
    hal::spi_status()
}

pub fn set_loopback(enable: bool) -> Result<(), &'static str> {
    hal::spi_set_loopback(enable)
}

pub fn transfer(tx: &[u8], rx: &mut [u8]) -> Result<(), &'static str> {
    if tx.is_empty() || tx.len() != rx.len() || tx.len() > MAX_TRANSFER_BYTES {
        return Err("SPI transfer length must be 1..256 bytes");
    }
    hal::spi_transfer(tx, rx)
}

pub fn transfer_hex(tx_hex: &str) -> Result<String, &'static str> {
    let tx = parse_hex_bytes(tx_hex)?;
    if tx.is_empty() || tx.len() > MAX_TRANSFER_BYTES {
        return Err("SPI transfer length must be 1..256 bytes");
    }
    let mut rx = vec![0u8; tx.len()];
    hal::spi_transfer(&tx, &mut rx)?;
    Ok(format_hex(&rx))
}

pub fn write_hex(tx_hex: &str) -> Result<usize, &'static str> {
    let tx = parse_hex_bytes(tx_hex)?;
    if tx.is_empty() || tx.len() > MAX_TRANSFER_BYTES {
        return Err("SPI write length must be 1..256 bytes");
    }
    let mut rx = vec![0u8; tx.len()];
    hal::spi_transfer(&tx, &mut rx)?;
    Ok(tx.len())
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
