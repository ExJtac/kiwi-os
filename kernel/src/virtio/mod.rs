//! Transitional PCI transport for the Q35 reference VM. Devices use pinned
//! identity-mapped frames and split queues. MSI-X and indirect descriptors
//! are outside this transport profile.
pub mod block;
pub mod net;

use crate::x86::{interrupts, memory, port};
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

const LEGACY_VENDOR: u32 = 0x1af4;
const ACKNOWLEDGE: u8 = 1;
const DRIVER: u8 = 2;
const DRIVER_OK: u8 = 4;
const FAILED: u8 = 128;
const NEXT: u16 = 1;
const DEVICE_WRITES: u16 = 2;
const MAX_QUEUE_SIZE: u16 = 1024;

#[derive(Clone, Copy)]
struct Pci(u32);

impl Pci {
    fn read(self, offset: u8) -> u32 {
        port::write32(0xcf8, self.0 | u32::from(offset & !3));
        port::read32(0xcfc)
    }

    fn enable_dma(self) {
        let command = self.read(4) as u16;
        port::write16(0xcfc, command | 0x405);
    }
}

pub struct Devices {
    pub blocks: [Option<block::Block>; 4],
    pub network: Option<net::Network>,
}

impl Devices {
    pub fn discover() -> Self {
        let mut devices = Self {
            blocks: [const { None }; 4],
            network: None,
        };
        for slot in 0..32 {
            for function in 0..8 {
                let pci = Pci(0x8000_0000 | (slot << 11) | (function << 8));
                let id = pci.read(0);
                if id & 0xffff != LEGACY_VENDOR {
                    continue;
                }
                let bar = pci.read(0x10);
                if bar & 1 == 0 || bar & !3 == 0 || bar & !3 > 0xffc0 {
                    continue;
                }
                let device = Device {
                    base: (bar & !3) as u16,
                };
                match id >> 16 {
                    0x1001 => {
                        if let Some(slot) = devices.blocks.iter_mut().find(|slot| slot.is_none()) {
                            pci.enable_dma();
                            *slot = block::Block::initialize(device);
                        }
                    }
                    0x1000 if devices.network.is_none() => {
                        pci.enable_dma();
                        devices.network = net::Network::initialize(device);
                    }
                    _ => {}
                }
            }
        }
        devices
    }
}

struct Device {
    base: u16,
}

impl Device {
    fn prepare(&self, understood: u32) -> Option<u32> {
        port::write8(self.base + 18, 0);
        let started = interrupts::ticks();
        while port::read8(self.base + 18) != 0 {
            if interrupts::ticks().wrapping_sub(started) >= interrupts::FREQUENCY {
                return None;
            }
            interrupts::wait();
        }
        port::write8(self.base + 18, ACKNOWLEDGE | DRIVER);
        let features = port::read32(self.base) & understood;
        port::write32(self.base + 4, features);
        Some(features)
    }

    fn ready(&self) {
        port::write8(self.base + 18, ACKNOWLEDGE | DRIVER | DRIVER_OK);
    }

    fn fail(&self) {
        port::write8(self.base + 18, FAILED);
    }

    fn config8(&self, index: u16) -> u8 {
        port::read8(self.base + 20 + index)
    }

    fn config32(&self, index: u16) -> u32 {
        port::read32(self.base + 20 + index)
    }

    fn notify(&self, queue: &Queue) {
        port::write16(self.base + 16, queue.index);
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Descriptor {
    address: u64,
    length: u32,
    flags: u16,
    next: u16,
}

struct Queue {
    index: u16,
    size: u16,
    descriptors: *mut Descriptor,
    available: *mut u16,
    used: *mut u8,
    published: u16,
    consumed: u16,
}

impl Queue {
    fn install(device: &Device, index: u16) -> Option<Self> {
        port::write16(device.base + 14, index);
        let size = port::read16(device.base + 12);
        if !size.is_power_of_two() || size > MAX_QUEUE_SIZE || size < 4 {
            return None;
        }
        let descriptor_bytes = size as usize * core::mem::size_of::<Descriptor>();
        let available_end = descriptor_bytes + 6 + usize::from(size) * 2;
        let used_offset = available_end.div_ceil(memory::PAGE) * memory::PAGE;
        let total = used_offset + 6 + usize::from(size) * 8;
        let base = memory::allocate(total.div_ceil(memory::PAGE))?;
        let queue = Self {
            index,
            size,
            descriptors: base as *mut Descriptor,
            available: (base + descriptor_bytes) as *mut u16,
            used: (base + used_offset) as *mut u8,
            published: 0,
            consumed: 0,
        };
        unsafe { write_volatile(queue.available, 1) }; // Poll, suppress interrupts.
        port::write32(device.base + 8, (base / memory::PAGE) as u32);
        Some(queue)
    }

    fn describe(
        &mut self,
        index: u16,
        address: usize,
        length: u32,
        write: bool,
        next: Option<u16>,
    ) {
        assert!(index < self.size && next.is_none_or(|value| value < self.size));
        let descriptor = Descriptor {
            address: address as u64,
            length,
            flags: if write { DEVICE_WRITES } else { 0 } | if next.is_some() { NEXT } else { 0 },
            next: next.unwrap_or(0),
        };
        unsafe { write_volatile(self.descriptors.add(usize::from(index)), descriptor) };
    }

    fn submit(&mut self, index: u16) {
        let slot = usize::from(self.published % self.size);
        unsafe { write_volatile(self.available.add(2 + slot), index) };
        fence(Ordering::Release);
        self.published = self.published.wrapping_add(1);
        unsafe { write_volatile(self.available.add(1), self.published) };
        fence(Ordering::SeqCst);
    }

    fn receive(&mut self) -> Result<Option<(u16, usize)>, &'static str> {
        let completed = unsafe { read_volatile(self.used.add(2).cast::<u16>()) };
        if completed == self.consumed {
            return Ok(None);
        }
        if completed.wrapping_sub(self.consumed) > self.published.wrapping_sub(self.consumed) {
            return Err("VirtIO returned a completion without a submitted buffer");
        }
        fence(Ordering::Acquire);
        let slot = 4 + 8 * usize::from(self.consumed % self.size);
        let head = unsafe { read_volatile(self.used.add(slot).cast::<u32>()) };
        let length = unsafe { read_volatile(self.used.add(slot + 4).cast::<u32>()) };
        if head >= u32::from(self.size) {
            return Err("VirtIO returned an out-of-range descriptor");
        }
        self.consumed = self.consumed.wrapping_add(1);
        Ok(Some((head as u16, length as usize)))
    }

    fn wait(&mut self) -> Result<(u16, usize), &'static str> {
        let started = interrupts::ticks();
        loop {
            if let Some(result) = self.receive()? {
                return Ok(result);
            }
            if interrupts::ticks().wrapping_sub(started) > 3 * interrupts::FREQUENCY {
                return Err("VirtIO device timed out");
            }
            interrupts::wait();
        }
    }
}
