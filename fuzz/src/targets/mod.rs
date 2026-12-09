//! One fuzz target for each kernel parser that reads bytes the kernel does
//! not control.
use crate::engine::Target;

mod elf;
mod installer;
mod kernel_image;
mod net;
mod package;
#[cfg(target_arch = "x86_64")]
mod privacy;
mod ps2;
mod serial_setup;
mod sheets;
mod storage;
mod text;
mod usb_hid;
mod x11;

/// In the order of exposure: what an attacker reaches first comes first.
pub static ALL: &[Target] = &[
    net::TARGET,
    storage::TARGET,
    package::TARGET,
    usb_hid::TARGET,
    ps2::TARGET,
    serial_setup::TARGET,
    installer::TARGET,
    #[cfg(target_arch = "x86_64")]
    privacy::TARGET,
    sheets::TARGET,
    elf::TARGET,
    x11::TARGET,
    text::TARGET,
    kernel_image::TARGET,
];

/// Names the class of one result. Two inputs that end the same way, with the
/// same error or the same counts, get the same number.
pub struct Class(u64);

impl Class {
    pub fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    pub fn number(&mut self, value: u64) -> &mut Self {
        for byte in value.to_le_bytes() {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        self
    }

    pub fn text(&mut self, value: &str) -> &mut Self {
        for byte in value.bytes() {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        self.number(value.len() as u64)
    }

    pub fn finish(&self) -> u64 {
        self.0
    }
}

/// Give each seed twice: as it is, and with every repair switch on. See the
/// targets that take a switch byte.
pub fn switched(images: Vec<Vec<u8>>, all: u8) -> Vec<Vec<u8>> {
    images
        .into_iter()
        .flat_map(|image| {
            [0, all].map(|switches| {
                let mut input = vec![switches];
                input.extend_from_slice(&image);
                input
            })
        })
        .collect()
}
