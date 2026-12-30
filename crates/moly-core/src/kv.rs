//! Power-loss-safe rotating Copy-on-Write (COW) SPI Flash Key-Value store (`kv`)
//! with IEEE CRC32 integrity verification and automatic wear-leveling.
//!
//! Stores configuration pairs (Wi-Fi credentials, node IDs, sensor calibration,
//! TLS pins, thresholds) across all 4 KiB sectors in the board's NVS Flash
//! partition (6 sectors = 24 KiB on ESP32-C3):
//! - Each commit writes the new revision (`seq + 1`) into the NEXT sector
//!   `(active_slot + 1) % num_slots`, writing the payload first and sealing the
//!   20-byte `MKV2` header (covering header metadata + payload via CRC32) LAST.
//! - If power drops during erase or write, the previous active sector remains
//!   100% intact and boot recovery automatically selects the highest valid `seq`.
//! - Seamlessly reads legacy single-sector `MKV1` (`v1.0.0`..`v1.5.0`) records
//!   on upgrade and migrates them to `MKV2` on the next write.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::hal;
use crate::sync::{IrqSpinLock, TaskMutex};

const KV_MAGIC_V1: u32 = 0x4D4F_4C59; // "MOLY" (legacy v1 single-sector)
const KV_VERSION_V1: u16 = 1;
const HEADER_V1_SIZE: usize = 16;

const KV_MAGIC_V2: u32 = 0x4D4B_5632; // "MKV2" (rotating COW with seq + full CRC32)
const KV_VERSION_V2: u16 = 2;
const HEADER_V2_SIZE: usize = 20;

const SECTOR_SIZE: usize = 4096;
const MAX_KEY_LEN: usize = 64;
const MAX_VAL_LEN: usize = 256;

#[derive(Debug, Clone, Copy)]
pub struct KvStats {
    pub base: u32,
    pub total_bytes: u32,
    pub num_slots: usize,
    pub active_slot: Option<usize>,
    pub seq: u32,
    pub key_count: usize,
}

struct KvInner {
    map: BTreeMap<String, String>,
    base: u32,
    total_bytes: u32,
    num_slots: usize,
    active_slot: Option<usize>,
    seq: u32,
}

impl KvInner {
    const fn empty() -> Self {
        Self {
            map: BTreeMap::new(),
            base: 0,
            total_bytes: 0,
            num_slots: 0,
            active_slot: None,
            seq: 0,
        }
    }
}

static STORE: IrqSpinLock<KvInner> = IrqSpinLock::new(KvInner::empty());

fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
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
    crc
}

fn crc32(data: &[u8]) -> u32 {
    !crc32_update(0xFFFF_FFFF, data)
}

fn crc32_two(a: &[u8], b: &[u8]) -> u32 {
    let c = crc32_update(0xFFFF_FFFF, a);
    !crc32_update(c, b)
}

fn decode_entries(payload: &[u8], count: usize) -> BTreeMap<String, String> {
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
    map
}

fn parse_sector_v2(buf: &[u8]) -> Option<(u32, BTreeMap<String, String>)> {
    if buf.len() < HEADER_V2_SIZE {
        return None;
    }
    let magic = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    let version = u16::from_le_bytes([buf[4], buf[5]]);
    let count = u16::from_le_bytes([buf[6], buf[7]]) as usize;
    let data_len = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]) as usize;
    let seq = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]);
    let stored_crc = u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]);

    if magic != KV_MAGIC_V2
        || version != KV_VERSION_V2
        || seq == 0
        || data_len > SECTOR_SIZE - HEADER_V2_SIZE
    {
        return None;
    }

    let payload = &buf[HEADER_V2_SIZE..HEADER_V2_SIZE + data_len];
    if crc32_two(&buf[0..16], payload) != stored_crc {
        return None;
    }

    Some((seq, decode_entries(payload, count)))
}

fn parse_sector_v1(buf: &[u8]) -> Option<BTreeMap<String, String>> {
    if buf.len() < HEADER_V1_SIZE {
        return None;
    }
    let magic = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    let version = u16::from_le_bytes([buf[4], buf[5]]);
    let count = u16::from_le_bytes([buf[6], buf[7]]) as usize;
    let data_len = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]) as usize;
    let stored_crc = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]);

    if magic != KV_MAGIC_V1
        || version != KV_VERSION_V1
        || data_len > SECTOR_SIZE - HEADER_V1_SIZE
    {
        return None;
    }

    let payload = &buf[HEADER_V1_SIZE..HEADER_V1_SIZE + data_len];
    if crc32(payload) != stored_crc {
        return None;
    }

    Some(decode_entries(payload, count))
}

/// Scan all sectors in the board's NVS KV region at boot and mount the newest
/// CRC32-verified revision (`MKV2` highest `seq`, falling back to legacy `MKV1`).
pub fn init() -> usize {
    let (base, size) = hal::flash_kv_region();
    let num_slots = (size as usize) / SECTOR_SIZE;
    if num_slots == 0 {
        *STORE.lock() = KvInner::empty();
        return 0;
    }

    // 4-byte aligned sector scratch buffer required by ESP32-C3 ROM SPIFlash reads
    let mut words = vec![0u32; SECTOR_SIZE / 4];
    let buf = unsafe {
        core::slice::from_raw_parts_mut(words.as_mut_ptr() as *mut u8, SECTOR_SIZE)
    };

    let mut best_slot: Option<usize> = None;
    let mut best_seq: u32 = 0;
    let mut best_is_v2 = false;
    let mut best_map: BTreeMap<String, String> = BTreeMap::new();

    for slot in 0..num_slots {
        let addr = base + (slot as u32) * (SECTOR_SIZE as u32);
        if hal::flash_read(addr, buf).is_err() {
            continue;
        }
        if let Some((seq, map)) = parse_sector_v2(buf) {
            if !best_is_v2 || seq > best_seq {
                best_is_v2 = true;
                best_seq = seq;
                best_slot = Some(slot);
                best_map = map;
            }
        } else if !best_is_v2 && best_slot.is_none() {
            if let Some(map) = parse_sector_v1(buf) {
                best_slot = Some(slot);
                best_seq = 0;
                best_map = map;
            }
        }
    }

    let loaded = best_map.len();
    let mut inner = STORE.lock();
    inner.map = best_map;
    inner.base = base;
    inner.total_bytes = size;
    inner.num_slots = num_slots;
    inner.active_slot = best_slot;
    inner.seq = best_seq;
    loaded
}

fn flush_to_flash(
    map: &BTreeMap<String, String>,
    cur_active: Option<usize>,
    cur_seq: u32,
    purge_others: bool,
) -> Result<(usize, u32, usize), &'static str> {
    let geo = hal::flash_geometry().ok_or("Flash KV unsupported on this board")?;
    if geo.sector_size as usize != SECTOR_SIZE || geo.write_align > 4 {
        return Err("unsupported Flash geometry for KV store");
    }
    let (base, size) = hal::flash_kv_region();
    let num_slots = (size as usize) / SECTOR_SIZE;
    if num_slots == 0 {
        return Err("no Flash KV partition available on this board");
    }

    let mut payload = Vec::new();
    for (k, v) in map {
        let kb = k.as_bytes();
        let vb = v.as_bytes();
        if payload.len() + 3 + kb.len() + vb.len() > SECTOR_SIZE - HEADER_V2_SIZE {
            return Err("Flash KV sector full (max 4 KiB)");
        }
        payload.push(kb.len() as u8);
        payload.extend_from_slice(&(vb.len() as u16).to_le_bytes());
        payload.extend_from_slice(kb);
        payload.extend_from_slice(vb);
    }

    let next_seq = cur_seq.saturating_add(1).max(1);
    let target_slot = if num_slots >= 2 {
        match cur_active {
            Some(s) => (s + 1) % num_slots,
            None => 0,
        }
    } else {
        0
    };
    let target_addr = base + (target_slot as u32) * (SECTOR_SIZE as u32);

    // 4-byte aligned sector buffer so both payload (+20) and header (+0) are word-aligned
    let mut words = vec![0xFFFF_FFFFu32; SECTOR_SIZE / 4];
    let sector = unsafe {
        core::slice::from_raw_parts_mut(words.as_mut_ptr() as *mut u8, SECTOR_SIZE)
    };
    sector[0..4].copy_from_slice(&KV_MAGIC_V2.to_le_bytes());
    sector[4..6].copy_from_slice(&KV_VERSION_V2.to_le_bytes());
    sector[6..8].copy_from_slice(&(map.len() as u16).to_le_bytes());
    sector[8..12].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    sector[12..16].copy_from_slice(&next_seq.to_le_bytes());
    let checksum = crc32_two(&sector[0..16], &payload);
    sector[16..20].copy_from_slice(&checksum.to_le_bytes());
    sector[HEADER_V2_SIZE..HEADER_V2_SIZE + payload.len()].copy_from_slice(&payload);

    let payload_aligned_len = (payload.len() + 3) & !3;
    let total_write_len = HEADER_V2_SIZE + payload_aligned_len;

    // Power-loss-safe COW commit:
    // 1) Erase ONLY the next rotating sector (previous active sector stays 100% intact)
    // 2) Write payload bytes FIRST
    // 3) Seal 20-byte MKV2 header (magic + seq + full CRC32) LAST
    hal::flash_erase_sector(target_addr)?;
    if payload_aligned_len > 0 {
        hal::flash_write(
            target_addr + HEADER_V2_SIZE as u32,
            &sector[HEADER_V2_SIZE..total_write_len],
        )?;
    }
    hal::flash_write(target_addr, &sector[..HEADER_V2_SIZE])?;

    // On explicit `kv clear`, scrub older sectors AFTER committing the empty revision
    // so cleared secrets (e.g., Wi-Fi passwords) do not remain in stale Flash sectors.
    if purge_others && num_slots >= 2 {
        for slot in 0..num_slots {
            if slot != target_slot {
                let addr = base + (slot as u32) * (SECTOR_SIZE as u32);
                let _ = hal::flash_erase_sector(addr);
            }
        }
    }

    Ok((target_slot, next_seq, total_write_len))
}

pub fn stats() -> KvStats {
    let inner = STORE.lock();
    KvStats {
        base: inner.base,
        total_bytes: inner.total_bytes,
        num_slots: inner.num_slots,
        active_slot: inner.active_slot,
        seq: inner.seq,
        key_count: inner.map.len(),
    }
}

/// Serializes MKV2 rotating copy-on-write Flash transactions across preemptible tasks
/// with Priority Inheritance while keeping hardware interrupts ENABLED during Flash I/O.
static KV_TX: TaskMutex<()> = TaskMutex::new(());

pub fn set(key: &str, val: &str) -> Result<(), &'static str> {
    if key.is_empty() || key.len() > MAX_KEY_LEN {
        return Err("KV key length must be 1..64 bytes");
    }
    if val.len() > MAX_VAL_LEN {
        return Err("KV value length must be <= 256 bytes");
    }
    let _tx = KV_TX.lock();
    let (mut snapshot, cur_active, cur_seq) = {
        let inner = STORE.lock();
        (inner.map.clone(), inner.active_slot, inner.seq)
    };
    snapshot.insert(String::from(key), String::from(val));
    let (new_slot, new_seq, _) = flush_to_flash(&snapshot, cur_active, cur_seq, false)?;
    {
        let mut inner = STORE.lock();
        inner.map = snapshot;
        inner.active_slot = Some(new_slot);
        inner.seq = new_seq;
    }
    Ok(())
}

pub fn get(key: &str) -> Option<String> {
    STORE.lock().map.get(key).cloned()
}

pub fn del(key: &str) -> Result<bool, &'static str> {
    let _tx = KV_TX.lock();
    let (mut snapshot, cur_active, cur_seq) = {
        let inner = STORE.lock();
        (inner.map.clone(), inner.active_slot, inner.seq)
    };
    let existed = snapshot.remove(key).is_some();
    if existed {
        let (new_slot, new_seq, _) = flush_to_flash(&snapshot, cur_active, cur_seq, false)?;
        let mut inner = STORE.lock();
        inner.map = snapshot;
        inner.active_slot = Some(new_slot);
        inner.seq = new_seq;
    }
    Ok(existed)
}

pub fn clear() -> Result<(), &'static str> {
    let _tx = KV_TX.lock();
    let (cur_active, cur_seq) = {
        let inner = STORE.lock();
        (inner.active_slot, inner.seq)
    };
    let empty = BTreeMap::new();
    let (new_slot, new_seq, _) = flush_to_flash(&empty, cur_active, cur_seq, true)?;
    {
        let mut inner = STORE.lock();
        inner.map.clear();
        inner.active_slot = Some(new_slot);
        inner.seq = new_seq;
    }
    Ok(())
}

pub fn list() -> Vec<(String, String)> {
    STORE
        .lock()
        .map
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}
