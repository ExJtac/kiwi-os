//! Own frames reported as conventional memory by UEFI. The 4 GiB identity
//! window is supervisor-only and covers QEMU RAM, firmware and PCI apertures.
//! It is data: every page is non-executable except the kernel's own code
//! section, which is read-only. Page zero is unmapped.
use crate::firmware::handoff::MemoryMap;
use core::arch::{
    asm,
    x86_64::{__cpuid, __cpuid_count},
};
use core::ptr::{addr_of, addr_of_mut, copy_nonoverlapping, read_unaligned, write_bytes};

#[cfg(feature = "linux-pilot")]
pub mod linux;

pub const PAGE: usize = 4096;
pub const IDENTITY_END: usize = 1 << 32;
const FRAME_COUNT: usize = IDENTITY_END / PAGE;
const PRESENT: u64 = 1;
const WRITE: u64 = 1 << 1;
const USER: u64 = 1 << 2;
const HUGE: u64 = 1 << 7;
const UNCACHED: u64 = (1 << 3) | (1 << 4);
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
const HUGE_BYTES: usize = 2 * 1024 * 1024;
const MMIO_WINDOW: usize = 1 << 38;
const MMIO_REGION: usize = HUGE_BYTES;
const MMIO_PDPT: usize = MMIO_WINDOW >> 30;
const NO_EXECUTE: u64 = 1 << 63;
pub const USER_ENTRY: u64 = 1 << 39;
pub const USER_STACK: u64 = USER_ENTRY + (3 * PAGE) as u64;
const APP_FRAMES: usize = 6;

static mut FREE: [u64; FRAME_COUNT / 64] = [0; FRAME_COUNT / 64];
static mut KERNEL_ROOT: usize = 0;
static mut KERNEL_DIRECTORY: usize = 0;
static mut MMIO_USED: usize = 0;
static mut PROTECTIONS: u64 = 0;

/// CR4 bits for the supervisor protections Kiwi turns on when the CPU has them.
pub const UMIP: u64 = 1 << 11;
pub const SMEP: u64 = 1 << 20;
pub const SMAP: u64 = 1 << 21;

extern "C" {
    /// Provided by the PE linker: the first byte of the loaded kernel image.
    static __ImageBase: u8;
}

/// The running kernel as firmware loaded it. UEFI copies the PE headers to
/// the image base, and Secure Boot's signature covers them.
struct Image {
    base: usize,
    size: usize,
    sections: usize,
    count: usize,
}

struct Section {
    start: usize,
    end: usize,
    writable: bool,
    executable: bool,
}

impl Image {
    fn locate() -> Result<Self, &'static str> {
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
        let count = word(pe + 6);
        let sections = pe + 24 + word(pe + 20);
        let alignment = long(pe + 24 + 32);
        let size = long(pe + 24 + 56);
        let headers = long(pe + 24 + 60);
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
        Ok(Self {
            base,
            size,
            sections: base + sections,
            count,
        })
    }

    fn sections(&self) -> impl Iterator<Item = Result<Section, &'static str>> + '_ {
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
}

pub fn initialize(map: &MemoryMap) -> Result<(), &'static str> {
    // The reference CPU provides four-level paging and NX. Reject other boot
    // modes before replacing the firmware's page tables.
    // `__cpuid` is a safe function on newer toolchains. The block keeps the
    // declared minimum Rust version building.
    #[allow(unused_unsafe)]
    let capabilities = unsafe { __cpuid(0x8000_0001) };
    let cr4: u64;
    unsafe { asm!("mov {}, cr4", out(reg) cr4, options(nostack, preserves_flags)) };
    if capabilities.edx & (1 << 20) == 0 || cr4 & (1 << 12) != 0 {
        return Err("Kiwi requires four-level paging with NX");
    }
    let image = Image::locate()?;
    #[cfg(feature = "linux-pilot")]
    let mut compatibility_pages = [false; linux::BINARY_PAGES];
    for range in map.conventional_ranges() {
        let (start, end) = range?;
        let start = start.max(0x10_0000);
        for index in start / PAGE..end.min(IDENTITY_END) / PAGE {
            #[cfg(feature = "linux-pilot")]
            if linux::ELF_WINDOW.contains(&(index * PAGE)) {
                compatibility_pages[index - linux::ELF_WINDOW.start / PAGE] = true;
                continue;
            }
            unsafe { set_free(index, true) };
        }
    }
    #[cfg(feature = "linux-pilot")]
    linux::record_boot_reservation(compatibility_pages.into_iter().all(|reserved| reserved));
    let base = allocate(6).ok_or("no contiguous frames for kernel page tables")?;
    let directory = base + PAGE;
    unsafe {
        table(base)[0] = entry(directory, PRESENT | WRITE);
        for region in 0..4 {
            let region_table = base + (2 + region) * PAGE;
            table(directory)[region] = entry(region_table, PRESENT | WRITE);
            for index in 0..512 {
                let physical = (region * 512 + index) * 2 * 1024 * 1024;
                table(region_table)[index] = entry(physical, PRESENT | WRITE | HUGE | NO_EXECUTE);
            }
        }
        KERNEL_ROOT = base;
        KERNEL_DIRECTORY = directory;
        protect_image(&image)?;
        // A null pointer in the kernel faults. It does not read firmware data.
        set_pages(0, PAGE, 0)?;
        // The Linux pilot routes SYSCALL through #UD. It does not install a
        // hardware SYSCALL entry point. NX keeps user data non-executable.
        let efer_mask = if cfg!(feature = "linux-pilot") {
            !1u32
        } else {
            u32::MAX
        };
        asm!(
            "rdmsr", "and eax, {mask:e}", "or eax, 0x800", "wrmsr",
            mask = in(reg) efer_mask, in("ecx") 0xc000_0080_u32,
            out("eax") _, out("edx") _, options(nostack),
        );
        // Remove global mappings. The pilot also keeps FS base changes in the kernel.
        let cr4_disabled = (1 << 7) | (u64::from(cfg!(feature = "linux-pilot")) << 16);
        let cr4 = cr4 & !cr4_disabled;
        asm!("mov cr4, {}", in(reg) cr4, options(nostack, preserves_flags));
        activate(base);
        let cr0: u64;
        asm!("mov {}, cr0", out(reg) cr0, options(nostack, preserves_flags));
        asm!("mov cr0, {}", in(reg) cr0 | (1 << 16), options(nostack, preserves_flags));
        // Firmware page tables can mark every page user-accessible. Turn on
        // the supervisor protections only after Kiwi's own tables are live.
        #[allow(unused_unsafe)]
        let features = if unsafe { __cpuid(0) }.eax >= 7 {
            unsafe { __cpuid_count(7, 0) }
        } else {
            core::mem::zeroed()
        };
        let mut protections = 0;
        for (present, bit) in [
            (features.ebx & (1 << 7) != 0, SMEP),
            (features.ebx & (1 << 20) != 0, SMAP),
            (features.ecx & (1 << 2) != 0, UMIP),
        ] {
            if present {
                protections |= bit;
            }
        }
        // SMAP honors EFLAGS.AC. The kernel never sets it.
        asm!("pushfq", "and qword ptr [rsp], {mask}", "popfq", mask = const !(1i32 << 18));
        asm!("mov cr4, {}", in(reg) cr4 | protections, options(nostack, preserves_flags));
        PROTECTIONS = protections;
    }
    Ok(())
}

/// The SMEP, SMAP and UMIP bits this boot enabled in CR4.
pub fn protections() -> u64 {
    unsafe { PROTECTIONS }
}

/// Give the kernel image its section permissions: code is read-only, and
/// nothing else in the image can execute.
unsafe fn protect_image(image: &Image) -> Result<(), &'static str> {
    unsafe { set_pages(image.base, image.base + image.size, PRESENT | NO_EXECUTE)? };
    for section in image.sections() {
        let section = section?;
        let flags = match (section.writable, section.executable) {
            (true, true) => return Err("the kernel image has a writable code section"),
            (true, false) => PRESENT | WRITE | NO_EXECUTE,
            (false, true) => PRESENT,
            (false, false) => PRESENT | NO_EXECUTE,
        };
        unsafe { set_pages(section.start, section.end, flags)? };
    }
    Ok(())
}

/// Replace the identity mapping of whole 4 KiB pages. Zero flags unmap them.
/// A 2 MiB page that holds the range is first split into 4 KiB pages.
unsafe fn set_pages(start: usize, end: usize, flags: u64) -> Result<(), &'static str> {
    for address in (start..end).step_by(PAGE) {
        unsafe {
            let regions = table((table(KERNEL_DIRECTORY)[address >> 30] & ADDRESS) as usize);
            let region = &mut regions[(address >> 21) & 511];
            if *region & HUGE != 0 {
                let leaves = allocate(1).ok_or("no frame for a kernel page table")?;
                let first = *region & ADDRESS;
                let inherited = *region & !(ADDRESS | HUGE);
                for (index, leaf) in table(leaves).iter_mut().enumerate() {
                    *leaf = (first + (index * PAGE) as u64) | inherited;
                }
                *region = entry(leaves, PRESENT | WRITE);
            }
            let leaf = &mut table((*region & ADDRESS) as usize)[(address >> 12) & 511];
            *leaf = if flags == 0 { 0 } else { entry(address, flags) };
            asm!("invlpg [{}]", in(reg) address, options(nostack, preserves_flags));
        }
    }
    Ok(())
}

/// Walk the kernel half of the page tables. Return the count of executable
/// 4 KiB pages and the count that are also writable, which must be zero.
pub fn audit() -> (usize, usize) {
    let mut executable = 0;
    let mut writable_code = 0;
    let mut count = |leaf: u64, pages: usize| {
        if leaf & PRESENT != 0 && leaf & NO_EXECUTE == 0 {
            executable += pages;
            if leaf & WRITE != 0 {
                writable_code += pages;
            }
        }
    };
    unsafe {
        for directory in table(KERNEL_DIRECTORY)
            .iter()
            .filter(|e| **e & PRESENT != 0)
        {
            for region in table((directory & ADDRESS) as usize).iter().copied() {
                if region & PRESENT == 0 {
                    continue;
                }
                if region & HUGE != 0 {
                    count(region, 512);
                    continue;
                }
                for leaf in table((region & ADDRESS) as usize).iter().copied() {
                    count(leaf, 1);
                }
            }
        }
    }
    (executable, writable_code)
}

fn entry(address: usize, flags: u64) -> u64 {
    address as u64 | flags
}

unsafe fn table(address: usize) -> &'static mut [u64; 512] {
    unsafe { &mut *(address as *mut [u64; 512]) }
}

unsafe fn set_free(index: usize, available: bool) {
    let word = unsafe { addr_of_mut!(FREE).cast::<u64>().add(index / 64) };
    let bit = 1 << (index % 64);
    unsafe { *word = if available { *word | bit } else { *word & !bit } };
}

/// Allocate and zero contiguous frames. Called only by the boot CPU, with no
/// competing allocator in interrupt context.
pub fn allocate(count: usize) -> Option<usize> {
    if count == 0 || count > FRAME_COUNT {
        return None;
    }
    let mut contiguous = 0;
    for index in 0..FRAME_COUNT {
        let word = unsafe { *addr_of_mut!(FREE).cast::<u64>().add(index / 64) };
        if word & (1 << (index % 64)) == 0 {
            contiguous = 0;
            continue;
        }
        contiguous += 1;
        if contiguous == count {
            let first = index + 1 - count;
            for page in first..=index {
                unsafe { set_free(page, false) };
            }
            let base = first * PAGE;
            unsafe { write_bytes(base as *mut u8, 0, count * PAGE) };
            return Some(base);
        }
    }
    None
}

/// The caller owns this allocation and has removed every hardware reference.
pub unsafe fn release(base: usize, count: usize) {
    for index in base / PAGE..base / PAGE + count {
        unsafe { set_free(index, true) };
    }
}

/// Map a firmware-assigned register aperture in a supervisor-only, uncached
/// region independent of the 4 GiB identity map used for DMA and RAM.
pub fn map_mmio(physical: u64, bytes: usize) -> Option<usize> {
    let offset = physical as usize & (PAGE - 1);
    let pages = bytes.checked_add(offset)?.div_ceil(PAGE);
    let page_address = physical & !(PAGE as u64 - 1);
    let end = page_address.checked_add((pages * PAGE) as u64)?;
    #[allow(unused_unsafe)] // See `initialize`.
    let physical_bits = unsafe { __cpuid(0x8000_0008) }.eax & 0xff;
    if bytes == 0
        || pages > 512
        || !(32..=52).contains(&physical_bits)
        || end > 1u64 << physical_bits
    {
        return None;
    }
    unsafe {
        let directory = table(KERNEL_DIRECTORY);
        if directory[MMIO_PDPT] == 0 {
            directory[MMIO_PDPT] = entry(allocate(1)?, PRESENT | WRITE);
        }
        let mappings = table((directory[MMIO_PDPT] & ADDRESS) as usize);
        let region = MMIO_USED;
        if region >= mappings.len() {
            return None;
        }
        let page_table = allocate(1)?;
        for page in 0..pages {
            table(page_table)[page] =
                (page_address + (page * PAGE) as u64) | PRESENT | WRITE | UNCACHED | NO_EXECUTE;
        }
        mappings[region] = entry(page_table, PRESENT | WRITE);
        MMIO_USED = region + 1;
        Some(MMIO_WINDOW + region * MMIO_REGION + offset)
    }
}

pub struct AddressSpace {
    root: usize,
}

impl AddressSpace {
    pub fn new(image: &[u8]) -> Option<Self> {
        if image.is_empty() || image.len() > PAGE {
            return None;
        }
        let root = allocate(APP_FRAMES)?;
        let user_directory = root + PAGE;
        let user_middle = root + 2 * PAGE;
        let user_leaves = root + 3 * PAGE;
        let code = root + 4 * PAGE;
        let stack = root + 5 * PAGE;
        let user_table_flags = PRESENT | WRITE | USER;
        unsafe {
            table(root)[0] = entry(KERNEL_DIRECTORY, PRESENT | WRITE);
            table(root)[1] = entry(user_directory, user_table_flags);
            table(user_directory)[0] = entry(user_middle, user_table_flags);
            table(user_middle)[0] = entry(user_leaves, user_table_flags);
            table(user_leaves)[0] = entry(code, PRESENT | USER);
            // The unmapped page between code and the stack is a guard page.
            table(user_leaves)[2] = entry(stack, user_table_flags | NO_EXECUTE);
            copy_nonoverlapping(image.as_ptr(), code as *mut u8, image.len());
        }
        Some(Self { root })
    }

    pub fn root(&self) -> usize {
        self.root
    }
}

impl Drop for AddressSpace {
    fn drop(&mut self) {
        // A scheduler holds the allocation until it has restored kernel CR3.
        unsafe { release(self.root, APP_FRAMES) };
    }
}

pub unsafe fn activate(root: usize) {
    unsafe { asm!("mov cr3, {}", in(reg) root, options(nostack, preserves_flags)) };
}

pub unsafe fn restore_kernel() {
    unsafe { activate(KERNEL_ROOT) };
}
