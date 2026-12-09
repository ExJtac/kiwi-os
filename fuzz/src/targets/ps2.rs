//! The i8042 keyboard and mouse stream, as `Input` reads it from the ports.
//!
//! The input is the sequence of bytes the port reads return: a status byte,
//! then a data byte when the status says one is ready.
use super::Class;
use crate::engine::Target;
use crate::input::{Event, Input};
use crate::keyboard::Code;
use crate::x86::{interrupts, memory, port};

pub const TARGET: Target = Target {
    name: "ps2",
    covers: "PS/2 scan codes and mouse packets. Input: keyboard and mouse.",
    seeds,
    run,
    limit: 512,
};

/// The controller answers that start the mouse: ready, then two commands
/// that the mouse acknowledges.
const MOUSE_READY: [u8; 9] = [0, 0, 0, 0x21, 0xfa, 0, 0, 0x21, 0xfa];

fn stream(ready: bool, events: &[(u8, &[u8])]) -> Vec<u8> {
    let mut bytes = if ready {
        MOUSE_READY.to_vec()
    } else {
        vec![0x02; 19]
    };
    for &(status, data) in events {
        for &byte in data {
            bytes.extend_from_slice(&[status, byte]);
        }
    }
    bytes
}

fn seeds() -> Vec<Vec<u8>> {
    let typed: &[u8] = &[
        0x1e, 0x9e, 0x2a, 0x1e, 0xaa, 0xe0, 0x4b, 0x1d, 0x2e, 0x9d, 0x3b,
    ];
    vec![
        stream(
            true,
            &[(0x01, typed), (0x21, &[0x09, 5, 0xfb, 0x18, 0xff, 1])],
        ),
        stream(
            true,
            &[
                (0x21, &[0x48, 0, 0, 0x38, 2, 3]),
                (0xe1, &[1]),
                (0x01, &[0xe1, 1, 2, 3, 4, 5, 0x1c]),
            ],
        ),
        stream(false, &[(0x01, typed), (0x21, &[0x09, 5, 0xfb])]),
    ]
}

fn run(input: &[u8]) -> u64 {
    interrupts::reset(None);
    port::script(input);
    let mut device = Input::new();
    let (mut keys, mut moves, mut codes) = (0u64, 0u64, 0u64);
    while port::remaining() != 0 {
        match device.poll() {
            Some(Event::Key(key)) => {
                keys += 1;
                codes |= 1
                    << match key.code {
                        Code::Character(value) => {
                            assert!(value.is_ascii_graphic(), "a key produced byte {value}");
                            0
                        }
                        Code::Function(number) => {
                            assert!((1..=12).contains(&number), "function key {number}");
                            1
                        }
                        Code::Space => 2,
                        Code::Enter | Code::Escape | Code::Backspace | Code::Tab | Code::Delete => {
                            3
                        }
                        _ => 4,
                    };
                codes |= u64::from(key.shift) << 8 | u64::from(key.control) << 9;
                codes |= u64::from(key.alt) << 10 | u64::from(key.super_key) << 11;
            }
            Some(Event::Pointer { dx, dy, .. }) => {
                assert!(device.has_pointer(), "a pointer event without a mouse");
                assert!(dx.abs() <= 256 && dy.abs() <= 256, "pointer step {dx},{dy}");
                moves += 1;
            }
            None => {}
        }
    }
    assert_eq!(memory::reclaim(), 0, "input start left frames allocated");
    Class::new()
        .number(keys.min(3))
        .number(moves.min(3))
        .number(codes)
        .number(u64::from(device.has_pointer()))
        .finish()
}
