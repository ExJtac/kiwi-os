//! The kernel's view of its own PE image, pointed at a buffer on the host.
use std::cell::UnsafeCell;

pub const CAPACITY: usize = 16 * memory::PAGE;

/// The host loads this program above 4 GiB. The image code refuses an image
/// that ends above the identity map, so that one limit is lifted here.
pub mod memory {
    pub const PAGE: usize = 4096;
    pub const IDENTITY_END: usize = usize::MAX;
}

// With the limit lifted, the image code's comparison against it is always false.
#[allow(dead_code, clippy::absurd_extreme_comparisons)]
#[path = "../../kernel/src/x86/image.rs"]
pub mod image;

#[repr(C, align(4096))]
pub struct Loaded(UnsafeCell<[u8; CAPACITY]>);

// One fuzz thread writes the buffer, then reads it through the kernel code.
unsafe impl Sync for Loaded {}

/// The PE linker provides this symbol in the kernel. Here it is the input.
#[allow(non_upper_case_globals)]
#[no_mangle]
pub static __ImageBase: Loaded = Loaded(UnsafeCell::new([0; CAPACITY]));

/// Place `bytes` where the kernel expects its loaded image.
pub fn load(bytes: &[u8]) -> &'static mut [u8; CAPACITY] {
    let buffer = unsafe { &mut *__ImageBase.0.get() };
    buffer.fill(0);
    let length = bytes.len().min(CAPACITY);
    buffer[..length].copy_from_slice(&bytes[..length]);
    buffer
}
