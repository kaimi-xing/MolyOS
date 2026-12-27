//! Persistent SPI Flash Key-Value store (`kv`) with CRC32 integrity verification.
//!
//! Stores configuration pairs (baud rates, node IDs, sensor calibration, thresholds)
//! inside the board's dedicated NVS Flash sector so data survives `reboot` and
//! complete power loss.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::hal;
use crate::sync::IrqSpinLock;

const KV_MAGIC: u32 = 0x4D4F_4C59; // "MOLY"
const KV_VERSION: u16 = 1;
const SECTOR_SIZE: usize = 4096;
const HEADER_SIZE: usize = 16;
const MAX_KEY_LEN: usize = 64;
const MAX_VAL_LEN: usize = 256;

static STORE: IrqSpinLock<BTreeMap<String, String>> = IrqSpinLock::new(BTreeMap::new());

fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

/// Load persisted key-value pairs from Flash at boot (ignores blank/unformatted sector).
pub fn init() -> usize {
    let (base, size) = hal::flash_kv_region();
    if size < SECTOR_SIZE as u32 {
        return 0;
    }

    let mut buf = vec![0u8; SECTOR_SIZE];
    if hal::flash_read(base, &mut buf).is_err() {
        return 0;
    }

    let magic = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    let version = u16::from_le_bytes([buf[4], buf[5]]);
    let count = u16::from_le_bytes([buf[6], buf[7]]) as usize;
    let data_len = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]) as usize;
    let stored_crc = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]);

    if magic != KV_MAGIC || version != KV_VERSION || data_len > SECTOR_SIZE - HEADER_SIZE {
        return 0;
    }

    let payload = &buf[HEADER_SIZE..HEADER_SIZE + data_len];
    if crc32(payload) != stored_crc {
        return 0;
    }

    let mut map = BTreeMap::new();
    let mut pos = 0usize;
    for _ in 0..count {
        if pos + 3 > payload.len() {
            break;
        }
        let klen = payload[pos] as usize;
        let vlen = u16::from_le_bytes([payload[pos + 1], payload[pos + 2]]) as usize;
        pos += 3;
        if pos + klen + vlen > payload.len() {
            break;
        }
        if let (Ok(k), Ok(v)) = (
            core::str::from_utf8(&payload[pos..pos + klen]),
            core::str::from_utf8(&payload[pos + klen..pos + klen + vlen]),
        ) {
            map.insert(String::from(k), String::from(v));
        }
        pos += klen + vlen;
    }

    let loaded = map.len();
    *STORE.lock() = map;
    loaded
}

fn flush_to_flash(map: &BTreeMap<String, String>) -> Result<usize, &'static str> {
    let geo = hal::flash_geometry().ok_or("Flash KV unsupported on this board")?;
    if geo.sector_size as usize != SECTOR_SIZE || geo.write_align > 4 {
        return Err("unsupported Flash geometry for KV store");
    }
    let (base, size) = hal::flash_kv_region();
    if size < SECTOR_SIZE as u32 {
        return Err("no Flash KV partition available on this board");
    }

    let mut payload = Vec::new();
    for (k, v) in map {
        let kb = k.as_bytes();
        let vb = v.as_bytes();
        if payload.len() + 3 + kb.len() + vb.len() > SECTOR_SIZE - HEADER_SIZE {
            return Err("Flash KV sector full (max 4 KiB)");
        }
        payload.push(kb.len() as u8);
        payload.extend_from_slice(&(vb.len() as u16).to_le_bytes());
        payload.extend_from_slice(kb);
        payload.extend_from_slice(vb);
    }

    let checksum = crc32(&payload);
    let mut sector = vec![0xFFu8; SECTOR_SIZE];
    sector[0..4].copy_from_slice(&KV_MAGIC.to_le_bytes());
    sector[4..6].copy_from_slice(&KV_VERSION.to_le_bytes());
    sector[6..8].copy_from_slice(&(map.len() as u16).to_le_bytes());
    sector[8..12].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    sector[12..16].copy_from_slice(&checksum.to_le_bytes());
    sector[HEADER_SIZE..HEADER_SIZE + payload.len()].copy_from_slice(&payload);

    // Write only the used 4-byte-aligned prefix after erasing the 4 KiB sector
    let write_len = ((HEADER_SIZE + payload.len()) + 3) & !3;
    hal::flash_erase_sector(base)?;
    hal::flash_write(base, &sector[..write_len])?;
    Ok(write_len)
}

pub fn set(key: &str, val: &str) -> Result<(), &'static str> {
    if key.is_empty() || key.len() > MAX_KEY_LEN {
        return Err("KV key length must be 1..64 bytes");
    }
    if val.len() > MAX_VAL_LEN {
        return Err("KV value length must be <= 256 bytes");
    }
    let mut snapshot = STORE.lock().clone();
    snapshot.insert(String::from(key), String::from(val));
    flush_to_flash(&snapshot)?;
    *STORE.lock() = snapshot;
    Ok(())
}

pub fn get(key: &str) -> Option<String> {
    STORE.lock().get(key).cloned()
}

pub fn del(key: &str) -> Result<bool, &'static str> {
    let mut snapshot = STORE.lock().clone();
    let existed = snapshot.remove(key).is_some();
    if existed {
        flush_to_flash(&snapshot)?;
        *STORE.lock() = snapshot;
    }
    Ok(existed)
}

pub fn clear() -> Result<(), &'static str> {
    let empty = BTreeMap::new();
    flush_to_flash(&empty)?;
    STORE.lock().clear();
    Ok(())
}

pub fn list() -> Vec<(String, String)> {
    STORE
        .lock()
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}
