//! One VirtIO Ethernet transmit queue and a four-buffer receive queue.
//! The driver supplies no address, routes, or default network policy.
use super::{Device, Queue};
use crate::x86::memory;
#[cfg(feature = "section1-probe")]
use core::ptr::{copy_nonoverlapping, write_bytes};

#[cfg(feature = "section1-probe")]
pub const FRAME_MAX: usize = 1514;
#[cfg(feature = "section1-probe")]
const NET_HEADER: usize = 10;
const BUFFER_BYTES: usize = 2048;
const RECEIVE_BUFFERS: u16 = 4;
const VIRTIO_NET_F_MAC: u32 = 1 << 5;

#[cfg_attr(not(feature = "section1-probe"), allow(dead_code))]
pub struct Network {
    device: Device,
    receive: Queue,
    transmit: Queue,
    receive_base: usize,
    transmit_base: usize,
    mac: [u8; 6],
    working: bool,
}

impl Network {
    pub(super) fn initialize(device: Device) -> Option<Self> {
        if device.prepare(VIRTIO_NET_F_MAC)? != VIRTIO_NET_F_MAC {
            device.fail();
            return None;
        }
        let Some(((mut receive, transmit), base)) = Queue::install(&device, 0)
            .zip(Queue::install(&device, 1))
            .zip(memory::allocate(3))
        else {
            device.fail();
            return None;
        };
        let mac = core::array::from_fn(|index| device.config8(index as u16));
        if mac == [0; 6] || mac[0] & 1 != 0 {
            device.fail();
            return None;
        }
        for index in 0..RECEIVE_BUFFERS {
            receive.describe(
                index,
                base + usize::from(index) * BUFFER_BYTES,
                BUFFER_BYTES as u32,
                true,
                None,
            );
            receive.submit(index);
        }
        device.ready();
        device.notify(&receive);
        Some(Self {
            device,
            receive,
            transmit,
            receive_base: base,
            transmit_base: base + 2 * memory::PAGE,
            mac,
            working: true,
        })
    }

    #[cfg(feature = "section1-probe")]
    pub fn mac(&self) -> [u8; 6] {
        self.mac
    }

    #[cfg(feature = "section1-probe")]
    pub fn send(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        if !self.working || !(14..=FRAME_MAX).contains(&frame.len()) {
            return Err("invalid Ethernet transmit request");
        }
        let length = frame.len().max(60);
        unsafe {
            let buffer = self.transmit_base as *mut u8;
            write_bytes(buffer, 0, NET_HEADER + length);
            copy_nonoverlapping(frame.as_ptr(), buffer.add(NET_HEADER), frame.len());
        }
        self.transmit.describe(
            0,
            self.transmit_base,
            (NET_HEADER + length) as u32,
            false,
            None,
        );
        self.transmit.submit(0);
        self.device.notify(&self.transmit);
        if self.transmit.wait() != Ok((0, 0)) {
            self.working = false;
            self.device.fail();
            return Err("VirtIO Ethernet transmit failed");
        }
        Ok(())
    }

    #[cfg(feature = "section1-probe")]
    pub fn poll(&mut self, frame: &mut [u8; FRAME_MAX]) -> Result<Option<usize>, &'static str> {
        if !self.working {
            return Err("VirtIO Ethernet device stopped");
        }
        let completed = self.receive.receive();
        let packet = match completed {
            Ok(None) => return Ok(None),
            Ok(Some(packet)) if packet.0 < RECEIVE_BUFFERS => packet,
            _ => {
                self.working = false;
                self.device.fail();
                return Err("VirtIO Ethernet returned an invalid receive buffer");
            }
        };
        let (head, length) = packet;
        let address = self.receive_base + usize::from(head) * BUFFER_BYTES;
        let frame_size = length.saturating_sub(NET_HEADER);
        let valid = (14..=FRAME_MAX).contains(&frame_size);
        if valid {
            unsafe {
                copy_nonoverlapping(
                    (address + NET_HEADER) as *const u8,
                    frame.as_mut_ptr(),
                    frame_size,
                )
            };
        }
        self.receive.submit(head);
        self.device.notify(&self.receive);
        Ok(valid.then_some(frame_size))
    }
}
