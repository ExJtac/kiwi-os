// Decode reference PC keyboard scan codes after i8042 demultiplexing.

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

    pub fn decode(&mut self, byte: u8) -> Option<Key> {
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
