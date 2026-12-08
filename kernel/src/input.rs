//! The Q35 i8042 controller supplies translated keyboard scan codes and
//! three-byte PS/2 mouse packets. One reader owns and demultiplexes the FIFO.
use crate::keyboard::{Key, Keyboard};
use crate::{
    usb::Usb,
    x86::{interrupts, port},
};

const DATA: u16 = 0x60;
const STATE: u16 = 0x64;
const AUXILIARY: u8 = 0x20;
const OUTPUT_FULL: u8 = 1;
const INPUT_FULL: u8 = 2;
const RECEIVE_ERROR: u8 = 0xc0;

pub struct Input {
    usb: Usb,
    keyboard: Keyboard,
    mouse: Mouse,
    auxiliary_enabled: bool,
}

pub enum Event {
    Key(Key),
    Pointer { dx: i16, dy: i16, left: bool },
}

impl Input {
    pub fn new() -> Self {
        let usb = Usb::discover();
        let auxiliary_enabled = !usb.mouse() && initialize_mouse();
        if auxiliary_enabled {
            crate::serial::line("Kiwi OS: PS/2 mouse ready");
        }
        Self {
            usb,
            keyboard: Keyboard::new(),
            mouse: Mouse::new(),
            auxiliary_enabled,
        }
    }

    pub fn has_pointer(&self) -> bool {
        self.auxiliary_enabled || self.usb.mouse()
    }

    pub fn poll(&mut self) -> Option<Event> {
        if let Some(event) = self.usb.poll() {
            return Some(event);
        }
        for _ in 0..24 {
            let status = port::read8(STATE);
            if status == 0xff || status & OUTPUT_FULL == 0 {
                break;
            }
            let data = port::read8(DATA);
            let auxiliary = status & AUXILIARY != 0;
            if status & RECEIVE_ERROR != 0 {
                if auxiliary {
                    self.mouse.received = 0;
                }
                continue;
            }
            let event = if auxiliary {
                if self.auxiliary_enabled {
                    self.mouse.decode(data)
                } else {
                    None
                }
            } else if self.usb.keyboard() {
                None
            } else {
                self.keyboard.decode(data).map(Event::Key)
            };
            if event.is_some() {
                return event;
            }
        }
        None
    }
}

struct Mouse {
    packet: [u8; 3],
    received: usize,
    left_down: bool,
}

impl Mouse {
    fn new() -> Self {
        Self {
            packet: [0; 3],
            received: 0,
            left_down: false,
        }
    }

    fn decode(&mut self, byte: u8) -> Option<Event> {
        if self.received == 0 && byte & 8 == 0 {
            return None;
        }
        self.packet[self.received] = byte;
        self.received += 1;
        if self.received != 3 {
            return None;
        }
        self.received = 0;
        let [flags, x, y] = self.packet;
        let left = flags & 1 != 0;
        let changed = left != self.left_down;
        self.left_down = left;
        if flags & 0xc0 != 0 {
            return changed.then_some(Event::Pointer { dx: 0, dy: 0, left });
        }
        let dx = i16::from(x) - if flags & 0x10 != 0 { 256 } else { 0 };
        let dy = i16::from(y) - if flags & 0x20 != 0 { 256 } else { 0 };
        (dx != 0 || dy != 0 || changed).then_some(Event::Pointer { dx, dy: -dy, left })
    }
}

fn initialize_mouse() -> bool {
    // Enable the second port. PIC interrupts remain masked for input because
    // this driver drains the shared FIFO from the desktop event loop.
    if !write(STATE, 0xa8) {
        return false;
    }
    for command in [0xf6, 0xf4] {
        if !write(STATE, 0xd4) || !write(DATA, command) {
            return false;
        }
        let start = interrupts::ticks();
        loop {
            let status = port::read8(STATE);
            if status != 0xff && status & OUTPUT_FULL != 0 {
                let reply = port::read8(DATA);
                if status & AUXILIARY != 0 {
                    if reply != 0xfa || status & RECEIVE_ERROR != 0 {
                        return false;
                    }
                    break;
                }
            }
            if interrupts::ticks().wrapping_sub(start) >= 20 {
                return false;
            }
            core::hint::spin_loop();
        }
    }
    true
}

fn write(to: u16, byte: u8) -> bool {
    let start = interrupts::ticks();
    while interrupts::ticks().wrapping_sub(start) < 20 {
        let status = port::read8(STATE);
        if status == 0xff {
            return false;
        }
        if status & INPUT_FULL == 0 {
            port::write8(to, byte);
            return true;
        }
        core::hint::spin_loop();
    }
    false
}
