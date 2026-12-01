// The reference QEMU PC exposes its keyboard on the i8042 controller.
use core::arch::asm;

#[derive(Clone, Copy)]
pub enum Key {
    Home,
    Apps,
    Privacy,
    Back,
    Enter,
    Left,
    Right,
    Up,
    Down,
}

pub struct Keyboard {
    extended: bool,
    skip: u8,
}

impl Keyboard {
    pub fn new() -> Self {
        Self {
            extended: false,
            skip: 0,
        }
    }

    pub fn poll(&mut self) -> Option<Key> {
        let status = input(0x64);
        if status & 1 == 0 || status == 0xff {
            return None;
        }
        let byte = input(0x60);
        if status & 0xe0 != 0 {
            return None;
        }
        if self.skip != 0 {
            self.skip -= 1;
            return None;
        }
        if byte == 0xe1 {
            self.extended = false;
            self.skip = 5;
            return None;
        }
        if byte == 0xe0 {
            self.extended = true;
            return None;
        }
        let extended = core::mem::replace(&mut self.extended, false);
        match (extended, byte) {
            (true, 0x4b) => Some(Key::Left),
            (true, 0x4d) => Some(Key::Right),
            (true, 0x48) => Some(Key::Up),
            (true, 0x50) => Some(Key::Down),
            (false, 0x02) => Some(Key::Home),
            (false, 0x03) => Some(Key::Apps),
            (false, 0x04) => Some(Key::Privacy),
            (false, 0x01) => Some(Key::Back),
            (false, 0x1c) => Some(Key::Enter),
            _ => None,
        }
    }
}

fn input(port: u16) -> u8 {
    let value: u8;
    unsafe {
        asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack, preserves_flags));
    }
    value
}
