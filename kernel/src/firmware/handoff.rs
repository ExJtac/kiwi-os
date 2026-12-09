//! Transfer memory ownership from UEFI to a 64-bit Kiwi kernel.
use super::{BootServices, SystemTable, EFI_SUCCESS};
use core::ffi::c_void;
use core::mem::size_of;
use core::ptr::{addr_of_mut, read_unaligned};

const EFI_ERROR: usize = 1 << (usize::BITS - 1);
const EFI_INVALID_PARAMETER: usize = EFI_ERROR | 2;
const EFI_BUFFER_TOO_SMALL: usize = EFI_ERROR | 5;
const EFI_CONVENTIONAL_MEMORY: u32 = 7;
const MAP_WORDS: usize = 8192;
const MAP_CAPACITY: usize = MAP_WORDS * size_of::<u64>();
static mut MAP_STORAGE: [u64; MAP_WORDS] = [0; MAP_WORDS];

#[repr(C)]
struct MemoryDescriptor {
    kind: u32,
    physical_start: u64,
    virtual_start: u64,
    pages: u64,
    attribute: u64,
}

const _: () = assert!(size_of::<MemoryDescriptor>() == 40);

pub struct MemoryMap {
    buffer: *const u8,
    size: usize,
    stride: usize,
}

impl MemoryMap {
    pub fn conventional_pages(&self) -> Option<u64> {
        self.conventional_ranges().try_fold(0u64, |pages, range| {
            let (start, end) = range.ok()?;
            pages.checked_add(((end - start) / 4096) as u64)
        })
    }

    pub fn conventional_ranges(
        &self,
    ) -> impl Iterator<Item = Result<(usize, usize), &'static str>> + '_ {
        (0..self.size)
            .step_by(self.stride)
            .map(|offset| unsafe {
                read_unaligned(self.buffer.add(offset).cast::<MemoryDescriptor>())
            })
            .filter(|entry| entry.kind == EFI_CONVENTIONAL_MEMORY)
            .map(|entry| {
                let size = entry
                    .pages
                    .checked_mul(4096)
                    .ok_or("UEFI memory size overflow")?;
                let end = entry
                    .physical_start
                    .checked_add(size)
                    .ok_or("UEFI memory range overflow")?;
                if entry.physical_start % 4096 != 0 {
                    return Err("UEFI conventional memory is not page-aligned");
                }
                Ok((entry.physical_start as usize, end as usize))
            })
    }
}

unsafe fn boot_services(table: *const c_void) -> Result<*const BootServices, &'static str> {
    if table.is_null() {
        return Err("missing UEFI system table");
    }
    let services = unsafe { (*table.cast::<SystemTable>()).boot_services };
    if services.is_null() {
        return Err("missing UEFI boot services");
    }
    Ok(services)
}

/// Read the current memory map into the image's boot buffer, and return it
/// with the key that firmware needs for the handoff.
unsafe fn read(services: *const BootServices) -> Result<(MemoryMap, usize), &'static str> {
    let buffer = addr_of_mut!(MAP_STORAGE).cast::<u8>();
    let mut size = MAP_CAPACITY;
    let mut key = 0;
    let mut stride = 0;
    let mut version = 0;
    let status = unsafe {
        ((*services).get_memory_map)(
            &mut size,
            buffer.cast(),
            &mut key,
            &mut stride,
            &mut version,
        )
    };
    if status == EFI_BUFFER_TOO_SMALL {
        return Err("UEFI memory map exceeds the 64 KiB boot buffer");
    }
    if status != EFI_SUCCESS {
        return Err("firmware refused to describe memory");
    }
    if version != 1
        || stride < size_of::<MemoryDescriptor>()
        || size == 0
        || size > MAP_CAPACITY
        || size % stride != 0
    {
        return Err("unsupported UEFI memory map layout");
    }
    let map = MemoryMap {
        buffer,
        size,
        stride,
    };
    Ok((map, key))
}

/// Read the memory map while boot services still run. The next call to this
/// function or to `exit_boot_services` replaces the map, so the caller must
/// finish with it first.
pub unsafe fn memory_map(table: *const c_void) -> Result<MemoryMap, &'static str> {
    let services = unsafe { boot_services(table) }?;
    Ok(unsafe { read(services) }?.0)
}

/// Call once with the original UEFI entry arguments. This hands control to the
/// kernel and keeps the final memory map in storage owned by the loaded image.
pub unsafe fn exit_boot_services(
    image: *mut c_void,
    table: *const c_void,
) -> Result<MemoryMap, &'static str> {
    let services = unsafe { boot_services(table) }?;
    let exit = unsafe { (*services).exit_boot_services };

    // A stale map key permits a retry. Between getting the map and trying the
    // handoff, make no other firmware calls that could modify memory ownership.
    for _ in 0..2 {
        let (map, key) = unsafe { read(services) }?;
        match unsafe { exit(image, key) } {
            EFI_SUCCESS => return Ok(map),
            EFI_INVALID_PARAMETER => continue,
            _ => return Err("firmware refused to hand off control"),
        }
    }
    Err("firmware memory map changed twice during handoff")
}
