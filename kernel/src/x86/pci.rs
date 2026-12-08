//! Legacy configuration access for segment zero. Walk enumerated PCI bridges
//! when looking for a native controller, without writing configuration space.
use super::port;

#[derive(Clone, Copy)]
pub struct Function(u32);

impl Function {
    pub fn address(bus: u8, slot: u8, function: u8) -> Self {
        Self(
            0x8000_0000
                | (u32::from(bus) << 16)
                | (u32::from(slot) << 11)
                | (u32::from(function) << 8),
        )
    }

    pub fn read(self, offset: u8) -> u32 {
        port::write32(0xcf8, self.0 | u32::from(offset & !3));
        port::read32(0xcfc)
    }

    pub fn enable_io_dma(self) {
        self.enable(0x405);
    }

    pub fn enable_memory_dma(self) {
        self.enable(0x406);
    }

    fn enable(self, mask: u16) {
        let command = self.read(4) as u16;
        port::write16(0xcfc, command | mask);
    }

    pub fn memory_bar0(self) -> Option<u64> {
        let low = self.read(0x10);
        if low & 1 != 0 {
            return None;
        }
        let high = match low & 6 {
            0 => 0,
            4 => u64::from(self.read(0x14)) << 32,
            _ => return None,
        };
        let address = high | u64::from(low & !15);
        (address != 0).then_some(address)
    }
}

pub fn discover(mut found: impl FnMut(Function, u32)) {
    let mut queue = [0u8; 256];
    let mut seen = [false; 256];
    seen[0] = true;
    let mut end = 1;
    let mut at = 0;
    while at < end {
        let bus = queue[at];
        at += 1;
        for slot in 0..32 {
            let first = Function::address(bus, slot, 0);
            if first.read(0) as u16 == u16::MAX {
                continue;
            }
            let functions = if first.read(0x0c) & (1 << 23) != 0 {
                8
            } else {
                1
            };
            for number in 0..functions {
                let function = Function::address(bus, slot, number);
                if function.read(0) as u16 == u16::MAX {
                    continue;
                }
                let class = function.read(8) >> 8;
                if class >> 8 == 0x0604 {
                    let bridge = function.read(0x18);
                    let secondary = (bridge >> 8) as u8;
                    let subordinate = (bridge >> 16) as u8;
                    if secondary != 0 && secondary <= subordinate && !seen[usize::from(secondary)] {
                        seen[usize::from(secondary)] = true;
                        queue[end] = secondary;
                        end += 1;
                    }
                }
                found(function, class);
            }
        }
    }
}
