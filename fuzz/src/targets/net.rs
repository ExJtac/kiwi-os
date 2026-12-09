//! Frames from the Ethernet link, as the IPv4 and UDP code receives them.
//!
//! Input: one switch byte, then frames. Each frame is a two-byte length and
//! that many bytes. The switch repairs the IPv4 header checksum and clears
//! the UDP checksum, so a mutated packet reaches the code behind them.
use super::{switched, Class};
use crate::engine::Target;
use crate::net::{Endpoint, Link};
use crate::virtio::net::{Network, FRAME_MAX};
use crate::x86::interrupts;

const REPAIR: u8 = 1;
const OURS: [u8; 6] = [2, 0, 0, 0, 0, 1];
const THEIRS: [u8; 6] = [2, 0, 0, 0, 0, 2];
const LOCAL: Endpoint = Endpoint {
    address: [10, 0, 0, 2],
    port: 4000,
};
const PEER: Endpoint = Endpoint {
    address: [10, 0, 0, 1],
    port: 5000,
};

pub const TARGET: Target = Target {
    name: "net",
    covers: "ARP, IPv4 and UDP receive path. Input: the Ethernet link.",
    seeds,
    run,
    limit: 1 + 2400,
};

fn sum(bytes: &[u8]) -> u16 {
    let mut total = 0u32;
    for pair in bytes.chunks(2) {
        total += u32::from(pair[0]) << 8 | u32::from(*pair.get(1).unwrap_or(&0));
    }
    while total > 0xffff {
        total = (total >> 16) + (total & 0xffff);
    }
    !(total as u16)
}

fn arp(target: [u8; 6], operation: u8) -> Vec<u8> {
    let mut frame = [
        &target[..],
        &THEIRS,
        &[8, 6, 0, 1, 8, 0, 6, 4, 0, operation],
    ]
    .concat();
    frame.extend_from_slice(&THEIRS);
    frame.extend_from_slice(&PEER.address);
    frame.extend_from_slice(if operation == 2 { &OURS } else { &[0; 6] });
    frame.extend_from_slice(&LOCAL.address);
    frame.resize(60, 0);
    frame
}

fn udp(payload: &[u8]) -> Vec<u8> {
    let mut frame = [&OURS[..], &THEIRS, &[8, 0, 0x45, 0]].concat();
    frame.extend_from_slice(&(28 + payload.len() as u16).to_be_bytes());
    frame.extend_from_slice(&[0, 0, 0x40, 0, 64, 17, 0, 0]);
    frame.extend_from_slice(&PEER.address);
    frame.extend_from_slice(&LOCAL.address);
    let checksum = sum(&frame[14..34]);
    frame[24..26].copy_from_slice(&checksum.to_be_bytes());
    frame.extend_from_slice(&PEER.port.to_be_bytes());
    frame.extend_from_slice(&LOCAL.port.to_be_bytes());
    frame.extend_from_slice(&(8 + payload.len() as u16).to_be_bytes());
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(payload);
    frame
}

fn seeds() -> Vec<Vec<u8>> {
    let record = |frames: &[Vec<u8>]| -> Vec<u8> {
        frames
            .iter()
            .flat_map(|frame| [&(frame.len() as u16).to_le_bytes()[..], frame].concat())
            .collect()
    };
    switched(
        vec![
            record(&[arp(OURS, 2), udp(b"hello")]),
            record(&[arp([0xff; 6], 1), arp(OURS, 2), udp(&[7; 300]), udp(b"")]),
            record(&[udp(b"unresolved")]),
        ],
        REPAIR,
    )
}

fn run(input: &[u8]) -> u64 {
    let mut class = Class::new();
    let Some((&switches, mut rest)) = input.split_first() else {
        return class.finish();
    };
    let mut device = Network {
        received: Default::default(),
        sent: Vec::new(),
        mac: OURS,
    };
    while let [low, high, frames @ ..] = rest {
        let length = usize::from(u16::from_le_bytes([*low, *high])).min(frames.len());
        let (frame, after) = frames.split_at(length);
        let mut frame = frame.to_vec();
        if switches & REPAIR != 0 && frame.len() >= 42 && frame[12..14] == [8, 0] {
            frame[24..26].fill(0);
            let checksum = sum(&frame[14..34]);
            frame[24..26].copy_from_slice(&checksum.to_be_bytes());
            frame[40..42].fill(0);
        }
        device.received.push_back(frame);
        rest = after;
    }
    interrupts::reset(None);
    let mut link = Link::new(&mut device, LOCAL, PEER);
    match link.resolve() {
        Ok(()) => class.number(1),
        Err(reason) => class.text(reason),
    };
    for _ in 0..3 {
        let mut datagram = [0; 256];
        match link.receive(&mut datagram) {
            Ok(length) => {
                class.number(length.min(2) as u64);
                // Answer with what came in, as the network test does.
                let sent = link.send(&datagram[..length]);
                assert_eq!(sent, Ok(()), "a reply to a resolved peer failed");
            }
            Err(reason) => {
                class.text(reason);
            }
        }
    }
    for frame in &device.sent {
        assert!(
            frame.len() <= FRAME_MAX && frame[6..12] == OURS,
            "a frame from another sender"
        );
    }
    class.number(device.sent.len().min(4) as u64).finish()
}
