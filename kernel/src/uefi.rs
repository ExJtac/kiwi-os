// The x86-64 UEFI system table and the two boot services needed for the handoff.
use core::ffi::c_void;
use core::mem::{offset_of, size_of};
use core::ptr::{addr_of_mut, read_unaligned};

const EFI_SUCCESS: usize = 0;
const EFI_ERROR: usize = 1 << (usize::BITS - 1);
const EFI_INVALID_PARAMETER: usize = EFI_ERROR | 2;
const EFI_BUFFER_TOO_SMALL: usize = EFI_ERROR | 5;
const EFI_CONVENTIONAL_MEMORY: u32 = 7;
const MAP_WORDS: usize = 8192;
const MAP_CAPACITY: usize = MAP_WORDS * size_of::<u64>();

static mut MAP_STORAGE: [u64; MAP_WORDS] = [0; MAP_WORDS];

type GetMemoryMap = unsafe extern "efiapi" fn(
    size: *mut usize,
    buffer: *mut MemoryDescriptor,
    key: *mut usize,
    descriptor_size: *mut usize,
    descriptor_version: *mut u32,
) -> usize;
type ExitBootServices = unsafe extern "efiapi" fn(image: *mut c_void, key: usize) -> usize;

#[repr(C)]
struct TableHeader {
    signature: u64,
    revision: u32,
    header_size: u32,
    crc32: u32,
    reserved: u32,
}

#[repr(C)]
struct SystemTable {
    header: TableHeader,
    firmware_vendor: *const u16,
    firmware_revision: u32,
    console_in_handle: *mut c_void,
    console_in: *mut c_void,
    console_out_handle: *mut c_void,
    console_out: *mut c_void,
    error_handle: *mut c_void,
    error_output: *mut c_void,
    runtime_services: *mut c_void,
    boot_services: *const BootServices,
}

#[repr(C)]
struct BootServices {
    header: TableHeader,
    preceding_entries: [usize; 4],
    get_memory_map: GetMemoryMap,
    entries_between_services: [usize; 21],
    exit_boot_services: ExitBootServices,
}

#[repr(C)]
struct MemoryDescriptor {
    kind: u32,
    physical_start: u64,
    virtual_start: u64,
    pages: u64,
    attribute: u64,
}

const _: () = {
    assert!(offset_of!(SystemTable, boot_services) == 96);
    assert!(offset_of!(BootServices, get_memory_map) == 56);
    assert!(offset_of!(BootServices, exit_boot_services) == 232);
    assert!(size_of::<MemoryDescriptor>() == 40);
};

pub struct MemoryMap {
    buffer: *const u8,
    size: usize,
    stride: usize,
}

impl MemoryMap {
    pub fn conventional_pages(&self) -> Option<u64> {
        let mut pages = 0u64;
        for offset in (0..self.size).step_by(self.stride) {
            // Firmware populated the prefix of this descriptor in the static map buffer.
            let entry =
                unsafe { read_unaligned(self.buffer.add(offset).cast::<MemoryDescriptor>()) };
            if entry.kind == EFI_CONVENTIONAL_MEMORY {
                pages = pages.checked_add(entry.pages)?;
            }
        }
        Some(pages)
    }
}

/// Call once with the original UEFI entry arguments. This hands control to the
/// kernel and keeps the final memory map in storage owned by the loaded image.
pub unsafe fn exit_boot_services(
    image: *mut c_void,
    table: *const c_void,
) -> Result<MemoryMap, &'static str> {
    if table.is_null() {
        return Err("missing UEFI system table");
    }
    let services = unsafe { (*table.cast::<SystemTable>()).boot_services };
    if services.is_null() {
        return Err("missing UEFI boot services");
    }
    let get_map = unsafe { (*services).get_memory_map };
    let exit = unsafe { (*services).exit_boot_services };
    let buffer = addr_of_mut!(MAP_STORAGE).cast::<u8>();

    // A stale map key permits a retry. Between getting the map and trying the
    // handoff, make no other firmware calls that could modify memory ownership.
    for _ in 0..2 {
        let mut size = MAP_CAPACITY;
        let mut key = 0;
        let mut stride = 0;
        let mut version = 0;
        let status = unsafe {
            get_map(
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
        match unsafe { exit(image, key) } {
            EFI_SUCCESS => {
                return Ok(MemoryMap {
                    buffer,
                    size,
                    stride,
                })
            }
            EFI_INVALID_PARAMETER => continue,
            _ => return Err("firmware refused to hand off control"),
        }
    }
    Err("firmware memory map changed twice during handoff")
}
