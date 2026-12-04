//! Select a directly addressable UEFI graphics mode for Kiwi's desktop.
use crate::firmware::{Guid, SystemTable, EFI_SUCCESS};
use crate::video::{FrameBuffer, PixelOrder};
use core::ffi::c_void;
use core::mem::size_of;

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
