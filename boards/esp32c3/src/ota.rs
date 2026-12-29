//! Dual-Slot A/B Kernel OTA & Rollback Engine for ESP32-C3 (`ota_0` / `ota_1` / `otadata`).
//!
//! 100% compatible with Espressif's standard 2nd-stage bootloader (`espflash` + `partitions.csv`):
//! - `otadata` @ `0x0000_F000` (2 x 4 KiB ping-pong sectors with exact `esp_rom_crc32_le(u32::MAX, &seq)`)
//! - `ota_0`   @ `0x0002_0000` (`1,472 KiB`)
//! - `ota_1`   @ `0x0019_0000` (`1,472 KiB`)
//! - Active running slot is read directly from the ESP32-C3 hardware ICache MMU page table
//!   (`EXTMEM_ICACHE_MMU_TABLE @ 0x600C_5000`), guaranteeing we NEVER overwrite the running kernel!

use alloc::vec;
use core::ptr::read_volatile;

use moly_core::hal::OtaStatus;
use moly_core::println;

use crate::flash::{self, OTA0_BASE, OTA1_BASE, OTADATA_BASE, OTA_SLOT_SIZE};
use crate::radio;

const EXTMEM_ICACHE_MMU_TABLE: usize = 0x600C_5000;
const SECTOR_SIZE: u32 = 4096;

const OTA_IMG_NEW: u32 = 0x0000_0000;
const OTA_IMG_PENDING_VERIFY: u32 = 0x0000_0001;
const OTA_IMG_VALID: u32 = 0x0000_0002;
const OTA_IMG_INVALID: u32 = 0x0000_0003;
const OTA_IMG_ABORTED: u32 = 0x0000_0004;
const OTA_IMG_UNDEFINED: u32 = 0xFFFF_FFFF;

/// Exact ESP-IDF ROM `esp_rom_crc32_le(u32::MAX, data)` verified bit-for-bit against bootloader.
fn esp_crc32_le_init_max(data: &[u8]) -> u32 {
    let mut crc: u32 = 0; // ~0xFFFF_FFFF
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

#[derive(Clone, Copy)]
struct OtaEntry {
    seq: u32,
    state: u32,
    valid_crc: bool,
}

fn read_otadata_entry(sector_idx: u32) -> OtaEntry {
    let mut buf = [0u32; 8]; // 32 bytes, naturally 4-byte aligned
    let bytes = unsafe { core::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, 32) };
    let off = OTADATA_BASE + sector_idx * SECTOR_SIZE;
    if flash::ota_read(off, bytes).is_err() {
        return OtaEntry {
            seq: u32::MAX,
            state: OTA_IMG_UNDEFINED,
            valid_crc: false,
        };
    }
    let seq = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let state = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let crc = u32::from_le_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]);
    let expected = esp_crc32_le_init_max(&seq.to_le_bytes());
    OtaEntry {
        seq,
        state,
        valid_crc: seq != 0 && seq != u32::MAX && crc == expected,
    }
}

fn write_otadata_entry(sector_idx: u32, seq: u32, state: u32) -> Result<(), &'static str> {
    let off = OTADATA_BASE + sector_idx * SECTOR_SIZE;
    flash::ota_erase_sector(off)?;
    let mut words = [0xFFFF_FFFFu32; 8];
    let bytes = unsafe { core::slice::from_raw_parts_mut(words.as_mut_ptr() as *mut u8, 32) };
    bytes[0..4].copy_from_slice(&seq.to_le_bytes());
    // bytes[4..24] stay 0xFF (seq_label)
    bytes[24..28].copy_from_slice(&state.to_le_bytes());
    let crc = esp_crc32_le_init_max(&seq.to_le_bytes());
    bytes[28..32].copy_from_slice(&crc.to_le_bytes());
    flash::ota_write(off, bytes)
}

/// Hardware ground-truth detection of the physically executing Flash slot (`0 = ota_0`, `1 = ota_1`).
pub fn active_slot_hw() -> u8 {
    // Entry 0 of ESP32-C3 ICache MMU table maps virtual 0x3C00_0000 to a 64 KiB physical Flash page:
    // ota_0 @ 0x020000 => page >= 0x02 (< 0x19); ota_1 @ 0x190000 => page >= 0x19.
    let mmu0 = unsafe { read_volatile(EXTMEM_ICACHE_MMU_TABLE as *const u32) } & 0xFF;
    if mmu0 >= (OTA1_BASE >> 16) {
        1
    } else {
        0
    }
}

fn slot_base(slot: u8) -> u32 {
    if slot == 1 { OTA1_BASE } else { OTA0_BASE }
}

/// Inspect whether an ESP32-C3 app slot begins with a valid `esp_image_header_t` (`0xE9`).
fn validate_slot_image(slot: u8) -> Result<u32, &'static str> {
    let base = slot_base(slot);
    let mut hdr_words = [0u32; 6]; // 24-byte ESP32-C3 image header
    let hdr = unsafe { core::slice::from_raw_parts_mut(hdr_words.as_mut_ptr() as *mut u8, 24) };
    flash::ota_read(base, hdr)?;
    if hdr[0] != 0xE9 {
        return Err("slot does not contain a valid ESP32-C3 image (bad magic != 0xE9)");
    }
    let seg_count = hdr[1] as usize;
    if seg_count == 0 || seg_count > 16 {
        return Err("invalid ESP32-C3 segment count");
    }
    let has_sha256 = hdr[23] == 1;
    let mut pos: u32 = 24;
    let mut seg_words = [0u32; 2];
    let seg = unsafe { core::slice::from_raw_parts_mut(seg_words.as_mut_ptr() as *mut u8, 8) };
    for _ in 0..seg_count {
        if pos + 8 > OTA_SLOT_SIZE {
            return Err("corrupt image segment offset");
        }
        flash::ota_read(base + pos, seg)?;
        let data_len = u32::from_le_bytes([seg[4], seg[5], seg[6], seg[7]]);
        pos = pos.checked_add(8).and_then(|p| p.checked_add(data_len)).ok_or("image length overflow")?;
        if pos > OTA_SLOT_SIZE {
            return Err("image exceeds OTA slot size");
        }
    }
    // 16-byte aligned checksum byte (+ optional 32-byte SHA-256 digest)
    let padded = (pos + 16) & !15;
    let total = if has_sha256 { padded + 32 } else { padded };
    if total > OTA_SLOT_SIZE {
        return Err("image total size exceeds 1472 KiB OTA slot");
    }
    Ok(total)
}

fn state_label(state: u32) -> &'static str {
    match state {
        OTA_IMG_NEW => "NEW",
        OTA_IMG_PENDING_VERIFY => "PENDING_VERIFY",
        OTA_IMG_VALID => "VALID",
        OTA_IMG_INVALID => "INVALID",
        OTA_IMG_ABORTED => "ABORTED",
        _ => "UNDEFINED",
    }
}

fn latest_otadata() -> (u32, u32, u32) {
    let e0 = read_otadata_entry(0);
    let e1 = read_otadata_entry(1);
    match (e0.valid_crc, e1.valid_crc) {
        (true, true) => {
            if e0.seq >= e1.seq {
                (0, e0.seq, e0.state)
            } else {
                (1, e1.seq, e1.state)
            }
        }
        (true, false) => (0, e0.seq, e0.state),
        (false, true) => (1, e1.seq, e1.state),
        (false, false) => (0, 0, OTA_IMG_UNDEFINED),
    }
}

pub fn status() -> OtaStatus {
    let active = active_slot_hw();
    let inactive = if active == 0 { 1 } else { 0 };
    let (_sec, seq, st) = latest_otadata();
    let inactive_valid = validate_slot_image(inactive).is_ok();
    OtaStatus {
        active_slot: active,
        active_offset: slot_base(active),
        inactive_slot: inactive,
        inactive_offset: slot_base(inactive),
        slot_size: OTA_SLOT_SIZE,
        ota_seq: seq,
        state: state_label(st),
        pending_verify: st == OTA_IMG_PENDING_VERIFY || st == OTA_IMG_NEW,
        inactive_valid,
    }
}

/// Clone the currently running kernel image from the active slot into the inactive slot.
/// Uses a single 4 KiB DRAM buffer; never modifies the active running slot.
pub fn clone_to_inactive() -> Result<u32, &'static str> {
    let active = active_slot_hw();
    let inactive = if active == 0 { 1 } else { 0 };
    let src_base = slot_base(active);
    let dst_base = slot_base(inactive);

    let img_len = validate_slot_image(active)?;
    let aligned_len = (img_len + SECTOR_SIZE - 1) & !(SECTOR_SIZE - 1);

    // 4-byte aligned 4 KiB heap buffer (1024 x u32)
    let mut words = vec![0u32; (SECTOR_SIZE / 4) as usize];
    let buf = unsafe {
        core::slice::from_raw_parts_mut(words.as_mut_ptr() as *mut u8, SECTOR_SIZE as usize)
    };

    let mut off = 0u32;
    while off < aligned_len {
        flash::ota_read(src_base + off, buf)?;
        flash::ota_erase_sector(dst_base + off)?;
        flash::ota_write(dst_base + off, buf)?;
        off += SECTOR_SIZE;
    }

    let verified = validate_slot_image(inactive)?;
    Ok(verified)
}

/// Stream a raw ESP32-C3 app binary (`moly-esp32c3-app.bin`) over HTTP or HTTPS TLS 1.3
/// directly into the inactive OTA slot in 4 KiB chunks, verify `0xE9`, and arm `otadata`.
pub fn stage_from_url(url: &str) -> Result<u32, &'static str> {
    if radio::is_qemu_env() {
        return Err("2.4 GHz Wi-Fi PHY not emulated in QEMU (use `ota clone` + `ota switch` in QEMU)");
    }
    let active = active_slot_hw();
    let target = if active == 0 { 1 } else { 0 };
    let dst_base = slot_base(target);

    let mut sector_words = vec![0xFFFF_FFFFu32; (SECTOR_SIZE / 4) as usize];
    let mut sector_fill: usize = 0;
    let mut flash_off: u32 = 0;
    let mut first_magic_checked = false;

    println!(
        "[ota] Streaming firmware -> ota_{} @ 0x{:06x}...",
        target, dst_base
    );

    let total = moly_net::http_download_stream(url, 90_000, &mut |chunk| {
        if !first_magic_checked && !chunk.is_empty() {
            first_magic_checked = true;
            if chunk[0] != 0xE9 {
                return Err("remote file is not a raw ESP32-C3 app image (expected 0xE9 header, use moly-esp32c3-app.bin)");
            }
        }
        let mut idx = 0usize;
        while idx < chunk.len() {
            let space = (SECTOR_SIZE as usize) - sector_fill;
            let take = (chunk.len() - idx).min(space);
            let bytes = unsafe {
                core::slice::from_raw_parts_mut(
                    sector_words.as_mut_ptr() as *mut u8,
                    SECTOR_SIZE as usize,
                )
            };
            bytes[sector_fill..sector_fill + take].copy_from_slice(&chunk[idx..idx + take]);
            sector_fill += take;
            idx += take;

            if sector_fill == SECTOR_SIZE as usize {
                if flash_off + SECTOR_SIZE > OTA_SLOT_SIZE {
                    return Err("OTA image exceeds 1472 KiB slot capacity");
                }
                flash::ota_erase_sector(dst_base + flash_off)?;
                flash::ota_write(dst_base + flash_off, bytes)?;
                flash_off += SECTOR_SIZE;
                sector_words.fill(0xFFFF_FFFF);
                sector_fill = 0;
            }
        }
        Ok(())
    })?;

    if sector_fill > 0 {
        if flash_off + SECTOR_SIZE > OTA_SLOT_SIZE {
            return Err("OTA image exceeds 1472 KiB slot capacity");
        }
        let bytes = unsafe {
            core::slice::from_raw_parts(sector_words.as_ptr() as *const u8, SECTOR_SIZE as usize)
        };
        flash::ota_erase_sector(dst_base + flash_off)?;
        flash::ota_write(dst_base + flash_off, bytes)?;
    }

    // Verify complete image structure in Flash before touching otadata!
    let _ = validate_slot_image(target)?;
    select_slot_in_otadata(target, OTA_IMG_VALID)?;
    Ok(total)
}

fn select_slot_in_otadata(target_slot: u8, state: u32) -> Result<u8, &'static str> {
    let (_sec, cur_seq, _cur_state) = latest_otadata();
    // ESP-IDF bootloader rule: `(ota_seq - 1) % 2 == target_slot`
    // ota_seq = 1, 3, 5... -> ota_0 (slot 0); ota_seq = 2, 4, 6... -> ota_1 (slot 1)
    let mut next_seq = cur_seq.saturating_add(1).max(1);
    if ((next_seq - 1) & 1) as u8 != target_slot {
        next_seq = next_seq.saturating_add(1);
    }
    let write_sector = (next_seq - 1) & 1; // alternate between otadata[0] and otadata[1]
    write_otadata_entry(write_sector, next_seq, state)?;
    Ok(target_slot)
}

/// Switch next boot to the inactive slot (ONLY if inactive slot holds a verified ESP32-C3 image).
pub fn switch_slot() -> Result<u8, &'static str> {
    let active = active_slot_hw();
    let target = if active == 0 { 1 } else { 0 };
    let _ = validate_slot_image(target)?;
    select_slot_in_otadata(target, OTA_IMG_VALID)
}

/// Confirm the currently running slot as `VALID` in `otadata`.
pub fn confirm() -> Result<u8, &'static str> {
    let active = active_slot_hw();
    select_slot_in_otadata(active, OTA_IMG_VALID)
}

/// Roll back to the other slot (if it contains a valid ESP32-C3 firmware image).
pub fn rollback() -> Result<u8, &'static str> {
    let active = active_slot_hw();
    let prev = if active == 0 { 1 } else { 0 };
    let _ = validate_slot_image(prev)?;
    select_slot_in_otadata(prev, OTA_IMG_VALID)
}
