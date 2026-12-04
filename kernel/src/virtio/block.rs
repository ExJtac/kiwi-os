//! VirtIO block I/O in 512-byte sectors. Writes require a negotiated device
//! flush so the filesystem can commit after the backing store is durable.
use super::{Device, Queue};
use crate::x86::memory;
use core::ptr::{copy_nonoverlapping, read_volatile, write_volatile};

pub const SECTOR: usize = 512;
const VIRTIO_BLK_F_RO: u32 = 1 << 5;
#[cfg(feature = "section1-probe")]
const VIRTIO_BLK_F_FLUSH: u32 = 1 << 9;
const REQUEST_READ: u32 = 0;
#[cfg(feature = "section1-probe")]
const REQUEST_WRITE: u32 = 1;
const REQUEST_FLUSH: u32 = 4;

#[repr(C)]
struct Header {
    command: u32,
    reserved: u32,
    sector: u64,
}

pub struct Block {
    device: Device,
    queue: Queue,
    buffer: usize,
    sectors: u64,
    #[cfg(feature = "section1-probe")]
    durable_writes: bool,
    working: bool,
}

impl Block {
    pub(super) fn initialize(device: Device) -> Option<Self> {
        #[cfg(feature = "section1-probe")]
        let desired = VIRTIO_BLK_F_RO | VIRTIO_BLK_F_FLUSH;
        #[cfg(not(feature = "section1-probe"))]
        let desired = VIRTIO_BLK_F_RO;
        let features = device.prepare(desired)?;
        #[cfg(not(feature = "section1-probe"))]
        let _ = features;
        #[cfg(feature = "section1-probe")]
        let durable_writes = features & desired == VIRTIO_BLK_F_FLUSH;
        let sectors = u64::from(device.config32(0)) | (u64::from(device.config32(4)) << 32);
        let Some((queue, buffer)) = Queue::install(&device, 0).zip(memory::allocate(1)) else {
            device.fail();
            return None;
        };
        device.ready();
        Some(Self {
            device,
            queue,
            buffer,
            sectors,
            #[cfg(feature = "section1-probe")]
            durable_writes,
            working: true,
        })
    }

    pub fn capacity(&self) -> u64 {
        self.sectors
    }

    pub fn read(&mut self, sector: u64, out: &mut [u8; SECTOR]) -> Result<(), &'static str> {
        self.request(REQUEST_READ, sector, None)?;
        unsafe { copy_nonoverlapping((self.buffer + 32) as *const u8, out.as_mut_ptr(), SECTOR) };
        Ok(())
    }

    #[cfg(feature = "section1-probe")]
    pub fn write(&mut self, sector: u64, bytes: &[u8; SECTOR]) -> Result<(), &'static str> {
        if !self.durable_writes {
            return Err("block device does not support durable writes");
        }
        self.request(REQUEST_WRITE, sector, Some(bytes))
    }

    #[cfg(feature = "section1-probe")]
    pub fn flush(&mut self) -> Result<(), &'static str> {
        if !self.durable_writes {
            return Err("block device does not support a durability barrier");
        }
        self.request(REQUEST_FLUSH, 0, None)
    }

    fn request(
        &mut self,
        command: u32,
        sector: u64,
        data: Option<&[u8; SECTOR]>,
    ) -> Result<(), &'static str> {
        if !self.working || sector >= self.sectors {
            return Err("block request outside a usable device");
        }
        let header = self.buffer as *mut Header;
        let data_ptr = self.buffer + 32;
        let status = data_ptr + SECTOR;
        unsafe {
            write_volatile(
                header,
                Header {
                    command,
                    reserved: 0,
                    sector,
                },
            );
            write_volatile(status as *mut u8, 0xff);
            if let Some(bytes) = data {
                copy_nonoverlapping(bytes.as_ptr(), data_ptr as *mut u8, SECTOR);
            }
        }
        self.queue.describe(0, self.buffer, 16, false, Some(1));
        let status_id = if command == REQUEST_FLUSH {
            1
        } else {
            self.queue
                .describe(1, data_ptr, SECTOR as u32, command == REQUEST_READ, Some(2));
            2
        };
        self.queue.describe(status_id, status, 1, true, None);
        self.queue.submit(0);
        self.device.notify(&self.queue);
        let expected = if command == REQUEST_READ {
            SECTOR + 1
        } else {
            1
        };
        match self.queue.wait() {
            Ok((0, length))
                if length == expected && unsafe { read_volatile(status as *const u8) } == 0 =>
            {
                Ok(())
            }
            _ => {
                self.working = false;
                self.device.fail();
                Err("VirtIO block request did not complete successfully")
            }
        }
    }
}
