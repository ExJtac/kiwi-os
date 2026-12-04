//! Bounded GPT reader for 512-byte-sector disks. Validate both CRCs and the
//! entire primary table before returning the extent of the Kiwi data volume.
use crate::virtio::block::{Block, SECTOR};

use crate::disk::{crc, u32_at, u64_at, Crc, KIWI_DATA};
const ENTRY_SIZE: usize = 128;
const MAX_ENTRIES: usize = 128;

#[derive(Clone, Copy)]
pub struct Extent {
    pub first: u64,
    pub last: u64,
}

pub fn kiwi_partition(disk: &mut Block) -> Result<Option<Extent>, &'static str> {
    let capacity = disk.capacity();
    if capacity < 6 {
        return Ok(None);
    }
    let mut sector = [0; SECTOR];
    disk.read(1, &mut sector)?;
    if &sector[..8] != b"EFI PART" {
        return Ok(None);
    }
    let header_size = u32_at(&sector, 12) as usize;
    if !(92..=SECTOR).contains(&header_size)
        || u32_at(&sector, 8) != 0x0001_0000
        || u32_at(&sector, 20) != 0
        || u64_at(&sector, 24) != 1
        || u64_at(&sector, 32) != capacity - 1
        || sector[56..72].iter().all(|&byte| byte == 0)
    {
        return Err("invalid GPT header");
    }
    let expected_header = u32_at(&sector, 16);
    sector[16..20].fill(0);
    if crc(&sector[..header_size]) != expected_header {
        return Err("GPT header checksum failed");
    }

    let first_usable = u64_at(&sector, 40);
    let last_usable = u64_at(&sector, 48);
    let table_start = u64_at(&sector, 72);
    let count = u32_at(&sector, 80) as usize;
    let expected_entries = u32_at(&sector, 88);
    if count == 0
        || count > MAX_ENTRIES
        || u32_at(&sector, 84) != ENTRY_SIZE as u32
        || first_usable > last_usable
        || last_usable >= capacity - 1
        || table_start < 2
    {
        return Err("unsupported GPT table layout");
    }
    let table_sectors = (count * ENTRY_SIZE).div_ceil(SECTOR) as u64;
    if table_start
        .checked_add(table_sectors)
        .is_none_or(|end| end > first_usable)
        || last_usable
            .checked_add(table_sectors)
            .is_none_or(|end| end >= capacity - 1)
    {
        return Err("GPT table overlaps usable sectors");
    }

    let mut checksum = Crc::new();
    let mut occupied = [Extent { first: 0, last: 0 }; MAX_ENTRIES];
    let mut used = 0;
    let mut kiwi = None;
    for offset in 0..table_sectors {
        disk.read(table_start + offset, &mut sector)?;
        let remaining = count * ENTRY_SIZE - offset as usize * SECTOR;
        let data = &sector[..remaining.min(SECTOR)];
        checksum.add(data);
        for entry in data.chunks_exact(ENTRY_SIZE) {
            if entry[..16].iter().all(|&byte| byte == 0) {
                continue;
            }
            let extent = Extent {
                first: u64_at(entry, 32),
                last: u64_at(entry, 40),
            };
            if extent.first < first_usable
                || extent.last > last_usable
                || extent.first > extent.last
                || entry[16..32].iter().all(|&byte| byte == 0)
                || occupied[..used]
                    .iter()
                    .any(|old| extent.first <= old.last && old.first <= extent.last)
            {
                return Err("GPT contains an invalid or overlapping partition");
            }
            occupied[used] = extent;
            used += 1;
            if entry[..16] == KIWI_DATA && kiwi.replace(extent).is_some() {
                return Err("more than one Kiwi data partition on a disk");
            }
        }
    }
    if checksum.finish() != expected_entries {
        return Err("GPT partition table checksum failed");
    }
    Ok(kiwi)
}
