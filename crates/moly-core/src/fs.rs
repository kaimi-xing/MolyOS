//! `MolyFS v2` — Power-loss-safe, CRC32-verified on-chip SPI Flash file system.
//!
//! FROZEN PROTOCOL — Copy-on-write multi-slot `write_extent()` commit-header-last
//! ordering, `invalidate_extent()`, and 3-pass descending-`seq` `init()` mount
//! recovery are bounded model-checked by `specs/tla/MolyFSv2Crash.tla`. Any
//! change to extent allocation, commit ordering, or mount passes MUST update
//! and re-verify `specs/tla/verify.sh`.
//!
//! Designed for zero-reflash IoT development (upload/download/autorun `.moly`
//! scripts, compiled Rust `.mapp` binaries, and persistent sensor CSV logs):
//! - Divides the board's Flash FS partition (1,024 KiB on ESP32-C3) into 16 KiB
//!   allocation slots (64 slots total).
//! - Supports contiguous multi-slot extents (`1..=4` slots = up to 65,408 B per
//!   file) so small scripts consume only 1 slot while heavy Rust `.mapp` apps or
//!   data logs seamlessly span up to 4 contiguous slots.
//! - Copy-on-write atomic overwrites with a full multi-slot occupancy bitmap:
//!   streams the new revision (`seq + 1`) into a disjoint contiguous free run in
//!   4 KiB sector chunks (only 4 KiB peak RAM scratch!) and commits the 128 B
//!   CRC32 header LAST before invalidating all slots of the replaced revision.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::hal;
use crate::sync::{IrqSpinLock, TaskMutex};

pub const SLOT_SIZE: usize = 16 * 1024; // 4 x 4 KiB SPI Flash sectors
pub const MAX_SPAN_SLOTS: usize = 4; // Up to 4 contiguous slots (~64 KiB) per file
pub const SECTOR_SIZE: usize = 4096;
pub const HEADER_SIZE: usize = 128;
pub const MAX_FILE_SIZE: usize = MAX_SPAN_SLOTS * SLOT_SIZE - HEADER_SIZE; // 65,408 bytes
pub const MAX_NAME_LEN: usize = 48;

pub const FLAG_AUTORUN: u16 = 0x0001;
pub const FLAG_BINARY: u16 = 0x0002;

const MFS_MAGIC: u32 = 0x4D46_5332; // "MFS2"
const MFS_VERSION: u16 = 2;

/// Number of contiguous 16 KiB slots required for a file of `size` bytes (`1..=4`).
pub const fn slots_for_size(size: usize) -> usize {
    let total = HEADER_SIZE + size;
    let s = (total + SLOT_SIZE - 1) / SLOT_SIZE;
    if s == 0 {
        1
    } else {
        s
    }
}

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub name: String,
    pub size: usize,
    pub flags: u16,
    pub crc32: u32,
    pub seq: u32,
    pub slot: usize,
    pub span: usize,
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
    pub file_count: usize,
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

    /// Build a zero-allocation stack occupancy bitmask covering ALL slots (`slot..slot+span`).
    /// Supports up to 256 slots (4 MiB MolyFS partition) without allocating under `FS.lock()`.
    fn occupied_mask(&self) -> [u64; 4] {
        let mut mask = [0u64; 4];
        let limit = self.max_slots.min(256);
        for e in &self.entries {
            let end = e.slot.saturating_add(e.span).min(limit);
            for s in e.slot..end {
                mask[s >> 6] |= 1u64 << (s & 63);
            }
        }
        mask
    }

    /// Find `need` contiguous unoccupied slots (100% disjoint from all live extents, zero heap alloc).
    fn find_free_run(&self, need: usize) -> Option<usize> {
        let limit = self.max_slots.min(256);
        if need == 0 || need > limit {
            return None;
        }
        let occ = self.occupied_mask();
        let mut run_start = 0usize;
        let mut run_len = 0usize;
        for idx in 0..limit {
            let used = (occ[idx >> 6] & (1u64 << (idx & 63))) != 0;
            if !used {
                if run_len == 0 {
                    run_start = idx;
                }
                run_len += 1;
                if run_len >= need {
                    return Some(run_start);
                }
            } else {
                run_len = 0;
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

fn parse_header(hdr: &[u8], slot: usize, max_slots: usize) -> Option<FileEntry> {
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
    let span = hdr[21] as usize;
    if data_len > MAX_FILE_SIZE || name_len == 0 || name_len > MAX_NAME_LEN {
        return None;
    }
    if span == 0 || span > MAX_SPAN_SLOTS || span != slots_for_size(data_len) {
        return None;
    }
    if slot.saturating_add(span) > max_slots {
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
        span,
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
    out[21] = entry.span as u8;
    out[22] = 0;
    out[23] = 0;
    out[24..24 + nb.len()].copy_from_slice(nb);
}

/// Stream-read a file's payload from Flash in 4 KiB chunks (4 KiB peak scratch RAM).
fn read_extent_payload(slot_off: u32, size: usize) -> Result<Vec<u8>, &'static str> {
    if size == 0 {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(size);
    let mut chunk_words = vec![0u32; SECTOR_SIZE / 4];
    let chunk_bytes = unsafe {
        core::slice::from_raw_parts_mut(chunk_words.as_mut_ptr() as *mut u8, SECTOR_SIZE)
    };

    let mut rem = size;
    let mut flash_off = slot_off + HEADER_SIZE as u32;
    while rem > 0 {
        let take = rem.min(SECTOR_SIZE);
        let aligned = (take + 3) & !3;
        hal::flash_read(flash_off, &mut chunk_bytes[..aligned])?;
        out.extend_from_slice(&chunk_bytes[..take]);
        flash_off += take as u32;
        rem -= take;
    }
    Ok(out)
}

/// Erase the header sector of EVERY slot in `start_slot..start_slot+span` so no
/// stale or ghost headers can remain anywhere in an invalidated/deleted extent.
fn invalidate_extent(base: u32, start_slot: usize, span: usize) -> Result<(), &'static str> {
    for s in 0..span {
        let off = base + ((start_slot + s) as u32) * (SLOT_SIZE as u32);
        hal::flash_erase_sector(off)?;
    }
    Ok(())
}

/// Stream-write an extent in 4 KiB sector chunks (only 4 KiB scratch RAM even for 64 KiB files).
/// Erases all required sectors first, writes payload sectors 1..N, writes sector 0 payload,
/// and commits the 128 B CRC32 header LAST so mid-write power loss never leaves a corrupt file.
fn write_extent(slot_off: u32, entry: &FileEntry, data: &[u8]) -> Result<(), &'static str> {
    let total_raw = HEADER_SIZE + data.len();
    let sectors_needed = (total_raw + SECTOR_SIZE - 1) / SECTOR_SIZE;

    // Erase all 4 KiB sectors to be written (automatically covers every slot header in `0..entry.span`)
    for s in 0..sectors_needed {
        hal::flash_erase_sector(slot_off + (s as u32) * (SECTOR_SIZE as u32))?;
    }

    let mut sec_words = vec![0xFFFF_FFFFu32; SECTOR_SIZE / 4];
    let sec_buf = unsafe {
        core::slice::from_raw_parts_mut(sec_words.as_mut_ptr() as *mut u8, SECTOR_SIZE)
    };

    // 1. Write payload bytes residing in sectors 1..sectors_needed
    let first_sec_cap = SECTOR_SIZE - HEADER_SIZE;
    if data.len() > first_sec_cap {
        let mut data_pos = first_sec_cap;
        let mut sec_idx = 1usize;
        while data_pos < data.len() {
            let take = (data.len() - data_pos).min(SECTOR_SIZE);
            let aligned = (take + 3) & !3;
            sec_buf[..aligned].fill(0xFF);
            sec_buf[..take].copy_from_slice(&data[data_pos..data_pos + take]);
            hal::flash_write(
                slot_off + (sec_idx as u32) * (SECTOR_SIZE as u32),
                &sec_buf[..aligned],
            )?;
            data_pos += take;
            sec_idx += 1;
        }
    }

    // 2. Write payload bytes residing in sector 0 ([HEADER_SIZE..])
    let sec0_data_len = data.len().min(first_sec_cap);
    if sec0_data_len > 0 {
        let aligned = (sec0_data_len + 3) & !3;
        sec_buf[..aligned].fill(0xFF);
        sec_buf[..sec0_data_len].copy_from_slice(&data[..sec0_data_len]);
        hal::flash_write(slot_off + HEADER_SIZE as u32, &sec_buf[..aligned])?;
    }

    // 3. Commit 128 B CRC32 header LAST at sector 0 offset 0
    encode_header(entry, &mut sec_buf[..HEADER_SIZE]);
    hal::flash_write(slot_off, &sec_buf[..HEADER_SIZE])?;
    Ok(())
}

/// Zero-stack-scratch insertion sort by filename (avoids Rust's 4 KiB driftsort frame).
fn sort_entries_by_name(entries: &mut [FileEntry]) {
    for i in 1..entries.len() {
        let mut j = i;
        while j > 0 && entries[j].name < entries[j - 1].name {
            entries.swap(j, j - 1);
            j -= 1;
        }
    }
}

/// Zero-stack-scratch insertion sort by `seq` descending (newest revision first).
fn sort_entries_by_seq_desc(entries: &mut [FileEntry]) {
    for i in 1..entries.len() {
        let mut j = i;
        while j > 0 && entries[j].seq > entries[j - 1].seq {
            entries.swap(j, j - 1);
            j -= 1;
        }
    }
}

/// Mount `MolyFS v2` at boot by scanning all 16 KiB slots and verifying payload CRC32.
///
/// Uses a 3-pass sequence-ordered mount:
/// 1. Collect all slots whose `MFS2` header and full extent payload pass CRC32.
/// 2. Sort candidates descending by `seq` and accept only disjoint extents (guaranteeing
///    that continuation-slot bytes can never masquerade as headers, and interrupted COW
///    duplicates always resolve to the newest revision).
/// 3. Invalidate stale/corrupt slots strictly outside every accepted live extent.
pub fn init() -> FsStats {
    let empty_stats = FsStats {
        base: 0,
        total_bytes: 0,
        file_count: 0,
        max_slots: 0,
        used_slots: 0,
        used_bytes: 0,
    };
    let Some(geo) = hal::flash_geometry() else {
        *FS.lock() = FsInner::empty();
        return empty_stats;
    };
    if geo.sector_size as usize != SECTOR_SIZE || geo.write_align > 4 {
        *FS.lock() = FsInner::empty();
        return empty_stats;
    }
    let (base, size) = hal::flash_fs_region();
    let max_slots = (size as usize) / SLOT_SIZE;
    if max_slots == 0 {
        *FS.lock() = FsInner::empty();
        return empty_stats;
    }

    let mut candidates: Vec<FileEntry> = Vec::new();
    let mut corrupt_slots: Vec<usize> = Vec::new();

    let mut hdr_words = [0u32; HEADER_SIZE / 4];
    let hdr_bytes = unsafe {
        core::slice::from_raw_parts_mut(hdr_words.as_mut_ptr() as *mut u8, HEADER_SIZE)
    };

    // Pass 1: Discover all CRC32-verified candidate extents
    for slot in 0..max_slots {
        let off = base + (slot as u32) * (SLOT_SIZE as u32);
        if hal::flash_read(off, hdr_bytes).is_err() {
            continue;
        }
        let Some(entry) = parse_header(hdr_bytes, slot, max_slots) else {
            continue;
        };
        let Ok(payload) = read_extent_payload(off, entry.size) else {
            continue;
        };
        if crc32(&payload) != entry.crc32 {
            corrupt_slots.push(slot);
            continue;
        }
        candidates.push(entry);
    }

    // Pass 2: Accept highest-`seq` non-overlapping revision per filename
    sort_entries_by_seq_desc(&mut candidates);
    let mut valid: Vec<FileEntry> = Vec::new();
    let mut occupied = vec![false; max_slots];
    let mut stale_extents: Vec<(usize, usize)> = Vec::new();
    let mut max_seq: u32 = 0;

    for entry in candidates {
        if entry.seq > max_seq {
            max_seq = entry.seq;
        }
        let overlaps = (entry.slot..entry.slot + entry.span).any(|s| occupied[s]);
        let dup_name = valid.iter().any(|e| e.name == entry.name);
        if overlaps || dup_name {
            stale_extents.push((entry.slot, entry.span));
            continue;
        }
        for s in entry.slot..entry.slot + entry.span {
            occupied[s] = true;
        }
        valid.push(entry);
    }

    // Pass 3: Reclaim stale/corrupt slots strictly outside any accepted live extent
    for slot in corrupt_slots {
        if !occupied[slot] {
            let _ = hal::flash_erase_sector(base + (slot as u32) * (SLOT_SIZE as u32));
        }
    }
    for (start, span) in stale_extents {
        for s in start..start + span {
            if !occupied[s] {
                let _ = hal::flash_erase_sector(base + (s as u32) * (SLOT_SIZE as u32));
            }
        }
    }

    sort_entries_by_name(&mut valid);

    let used_bytes: usize = valid.iter().map(|e| e.size).sum();
    let used_slots: usize = valid.iter().map(|e| e.span).sum();
    let file_count = valid.len();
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
        file_count,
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
        file_count: inner.entries.len(),
        max_slots: inner.max_slots,
        used_slots: inner.entries.iter().map(|e| e.span).sum(),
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

/// Serializes all Flash-touching MolyFS transactions (`read`/`write`/`append`/
/// `rename`/`delete`/`format`) across preemptible tasks with Priority Inheritance
/// while keeping hardware interrupts ENABLED during slow SPI Flash erase/program.
static FS_TX: TaskMutex<()> = TaskMutex::new(());

pub fn read(name: &str) -> Result<(FileEntry, Vec<u8>), &'static str> {
    let _tx = FS_TX.lock();
    read_tx(name)
}

fn read_tx(name: &str) -> Result<(FileEntry, Vec<u8>), &'static str> {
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
    let data = read_extent_payload(slot_off, entry.size)?;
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

/// Atomically create or overwrite a file in `MolyFS v2` using copy-on-write across contiguous slots.
pub fn write(name: &str, data: &[u8], flags: u16) -> Result<FileEntry, &'static str> {
    let _tx = FS_TX.lock();
    write_tx(name, data, flags)
}

fn write_tx(name: &str, data: &[u8], flags: u16) -> Result<FileEntry, &'static str> {
    validate_name(name)?;
    if data.len() > MAX_FILE_SIZE {
        return Err("file exceeds 65,408-byte MolyFS v2 limit");
    }
    let need_span = slots_for_size(data.len());

    let (base, target_slot, target_off, old_extent, seq) = {
        let inner = FS.lock();
        if inner.max_slots == 0 {
            return Err("MolyFS unsupported on this board (no Flash FS partition)");
        }
        let existing = inner
            .entries
            .iter()
            .find(|e| e.name == name)
            .map(|e| (e.slot, e.span));
        let free_run = inner.find_free_run(need_span);
        match (existing, free_run) {
            (Some((old_slot, old_span)), Some(new_slot)) => (
                inner.base,
                new_slot,
                inner.slot_offset(new_slot),
                Some((old_slot, old_span)),
                inner.next_seq,
            ),
            (Some((old_slot, old_span)), None) if need_span <= old_span => {
                // Disk completely full: safe in-place overwrite when new size fits inside old extent
                let trailing = if old_span > need_span {
                    Some((old_slot + need_span, old_span - need_span))
                } else {
                    None
                };
                (
                    inner.base,
                    old_slot,
                    inner.slot_offset(old_slot),
                    trailing,
                    inner.next_seq,
                )
            }
            (None, Some(new_slot)) => (
                inner.base,
                new_slot,
                inner.slot_offset(new_slot),
                None,
                inner.next_seq,
            ),
            _ => return Err("MolyFS full (not enough contiguous 16 KiB slots)"),
        }
    };

    let entry = FileEntry {
        name: String::from(name),
        size: data.len(),
        flags,
        crc32: crc32(data),
        seq,
        slot: target_slot,
        span: need_span,
    };

    write_extent(target_off, &entry, data)?;

    // Invalidate ALL slots of the replaced revision only AFTER the new extent is committed
    if let Some((old_slot, old_span)) = old_extent {
        let _ = invalidate_extent(base, old_slot, old_span);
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
    let _tx = FS_TX.lock();
    let (entry, data) = read_tx(name)?;
    let new_flags = if enable {
        entry.flags | FLAG_AUTORUN
    } else {
        entry.flags & !FLAG_AUTORUN
    };
    if new_flags == entry.flags {
        return Ok(entry);
    }
    write_tx(name, &data, new_flags)
}

/// Create a file if missing, or append `extra` bytes atomically (preserving existing flags).
pub fn append(name: &str, extra: &[u8]) -> Result<FileEntry, &'static str> {
    validate_name(name)?;
    let _tx = FS_TX.lock();
    match read_tx(name) {
        Ok((entry, mut data)) => {
            if data.len().saturating_add(extra.len()) > MAX_FILE_SIZE {
                return Err("file exceeds 65,408-byte MolyFS v2 limit after append");
            }
            data.extend_from_slice(extra);
            write_tx(name, &data, entry.flags)
        }
        Err("file not found") => write_tx(name, extra, 0),
        Err(e) => Err(e),
    }
}

/// Copy `src` to `dst` atomically (copies flags except clears AUTORUN on copy to avoid accidental duplicate boot).
pub fn copy(src: &str, dst: &str) -> Result<FileEntry, &'static str> {
    validate_name(dst)?;
    if src == dst {
        return Err("source and destination filenames are identical");
    }
    let _tx = FS_TX.lock();
    let (entry, data) = read_tx(src)?;
    write_tx(dst, &data, entry.flags & !FLAG_AUTORUN)
}

/// Rename/move `old_name` to `new_name` atomically (writes new extent first, then deletes old extent).
pub fn rename(old_name: &str, new_name: &str) -> Result<FileEntry, &'static str> {
    validate_name(new_name)?;
    if old_name == new_name {
        return get_entry(old_name).ok_or("file not found");
    }
    let _tx = FS_TX.lock();
    let (entry, data) = read_tx(old_name)?;
    let created = write_tx(new_name, &data, entry.flags)?;
    delete_tx(old_name)?;
    Ok(created)
}

pub fn delete(name: &str) -> Result<(), &'static str> {
    let _tx = FS_TX.lock();
    delete_tx(name)
}

fn delete_tx(name: &str) -> Result<(), &'static str> {
    let (base, slot, span) = {
        let inner = FS.lock();
        let entry = inner
            .entries
            .iter()
            .find(|e| e.name == name)
            .ok_or("file not found")?;
        (inner.base, entry.slot, entry.span)
    };
    invalidate_extent(base, slot, span)?;
    {
        let mut inner = FS.lock();
        if let Some(pos) = inner.entries.iter().position(|e| e.name == name) {
            inner.entries.remove(pos);
        }
    }
    Ok(())
}

pub fn format() -> Result<usize, &'static str> {
    let _tx = FS_TX.lock();
    let (base, extents): (u32, Vec<(usize, usize)>) = {
        let inner = FS.lock();
        let exts = inner.entries.iter().map(|e| (e.slot, e.span)).collect();
        (inner.base, exts)
    };
    let count = extents.len();
    for (slot, span) in extents {
        invalidate_extent(base, slot, span)?;
    }
    {
        let mut inner = FS.lock();
        inner.entries.clear();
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
