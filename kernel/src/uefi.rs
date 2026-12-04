// The x86-64 UEFI system table and the two boot services needed for the handoff.
use crate::video::{FrameBuffer, PixelOrder};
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
    allocate_pool: usize,
    free_pool: unsafe extern "efiapi" fn(*mut c_void) -> usize,
    entries_before_exit: [usize; 19],
    exit_boot_services: ExitBootServices,
    entries_before_locate: [usize; 10],
    locate_protocol: unsafe extern "efiapi" fn(*const Guid, *mut c_void, *mut *mut c_void) -> usize,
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
    assert!(offset_of!(BootServices, locate_protocol) == 320);
    assert!(size_of::<MemoryDescriptor>() == 40);
};

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

const GRAPHICS_OUTPUT: Guid = Guid(
    0x9042a9de,
    0x23dc,
    0x4a38,
    [0x96, 0xfb, 0x7a, 0xde, 0xd0, 0x80, 0x51, 0x6a],
);

#[repr(C)]
struct GraphicsInfo {
    version: u32,
    width: u32,
    height: u32,
    pixel_format: u32,
    masks: [u32; 4],
    stride: u32,
}

#[repr(C)]
struct GraphicsMode {
    max_mode: u32,
    index: u32,
    info: *const GraphicsInfo,
    info_size: usize,
    base: u64,
    framebuffer_size: usize,
}

#[repr(C)]
struct GraphicsProtocol {
    query_mode: unsafe extern "efiapi" fn(
        *mut GraphicsProtocol,
        u32,
        *mut usize,
        *mut *mut GraphicsInfo,
    ) -> usize,
    set_mode: unsafe extern "efiapi" fn(*mut GraphicsProtocol, u32) -> usize,
    blt: usize,
    mode: *const GraphicsMode,
}

/// Choose a direct framebuffer before firmware services end. Only the pixel
/// memory and plain layout values are retained across the handoff.
pub unsafe fn framebuffer(table: *const c_void) -> Option<FrameBuffer> {
    let system = unsafe { table.cast::<SystemTable>().as_ref() }?;
    let services = unsafe { system.boot_services.as_ref() }?;
    let mut interface = core::ptr::null_mut();
    if unsafe {
        (services.locate_protocol)(&GRAPHICS_OUTPUT, core::ptr::null_mut(), &mut interface)
    } != EFI_SUCCESS
    {
        return None;
    }
    let gop = interface.cast::<GraphicsProtocol>();
    if gop.is_null() {
        return None;
    }
    let query_mode = unsafe { (*gop).query_mode };
    let set_mode = unsafe { (*gop).set_mode };
    let max_mode = unsafe { (*gop).mode.as_ref() }?.max_mode;
    let mut preferred = None;
    let preferred_size = if cfg!(feature = "section1-probe") {
        (800, 600)
    } else {
        (1024, 768)
    };
    for index in 0..max_mode.min(128) {
        let mut info = core::ptr::null_mut();
        let mut size = 0;
        if unsafe { query_mode(gop, index, &mut size, &mut info) } != EFI_SUCCESS {
            continue;
        }
        if size >= size_of::<GraphicsInfo>() {
            if let Some(candidate) = unsafe { info.as_ref() } {
                if (candidate.width, candidate.height) == preferred_size
                    && candidate.pixel_format <= 1
                {
                    preferred = Some(index);
                }
            }
        }
        if !info.is_null() {
            unsafe { (services.free_pool)(info.cast()) };
        }
        if preferred.is_some() {
            break;
        }
    }
    if let Some(index) = preferred {
        let current = unsafe { (*gop).mode.as_ref() }?.index;
        if current != index {
            // The current mode remains a fallback if firmware refuses the preference.
            unsafe { set_mode(gop, index) };
        }
    }
    let mode = unsafe { (*gop).mode.as_ref() }?;
    if mode.info_size < size_of::<GraphicsInfo>() {
        return None;
    }
    let info = unsafe { mode.info.as_ref() }?;
    let order = match info.pixel_format {
        0 => PixelOrder::Rgb,
        1 => PixelOrder::Bgr,
        _ => return None,
    };
    FrameBuffer::new(
        mode.base as usize,
        mode.framebuffer_size,
        info.width as usize,
        info.height as usize,
        info.stride as usize,
        order,
    )
}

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
