//! What a USB device sends: its configuration descriptor, then its reports.
//!
//! The first input byte says how to read the rest as reports. The whole rest
//! is also given to the descriptor parser.
use super::Class;
use crate::engine::Target;
use crate::input::Event;
use crate::usb::{
    xhci::{hid_endpoint, Kind, Report},
    Usb,
};
use crate::x86::{interrupts, memory, port};

const MOUSE: u8 = 1;

pub const TARGET: Target = Target {
    name: "usb-hid",
    covers: "USB configuration descriptor and HID reports. Input: a USB device.",
    seeds,
    run,
    limit: 1 + 255,
};

fn seeds() -> Vec<Vec<u8>> {
    let configuration = |protocol: u8, bytes: u8| {
        let mut descriptor = vec![9, 2, 34, 0, 1, 1, 0, 0xa0, 50];
        descriptor.extend_from_slice(&[9, 4, 0, 0, 1, 3, 1, protocol, 0]);
        descriptor.extend_from_slice(&[9, 0x21, 0x11, 1, 0, 1, 0x22, 63, 0]);
        descriptor.extend_from_slice(&[7, 5, 0x81, 3, bytes, 0, 10]);
        descriptor
    };
    let mut keyboard = vec![0];
    keyboard.extend_from_slice(&configuration(1, 8));
    let mut mouse = vec![MOUSE];
    mouse.extend_from_slice(&configuration(2, 4));
    vec![
        keyboard,
        mouse,
        // Reports: a, then a and b with shift, a rollover error, release.
        [
            &[0][..],
            &[0, 0, 4, 0, 0, 0, 0, 0],
            &[2, 0, 4, 5, 0, 0, 0, 0],
        ]
        .concat(),
        [
            &[0][..],
            &[0, 0, 1, 1, 1, 1, 1, 1],
            &[0x11, 0, 40, 79, 58, 30, 45, 51],
        ]
        .concat(),
        vec![MOUSE, 1, 5, 0xfb, 0, 0, 0, 1, 0x80, 0x7f],
    ]
}

fn run(input: &[u8]) -> u64 {
    let mut class = Class::new();
    let Some((&mode, bytes)) = input.split_first() else {
        return class.finish();
    };
    match hid_endpoint(bytes) {
        Ok((kind, _interface, address, size, interval)) => {
            let smallest = if kind == Kind::Keyboard { 8 } else { 3 };
            assert!((smallest..=64).contains(&size), "report size {size}");
            assert!(
                address & 0x80 != 0 && address & 0x0f != 0,
                "endpoint {address:#x}"
            );
            assert!(interval != 0, "an endpoint that is never polled");
            class.number(u64::from(kind == Kind::Keyboard) + 1);
        }
        Err(reason) => {
            class.text(reason);
        }
    }
    interrupts::reset(None);
    port::script(&[]);
    let mut usb = Usb::discover();
    assert!(
        !usb.keyboard() && !usb.mouse(),
        "the host has no USB controller"
    );
    let (mut keys, mut moves) = (0u64, 0u64);
    let mut count = |event: Option<Event>| match event {
        Some(Event::Key(_)) => keys += 1,
        Some(Event::Pointer { dx, dy, .. }) => {
            assert!(dx.abs() <= 128 && dy.abs() <= 128, "pointer step {dx},{dy}");
            moves += 1;
        }
        None => {}
    };
    let size = if mode & MOUSE != 0 { 3 } else { 8 };
    for report in bytes.chunks_exact(size) {
        count(usb.report(if mode & MOUSE != 0 {
            Report::Mouse(report.try_into().unwrap())
        } else {
            Report::Keyboard(report.try_into().unwrap())
        }));
        // One report holds at most six new keys.
        for turn in 0.. {
            let event = usb.poll();
            if event.is_none() {
                break;
            }
            assert!(turn < 6, "one report produced more than six keys");
            count(event);
        }
    }
    assert_eq!(memory::reclaim(), 0, "USB discovery left frames allocated");
    class.number(keys.min(4)).number(moves.min(4)).finish()
}
