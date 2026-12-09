//! Directly attached USB boot keyboards and relative mice on xHCI.
pub(crate) mod xhci;

use crate::{
    input::Event,
    keyboard::{Code, Key},
    serial,
    x86::pci,
};

pub struct Usb {
    controller: Option<xhci::Controller>,
    keys: [u8; 6],
    pending: [u8; 6],
    modifiers: u8,
    left: bool,
}

impl Usb {
    pub fn discover() -> Self {
        let mut controller = None;
        pci::discover(|device, class| {
            if class != 0x0c0330 || controller.is_some() {
                return;
            }
            match xhci::Controller::start(device) {
                Ok(candidate) if candidate.keyboard() || candidate.mouse() => {
                    controller = Some(candidate)
                }
                Ok(_) => {}
                Err(reason) => {
                    serial::write("Kiwi OS: USB controller skipped: ");
                    serial::line(reason);
                }
            }
        });
        if controller.as_ref().is_some_and(xhci::Controller::keyboard) {
            serial::line("Kiwi OS: USB HID keyboard ready");
        }
        if controller.as_ref().is_some_and(xhci::Controller::mouse) {
            serial::line("Kiwi OS: USB HID mouse ready");
        }
        Self {
            controller,
            keys: [0; 6],
            pending: [0; 6],
            modifiers: 0,
            left: false,
        }
    }

    pub fn keyboard(&self) -> bool {
        self.controller
            .as_ref()
            .is_some_and(xhci::Controller::keyboard)
    }

    pub fn mouse(&self) -> bool {
        self.controller
            .as_ref()
            .is_some_and(xhci::Controller::mouse)
    }

    pub fn poll(&mut self) -> Option<Event> {
        if let Some(key) = self.pending_key() {
            return Some(Event::Key(key));
        }
        let report = self.controller.as_mut()?.poll()?;
        self.report(report)
    }

    /// Decode one HID report. More keys from the same report come from `poll`.
    pub(crate) fn report(&mut self, report: xhci::Report) -> Option<Event> {
        match report {
            xhci::Report::Keyboard(report) => {
                let keys: [u8; 6] = report[2..8].try_into().unwrap();
                if keys.iter().any(|key| (1..=3).contains(key)) {
                    return None; // ErrorRollOver and other invalid report tokens.
                }
                self.modifiers = report[0];
                self.pending = keys.map(|key| if self.keys.contains(&key) { 0 } else { key });
                self.keys = keys;
                self.pending_key().map(Event::Key)
            }
            xhci::Report::Mouse([buttons, x, y]) => {
                let left = buttons & 1 != 0;
                let changed = left != self.left;
                self.left = left;
                (changed || x != 0 || y != 0).then_some(Event::Pointer {
                    dx: i16::from(x as i8),
                    dy: i16::from(y as i8),
                    left,
                })
            }
        }
    }

    fn pending_key(&mut self) -> Option<Key> {
        let shift = self.modifiers & 0x22 != 0;
        for usage in &mut self.pending {
            let scan = core::mem::take(usage);
            if let Some(code) = key_code(scan, shift) {
                return Some(Key {
                    code,
                    shift,
                    control: self.modifiers & 0x11 != 0,
                    alt: self.modifiers & 0x44 != 0,
                    super_key: self.modifiers & 0x88 != 0,
                });
            }
        }
        None
    }
}

fn key_code(usage: u8, shift: bool) -> Option<Code> {
    let code = match usage {
        4..=29 => Code::Character(if shift { b'A' } else { b'a' } + usage - 4),
        30..=39 => Code::Character(
            (if shift { b"!@#$%^&*()" } else { b"1234567890" })[usize::from(usage - 30)],
        ),
        40 => Code::Enter,
        41 => Code::Escape,
        42 => Code::Backspace,
        43 => Code::Tab,
        44 => Code::Space,
        45..=49 => {
            Code::Character((if shift { b"_+{}|" } else { b"-=[]\\" })[usize::from(usage - 45)])
        }
        51..=56 => {
            Code::Character((if shift { b":\"~<>?" } else { b";'`,./" })[usize::from(usage - 51)])
        }
        58..=69 => Code::Function(usage - 57),
        74 => Code::Home,
        76 => Code::Delete,
        77 => Code::End,
        79 => Code::Right,
        80 => Code::Left,
        81 => Code::Down,
        82 => Code::Up,
        _ => return None,
    };
    Some(code)
}
