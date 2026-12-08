//! UEFI 64-bit entry structures shared by the kernel and installer.
#![allow(dead_code)] // Each EFI entry point uses a different subset.
use core::ffi::c_void;
use core::mem::{offset_of, size_of};

#[path = "firmware/console.rs"]
pub mod console;

#[path = "firmware/handoff.rs"]
pub mod handoff;

pub const EFI_SUCCESS: usize = 0;
pub type Handle = *mut c_void;

#[repr(C)]
pub struct Guid(pub u32, pub u16, pub u16, pub [u8; 8]);

/// The namespace of the variables the UEFI specification defines.
pub const GLOBAL_VARIABLE: Guid = Guid(
    0x8be4df61,
    0x93ca,
    0x11d2,
    [0xaa, 0x0d, 0x00, 0xe0, 0x98, 0x03, 0x2b, 0x8c],
);
const SECURE_BOOT: [u16; 11] = [83, 101, 99, 117, 114, 101, 66, 111, 111, 116, 0];

/// Whether the firmware checks signatures before it starts an image. `None`
/// when the firmware does not say. The firmware owns this variable and an
/// image cannot change it.
pub fn secure_boot(system: &SystemTable) -> Option<bool> {
    let runtime = unsafe { system.runtime_services.as_ref() }?;
    let mut value = 0u8;
    let mut size = 1;
    let status = unsafe {
        (runtime.get_variable)(
            SECURE_BOOT.as_ptr(),
            &GLOBAL_VARIABLE,
            core::ptr::null_mut(),
            &mut size,
            (&raw mut value).cast(),
        )
    };
    match (status, size, value) {
        (EFI_SUCCESS, 1, 0) => Some(false),
        (EFI_SUCCESS, 1, 1) => Some(true),
        _ => None,
    }
}

pub const GRAPHICS_OUTPUT: Guid = Guid(
    0x9042a9de,
    0x23dc,
    0x4a38,
    [0x96, 0xfb, 0x7a, 0xde, 0xd0, 0x80, 0x51, 0x6a],
);

#[repr(C)]
pub struct TableHeader {
    signature: u64,
    revision: u32,
    header_size: u32,
    crc32: u32,
    reserved: u32,
}

#[repr(C)]
pub struct SystemTable {
    header: TableHeader,
    firmware_vendor: *const u16,
    firmware_revision: u32,
    console_in_handle: Handle,
    pub console_in: *mut c_void,
    console_out_handle: Handle,
    pub console_out: *mut c_void,
    error_handle: Handle,
    error_output: *mut c_void,
    pub runtime_services: *const RuntimeServices,
    pub boot_services: *const BootServices,
}

#[repr(C)]
pub struct RuntimeServices {
    header: TableHeader,
    pub get_time: unsafe extern "efiapi" fn(*mut Time, *mut c_void) -> usize,
    time_and_virtual_map: [usize; 5],
    pub get_variable: unsafe extern "efiapi" fn(
        *const u16,
        *const Guid,
        *mut u32,
        *mut usize,
        *mut c_void,
    ) -> usize,
    get_next_variable_name: usize,
    pub set_variable:
        unsafe extern "efiapi" fn(*const u16, *const Guid, u32, usize, *const c_void) -> usize,
}

#[repr(C)]
#[derive(Default)]
pub struct Time {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pad1: u8,
    pub nanosecond: u32,
    time_zone: i16,
    daylight: u8,
    pad2: u8,
}

#[repr(C)]
pub struct BootServices {
    header: TableHeader,
    task_priority: [usize; 2],
    pub allocate_pages: unsafe extern "efiapi" fn(u32, u32, usize, *mut u64) -> usize,
    pub free_pages: unsafe extern "efiapi" fn(u64, usize) -> usize,
    pub get_memory_map: unsafe extern "efiapi" fn(
        *mut usize,
        *mut c_void,
        *mut usize,
        *mut usize,
        *mut u32,
    ) -> usize,
    allocate_pool: usize,
    pub free_pool: unsafe extern "efiapi" fn(*mut c_void) -> usize,
    entries_before_handle: [usize; 9],
    pub handle_protocol: unsafe extern "efiapi" fn(Handle, *const Guid, *mut *mut c_void) -> usize,
    entries_before_load: [usize; 5],
    pub load_image: unsafe extern "efiapi" fn(
        u8,
        Handle,
        *const c_void,
        *const c_void,
        usize,
        *mut Handle,
    ) -> usize,
    pub start_image: unsafe extern "efiapi" fn(Handle, *mut usize, *mut *mut u16) -> usize,
    exit_image: usize,
    pub unload_image: unsafe extern "efiapi" fn(Handle) -> usize,
    pub exit_boot_services: unsafe extern "efiapi" fn(Handle, usize) -> usize,
    pub get_next_monotonic_count: unsafe extern "efiapi" fn(*mut u64) -> usize,
    pub stall: unsafe extern "efiapi" fn(usize) -> usize,
    pub set_watchdog_timer: unsafe extern "efiapi" fn(usize, u64, usize, *const u16) -> usize,
    entries_before_locate_handle: [usize; 6],
    pub locate_handle_buffer: unsafe extern "efiapi" fn(
        u32,
        *const Guid,
        *mut c_void,
        *mut usize,
        *mut *mut Handle,
    ) -> usize,
    pub locate_protocol:
        unsafe extern "efiapi" fn(*const Guid, *mut c_void, *mut *mut c_void) -> usize,
}

const _: () = {
    assert!(size_of::<Guid>() == 16);
    assert!(offset_of!(SystemTable, boot_services) == 96);
    assert!(offset_of!(RuntimeServices, get_variable) == 72);
    assert!(offset_of!(RuntimeServices, set_variable) == 88);
    assert!(offset_of!(BootServices, allocate_pages) == 40);
    assert!(offset_of!(BootServices, get_memory_map) == 56);
    assert!(offset_of!(BootServices, handle_protocol) == 152);
    assert!(offset_of!(BootServices, load_image) == 200);
    assert!(offset_of!(BootServices, start_image) == 208);
    assert!(offset_of!(BootServices, exit_boot_services) == 232);
    assert!(offset_of!(BootServices, stall) == 248);
    assert!(offset_of!(BootServices, locate_handle_buffer) == 312);
    assert!(offset_of!(BootServices, locate_protocol) == 320);
};
