//! GPT disk metadata and the shared Kiwi data partition type.
pub const SECTOR: usize = 512;
pub const KIWI_DATA: [u8; 16] = [
    0x6a, 0x42, 0x7f, 0xd1, 0x89, 0x32, 0xd7, 0x4f, 0x98, 0xea, 0xd1, 0x6b, 0x5a, 0xb9, 0x3b, 0x07,
];
pub fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

pub fn u64_at(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

pub fn crc(bytes: &[u8]) -> u32 {
    let mut checksum = Crc::new();
    checksum.add(bytes);
    checksum.finish()
}

pub struct Crc(u32);

impl Crc {
    pub fn new() -> Self {
        Self(u32::MAX)
    }

    pub fn add(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u32::from(byte);
            for _ in 0..8 {
                self.0 = (self.0 >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(self.0 & 1));
            }
        }
    }

    pub fn finish(self) -> u32 {
        !self.0
    }
}
