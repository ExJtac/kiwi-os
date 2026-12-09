//! A scripted Ethernet device with the interface of the VirtIO driver.
pub mod net {
    use std::collections::VecDeque;

    pub const FRAME_MAX: usize = 1514;

    pub struct Network {
        pub received: VecDeque<Vec<u8>>,
        pub sent: Vec<Vec<u8>>,
        pub mac: [u8; 6],
    }

    impl Network {
        pub fn mac(&self) -> [u8; 6] {
            self.mac
        }

        pub fn send(&mut self, frame: &[u8]) -> Result<(), &'static str> {
            // The driver refuses this. Here it is a finding in the caller.
            assert!(
                (14..=FRAME_MAX).contains(&frame.len()),
                "the network stack sent a frame of {} bytes",
                frame.len()
            );
            self.sent.push(frame.to_vec());
            Ok(())
        }

        /// As the driver does: drop a frame of a wrong size, and leave the
        /// rest of the buffer as the last frame left it.
        pub fn poll(&mut self, frame: &mut [u8; FRAME_MAX]) -> Result<Option<usize>, &'static str> {
            let Some(next) = self.received.pop_front() else {
                return Ok(None);
            };
            let valid = (14..=FRAME_MAX).contains(&next.len());
            if valid {
                frame[..next.len()].copy_from_slice(&next);
            }
            Ok(valid.then_some(next.len()))
        }
    }
}
