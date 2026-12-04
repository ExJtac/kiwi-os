//! Inspect both copies of a standard GPT, and add two entries without mounting
//! existing partitions or rewriting the protective MBR.
use super::{
    boot_option::Partition, layout, platform::Target, verify, write_sector, Payload, SECTOR,
};
use crate::disk::{crc, u32_at, u64_at, KIWI_DATA};
use core::fmt::Write;

const ENTRY: usize = 128;
const ENTRIES: usize = 128;
const TABLE_BYTES: usize = ENTRY * ENTRIES;
const TABLE_SECTORS: u64 = (TABLE_BYTES / SECTOR) as u64;
const LABEL_BOOT: &str = "Kiwi boot";
const LABEL_DATA: &str = "Kiwi files";
type Result<T> = core::result::Result<T, &'static str>;

#[derive(Clone, Copy)]
struct Header {
    first: u64,
    last: u64,
    disk: [u8; 16],
    checksum: u32,
}

pub enum GptCopy {
    Primary,
    Backup,
}

pub struct Table {
    header: Header,
    capacity_end: u64,
    bytes: [u8; TABLE_BYTES],
}

#[derive(Clone, Copy)]
pub struct Placement {
    pub offset: u64,
    pub first: u64,
    pub last: u64,
    slots: [usize; 2],
}

impl Table {
    pub fn inspect(target: Target<'_>, buffer: &mut [u8]) -> Result<Self> {
        if target.last <= TABLE_SECTORS * 2 + 2 {
            return Err("Drive is too small for two GPT copies.");
        }
        target.read(0, &mut buffer[..SECTOR])?;
        check_protective_mbr(target.last, &buffer[..SECTOR])?;
        let primary = read_header(target, buffer, 1, target.last, 2)?;
        let backup = read_header(target, buffer, target.last, 1, target.last - TABLE_SECTORS)?;
        if primary.disk != backup.disk
            || primary.first != backup.first
            || primary.last != backup.last
            || primary.checksum != backup.checksum
        {
            return Err("Primary and backup partition tables disagree. No changes were made.");
        }
        target.read(2, &mut buffer[..TABLE_BYTES])?;
        target.read(
            target.last - TABLE_SECTORS,
            &mut buffer[TABLE_BYTES..TABLE_BYTES * 2],
        )?;
        if crc(&buffer[..TABLE_BYTES]) != primary.checksum
            || buffer[..TABLE_BYTES] != buffer[TABLE_BYTES..TABLE_BYTES * 2]
        {
            return Err(
                "Partition table copies are damaged or do not match. No changes were made.",
            );
        }
        let table = Self {
            header: primary,
            capacity_end: target.last,
            bytes: buffer[..TABLE_BYTES].try_into().unwrap(),
        };
        table.validate_entries()?;
        Ok(table)
    }

    fn validate_entries(&self) -> Result<()> {
        for (index, entry) in self.iter() {
            if unused(entry) {
                if entry.iter().any(|byte| *byte != 0) {
                    return Err("An unused partition entry contains unexpected data.");
                }
                continue;
            }
            let (start, end) = bounds(entry);
            if start < self.header.first
                || start > end
                || end > self.header.last
                || zero(&entry[16..32])
                || self.iter().take(index).any(|(_, previous)| {
                    let (left, right) = bounds(previous);
                    !unused(previous)
                        && (entry[16..32] == previous[16..32] || start <= right && left <= end)
                })
            {
                return Err(
                    "The disk has overlapping partitions or invalid partition identifiers.",
                );
            }
        }
        Ok(())
    }

    fn iter(&self) -> impl Iterator<Item = (usize, &[u8])> {
        self.bytes.chunks_exact(ENTRY).enumerate()
    }

    pub fn describe(&self, mut out: impl Write) {
        for (number, entry) in self.iter().filter(|(_, entry)| !unused(entry)) {
            let (first, last) = bounds(entry);
            let _ = write!(out, "  Partition {} ({first} to {last}) ", number + 1);
            let name = entry[56..128]
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
            for unit in name.take_while(|unit| *unit != 0) {
                let ch = char::from_u32(u32::from(unit))
                    .filter(|ch| ch.is_ascii_graphic() || *ch == ' ');
                let _ = out.write_char(ch.unwrap_or('?'));
            }
            let _ = writeln!(out);
        }
    }

    pub fn placement(&self, payload: &Payload) -> Result<Placement> {
        if self
            .iter()
            .any(|(_, entry)| entry[..16] == KIWI_DATA || label(entry, LABEL_BOOT))
        {
            return Err(
                "Kiwi partitions already exist. Use boot-entry repair for a completed install.",
            );
        }
        let mut available = self
            .iter()
            .filter(|(_, entry)| unused(entry))
            .map(|(slot, _)| slot);
        let slots = [available.next(), available.next()];
        let [Some(esp), Some(data)] = slots else {
            return Err("The GPT has fewer than two empty partition entries.");
        };
        let need = payload.data_end - payload.esp_start + 1;
        let mut first = align(self.header.first.max(payload.esp_start));
        loop {
            let last = first + need - 1;
            if last > self.header.last {
                return Err("There is no single unallocated range large enough for Kiwi.");
            }
            let overlap = self
                .iter()
                .filter(|(_, entry)| !unused(entry))
                .filter_map(|(_, entry)| {
                    let (left, right) = bounds(entry);
                    (first <= right && left <= last).then_some(right)
                })
                .max();
            if let Some(end) = overlap {
                first = align(end + 1);
                continue;
            }
            return Ok(Placement {
                offset: first - payload.esp_start,
                first,
                last,
                slots: [esp, data],
            });
        }
    }

    pub fn unchanged(&self, target: Target<'_>, buffer: &mut [u8]) -> Result<()> {
        target.read(0, &mut buffer[..SECTOR])?;
        check_protective_mbr(target.last, &buffer[..SECTOR])?;
        let primary = self.header_bytes(1, self.capacity_end, 2);
        let backup_start = self.capacity_end - TABLE_SECTORS;
        let backup = self.header_bytes(self.capacity_end, 1, backup_start);
        verify(
            target,
            [
                (1, primary.as_slice()),
                (self.capacity_end, backup.as_slice()),
            ],
            buffer,
        )
        .map_err(|_| "Partition headers changed while awaiting confirmation.")?;
        self.compare_entries(target, 2, buffer)?;
        self.compare_entries(target, backup_start, buffer)
    }

    fn compare_entries(&self, target: Target<'_>, at: u64, buffer: &mut [u8]) -> Result<()> {
        target.read(at, &mut buffer[..TABLE_BYTES])?;
        if self.bytes != buffer[..TABLE_BYTES] {
            return Err("Partition entries changed or could not be verified.");
        }
        Ok(())
    }

    pub fn add(&mut self, payload: &Payload, placement: Placement, seed: u64) -> Result<Partition> {
        let [esp, data] = placement.slots;
        let id = layout::uuid(seed, 1);
        let data_id = layout::uuid(seed, 2);
        if self
            .iter()
            .any(|(_, entry)| entry[16..32] == id || entry[16..32] == data_id)
        {
            return Err("Could not choose distinct Kiwi partition identifiers.");
        }
        let esp_end = placement.offset + payload.esp_end;
        layout::entry(
            &mut self.bytes[esp * ENTRY..][..ENTRY],
            layout::EFI,
            id,
            placement.first,
            esp_end,
            LABEL_BOOT,
        );
        layout::entry(
            &mut self.bytes[data * ENTRY..][..ENTRY],
            KIWI_DATA,
            data_id,
            placement.offset + payload.data_start,
            placement.last,
            LABEL_DATA,
        );
        self.header.checksum = crc(&self.bytes);
        Ok(Partition {
            number: (esp + 1) as u32,
            start: placement.first,
            end: esp_end,
            id,
        })
    }

    pub fn publish(
        &self,
        target: Target<'_>,
        placement: Placement,
        copy: GptCopy,
        buffer: &mut [u8],
    ) -> Result<()> {
        let (at, alternate, start) = match copy {
            GptCopy::Backup => (self.capacity_end, 1, self.capacity_end - TABLE_SECTORS),
            GptCopy::Primary => (1, self.capacity_end, 2),
        };
        let header = self.header_bytes(at, alternate, start);
        let [first, second] = placement.slots.map(|slot| slot * ENTRY / SECTOR);
        let sector_write = |sector: usize, buffer: &mut [u8]| {
            let offset = sector * SECTOR;
            write_sector(
                target,
                start + sector as u64,
                &self.bytes[offset..offset + SECTOR],
                buffer,
            )
        };
        sector_write(first, buffer)?;
        if first != second {
            sector_write(second, buffer)?;
        }
        target.flush()?;
        self.compare_entries(target, start, buffer)?;
        write_sector(target, at, &header, buffer)?;
        target.flush()?;
        verify(target, [(at, header.as_slice())], buffer)
    }

    pub fn kiwi_boot(&self, payload: &Payload) -> Result<(Partition, u64)> {
        let mut esps = self
            .iter()
            .filter(|(_, entry)| entry[..16] == layout::EFI && label(entry, LABEL_BOOT));
        let Some((slot, esp)) = esps.next() else {
            return Err("No Kiwi boot partition was found.");
        };
        if esps.next().is_some() {
            return Err("More than one candidate Kiwi boot partition was found.");
        }
        let (start, end) = bounds(esp);
        let offset = start
            .checked_sub(payload.esp_start)
            .ok_or("Unexpected Kiwi partition geometry.")?;
        if end != offset + payload.esp_end
            || self
                .iter()
                .filter(|(_, entry)| entry[..16] == KIWI_DATA)
                .map(|(_, entry)| bounds(entry))
                .ne(core::iter::once((
                    offset + payload.data_start,
                    offset + payload.data_end,
                )))
        {
            return Err("Kiwi's expected boot and files partitions could not be identified.");
        }
        Ok((
            Partition {
                number: (slot + 1) as u32,
                start,
                end,
                id: esp[16..32].try_into().unwrap(),
            },
            offset,
        ))
    }

    fn header_bytes(&self, at: u64, alternate: u64, start: u64) -> [u8; SECTOR] {
        let mut sector = [0; SECTOR];
        sector[..8].copy_from_slice(b"EFI PART");
        layout::put32(&mut sector, 8, 0x0001_0000);
        layout::put32(&mut sector, 12, 92);
        layout::put64(&mut sector, 24, at);
        layout::put64(&mut sector, 32, alternate);
        layout::put64(&mut sector, 40, self.header.first);
        layout::put64(&mut sector, 48, self.header.last);
        sector[56..72].copy_from_slice(&self.header.disk);
        layout::put64(&mut sector, 72, start);
        layout::put32(&mut sector, 80, ENTRIES as u32);
        layout::put32(&mut sector, 84, ENTRY as u32);
        layout::put32(&mut sector, 88, self.header.checksum);
        let checksum = crc(&sector[..92]);
        layout::put32(&mut sector, 16, checksum);
        sector
    }
}

fn read_header(
    target: Target<'_>,
    buffer: &mut [u8],
    at: u64,
    opposite: u64,
    start: u64,
) -> Result<Header> {
    let bytes = &mut buffer[..SECTOR];
    target.read(at, bytes)?;
    let first = u64_at(bytes, 40);
    let last = u64_at(bytes, 48);
    if &bytes[..8] != b"EFI PART"
        || u32_at(bytes, 8) != 0x0001_0000
        || u32_at(bytes, 12) != 92
        || !zero(&bytes[20..24])
        || !zero(&bytes[92..])
        || u64_at(bytes, 24) != at
        || u64_at(bytes, 32) != opposite
        || first < 2 + TABLE_SECTORS
        || last < first
        || last >= target.last - TABLE_SECTORS
        || zero(&bytes[56..72])
        || u64_at(bytes, 72) != start
        || u32_at(bytes, 80) != ENTRIES as u32
        || u32_at(bytes, 84) != ENTRY as u32
    {
        return Err("The disk uses an unsupported or invalid GPT layout. No changes were made.");
    }
    let found = u32_at(bytes, 16);
    bytes[16..20].fill(0);
    if found != crc(&bytes[..92]) {
        return Err("A GPT header failed its checksum. No changes were made.");
    }
    Ok(Header {
        first,
        last,
        disk: bytes[56..72].try_into().unwrap(),
        checksum: u32_at(bytes, 88),
    })
}

fn check_protective_mbr(last: u64, bytes: &[u8]) -> Result<()> {
    if bytes[510..512] != [0x55, 0xaa]
        || bytes[446] != 0
        || bytes[450] != 0xee
        || u32_at(bytes, 454) != 1
        || u64::from(u32_at(bytes, 458)) != last
        || !zero(&bytes[462..510])
    {
        return Err(
            "Install alongside requires a standard GPT. Legacy and hybrid layouts are refused.",
        );
    }
    Ok(())
}

fn align(value: u64) -> u64 {
    value.div_ceil(2048) * 2048
}

fn bounds(entry: &[u8]) -> (u64, u64) {
    (u64_at(entry, 32), u64_at(entry, 40))
}

fn label(entry: &[u8], value: &str) -> bool {
    entry[56..128]
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|unit| *unit != 0)
        .eq(value.encode_utf16())
}

fn unused(entry: &[u8]) -> bool {
    zero(&entry[..16])
}

fn zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}
