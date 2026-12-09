//! The running kernel as a PE image in memory. UEFI copies the PE headers to
//! the image base, and Secure Boot's signature covers them.
use super::memory::{IDENTITY_END, PAGE};
use core::ptr::{addr_of, read_unaligned, write_unaligned};

extern "C" {
    /// Provided by the PE linker: the first byte of the loaded kernel image.
    static __ImageBase: u8;
}

const RELOCATION_DIRECTORY: usize = 5;
const ABSOLUTE: u16 = 0;
const DIR64: u16 = 10;

pub struct Image {
    pub base: usize,
    pub size: usize,
    header: usize,
    sections: usize,
    count: usize,
    relocations: (usize, usize),
}

pub struct Section {
    pub start: usize,
    pub end: usize,
    pub writable: bool,
    pub executable: bool,
}

impl Image {
    pub fn locate() -> Result<Self, &'static str> {
        const UNREADABLE: &str = "the kernel image headers are not readable";
        let base = addr_of!(__ImageBase) as usize;
        let word =
            |offset: usize| unsafe { read_unaligned((base + offset) as *const u16) } as usize;
        let long =
            |offset: usize| unsafe { read_unaligned((base + offset) as *const u32) } as usize;
        if base % PAGE != 0 || word(0) != 0x5a4d {
            return Err(UNREADABLE);
        }
        let pe = long(0x3c);
        if pe > PAGE - 0x108 || long(pe) != 0x4550 || word(pe + 24) != 0x20b {
            return Err(UNREADABLE);
        }
        let header = pe + 24;
        let count = word(pe + 6);
        let sections = header + word(pe + 20);
        let alignment = long(header + 32);
        let size = long(header + 56);
        let headers = long(header + 60);
        if alignment == 0
            || alignment % PAGE != 0
            || size == 0
            || size % PAGE != 0
            || headers > size
            || sections + count * 40 > headers
            || base + size > IDENTITY_END
        {
            return Err(UNREADABLE);
        }
        let directory = header + 112 + RELOCATION_DIRECTORY * 8;
        let relocations = if long(header + 108) > RELOCATION_DIRECTORY && directory + 8 <= sections
        {
            (long(directory), long(directory + 4))
        } else {
            (0, 0)
        };
        Ok(Self {
            base,
            size,
            header,
            sections: base + sections,
            count,
            relocations,
        })
    }

    pub fn sections(&self) -> impl Iterator<Item = Result<Section, &'static str>> + '_ {
        (0..self.count).map(move |index| {
            let header = self.sections + index * 40;
            let long = |offset: usize| unsafe { read_unaligned((header + offset) as *const u32) };
            let bytes = long(8).max(long(16)) as usize;
            let offset = long(12) as usize;
            let flags = long(36);
            let end = offset
                .checked_add(bytes)
                .filter(|end| offset % PAGE == 0 && *end <= self.size)
                .ok_or("a kernel image section lies outside the image")?;
            Ok(Section {
                start: self.base + offset,
                end: self.base + end.next_multiple_of(PAGE),
                writable: flags & 0x8000_0000 != 0,
                executable: flags & 0x2000_0000 != 0,
            })
        })
    }

    /// Make a byte copy of this image valid at its own address: add the
    /// distance moved to every absolute address the base relocation table
    /// lists. The table is checked as it is read. An error leaves the copy
    /// unusable.
    ///
    /// # Safety
    ///
    /// `copy` is `self.size` writable bytes that hold a copy of this image.
    pub unsafe fn rebase(&self, copy: usize) -> Result<(), &'static str> {
        const MALFORMED: &str = "the kernel relocation table is malformed";
        let (table, bytes) = self.relocations;
        if bytes == 0 {
            return Err("the kernel image has no relocation table");
        }
        let end = table
            .checked_add(bytes)
            .filter(|end| table % 4 == 0 && *end <= self.size)
            .ok_or(MALFORMED)?;
        let word = |offset: usize| unsafe { read_unaligned((self.base + offset) as *const u16) };
        let long =
            |offset: usize| unsafe { read_unaligned((self.base + offset) as *const u32) } as usize;
        let inside = self.base as u64..=(self.base + self.size) as u64;
        let moved = copy.wrapping_sub(self.base) as u64;
        let mut block = table;
        while block < end {
            if end - block < 8 {
                return Err(MALFORMED);
            }
            let page = long(block);
            let length = long(block + 4);
            if page % PAGE != 0 || length < 8 || length % 4 != 0 || length > end - block {
                return Err(MALFORMED);
            }
            for entry in (block + 8..block + length).step_by(2) {
                let entry = word(entry);
                let target = page + usize::from(entry & 0xfff);
                match entry >> 12 {
                    ABSOLUTE => {}
                    DIR64 => {
                        if target > self.size - 8 {
                            return Err(MALFORMED);
                        }
                        let slot = (copy + target) as *mut u64;
                        // Firmware relocated the image to its current base,
                        // so every listed slot holds an address inside it.
                        let address = unsafe { read_unaligned(slot) };
                        if !inside.contains(&address) {
                            return Err("a kernel relocation does not point into the image");
                        }
                        unsafe { write_unaligned(slot, address.wrapping_add(moved)) };
                    }
                    _ => return Err("the kernel image has an unsupported relocation type"),
                }
            }
            block += length;
        }
        // Keep the copied header truthful about where the image now is.
        unsafe { write_unaligned((copy + self.header + 24) as *mut u64, copy as u64) };
        Ok(())
    }
}
