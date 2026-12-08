//! Own frames reported as conventional memory by UEFI. The 4 GiB identity
//! window is supervisor-only and covers QEMU RAM, firmware and PCI apertures.
use crate::firmware::handoff::MemoryMap;
use core::arch::{asm, x86_64::__cpuid};
use core::ptr::{addr_of_mut, copy_nonoverlapping, write_bytes};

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
const MMIO_WINDOW: usize = 1 << 38;
const MMIO_REGION: usize = 2 * 1024 * 1024;
const MMIO_PDPT: usize = MMIO_WINDOW >> 30;
const NO_EXECUTE: u64 = 1 << 63;
pub const USER_ENTRY: u64 = 1 << 39;
pub const USER_STACK: u64 = USER_ENTRY + (3 * PAGE) as u64;
const APP_FRAMES: usize = 6;

static mut FREE: [u64; FRAME_COUNT / 64] = [0; FRAME_COUNT / 64];
static mut KERNEL_ROOT: usize = 0;
static mut KERNEL_DIRECTORY: usize = 0;
static mut MMIO_USED: usize = 0;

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
                table(region_table)[index] = entry(physical, PRESENT | WRITE | HUGE);
            }
        }
        KERNEL_ROOT = base;
        KERNEL_DIRECTORY = directory;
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
        asm!("mov cr4, {}", in(reg) cr4 & !cr4_disabled, options(nostack, preserves_flags));
        activate(base);
        let cr0: u64;
        asm!("mov {}, cr0", out(reg) cr0, options(nostack, preserves_flags));
        asm!("mov cr0, {}", in(reg) cr0 | (1 << 16), options(nostack, preserves_flags));
    }
    Ok(())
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
        let mappings = table((directory[MMIO_PDPT] & !0xfff) as usize);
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
