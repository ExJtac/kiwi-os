//! Private page tables for the reviewed Linux x86-64 processes.
use super::{
    allocate, entry, release, table, KERNEL_DIRECTORY, NO_EXECUTE, PAGE, PRESENT, USER, USER_ENTRY,
    WRITE,
};
use crate::linux::elf::Elf;
use core::{arch::asm, ops::Range, ptr::copy_nonoverlapping};

#[cfg(feature = "linux-xedit")]
mod dynamic;
#[cfg(feature = "linux-xedit")]
pub use dynamic::{EXEC_BASE, LINKER_BASE};

const HUGE_BYTES: usize = 512 * PAGE;
pub const ELF_WINDOW: Range<usize> = 0x40_0000..0x60_0000;
pub const HEAP_START: usize = USER_ENTRY as usize + PAGE;
pub const HEAP_END: usize = HEAP_START + 256 * PAGE;
pub const STACK_TOP: usize = USER_ENTRY as usize + HUGE_BYTES;
pub const STACK_BYTES: usize = 32 * PAGE;
const STACK_START: usize = STACK_TOP - STACK_BYTES;
const TABLES: usize = 7;
pub(super) const BINARY_PAGES: usize = ELF_WINDOW.end / PAGE - ELF_WINDOW.start / PAGE;
const HEAP_PAGES: usize = (HEAP_END - HEAP_START) / PAGE;
const PAGES: usize = TABLES + BINARY_PAGES + HEAP_PAGES + STACK_BYTES / PAGE;
const ADDRESS_BITS: u64 = 0x000f_ffff_ffff_f000;
static mut WINDOW_RESERVED: bool = false;

pub(super) fn record_boot_reservation(reserved: bool) {
    unsafe { WINDOW_RESERVED = reserved };
}

#[derive(Clone, Copy)]
enum Access {
    Read,
    Write,
    Execute,
}

pub struct LinuxSpace {
    root: usize,
    #[cfg(feature = "linux-xedit")]
    arena: Option<dynamic::Arena>,
}

impl LinuxSpace {
    pub fn load(elf: &Elf) -> Result<Self, &'static str> {
        Self::allocate(Some(elf))
    }

    #[cfg(feature = "linux-xedit")]
    pub fn linked(application: &Elf, linker: &Elf) -> Result<Self, &'static str> {
        let mut space = Self::allocate(None)?;
        space.arena = Some(
            dynamic::Arena::new(space.root + 5 * PAGE, application, linker)
                .ok_or("Not enough memory for the Xedit library mappings.")?,
        );
        Ok(space)
    }

    fn allocate(elf: Option<&Elf>) -> Result<Self, &'static str> {
        if elf.is_some() && !unsafe { WINDOW_RESERVED } {
            return Err("Firmware did not provide the low-memory window the Linux pilot needs.");
        }
        let root =
            allocate(PAGES).ok_or("There is not enough contiguous memory for the Linux pilot.")?;
        let directory = root + PAGE;
        let low_middle = root + 2 * PAGE;
        let low_leaves = root + 3 * PAGE;
        let high_directory = root + 4 * PAGE;
        let high_middle = root + 5 * PAGE;
        let high_leaves = root + 6 * PAGE;
        let binary = root + TABLES * PAGE;
        let heap = binary + BINARY_PAGES * PAGE;
        let stack = heap + HEAP_PAGES * PAGE;
        let parents = PRESENT | WRITE | USER;
        // Only the reserved 4–6 MiB window changes under the kernel's low
        // identity map. The allocator never uses those frames. All sibling
        // mappings keep their existing supervisor-only bits.
        unsafe {
            let kernel_directory = KERNEL_DIRECTORY;
            table(root)[0] = entry(kernel_directory, PRESENT | WRITE);
            if elf.is_some() {
                table(root)[0] = entry(directory, parents);
                table(directory).copy_from_slice(table(kernel_directory));
                let kernel_middle = (table(directory)[0] & ADDRESS_BITS) as usize;
                table(low_middle).copy_from_slice(table(kernel_middle));
                table(directory)[0] = entry(low_middle, parents);
                table(low_middle)[ELF_WINDOW.start / HUGE_BYTES] = entry(low_leaves, parents);
            }

            table(root)[1] = entry(high_directory, parents);
            table(high_directory)[0] = entry(high_middle, parents);
            table(high_middle)[0] = entry(high_leaves, parents);
            for index in 0..HEAP_PAGES {
                table(high_leaves)[index + 1] = entry(heap + index * PAGE, parents | NO_EXECUTE);
            }
            for index in 0..STACK_BYTES / PAGE {
                let slot = (STACK_START - USER_ENTRY as usize) / PAGE + index;
                table(high_leaves)[slot] = entry(stack + index * PAGE, parents | NO_EXECUTE);
            }

            for segment in elf.into_iter().flat_map(Elf::segments) {
                let flags = PRESENT
                    | USER
                    | if segment.writable { WRITE } else { 0 }
                    | if segment.executable { 0 } else { NO_EXECUTE };
                for address in (segment.first_page()..segment.end_page()).step_by(PAGE) {
                    let offset = address - ELF_WINDOW.start;
                    table(low_leaves)[offset / PAGE] = entry(binary + offset, flags);
                }
                copy_nonoverlapping(
                    segment.data.as_ptr(),
                    (binary + segment.address - ELF_WINDOW.start) as *mut u8,
                    segment.data.len(),
                );
            }
        }
        Ok(Self {
            root,
            #[cfg(feature = "linux-xedit")]
            arena: None,
        })
    }

    #[cfg(feature = "linux-xedit")]
    pub fn map_file(
        &mut self,
        address: usize,
        bytes: usize,
        prot: usize,
        flags: usize,
        file: Option<&[u8]>,
    ) -> Option<usize> {
        self.arena
            .as_mut()?
            .mapping(address, bytes, prot, flags, file)
    }

    #[cfg(feature = "linux-xedit")]
    pub fn unmap_dynamic(&mut self, address: usize, bytes: usize) -> bool {
        self.arena
            .as_mut()
            .is_some_and(|arena| arena.unmap(address, bytes))
    }

    #[cfg(feature = "linux-xedit")]
    pub fn protect_dynamic(&mut self, address: usize, bytes: usize, prot: usize) -> bool {
        self.arena
            .as_mut()
            .is_some_and(|arena| arena.protect(address, bytes, prot))
    }

    pub fn root(&self) -> usize {
        self.root
    }

    pub fn read(&self, address: usize, out: &mut [u8]) -> bool {
        self.copy_out(address, out, Access::Read)
    }

    pub fn is_syscall(&self, rip: usize) -> bool {
        let mut bytes = [0; 2];
        self.copy_out(rip, &mut bytes, Access::Execute) && bytes == [0x0f, 0x05]
    }

    #[cfg(feature = "linux-xedit")]
    pub fn readable(&self, address: usize, size: usize) -> bool {
        self.range(address, size, Access::Read).is_some()
    }

    pub fn writable(&self, address: usize, size: usize) -> bool {
        self.range(address, size, Access::Write).is_some()
    }

    pub fn write(&self, address: usize, bytes: &[u8]) -> bool {
        let Some(backing) = self.range(address, bytes.len(), Access::Write) else {
            return false;
        };
        if !bytes.is_empty() {
            unsafe { copy_nonoverlapping(bytes.as_ptr(), backing as *mut u8, bytes.len()) };
        }
        true
    }

    /// glibc protects its ELF relocation data after startup. Permit only an
    /// aligned transition from writable private ELF data to read-only data.
    pub fn seal_data(&mut self, address: usize, size: usize) -> bool {
        if size == 0
            || address % PAGE != 0
            || size % PAGE != 0
            || address < ELF_WINDOW.start
            || address
                .checked_add(size)
                .is_none_or(|end| end > ELF_WINDOW.end)
            || !self.writable(address, size)
        {
            return false;
        }
        let leaves = self.root + 3 * PAGE;
        for page in (address..address + size).step_by(PAGE) {
            unsafe {
                table(leaves)[(page - ELF_WINDOW.start) / PAGE] &= !WRITE;
                asm!("invlpg [{}]", in(reg) page, options(nostack, preserves_flags));
            }
        }
        true
    }

    fn copy_out(&self, address: usize, out: &mut [u8], access: Access) -> bool {
        let Some(backing) = self.range(address, out.len(), access) else {
            return false;
        };
        if !out.is_empty() {
            unsafe { copy_nonoverlapping(backing as *const u8, out.as_mut_ptr(), out.len()) };
        }
        true
    }

    fn range(&self, address: usize, size: usize, access: Access) -> Option<usize> {
        if size == 0 {
            return Some(0);
        }
        let last = address.checked_add(size - 1)?;
        #[cfg(feature = "linux-xedit")]
        if let Some(arena) = &self.arena {
            let required = PRESENT
                | USER
                | if matches!(access, Access::Write) {
                    WRITE
                } else {
                    0
                };
            if address >= EXEC_BASE {
                return arena.translate(address, last, required, matches!(access, Access::Execute));
            }
            if address < USER_ENTRY as usize {
                return None;
            }
        }
        let (region, leaves) = if ELF_WINDOW.contains(&address) && ELF_WINDOW.contains(&last) {
            (ELF_WINDOW.start, self.root + 3 * PAGE)
        } else if (HEAP_START..HEAP_END).contains(&address) && last < HEAP_END
            || (STACK_START..STACK_TOP).contains(&address) && last < STACK_TOP
        {
            (USER_ENTRY as usize, self.root + 6 * PAGE)
        } else {
            return None;
        };
        let first = (address - region) / PAGE;
        let end = (last - region) / PAGE;
        let pages = unsafe { table(leaves) };
        let required = PRESENT
            | USER
            | if matches!(access, Access::Write) {
                WRITE
            } else {
                0
            };
        let origin = pages[first] & ADDRESS_BITS;
        for (index, pte) in pages[first..=end].iter().copied().enumerate() {
            if pte & required != required
                || matches!(access, Access::Execute) && pte & NO_EXECUTE != 0
                || pte & ADDRESS_BITS != origin + (index * PAGE) as u64
            {
                return None;
            }
        }
        Some(origin as usize + address % PAGE)
    }
}

impl Drop for LinuxSpace {
    fn drop(&mut self) {
        // The process always restores the kernel root before returning to its owner.
        #[cfg(feature = "linux-xedit")]
        drop(self.arena.take());
        unsafe { release(self.root, PAGES) };
    }
}
