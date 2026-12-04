//! IPv4 and UDP on a single, explicitly configured Ethernet link. There is
//! no automatic address assignment, name lookup, default route, or telemetry.
use crate::virtio::net::{Network, FRAME_MAX};
use crate::x86::interrupts;

type Address = [u8; 4];
type Mac = [u8; 6];
const BROADCAST: Mac = [0xff; 6];
const ETH_IP: u16 = 0x0800;
const ETH_ARP: u16 = 0x0806;
const IP_HEADER: usize = 20;
const UDP_HEADER: usize = 8;
const ETH_HEADER: usize = 14;

#[derive(Clone, Copy)]
pub struct Endpoint {
    pub address: Address,
    pub port: u16,
}

pub struct Link<'a> {
    device: &'a mut Network,
    local: Endpoint,
    peer: Endpoint,
    peer_mac: Option<Mac>,
}

impl<'a> Link<'a> {
    pub fn new(device: &'a mut Network, local: Endpoint, peer: Endpoint) -> Self {
        Self {
            device,
            local,
            peer,
            peer_mac: None,
        }
    }

    pub fn resolve(&mut self) -> Result<(), &'static str> {
        let mut frame = [0; FRAME_MAX];
        self.arp(BROADCAST, 1)?;
        let start = interrupts::ticks();
        while self.peer_mac.is_none() && !expired(start) {
            let _ = self.next_frame(&mut frame)?;
            if self.peer_mac.is_none() {
                interrupts::wait();
            }
        }
        self.peer_mac
            .ok_or("no IPv4 neighbor answered on the configured link")?;
        Ok(())
    }

    pub fn send(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        const HEADERS: usize = ETH_HEADER + IP_HEADER + UDP_HEADER;
        if bytes.len() > FRAME_MAX - HEADERS {
            return Err("UDP datagram exceeds the link MTU");
        }
        let mac = self.peer_mac.ok_or("IPv4 neighbor is unresolved")?;
        let mut frame = [0; FRAME_MAX];
        ethernet(&mut frame, mac, self.device.mac(), ETH_IP);
        let ip = &mut frame[ETH_HEADER..ETH_HEADER + IP_HEADER];
        ip[0] = 0x45;
        ip[2..4].copy_from_slice(&((IP_HEADER + UDP_HEADER + bytes.len()) as u16).to_be_bytes());
        ip[6] = 0x40; // Don't fragment.
        ip[8] = 64;
        ip[9] = 17;
        ip[12..16].copy_from_slice(&self.local.address);
        ip[16..20].copy_from_slice(&self.peer.address);
        let sum = checksum(&[], ip);
        ip[10..12].copy_from_slice(&sum.to_be_bytes());
        let udp = &mut frame[ETH_HEADER + IP_HEADER..HEADERS + bytes.len()];
        udp[..2].copy_from_slice(&self.local.port.to_be_bytes());
        udp[2..4].copy_from_slice(&self.peer.port.to_be_bytes());
        let udp_length = (udp.len() as u16).to_be_bytes();
        udp[4..6].copy_from_slice(&udp_length);
        udp[8..].copy_from_slice(bytes);
        let pseudo = self.pseudo(self.local.address, self.peer.address, udp_length);
        let sum = checksum(&pseudo, udp);
        udp[6..8].copy_from_slice(&(if sum == 0 { u16::MAX } else { sum }).to_be_bytes());
        self.device.send(&frame[..HEADERS + bytes.len()])
    }

    pub fn receive(&mut self, output: &mut [u8]) -> Result<usize, &'static str> {
        let mut frame = [0; FRAME_MAX];
        let start = interrupts::ticks();
        while !expired(start) {
            if let Some(length) = self.next_frame(&mut frame)? {
                if let Some(bytes) = self.datagram(&frame[..length]) {
                    let destination = output
                        .get_mut(..bytes.len())
                        .ok_or("UDP receive buffer is too small")?;
                    destination.copy_from_slice(bytes);
                    return Ok(bytes.len());
                }
            }
            interrupts::wait();
        }
        Err("timed out waiting for the configured UDP peer")
    }

    fn next_frame(&mut self, frame: &mut [u8; FRAME_MAX]) -> Result<Option<usize>, &'static str> {
        let Some(length) = self.device.poll(frame)? else {
            return Ok(None);
        };
        let ethertype = word(frame, 12);
        if ethertype == ETH_ARP && length >= 42 {
            let ours = self.device.mac();
            if frame[..6] != ours && frame[..6] != BROADCAST {
                return Ok(None);
            }
            let arp = &frame[14..42];
            if arp[..6] != [0, 1, 8, 0, 6, 4]
                || arp[14..18] != self.peer.address
                || arp[24..28] != self.local.address
                || frame[6..12] != arp[8..14]
                || arp[8] & 1 != 0
                || arp[8..14] == [0; 6]
            {
                return Ok(None);
            }
            let mac = arp[8..14].try_into().unwrap();
            match word(arp, 6) {
                1 => self.arp(mac, 2)?,
                2 if frame[..6] == ours && arp[18..24] == ours => self.peer_mac = Some(mac),
                _ => {}
            }
            return Ok(None);
        }
        if ethertype == ETH_IP
            && frame[..6] == self.device.mac()
            && self.peer_mac.is_some_and(|mac| frame[6..12] == mac)
        {
            return Ok(Some(length));
        }
        Ok(None)
    }

    fn arp(&mut self, target: Mac, operation: u16) -> Result<(), &'static str> {
        let mut frame = [0; 42];
        let source = self.device.mac();
        ethernet(&mut frame, target, source, ETH_ARP);
        let arp = &mut frame[14..];
        arp[..6].copy_from_slice(&[0, 1, 8, 0, 6, 4]);
        arp[6..8].copy_from_slice(&operation.to_be_bytes());
        arp[8..14].copy_from_slice(&source);
        arp[14..18].copy_from_slice(&self.local.address);
        if operation == 2 {
            arp[18..24].copy_from_slice(&target);
        }
        arp[24..28].copy_from_slice(&self.peer.address);
        self.device.send(&frame)
    }

    fn datagram<'b>(&self, frame: &'b [u8]) -> Option<&'b [u8]> {
        let ip = frame.get(ETH_HEADER..)?;
        if ip.len() < IP_HEADER + UDP_HEADER
            || ip[0] != 0x45
            || ip[9] != 17
            || word(ip, 6) & 0xbfff != 0
            || checksum(&[], &ip[..IP_HEADER]) != 0
            || ip[12..16] != self.peer.address
            || ip[16..20] != self.local.address
        {
            return None;
        }
        let udp = ip.get(IP_HEADER..usize::from(word(ip, 2)))?;
        if udp.len() < UDP_HEADER
            || usize::from(word(udp, 4)) != udp.len()
            || word(udp, 0) != self.peer.port
            || word(udp, 2) != self.local.port
        {
            return None;
        }
        let pseudo = self.pseudo(self.peer.address, self.local.address, [udp[4], udp[5]]);
        if word(udp, 6) != 0 && checksum(&pseudo, udp) != 0 {
            return None;
        }
        Some(&udp[UDP_HEADER..])
    }

    fn pseudo(&self, source: Address, destination: Address, length: [u8; 2]) -> [u8; 12] {
        let mut bytes = [0; 12];
        bytes[..4].copy_from_slice(&source);
        bytes[4..8].copy_from_slice(&destination);
        bytes[9] = 17;
        bytes[10..].copy_from_slice(&length);
        bytes
    }
}

fn expired(start: u64) -> bool {
    interrupts::ticks().wrapping_sub(start) > 3 * interrupts::FREQUENCY
}

fn ethernet(frame: &mut [u8], target: Mac, source: Mac, protocol: u16) {
    frame[..6].copy_from_slice(&target);
    frame[6..12].copy_from_slice(&source);
    frame[12..14].copy_from_slice(&protocol.to_be_bytes());
}

fn word(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([bytes[at], bytes[at + 1]])
}

fn checksum(prefix: &[u8], packet: &[u8]) -> u16 {
    let mut sum = 0u32;
    for pair in prefix.chunks(2).chain(packet.chunks(2)) {
        sum += u32::from(u16::from_be_bytes([
            pair[0],
            pair.get(1).copied().unwrap_or(0),
        ]));
    }
    while sum > u32::from(u16::MAX) {
        sum = (sum >> 16) + (sum & u32::from(u16::MAX));
    }
    !(sum as u16)
}
