//! Kernel address randomization. Firmware loads the kernel at an address an
//! attacker can predict. While boot services still run, the loader copies
//! the image to a random page in free memory, applies the base relocations
//! and continues in the copy. The kernel later erases the firmware's copy.
//!
//! Kernel memory is identity-mapped, so this hides where the kernel's code
//! and data are. It does not hide frames from the allocator, which hands
//! them out in address order.
use super::image::Image;
use super::memory::{IDENTITY_END, PAGE};
use crate::firmware::{handoff, SystemTable, EFI_SUCCESS};
use core::arch::{
    asm,
    x86_64::{__cpuid, __cpuid_count, _rdtsc},
};
use core::ffi::c_void;
use core::ptr::copy_nonoverlapping;

const ALLOCATE_ADDRESS: u32 = 2;
const EFI_LOADER_CODE: u32 = 1;
const LOWEST: usize = 0x10_0000;
const ATTEMPTS: usize = 4;

/// Where the random number for the address came from, strongest first.
#[derive(Clone, Copy, PartialEq)]
pub enum Source {
    Seed = 1,
    Generator = 2,
    Clock = 3,
}

impl Source {
    pub fn from_code(code: usize) -> Option<Self> {
        [Self::Seed, Self::Generator, Self::Clock]
            .into_iter()
            .find(|source| *source as usize == code)
    }

    pub fn describe(self) -> &'static str {
        match self {
            Self::Seed => "RDSEED",
            Self::Generator => "RDRAND",
            // The boot time is the only input. Someone who can time the
            // boot can narrow the address down.
            Self::Clock => "time stamp counter only, weak",
        }
    }
}

/// A relocated copy of the kernel that is ready to run.
pub struct Relocated {
    moved: usize,
    previous: usize,
    source: Source,
}

/// The kernel's entry point after the loader. `previous` is the base of the
/// firmware's copy, or zero if the kernel still runs there.
pub type Entry = unsafe extern "efiapi" fn(*mut c_void, *const c_void, usize, usize) -> !;

impl Relocated {
    /// Continue at `entry` in the copy and never use this image again.
    ///
    /// # Safety
    ///
    /// `entry` is a function in this image. `image` and `table` are the
    /// arguments firmware gave the loader.
    pub unsafe fn enter(self, entry: Entry, image: *mut c_void, table: *const c_void) -> ! {
        let address = (entry as usize).wrapping_add(self.moved);
        let entry = unsafe { core::mem::transmute::<usize, Entry>(address) };
        unsafe { entry(image, table, self.previous, self.source as usize) }
    }
}

/// Copy the running kernel to a random address.
///
/// # Safety
///
/// Boot services are running and `table` is the UEFI system table. The
/// caller has not yet stored an address in any static.
pub unsafe fn randomize(table: *const c_void) -> Result<Relocated, &'static str> {
    let image = Image::locate()?;
    let system = unsafe { table.cast::<SystemTable>().as_ref() }.ok_or("no UEFI system table")?;
    let services = unsafe { system.boot_services.as_ref() }.ok_or("no UEFI boot services")?;
    let (mut random, source) = entropy();
    for _ in 0..ATTEMPTS {
        // An allocation changes the memory map. Read it again for each attempt.
        let map = unsafe { handoff::memory_map(table) }?;
        let mut slots = 0;
        for range in map.conventional_ranges() {
            slots += pieces(range?)
                .into_iter()
                .map(|piece| count(piece, image.size))
                .sum::<u64>();
        }
        if slots == 0 {
            return Err("no free memory range can hold a second kernel image");
        }
        let mut choice = random % slots;
        let mut base = 0;
        'ranges: for range in map.conventional_ranges() {
            for piece in pieces(range?) {
                let here = count(piece, image.size);
                if choice < here {
                    base = piece.0 + choice as usize * PAGE;
                    break 'ranges;
                }
                choice -= here;
            }
        }
        let mut granted = base as u64;
        let status = unsafe {
            (services.allocate_pages)(
                ALLOCATE_ADDRESS,
                EFI_LOADER_CODE,
                image.size / PAGE,
                &mut granted,
            )
        };
        if status == EFI_SUCCESS && granted == base as u64 {
            unsafe { copy_nonoverlapping(image.base as *const u8, base as *mut u8, image.size) };
            if let Err(message) = unsafe { image.rebase(base) } {
                unsafe { (services.free_pages)(granted, image.size / PAGE) };
                return Err(message);
            }
            return Ok(Relocated {
                moved: base.wrapping_sub(image.base),
                previous: image.base,
                source,
            });
        }
        random = mix(random);
    }
    Err("firmware refused each chosen address")
}

/// The parts of a free range that may hold the kernel: above the first
/// megabyte and inside the identity map.
fn pieces((start, end): (usize, usize)) -> [(usize, usize); 2] {
    let (start, end) = (start.max(LOWEST), end.min(IDENTITY_END));
    // The Linux pilot loads guest programs at fixed addresses.
    #[cfg(feature = "linux-pilot")]
    {
        let window = super::memory::linux::ELF_WINDOW;
        [(start, end.min(window.start)), (start.max(window.end), end)]
    }
    #[cfg(not(feature = "linux-pilot"))]
    {
        [(start, end), (0, 0)]
    }
}

/// The number of page-aligned bases in a piece that leave room for `size` bytes.
fn count((start, end): (usize, usize), size: usize) -> u64 {
    match end.checked_sub(start) {
        Some(bytes) if bytes >= size => ((bytes - size) / PAGE + 1) as u64,
        _ => 0,
    }
}

fn entropy() -> (u64, Source) {
    // `__cpuid` and `_rdtsc` are safe functions on newer toolchains. The
    // blocks keep the declared minimum Rust version building.
    #[allow(unused_unsafe)]
    let (highest, basic) = unsafe { (__cpuid(0).eax, __cpuid(1)) };
    #[allow(unused_unsafe)]
    let clock = unsafe { _rdtsc() };
    #[allow(unused_unsafe)]
    let seed = highest >= 7 && unsafe { __cpuid_count(7, 0) }.ebx & (1 << 18) != 0;
    let generator = basic.ecx & (1 << 30) != 0;
    // Both instructions clear the carry flag when no number is ready yet.
    for _ in 0..32 * u32::from(seed) {
        let (value, ready): (u64, u8);
        unsafe {
            asm!("rdseed {}", "setc {}", out(reg) value, out(reg_byte) ready, options(nomem, nostack))
        };
        if ready != 0 {
            return (mix(value ^ clock), Source::Seed);
        }
    }
    for _ in 0..32 * u32::from(generator) {
        let (value, ready): (u64, u8);
        unsafe {
            asm!("rdrand {}", "setc {}", out(reg) value, out(reg_byte) ready, options(nomem, nostack))
        };
        if ready != 0 {
            return (mix(value ^ clock), Source::Generator);
        }
    }
    (mix(clock), Source::Clock)
}

/// The SplitMix64 output function: every input bit changes every output bit.
fn mix(value: u64) -> u64 {
    let value = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}
