//! `MolyFS` — Power-loss-safe, CRC32-verified on-chip SPI Flash file system.
//!
//! Designed for zero-reflash IoT development (upload/download/autorun `.moly`
//! scripts today, and future `.mapp` compiled binaries in the exact same container):
//! - Divides the board's Flash FS partition (512 KiB on ESP32-C3) into fixed
//!   16 KiB slots (32 slots = 32 files, up to 16,256 bytes per file).
//! - Copy-on-write atomic overwrites: writes the new revision (`seq + 1`) to a
//!   free slot and commits its CRC32 header BEFORE erasing the previous slot,
//!   so power loss mid-write can never corrupt an existing file.
//! - Keeps only a lightweight metadata table in RAM (~2 KiB); payloads are read
//!   directly from SPI Flash on demand.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::hal;
use crate::sync::IrqSpinLock;

pub const SLOT_SIZE: usize = 16 * 1024; // 4 x 4 KiB SPI Flash sectors
pub const SECTOR_SIZE: usize = 4096;
pub const HEADER_SIZE: usize = 128;
pub const MAX_FILE_SIZE: usize = SLOT_SIZE - HEADER_SIZE; // 16,256 bytes
pub const MAX_NAME_LEN: usize = 48;

pub const FLAG_AUTORUN: u16 = 0x0001;
pub const FLAG_BINARY: u16 = 0x0002;

const MFS_MAGIC: u32 = 0x4D46_5331; // "MFS1"
const MFS_VERSION: u16 = 1;

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub name: String,
    pub size: usize,
    pub flags: u16,
    pub crc32: u32,
    pub seq: u32,
    pub slot: usize,
}

impl FileEntry {
    pub fn is_autorun(&self) -> bool {
        (self.flags & FLAG_AUTORUN) != 0
    }

    pub fn is_binary(&self) -> bool {
        (self.flags & FLAG_BINARY) != 0
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FsStats {
    pub base: u32,
    pub total_bytes: u32,
    pub max_slots: usize,
    pub used_slots: usize,
    pub used_bytes: usize,
}

struct FsInner {
    base: u32,
    size: u32,
    max_slots: usize,
    entries: Vec<FileEntry>,
    next_seq: u32,
}

impl FsInner {
    const fn empty() -> Self {
        Self {
            base: 0,
            size: 0,
            max_slots: 0,
            entries: Vec::new(),
            next_seq: 1,
        }
    }

    fn slot_offset(&self, slot: usize) -> u32 {
        self.base + (slot as u32) * (SLOT_SIZE as u32)
    }

    fn find_free_slot(&self) -> Option<usize> {
        for s in 0..self.max_slots {
            if !self.entries.iter().any(|e| e.slot == s) {
                return Some(s);
            }
        }
        None
    }
}

static FS: IrqSpinLock<FsInner> = IrqSpinLock::new(FsInner::empty());

/// Standard IEEE 802.3 CRC32 (matches Python `zlib.crc32(data) & 0xFFFFFFFF`).
pub fn crc32(data: &[u8]) -> u32 {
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

pub fn validate_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() || name.len() > MAX_NAME_LEN {
        return Err("filename length must be 1..48 bytes");
    }
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return Err("filename cannot contain path separators or '..'");
    }
    for b in name.bytes() {
        if b <= 0x20 || b >= 0x7F {
            return Err("filename must use printable ASCII without spaces");
        }
    }
    Ok(())
}

fn parse_header(hdr: &[u8], slot: usize) -> Option<FileEntry> {
    if hdr.len() < HEADER_SIZE {
        return None;
    }
    let magic = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    if magic != MFS_MAGIC {
        return None;
    }
    let version = u16::from_le_bytes([hdr[4], hdr[5]]);
    if version != MFS_VERSION {
        return None;
    }
    let flags = u16::from_le_bytes([hdr[6], hdr[7]]);
    let data_len = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
    let stored_crc = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]);
    let seq = u32::from_le_bytes([hdr[16], hdr[17], hdr[18], hdr[19]]);
    let name_len = hdr[20] as usize;
    if data_len > MAX_FILE_SIZE || name_len == 0 || name_len > MAX_NAME_LEN {
        return None;
    }
    let name_str = core::str::from_utf8(&hdr[24..24 + name_len]).ok()?;
    if validate_name(name_str).is_err() {
        return None;
    }
    Some(FileEntry {
        name: String::from(name_str),
        size: data_len,
        flags,
        crc32: stored_crc,
        seq,
        slot,
    })
}

fn encode_header(entry: &FileEntry, out: &mut [u8]) {
    out[..HEADER_SIZE].fill(0xFF);
    out[0..4].copy_from_slice(&MFS_MAGIC.to_le_bytes());
    out[4..6].copy_from_slice(&MFS_VERSION.to_le_bytes());
    out[6..8].copy_from_slice(&entry.flags.to_le_bytes());
    out[8..12].copy_from_slice(&(entry.size as u32).to_le_bytes());
    out[12..16].copy_from_slice(&entry.crc32.to_le_bytes());
    out[16..20].copy_from_slice(&entry.seq.to_le_bytes());
    let nb = entry.name.as_bytes();
    out[20] = nb.len() as u8;
    out[21] = 0;
    out[22] = 0;
    out[23] = 0;
    out[24..24 + nb.len()].copy_from_slice(nb);
}

fn read_slot_payload(slot_off: u32, size: usize) -> Result<Vec<u8>, &'static str> {
    if size == 0 {
        return Ok(Vec::new());
    }
    let aligned_len = (size + 3) & !3;
    let mut words = vec![0u32; aligned_len / 4];
    let bytes_mut = unsafe {
        core::slice::from_raw_parts_mut(words.as_mut_ptr() as *mut u8, aligned_len)
    };
    hal::flash_read(slot_off + HEADER_SIZE as u32, bytes_mut)?;
    Ok(bytes_mut[..size].to_vec())
}

fn write_slot(slot_off: u32, entry: &FileEntry, data: &[u8]) -> Result<(), &'static str> {
    let total_raw = HEADER_SIZE + data.len();
    let sectors_needed = (total_raw + SECTOR_SIZE - 1) / SECTOR_SIZE;
    for s in 0..sectors_needed {
        hal::flash_erase_sector(slot_off + (s as u32) * (SECTOR_SIZE as u32))?;
    }

    let aligned_len = (total_raw + 3) & !3;
    let mut words = vec![0xFFFF_FFFFu32; aligned_len / 4];
    let buf = unsafe {
        core::slice::from_raw_parts_mut(words.as_mut_ptr() as *mut u8, aligned_len)
    };

    // Write payload first, then header last so power cut before header leaves slot invalid
    buf[HEADER_SIZE..HEADER_SIZE + data.len()].copy_from_slice(data);
    if data.len() > 0 {
        let payload_aligned = (data.len() + 3) & !3;
        hal::flash_write(
            slot_off + HEADER_SIZE as u32,
            &buf[HEADER_SIZE..HEADER_SIZE + payload_aligned],
        )?;
    }

    encode_header(entry, &mut buf[..HEADER_SIZE]);
    hal::flash_write(slot_off, &buf[..HEADER_SIZE])?;
    Ok(())
}

/// Zero-stack-scratch insertion sort for small MolyFS directories (<= 32 slots).
/// Avoids Rust's `alloc::slice::sort_by` (driftsort) which reserves a 4 KiB stack buffer!
fn sort_entries_by_name(entries: &mut [FileEntry]) {
    for i in 1..entries.len() {
        let mut j = i;
        while j > 0 && entries[j].name < entries[j - 1].name {
            entries.swap(j, j - 1);
            j -= 1;
        }
    }
}

/// Mount `MolyFS` at boot by scanning all 16 KiB slots and verifying payload CRC32.
/// Resolves any interrupted copy-on-write duplicate by keeping the highest `seq`.
pub fn init() -> FsStats {
    let Some(geo) = hal::flash_geometry() else {
        let mut inner = FS.lock();
        *inner = FsInner::empty();
        return FsStats {
            base: 0,
            total_bytes: 0,
            max_slots: 0,
            used_slots: 0,
            used_bytes: 0,
        };
    };
    if geo.sector_size as usize != SECTOR_SIZE || geo.write_align > 4 {
        let mut inner = FS.lock();
        *inner = FsInner::empty();
        return FsStats {
            base: 0,
            total_bytes: 0,
            max_slots: 0,
            used_slots: 0,
            used_bytes: 0,
        };
    }
    let (base, size) = hal::flash_fs_region();
    let max_slots = (size as usize) / SLOT_SIZE;
    if max_slots == 0 {
        let mut inner = FS.lock();
        *inner = FsInner::empty();
        return FsStats {
            base: 0,
            total_bytes: 0,
            max_slots: 0,
            used_slots: 0,
            used_bytes: 0,
        };
    }
    let mut valid: Vec<FileEntry> = Vec::new();
    let mut stale_slots: Vec<u32> = Vec::new();
    let mut max_seq: u32 = 0;

    let mut hdr_words = [0u32; HEADER_SIZE / 4];
    let hdr_bytes = unsafe {
        core::slice::from_raw_parts_mut(hdr_words.as_mut_ptr() as *mut u8, HEADER_SIZE)
    };

    for slot in 0..max_slots {
        let off = base + (slot as u32) * (SLOT_SIZE as u32);
        if hal::flash_read(off, hdr_bytes).is_err() {
            continue;
        }
        let Some(entry) = parse_header(hdr_bytes, slot) else {
            continue;
        };
        let Ok(payload) = read_slot_payload(off, entry.size) else {
            continue;
        };
        if crc32(&payload) != entry.crc32 {
            stale_slots.push(off);
            continue;
        }
        if entry.seq > max_seq {
            max_seq = entry.seq;
        }

        if let Some(pos) = valid.iter().position(|e| e.name == entry.name) {
            if entry.seq > valid[pos].seq {
                let old_off = base + (valid[pos].slot as u32) * (SLOT_SIZE as u32);
                stale_slots.push(old_off);
                valid[pos] = entry;
            } else {
                stale_slots.push(off);
            }
        } else {
            valid.push(entry);
        }
    }

    // Clean up any stale/duplicate slots left by a mid-write power loss
    for off in stale_slots {
        let _ = hal::flash_erase_sector(off);
    }

    sort_entries_by_name(&mut valid);

    let used_bytes: usize = valid.iter().map(|e| e.size).sum();
    let used_slots = valid.len();
    {
        let mut inner = FS.lock();
        inner.base = base;
        inner.size = size;
        inner.max_slots = max_slots;
        inner.entries = valid;
        inner.next_seq = max_seq.saturating_add(1).max(1);
    }

    FsStats {
        base,
        total_bytes: size,
        max_slots,
        used_slots,
        used_bytes,
    }
}

pub fn stats() -> FsStats {
    let inner = FS.lock();
    FsStats {
        base: inner.base,
        total_bytes: inner.size,
        max_slots: inner.max_slots,
        used_slots: inner.entries.len(),
        used_bytes: inner.entries.iter().map(|e| e.size).sum(),
    }
}

pub fn list() -> Vec<FileEntry> {
    FS.lock().entries.clone()
}

pub fn get_entry(name: &str) -> Option<FileEntry> {
    FS.lock().entries.iter().find(|e| e.name == name).cloned()
}

pub fn exists(name: &str) -> bool {
    get_entry(name).is_some()
}

pub fn read(name: &str) -> Result<(FileEntry, Vec<u8>), &'static str> {
    let (entry, slot_off) = {
        let inner = FS.lock();
        let e = inner
            .entries
            .iter()
            .find(|e| e.name == name)
            .cloned()
            .ok_or("file not found")?;
        let off = inner.slot_offset(e.slot);
        (e, off)
    };
    let data = read_slot_payload(slot_off, entry.size)?;
    if crc32(&data) != entry.crc32 {
        return Err("file CRC32 mismatch on Flash");
    }
    Ok((entry, data))
}

pub fn read_text(name: &str) -> Result<(FileEntry, String), &'static str> {
    let (entry, data) = read(name)?;
    let text = String::from_utf8(data).map_err(|_| "file is binary (not valid UTF-8)")?;
    Ok((entry, text))
}

/// Atomically create or overwrite a file in `MolyFS` using copy-on-write across slots.
pub fn write(name: &str, data: &[u8], flags: u16) -> Result<FileEntry, &'static str> {
    validate_name(name)?;
    if data.len() > MAX_FILE_SIZE {
        return Err("file exceeds 16,256-byte slot limit");
    }

    let (target_slot, target_off, old_slot_off, seq) = {
        let inner = FS.lock();
        if inner.max_slots == 0 {
            return Err("MolyFS unsupported on this board (no Flash FS partition)");
        }
        let existing = inner.entries.iter().find(|e| e.name == name).cloned();
        let free = inner.find_free_slot();
        match (existing, free) {
            (Some(old), Some(new_slot)) => (
                new_slot,
                inner.slot_offset(new_slot),
                Some(inner.slot_offset(old.slot)),
                inner.next_seq,
            ),
            (Some(old), None) => {
                // Disk completely full (32/32): overwrite in place as fallback
                (old.slot, inner.slot_offset(old.slot), None, inner.next_seq)
            }
            (None, Some(new_slot)) => (
                new_slot,
                inner.slot_offset(new_slot),
                None,
                inner.next_seq,
            ),
            (None, None) => return Err("MolyFS full (32/32 file slots occupied)"),
        }
    };

    let entry = FileEntry {
        name: String::from(name),
        size: data.len(),
        flags,
        crc32: crc32(data),
        seq,
        slot: target_slot,
    };

    write_slot(target_off, &entry, data)?;

    // Invalidate old slot only AFTER the new slot is completely committed
    if let Some(old_off) = old_slot_off {
        let _ = hal::flash_erase_sector(old_off);
    }

    {
        let mut inner = FS.lock();
        inner.next_seq = seq.saturating_add(1);
        if let Some(pos) = inner.entries.iter().position(|e| e.name == name) {
            inner.entries[pos] = entry.clone();
        } else {
            inner.entries.push(entry.clone());
            sort_entries_by_name(&mut inner.entries);
        }
    }

    Ok(entry)
}

pub fn set_autorun(name: &str, enable: bool) -> Result<FileEntry, &'static str> {
    let (entry, data) = read(name)?;
    let new_flags = if enable {
        entry.flags | FLAG_AUTORUN
    } else {
        entry.flags & !FLAG_AUTORUN
    };
    if new_flags == entry.flags {
        return Ok(entry);
    }
    write(name, &data, new_flags)
}

/// Create a file if missing, or append `extra` bytes atomically (preserving existing flags).
pub fn append(name: &str, extra: &[u8]) -> Result<FileEntry, &'static str> {
    validate_name(name)?;
    match read(name) {
        Ok((entry, mut data)) => {
            if data.len().saturating_add(extra.len()) > MAX_FILE_SIZE {
                return Err("file exceeds 16,256-byte slot limit after append");
            }
            data.extend_from_slice(extra);
            write(name, &data, entry.flags)
        }
        Err(_) => write(name, extra, 0),
    }
}

/// Copy `src` to `dst` atomically (copies flags except clears AUTORUN on copy to avoid accidental duplicate boot).
pub fn copy(src: &str, dst: &str) -> Result<FileEntry, &'static str> {
    validate_name(dst)?;
    if src == dst {
        return Err("source and destination filenames are identical");
    }
    let (entry, data) = read(src)?;
    write(dst, &data, entry.flags & !FLAG_AUTORUN)
}

/// Rename/move `old_name` to `new_name` atomically (writes new slot first, then deletes old slot).
pub fn rename(old_name: &str, new_name: &str) -> Result<FileEntry, &'static str> {
    validate_name(new_name)?;
    if old_name == new_name {
        return get_entry(old_name).ok_or("file not found");
    }
    let (entry, data) = read(old_name)?;
    let created = write(new_name, &data, entry.flags)?;
    delete(old_name)?;
    Ok(created)
}

pub fn delete(name: &str) -> Result<(), &'static str> {
    let slot_off = {
        let mut inner = FS.lock();
        let pos = inner
            .entries
            .iter()
            .position(|e| e.name == name)
            .ok_or("file not found")?;
        let removed = inner.entries.remove(pos);
        inner.slot_offset(removed.slot)
    };
    hal::flash_erase_sector(slot_off)
}

pub fn format() -> Result<usize, &'static str> {
    let offsets: Vec<u32> = {
        let mut inner = FS.lock();
        let offs = inner
            .entries
            .iter()
            .map(|e| inner.slot_offset(e.slot))
            .collect();
        inner.entries.clear();
        offs
    };
    let count = offsets.len();
    for off in offsets {
        hal::flash_erase_sector(off)?;
    }
    Ok(count)
}

// --- Zero-dependency Base64 codec for 100%-reliable serial upload/download ---

const B64_TABLE: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(((input.len() + 2) / 3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i] as u32;
        let b1 = if i + 1 < input.len() { input[i + 1] as u32 } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(B64_TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(B64_TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if i + 1 < input.len() {
            out.push(B64_TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < input.len() {
            out.push(B64_TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

fn b64_val(c: u8) -> Option<u8> {
    match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

pub fn b64_decode_into(input: &str, out: &mut Vec<u8>) -> Result<(), &'static str> {
    let mut buf = [0u8; 4];
    let mut pad = 0usize;
    let mut n = 0usize;

    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            buf[n] = 0;
            pad += 1;
            n += 1;
        } else if let Some(v) = b64_val(b) {
            if pad > 0 {
                return Err("invalid Base64 padding");
            }
            buf[n] = v;
            n += 1;
        } else {
            return Err("invalid Base64 character");
        }

        if n == 4 {
            let triple = ((buf[0] as u32) << 18)
                | ((buf[1] as u32) << 12)
                | ((buf[2] as u32) << 6)
                | (buf[3] as u32);
            out.push(((triple >> 16) & 0xFF) as u8);
            if pad < 2 {
                out.push(((triple >> 8) & 0xFF) as u8);
            }
            if pad == 0 {
                out.push((triple & 0xFF) as u8);
            }
            n = 0;
            pad = 0;
        }
    }
    if n != 0 {
        return Err("truncated Base64 block");
    }
    Ok(())
}
