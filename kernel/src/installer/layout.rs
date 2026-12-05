use super::SECTOR;
use crate::disk::{self, KIWI_DATA};
use core::cmp::Ordering;

const MAGIC: &[u8; 8] = b"KIWIIMG3";
const JOURNAL: &[u8; 8] = b"KIWIINS3";
const HEADER: usize = 48;
const RECORD: usize = 8 + SECTOR;
pub const JOURNAL_LBA: u64 = 128;
const GPT_SECTORS: u64 = 32;
pub const EFI: [u8; 16] = [
    0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b,
];
const EMPTY: [u8; SECTOR] = [0; SECTOR];

pub struct Payload {
    records: &'static [u8],
    pub esp_start: u64,
    pub esp_end: u64,
    pub data_start: u64,
    pub data_end: u64,
    checksum: u32,
}

impl Payload {
    pub fn parse(bytes: &'static [u8]) -> Option<Self> {
        if bytes.len() < HEADER || &bytes[..8] != MAGIC {
            return None;
        }
        let records = &bytes[HEADER..];
        let count = disk::u32_at(bytes, 40) as usize;
        let checksum = disk::u32_at(bytes, 44);
        if count.checked_mul(RECORD)? != records.len()
            || count == 0
            || disk::crc(records) != checksum
        {
            return None;
        }
        let payload = Self {
            records,
            checksum,
            esp_start: disk::u64_at(bytes, 8),
            esp_end: disk::u64_at(bytes, 16),
            data_start: disk::u64_at(bytes, 24),
            data_end: disk::u64_at(bytes, 32),
        };
        if payload.esp_start <= JOURNAL_LBA
            || payload.esp_start >= payload.esp_end
            || payload.esp_end.checked_add(1)? != payload.data_start
            || payload.data_start >= payload.data_end
        {
            return None;
        }
        let mut previous = payload.esp_start - 1;
        for (lba, bytes) in payload.sectors() {
            if lba <= previous
                || lba > payload.data_start + 1
                || (lba == payload.data_start + 1 && !bytes.starts_with(b"KIWIFILE"))
            {
                return None;
            }
            previous = lba;
        }
        if payload.find(payload.esp_start).is_none()
            || !payload.find(payload.data_start)?.starts_with(b"KIWIFS01")
        {
            return None;
        }
        Some(payload)
    }

    pub fn sectors(&self) -> impl Iterator<Item = (u64, &'static [u8])> + '_ {
        self.records
            .chunks_exact(RECORD)
            .map(|record| (disk::u64_at(record, 0), &record[8..]))
    }

    pub fn find(&self, lba: u64) -> Option<&'static [u8]> {
        let mut low = 0;
        let mut high = self.records.len() / RECORD;
        while low < high {
            let middle = low + (high - low) / 2;
            let record = &self.records[middle * RECORD..][..RECORD];
            match disk::u64_at(record, 0).cmp(&lba) {
                Ordering::Equal => return Some(&record[8..]),
                Ordering::Less => low = middle + 1,
                Ordering::Greater => high = middle,
            }
        }
        None
    }

    pub fn fits(&self, last: u64) -> bool {
        last.checked_sub(GPT_SECTORS + 1)
            .is_some_and(|end| end >= self.data_end)
    }
}

pub struct Layout {
    last: u64,
    pub mbr: [u8; SECTOR],
    pub primary: [u8; SECTOR],
    pub backup: [u8; SECTOR],
    pub entries: [u8; SECTOR],
    pub journal: [u8; SECTOR],
}

impl Layout {
    pub fn new(payload: &Payload, last: u64, seed: u64) -> Self {
        let mut mbr = EMPTY;
        mbr[446 + 1..446 + 8].copy_from_slice(&[0, 2, 0, 0xee, 0xff, 0xff, 0xff]);
        put32(&mut mbr, 454, 1);
        put32(&mut mbr, 458, last as u32);
        mbr[510..].copy_from_slice(&[0x55, 0xaa]);

        let mut entries = EMPTY;
        entry(
            &mut entries[..128],
            EFI,
            uuid(seed, 1),
            payload.esp_start,
            payload.esp_end,
            "Kiwi boot",
        );
        entry(
            &mut entries[128..256],
            KIWI_DATA,
            uuid(seed, 2),
            payload.data_start,
            payload.data_end,
            "Kiwi files",
        );
        let mut checksum = disk::Crc::new();
        checksum.add(&entries);
        for _ in 1..GPT_SECTORS {
            checksum.add(&EMPTY);
        }
        let table_checksum = checksum.finish();

        let mut primary = EMPTY;
        primary[..8].copy_from_slice(b"EFI PART");
        put32(&mut primary, 8, 0x0001_0000);
        put32(&mut primary, 12, 92);
        put64(&mut primary, 40, 34);
        put64(&mut primary, 48, last - GPT_SECTORS - 1);
        primary[56..72].copy_from_slice(&uuid(seed, 0));
        put32(&mut primary, 80, 128);
        put32(&mut primary, 84, 128);
        put32(&mut primary, 88, table_checksum);
        let mut backup = primary;
        fill_header(&mut primary, 1, last, 2);
        fill_header(&mut backup, last, 1, last - GPT_SECTORS);

        let mut journal = EMPTY;
        journal[..8].copy_from_slice(JOURNAL);
        put64(&mut journal, 8, last);
        put64(&mut journal, 16, seed);
        put32(&mut journal, 24, payload.checksum);
        put64(&mut journal, 28, payload.esp_start);
        put64(&mut journal, 36, payload.esp_end);
        put64(&mut journal, 44, payload.data_start);
        put64(&mut journal, 52, payload.data_end);
        let journal_checksum = disk::crc(&journal[..60]);
        put32(&mut journal, 60, journal_checksum);
        Self {
            last,
            mbr,
            primary,
            backup,
            entries,
            journal,
        }
    }

    pub fn backup_entries(&self) -> u64 {
        self.last - GPT_SECTORS
    }

    pub fn populated_metadata(&self, marker: bool) -> [(u64, &[u8]); 6] {
        [
            (0, &self.mbr),
            (1, &self.primary),
            (2, &self.entries),
            (JOURNAL_LBA, if marker { &self.journal } else { &EMPTY }),
            (self.backup_entries(), &self.entries),
            (self.last, &self.backup),
        ]
    }

    pub fn resume(payload: &Payload, last: u64, sector: &[u8]) -> Option<Self> {
        let layout = Self::new(payload, last, disk::u64_at(sector, 16));
        (sector == layout.journal).then_some(layout)
    }
}

pub fn entry(bytes: &mut [u8], kind: [u8; 16], id: [u8; 16], start: u64, end: u64, label: &str) {
    bytes[..16].copy_from_slice(&kind);
    bytes[16..32].copy_from_slice(&id);
    put64(bytes, 32, start);
    put64(bytes, 40, end);
    for (index, unit) in label.encode_utf16().enumerate() {
        bytes[56 + index * 2..58 + index * 2].copy_from_slice(&unit.to_le_bytes());
    }
}

pub fn uuid(seed: u64, index: u64) -> [u8; 16] {
    // GPT identifiers need distinct values, not cryptographic secrecy.
    fn mix(mut value: u64) -> u64 {
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }
    let mut id = [0; 16];
    id[..8].copy_from_slice(&mix(seed.wrapping_add(index * 2 + 1)).to_le_bytes());
    id[8..].copy_from_slice(&mix(seed.wrapping_add(index * 2 + 2)).to_le_bytes());
    id[7] = (id[7] & 0x0f) | 0x40;
    id[8] = (id[8] & 0x3f) | 0x80;
    id
}

fn fill_header(header: &mut [u8], at: u64, other: u64, table: u64) {
    put64(header, 24, at);
    put64(header, 32, other);
    put64(header, 72, table);
    let checksum = disk::crc(&header[..92]);
    put32(header, 16, checksum);
}

pub fn put32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

pub fn put64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}
