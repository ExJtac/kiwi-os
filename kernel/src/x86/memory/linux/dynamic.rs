//! File mappings for a bounded private Linux dynamic loader arena.
use super::{Elf, HUGE_BYTES};
use crate::x86::memory::{
    allocate, entry, release, table, NO_EXECUTE, PAGE, PRESENT, USER, USER_ENTRY, WRITE,
};
use core::{
    arch::asm,
    ptr::{copy_nonoverlapping, write_bytes},
};

pub const EXEC_BASE: usize = USER_ENTRY as usize + HUGE_BYTES;
pub const LINKER_BASE: usize = EXEC_BASE + HUGE_BYTES;
const MAP_START: usize = LINKER_BASE + HUGE_BYTES;
const TABLE_PAGES: usize = 16;
const REGION: usize = TABLE_PAGES * HUGE_BYTES;
const SPACE_PAGES: usize = TABLE_PAGES + REGION / PAGE;
const MAP_END: usize = EXEC_BASE + REGION;
// Software-only bits to keep PROT_NONE reservations and executable provenance.
const OCCUPIED: u64 = 1 << 9;
const FILE_CODE: u64 = 1 << 10;

pub struct Arena {
    storage: usize,
    middle: usize,
}

impl Arena {
    pub fn new(middle: usize, application: &Elf, linker: &Elf) -> Option<Self> {
        let storage = allocate(SPACE_PAGES)?;
        let arena = Self { storage, middle };
        unsafe {
            for index in 0..TABLE_PAGES {
                table(middle)[index + 1] = entry(storage + index * PAGE, PRESENT | USER | WRITE);
            }
        }
        for image in [application, linker] {
            for segment in image.segments() {
                let start = segment.first_page();
                let end = segment.end_page();
                let prot = 1
                    | if segment.writable { 2 } else { 0 }
                    | if segment.executable { 4 } else { 0 };
                arena.set(start, end, prot, segment.executable);
                unsafe {
                    copy_nonoverlapping(
                        segment.data.as_ptr(),
                        arena.backing(segment.address) as *mut u8,
                        segment.data.len(),
                    );
                }
            }
        }
        Some(arena)
    }

    pub fn mapping(
        &mut self,
        address: usize,
        bytes: usize,
        prot: usize,
        flags: usize,
        source: Option<&[u8]>,
    ) -> Option<usize> {
        let size = bytes.checked_add(PAGE - 1)? / PAGE * PAGE;
        let fixed = flags & 0x10 != 0;
        if size == 0
            || size > MAP_END - MAP_START
            || prot & !7 != 0
            || prot & 6 == 6
            || (prot & 4 != 0 && source.is_none())
        {
            return None;
        }
        let base = if fixed {
            self.mmap_bounds(address, size)?;
            // glibc only overlays the space already reserved for this library.
            if (address..address + size)
                .step_by(PAGE)
                .any(|page| self.pte(page) & OCCUPIED == 0)
            {
                return None;
            }
            address
        } else {
            let mut begin = MAP_START;
            let mut run = 0;
            for page in (MAP_START..MAP_END).step_by(PAGE) {
                if self.pte(page) & OCCUPIED != 0 {
                    begin = page + PAGE;
                    run = 0;
                    continue;
                }
                run += PAGE;
                if run == size {
                    break;
                }
            }
            if run != size {
                return None;
            }
            begin
        };
        unsafe {
            let backing = self.backing(base) as *mut u8;
            write_bytes(backing, 0, size);
            if let Some(source) = source {
                copy_nonoverlapping(source.as_ptr(), backing, source.len().min(size));
            }
        }
        self.set(base, base + size, prot, source.is_some() && prot & 4 != 0);
        Some(base)
    }

    pub fn unmap(&mut self, address: usize, length: usize) -> bool {
        let Some(end) = self.mmap_bounds(address, length) else {
            return false;
        };
        for page in (address..end).step_by(PAGE) {
            self.put(page, 0);
        }
        true
    }

    pub fn protect(&mut self, address: usize, length: usize, prot: usize) -> bool {
        let Some(end) = self.bounds(address, length) else {
            return false;
        };
        if prot & !7 != 0
            || prot & 6 == 6
            || (address..end).step_by(PAGE).any(|page| {
                let old = self.pte(page);
                old & OCCUPIED == 0
                    || prot & 4 != 0 && old & FILE_CODE == 0
                    || prot & 2 != 0 && old & FILE_CODE != 0
            })
        {
            return false;
        }
        for page in (address..end).step_by(PAGE) {
            let was_code = self.pte(page) & FILE_CODE != 0;
            self.set(page, page + PAGE, prot, was_code);
        }
        true
    }

    pub fn translate(
        &self,
        address: usize,
        last: usize,
        required: u64,
        executable: bool,
    ) -> Option<usize> {
        if address < EXEC_BASE || last >= MAP_END {
            return None;
        }
        let mut page = address / PAGE * PAGE;
        while page <= last {
            let pte = self.pte(page);
            if pte & required != required || executable && pte & NO_EXECUTE != 0 {
                return None;
            }
            page += PAGE;
        }
        Some(self.backing(address))
    }

    fn bounds(&self, address: usize, length: usize) -> Option<usize> {
        let size = length.checked_add(PAGE - 1)? / PAGE * PAGE;
        let end = address.checked_add(size)?;
        (address >= EXEC_BASE && end <= MAP_END && address % PAGE == 0 && size != 0).then_some(end)
    }

    fn mmap_bounds(&self, address: usize, length: usize) -> Option<usize> {
        (address >= MAP_START).then_some(())?;
        self.bounds(address, length)
    }

    fn set(&self, start: usize, end: usize, prot: usize, code: bool) {
        let flags = USER
            | OCCUPIED
            | if prot == 0 { 0 } else { PRESENT }
            | if prot & 2 != 0 { WRITE } else { 0 }
            | if prot & 4 == 0 { NO_EXECUTE } else { 0 }
            | if code { FILE_CODE } else { 0 };
        for page in (start..end).step_by(PAGE) {
            self.put(page, entry(self.backing(page), flags));
        }
    }

    fn pte(&self, page: usize) -> u64 {
        let slot = (page - EXEC_BASE) / PAGE;
        unsafe { table(self.storage + slot / 512 * PAGE)[slot % 512] }
    }

    fn put(&self, page: usize, value: u64) {
        let slot = (page - EXEC_BASE) / PAGE;
        unsafe {
            table(self.storage + slot / 512 * PAGE)[slot % 512] = value;
            asm!("invlpg [{}]", in(reg) page, options(nostack, preserves_flags));
        }
    }

    fn backing(&self, address: usize) -> usize {
        self.storage + TABLE_PAGES * PAGE + address - EXEC_BASE
    }
}

impl Drop for Arena {
    fn drop(&mut self) {
        unsafe {
            table(self.middle)[1..1 + TABLE_PAGES].fill(0);
            release(self.storage, SPACE_PAGES);
        }
    }
}
