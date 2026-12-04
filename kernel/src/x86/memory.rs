//! Own frames reported as conventional memory by UEFI. The 4 GiB identity
//! window is supervisor-only and covers QEMU RAM, firmware and PCI apertures.
use crate::firmware::handoff::MemoryMap;
use core::arch::{asm, x86_64::__cpuid};
use core::ptr::{addr_of_mut, copy_nonoverlapping, write_bytes};

pub const PAGE: usize = 4096;
pub const IDENTITY_END: usize = 1 << 32;
const FRAME_COUNT: usize = IDENTITY_END / PAGE;
const PRESENT: u64 = 1;
const WRITE: u64 = 1 << 1;
const USER: u64 = 1 << 2;
const HUGE: u64 = 1 << 7;
const NO_EXECUTE: u64 = 1 << 63;
pub const USER_ENTRY: u64 = 1 << 39;
pub const USER_STACK: u64 = USER_ENTRY + (3 * PAGE) as u64;
const APP_FRAMES: usize = 6;

static mut FREE: [u64; FRAME_COUNT / 64] = [0; FRAME_COUNT / 64];
static mut KERNEL_ROOT: usize = 0;
static mut KERNEL_DIRECTORY: usize = 0;

pub fn initialize(map: &MemoryMap) -> Result<(), &'static str> {
    // The reference CPU provides four-level paging and NX. Reject other boot
    // modes before replacing the firmware's page tables.
    let capabilities = unsafe { __cpuid(0x8000_0001) };
    let cr4: u64;
    unsafe { asm!("mov {}, cr4", out(reg) cr4, options(nostack, preserves_flags)) };
    if capabilities.edx & (1 << 20) == 0 || cr4 & (1 << 12) != 0 {
        return Err("Kiwi requires four-level paging with NX");
    }
    for range in map.conventional_ranges() {
        let (start, end) = range?;
        let start = start.max(0x10_0000);
        for index in start / PAGE..end.min(IDENTITY_END) / PAGE {
            unsafe { set_free(index, true) };
        }
    }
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
        // Enable EFER.NXE so that the user stack mappings can be non-executable.
        asm!(
            "rdmsr", "or eax, 0x800", "wrmsr",
            in("ecx") 0xc000_0080_u32, out("eax") _, out("edx") _,
            options(nostack),
        );
        // Remove any global entries left by the firmware before taking CR3.
        asm!("mov cr4, {}", in(reg) cr4 & !(1 << 7), options(nostack, preserves_flags));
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
