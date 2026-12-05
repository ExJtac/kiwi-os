//! Admit bounded x86-64 static executables without an interpreter.
use crate::x86::memory::{linux::ELF_WINDOW, PAGE};

const PROGRAM_HEADER_SIZE: usize = 56;
const MAX_SEGMENTS: usize = 8;
const READ: u32 = 4;
const WRITE: u32 = 2;
const EXECUTE: u32 = 1;

#[derive(Clone, Copy)]
pub struct Segment {
    pub address: usize,
    pub size: usize,
    pub data: &'static [u8],
    pub writable: bool,
    pub executable: bool,
}

impl Segment {
    pub fn first_page(self) -> usize {
        self.address / PAGE * PAGE
    }

    pub fn end_page(self) -> usize {
        (self.address + self.size).div_ceil(PAGE) * PAGE
    }
}

pub struct Elf {
    segments: [Option<Segment>; MAX_SEGMENTS],
    pub entry: usize,
    pub program_headers: usize,
    pub program_count: usize,
}

impl Elf {
    pub fn parse(bytes: &'static [u8]) -> Result<Self, &'static str> {
        if bytes.len() < 64
            || bytes[..7] != *b"\x7fELF\x02\x01\x01"
            || !matches!(bytes[7], 0 | 3)
            || word(bytes, 16) != 2
            || word(bytes, 18) != 62
            || dword(bytes, 20) != 1
            || word(bytes, 52) != 64
            || usize::from(word(bytes, 54)) != PROGRAM_HEADER_SIZE
        {
            return Err("Kiwi requires a static x86-64 ELF executable.");
        }
        let start = qword(bytes, 32);
        let count = usize::from(word(bytes, 56));
        if !(1..=32).contains(&count) {
            return Err("Unsupported Linux program header count.");
        }
        let end = start
            .checked_add(count * PROGRAM_HEADER_SIZE)
            .ok_or("Linux program header range overflow.")?;
        let headers = bytes
            .get(start..end)
            .ok_or("Incomplete Linux program headers.")?;
        let mut elf = Self {
            segments: [None; MAX_SEGMENTS],
            entry: qword(bytes, 24),
            program_headers: 0,
            program_count: count,
        };
        let mut executable_entry = false;
        for header in headers.chunks_exact(PROGRAM_HEADER_SIZE) {
            match dword(header, 0) {
                1 => {}
                2 | 3 => return Err("Dynamic Linux binaries are outside this pilot."),
                0x6474_e551 if dword(header, 4) & EXECUTE != 0 => {
                    return Err("Kiwi refuses an executable Linux stack.")
                }
                _ => continue,
            }
            let flags = dword(header, 4);
            let offset = qword(header, 8);
            let address = qword(header, 16);
            let file = qword(header, 32);
            let size = qword(header, 40);
            let alignment = qword(header, 48);
            let virt_end = address
                .checked_add(size)
                .ok_or("Linux segment address overflow.")?;
            let file_end = offset
                .checked_add(file)
                .ok_or("Linux segment length overflow.")?;
            let data = bytes
                .get(offset..file_end)
                .ok_or("Truncated Linux load segment.")?;
            if flags & !7 != 0
                || flags & READ == 0
                || flags & (WRITE | EXECUTE) == (WRITE | EXECUTE)
                || size == 0
                || file > size
                || address < ELF_WINDOW.start
                || virt_end > ELF_WINDOW.end
                || address % PAGE != offset % PAGE
                || !alignment.is_power_of_two()
                || alignment > ELF_WINDOW.len()
                || address % alignment != offset % alignment
            {
                return Err("Unsupported Linux segment or page permissions.");
            }
            let segment = Segment {
                address,
                size,
                data,
                writable: flags & WRITE != 0,
                executable: flags & EXECUTE != 0,
            };
            if elf.segments().any(|old| {
                old.first_page() < segment.end_page() && segment.first_page() < old.end_page()
            }) {
                return Err("Overlapping Linux load pages.");
            }
            if segment.executable && (address..address + file).contains(&elf.entry) {
                executable_entry = true;
            }
            if offset <= start && end <= file_end {
                if elf.program_headers != 0 {
                    return Err("Ambiguous Linux program header mapping.");
                }
                elf.program_headers = address + (start - offset);
            }
            *elf.segments
                .iter_mut()
                .find(|slot| slot.is_none())
                .ok_or("Too many Linux load segments.")? = Some(segment);
        }
        if !executable_entry || elf.program_headers == 0 {
            return Err("Linux entry point or program headers are not mapped.");
        }
        Ok(elf)
    }

    pub fn segments(&self) -> impl Iterator<Item = Segment> + '_ {
        self.segments.iter().flatten().copied()
    }
}

fn word(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn dword(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn qword(bytes: &[u8], offset: usize) -> usize {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap()) as usize
}
