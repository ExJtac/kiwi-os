mod gpt;

use crate::disk::{crc, u32_at, u64_at, SECTOR};
use gpt::kiwi_partition;

pub trait Device {
    fn writable(&self) -> bool;
    fn capacity(&self) -> u64;
    fn read(&mut self, sector: u64, out: &mut [u8; SECTOR]) -> Result<(), &'static str>;
    fn write(&mut self, sector: u64, data: &[u8; SECTOR]) -> Result<(), &'static str>;
    fn flush(&mut self) -> Result<(), &'static str>;
}

const FORMAT: &[u8; 8] = b"KIWIFS01";
const FILE: &[u8; 8] = b"KIWIFILE";
pub const MAX_FILES: usize = 8;
const FILES: u64 = MAX_FILES as u64;
const NAME_START: usize = 24;
const NAME_END: usize = 56;
pub const MAX_FILE_BYTES: usize = SECTOR - NAME_END;

/// Fixed-size, single-writer filesystem. Each named file has two sectors.
/// The old sector stays intact until a replacement has been flushed.
pub struct Store<'a> {
    disk: &'a mut dyn Device,
    first: u64,
}

impl<'a> Store<'a> {
    pub fn mount(disk: &'a mut dyn Device) -> Result<Option<Self>, &'static str> {
        let Some(extent) = kiwi_partition(disk)? else {
            return Ok(None);
        };
        if extent.last - extent.first < FILES * 2 {
            return Err("Kiwi data partition is too small");
        }
        let mut header = [0; SECTOR];
        disk.read(extent.first, &mut header)?;
        if &header[..8] != FORMAT || header[8..].iter().any(|&byte| byte != 0) {
            return Err("unrecognized Kiwi data format");
        }
        Ok(Some(Self {
            disk,
            first: extent.first + 1,
        }))
    }

    pub fn writable(&self) -> bool {
        self.disk.writable()
    }

    pub fn list(&mut self) -> Result<[Option<FileInfo>; MAX_FILES], &'static str> {
        let mut files = [None::<FileInfo>; MAX_FILES];
        let mut count = 0;
        for slot in 0..FILES {
            if let Some(record) = self.pair(slot)?.current {
                let mut name = [0; NAME_END - NAME_START];
                name[..record.name().len()].copy_from_slice(record.name());
                if files[..count]
                    .iter()
                    .flatten()
                    .any(|file| file.name == name)
                {
                    return Err("duplicate file name on disk");
                }
                files[count] = Some(FileInfo {
                    name,
                    length: record.name().len(),
                    size: record.contents().len(),
                });
                count += 1;
            }
        }
        Ok(files)
    }

    pub fn read(
        &mut self,
        name: &str,
        output: &mut [u8; MAX_FILE_BYTES],
    ) -> Result<Option<usize>, &'static str> {
        validate_name(name.as_bytes())?;
        for slot in 0..FILES {
            if let Some(record) = self.pair(slot)?.current {
                if record.name() == name.as_bytes() {
                    let contents = record.contents();
                    output[..contents.len()].copy_from_slice(contents);
                    return Ok(Some(contents.len()));
                }
            }
        }
        Ok(None)
    }

    pub fn write(&mut self, name: &str, bytes: &[u8]) -> Result<(), &'static str> {
        validate_name(name.as_bytes())?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err("file exceeds the reference filesystem's capacity");
        }
        let mut empty = None;
        let mut update = None;
        for slot in 0..FILES {
            let pair = self.pair(slot)?;
            if let Some(record) = pair.current {
                if record.name() == name.as_bytes() {
                    let generation = record
                        .generation()
                        .checked_add(1)
                        .ok_or("file generation exhausted")?;
                    if update
                        .replace((slot, pair.replacement, generation))
                        .is_some()
                    {
                        return Err("duplicate file name on disk");
                    }
                }
            } else if empty.is_none() {
                empty = Some((slot, pair.replacement, 1));
            }
        }
        let (slot, copy, generation) = update.or(empty).ok_or("Kiwi data volume is full")?;
        let mut record = [0; SECTOR];
        record[..8].copy_from_slice(FILE);
        record[8..16].copy_from_slice(&generation.to_le_bytes());
        record[20..22].copy_from_slice(&(bytes.len() as u16).to_le_bytes());
        record[22] = name.len() as u8;
        record[NAME_START..NAME_START + name.len()].copy_from_slice(name.as_bytes());
        record[NAME_END..NAME_END + bytes.len()].copy_from_slice(bytes);
        let checksum = crc(&record);
        record[16..20].copy_from_slice(&checksum.to_le_bytes());
        self.disk.write(self.first + slot * 2 + copy, &record)?;
        self.disk.flush()
    }

    fn pair(&mut self, slot: u64) -> Result<Pair, &'static str> {
        let mut first = [0; SECTOR];
        let mut second = [0; SECTOR];
        self.disk.read(self.first + slot * 2, &mut first)?;
        self.disk.read(self.first + slot * 2 + 1, &mut second)?;
        let blank0 = first.iter().all(|&byte| byte == 0);
        let blank1 = second.iter().all(|&byte| byte == 0);
        match (Record::parse(first), Record::parse(second)) {
            (Some(a), Some(b)) => {
                if a.name() != b.name() || a.generation() == b.generation() {
                    return Err("conflicting file copies");
                }
                if a.generation() > b.generation() {
                    Ok(Pair::new(a, 1))
                } else {
                    Ok(Pair::new(b, 0))
                }
            }
            (Some(a), None) => Ok(Pair::new(a, 1)),
            (None, Some(b)) => Ok(Pair::new(b, 0)),
            (None, None) if blank0 || blank1 => Ok(Pair {
                current: None,
                replacement: u64::from(blank0 && !blank1),
            }),
            (None, None) => Err("both copies of a file are corrupt"),
        }
    }
}

fn validate_name(name: &[u8]) -> Result<(), &'static str> {
    if name.is_empty()
        || name.len() > NAME_END - NAME_START
        || name == b"."
        || name == b".."
        || !name
            .iter()
            .all(|&byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    {
        return Err("invalid file name");
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub struct FileInfo {
    name: [u8; NAME_END - NAME_START],
    length: usize,
    pub size: usize,
}

impl FileInfo {
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.length]).unwrap()
    }
}

struct Pair {
    current: Option<Record>,
    replacement: u64,
}

impl Pair {
    fn new(record: Record, replacement: u64) -> Self {
        Self {
            current: Some(record),
            replacement,
        }
    }
}

struct Record([u8; SECTOR]);

impl Record {
    fn parse(mut bytes: [u8; SECTOR]) -> Option<Self> {
        if &bytes[..8] != FILE || u64_at(&bytes, 8) == 0 {
            return None;
        }
        let expected = u32_at(&bytes, 16);
        bytes[16..20].fill(0);
        if crc(&bytes) != expected {
            return None;
        }
        let length = usize::from(u16::from_le_bytes(bytes[20..22].try_into().unwrap()));
        let name_end = NAME_START + usize::from(bytes[22]);
        if length > MAX_FILE_BYTES || name_end > NAME_END {
            return None;
        }
        validate_name(&bytes[NAME_START..name_end]).ok()?;
        Some(Self(bytes))
    }

    fn generation(&self) -> u64 {
        u64_at(&self.0, 8)
    }

    fn name(&self) -> &[u8] {
        &self.0[NAME_START..NAME_START + usize::from(self.0[22])]
    }

    fn contents(&self) -> &[u8] {
        let size = usize::from(u16::from_le_bytes(self.0[20..22].try_into().unwrap()));
        &self.0[NAME_END..NAME_END + size]
    }
}
