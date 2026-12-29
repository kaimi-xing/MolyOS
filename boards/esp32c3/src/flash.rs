//! ESP32-C3 SPI Flash driver using official mask-ROM SPI Flash & ICache APIs.
//!
//! 4 MiB SPI Flash partition map (`0x0000_0000 .. 0x0040_0000`, matches `partitions.csv`):
//! - Bootloader & partition table (`0x0000_0000 .. 0x0000_9000`, 36 KiB)
//! - `NVS KV` (`0x0000_9000 .. 0x0000_F000`, 24 KiB = 6 x 4 KiB rotating COW sectors, preserved across upgrades)
//! - `otadata` (`0x0000_F000 .. 0x0001_1000`, 8 KiB = 2 x 4 KiB ESP-IDF ping-pong OTA metadata)
//! - `ota_0` Kernel Slot A (`0x0002_0000 .. 0x0019_0000`, 1,472 KiB)
//! - `ota_1` Kernel Slot B (`0x0019_0000 .. 0x0030_0000`, 1,472 KiB)
//! - `MolyFS v2` (`0x0030_0000 .. 0x0040_0000`, 1,024 KiB = 64 x 16 KiB slots)
//!
//! All writes are strictly confined to `NVS KV` and `MolyFS` so bootloader,
//! partition table, and kernel slots can never be overwritten. All cache-suspended
//! ROM calls run from `.iram.text`.

const NVS_BASE: u32 = 0x0000_9000;
const NVS_SIZE: u32 = 0x0000_6000; // 24 KiB (6 sectors of 4 KiB)
const FS_BASE: u32 = 0x0030_0000;
const FS_SIZE: u32 = 0x0010_0000; // 1,024 KiB (256 sectors = 64 x 16 KiB slots)
const SECTOR_SIZE: u32 = 4096;

// ESP32-C3 mask ROM function addresses (`esp32c3.rom.ld`)
const ROM_CACHE_SUSPEND_ICACHE: usize = 0x4000_0524;
const ROM_CACHE_RESUME_ICACHE: usize = 0x4000_0528;
const ROM_SPIFLASH_ERASE_SECTOR: usize = 0x4000_0128;
const ROM_SPIFLASH_WRITE: usize = 0x4000_012C;
const ROM_SPIFLASH_READ: usize = 0x4000_0130;

pub fn geometry() -> moly_core::hal::FlashGeometry {
    moly_core::hal::FlashGeometry {
        sector_size: SECTOR_SIZE,
        write_align: 4,
        erased_byte: 0xFF,
    }
}

pub fn kv_region() -> (u32, u32) {
    (NVS_BASE, NVS_SIZE)
}

pub fn fs_region() -> (u32, u32) {
    (FS_BASE, FS_SIZE)
}

fn validate_range(offset: u32, len: u32) -> Result<(), &'static str> {
    let end = offset.checked_add(len).ok_or("Flash address overflow")?;
    let in_nvs = offset >= NVS_BASE && end <= NVS_BASE + NVS_SIZE;
    let in_fs = offset >= FS_BASE && end <= FS_BASE + FS_SIZE;
    if !in_nvs && !in_fs {
        return Err("Flash access outside protected NVS/MolyFS partitions");
    }
    if (offset & 3) != 0 || (len & 3) != 0 {
        return Err("Flash offset and length must be 4-byte aligned");
    }
    Ok(())
}

#[inline(never)]
#[link_section = ".iram.text"]
unsafe fn iram_flash_read(addr: u32, dst: *mut u32, len: u32) -> i32 {
    let suspend: extern "C" fn() -> u32 = core::mem::transmute(ROM_CACHE_SUSPEND_ICACHE);
    let resume: extern "C" fn(u32) = core::mem::transmute(ROM_CACHE_RESUME_ICACHE);
    let spi_read: extern "C" fn(u32, *mut u32, u32) -> i32 =
        core::mem::transmute(ROM_SPIFLASH_READ);

    let autoload = suspend();
    let res = spi_read(addr, dst, len);
    resume(autoload);
    res
}

#[inline(never)]
#[link_section = ".iram.text"]
unsafe fn iram_flash_erase_sector(sector: u32) -> i32 {
    let suspend: extern "C" fn() -> u32 = core::mem::transmute(ROM_CACHE_SUSPEND_ICACHE);
    let resume: extern "C" fn(u32) = core::mem::transmute(ROM_CACHE_RESUME_ICACHE);
    let spi_erase: extern "C" fn(u32) -> i32 = core::mem::transmute(ROM_SPIFLASH_ERASE_SECTOR);

    let autoload = suspend();
    let res = spi_erase(sector);
    resume(autoload);
    res
}

#[inline(never)]
#[link_section = ".iram.text"]
unsafe fn iram_flash_write(addr: u32, src: *const u32, len: u32) -> i32 {
    let suspend: extern "C" fn() -> u32 = core::mem::transmute(ROM_CACHE_SUSPEND_ICACHE);
    let resume: extern "C" fn(u32) = core::mem::transmute(ROM_CACHE_RESUME_ICACHE);
    let spi_write: extern "C" fn(u32, *const u32, u32) -> i32 =
        core::mem::transmute(ROM_SPIFLASH_WRITE);

    let autoload = suspend();
    let res = spi_write(addr, src, len);
    resume(autoload);
    res
}

pub fn read(offset: u32, buf: &mut [u8]) -> Result<(), &'static str> {
    validate_range(offset, buf.len() as u32)?;
    if ((buf.as_ptr() as usize) & 3) != 0 {
        return Err("Flash read buffer must be 4-byte aligned in DRAM");
    }
    let saved = moly_arch_riscv32::irq_save_disable();
    let rc = unsafe { iram_flash_read(offset, buf.as_mut_ptr() as *mut u32, buf.len() as u32) };
    moly_arch_riscv32::irq_restore(saved);
    if rc == 0 {
        Ok(())
    } else {
        Err("ESP32-C3 ROM SPIFlash read failed")
    }
}

pub fn erase_sector(offset: u32) -> Result<(), &'static str> {
    if (offset & (SECTOR_SIZE - 1)) != 0 {
        return Err("Flash erase offset must be 4 KiB sector-aligned");
    }
    validate_range(offset, SECTOR_SIZE)?;
    let sector = offset / SECTOR_SIZE;
    let saved = moly_arch_riscv32::irq_save_disable();
    let rc = unsafe { iram_flash_erase_sector(sector) };
    moly_arch_riscv32::irq_restore(saved);
    if rc == 0 {
        Ok(())
    } else {
        Err("ESP32-C3 ROM SPIFlash erase failed")
    }
}

pub fn write(offset: u32, data: &[u8]) -> Result<(), &'static str> {
    validate_range(offset, data.len() as u32)?;
    if ((data.as_ptr() as usize) & 3) != 0 {
        return Err("Flash write buffer must be 4-byte aligned in DRAM");
    }
    let saved = moly_arch_riscv32::irq_save_disable();
    let rc = unsafe { iram_flash_write(offset, data.as_ptr() as *const u32, data.len() as u32) };
    moly_arch_riscv32::irq_restore(saved);
    if rc == 0 {
        Ok(())
    } else {
        Err("ESP32-C3 ROM SPIFlash write failed")
    }
}

// ---------------------------------------------------------------------------
// Dedicated OTA-Only Flash Primitives (Strictly Confined to `otadata` & `ota_0`/`ota_1`)
// ---------------------------------------------------------------------------

pub const OTADATA_BASE: u32 = 0x0000_F000;
pub const OTADATA_SIZE: u32 = 0x0000_2000; // 2 x 4 KiB ping-pong sectors
pub const OTA0_BASE: u32 = 0x0002_0000;
pub const OTA1_BASE: u32 = 0x0019_0000;
pub const OTA_SLOT_SIZE: u32 = 0x0017_0000; // 1,472 KiB per slot

fn validate_ota_range(offset: u32, len: u32) -> Result<(), &'static str> {
    let end = offset.checked_add(len).ok_or("OTA Flash address overflow")?;
    let in_otadata = offset >= OTADATA_BASE && end <= OTADATA_BASE + OTADATA_SIZE;
    let in_ota0 = offset >= OTA0_BASE && end <= OTA0_BASE + OTA_SLOT_SIZE;
    let in_ota1 = offset >= OTA1_BASE && end <= OTA1_BASE + OTA_SLOT_SIZE;
    if !in_otadata && !in_ota0 && !in_ota1 {
        return Err("OTA Flash access outside protected otadata/ota_0/ota_1 partitions");
    }
    if (offset & 3) != 0 || (len & 3) != 0 {
        return Err("OTA Flash offset and length must be 4-byte aligned");
    }
    Ok(())
}

pub fn ota_read(offset: u32, buf: &mut [u8]) -> Result<(), &'static str> {
    validate_ota_range(offset, buf.len() as u32)?;
    if ((buf.as_ptr() as usize) & 3) != 0 {
        return Err("OTA Flash read buffer must be 4-byte aligned in DRAM");
    }
    let saved = moly_arch_riscv32::irq_save_disable();
    let rc = unsafe { iram_flash_read(offset, buf.as_mut_ptr() as *mut u32, buf.len() as u32) };
    moly_arch_riscv32::irq_restore(saved);
    if rc == 0 { Ok(()) } else { Err("ESP32-C3 ROM SPIFlash OTA read failed") }
}

pub fn ota_erase_sector(offset: u32) -> Result<(), &'static str> {
    if (offset & (SECTOR_SIZE - 1)) != 0 {
        return Err("OTA Flash erase offset must be 4 KiB aligned");
    }
    validate_ota_range(offset, SECTOR_SIZE)?;
    let sector = offset / SECTOR_SIZE;
    let saved = moly_arch_riscv32::irq_save_disable();
    let rc = unsafe { iram_flash_erase_sector(sector) };
    moly_arch_riscv32::irq_restore(saved);
    if rc == 0 { Ok(()) } else { Err("ESP32-C3 ROM SPIFlash OTA erase failed") }
}

pub fn ota_write(offset: u32, data: &[u8]) -> Result<(), &'static str> {
    validate_ota_range(offset, data.len() as u32)?;
    if ((data.as_ptr() as usize) & 3) != 0 {
        return Err("OTA Flash write buffer must be 4-byte aligned in DRAM");
    }
    let saved = moly_arch_riscv32::irq_save_disable();
    let rc = unsafe { iram_flash_write(offset, data.as_ptr() as *const u32, data.len() as u32) };
    moly_arch_riscv32::irq_restore(saved);
    if rc == 0 { Ok(()) } else { Err("ESP32-C3 ROM SPIFlash OTA write failed") }
}
