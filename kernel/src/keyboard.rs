//! Translated PS/2 set 1, with an explicit US layout for the reference VM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    Character(u8),
    Escape,
    Backspace,
    Tab,
    Enter,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Delete,
    Space,
    Function(u8),
}

#[derive(Clone, Copy, Debug)]
pub struct Key {
    pub code: Code,
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub super_key: bool,
}

impl Key {
    pub fn text(self) -> Option<u8> {
        if self.control || self.alt || self.super_key {
            return None;
        }
        match self.code {
            Code::Character(value) => Some(value),
            Code::Space => Some(b' '),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct Keyboard {
    extended: bool,
    skip: u8,
    modifiers: u8,
}

impl Keyboard {
    pub fn new() -> Self {
        Self::default()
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
        let extended = core::mem::take(&mut self.extended);
        let scan = byte & 0x7f;
        let pressed = byte & 0x80 == 0;
        let modifier = match (extended, scan) {
            (false, 0x2a) => 1,
            (false, 0x36) => 2,
            (false, 0x1d) => 4,
            (true, 0x1d) => 8,
            (false, 0x38) => 16,
            (true, 0x38) => 32,
            (true, 0x5b) => 64,
            (true, 0x5c) => 128,
            _ => 0,
        };
        if modifier != 0 {
            if pressed {
                self.modifiers |= modifier
            } else {
                self.modifiers &= !modifier
            }
            return None;
        }
        if !pressed {
            return None;
        }
        let shift = self.modifiers & 3 != 0;
        let code = match (extended, scan) {
            (true, 0x4b) => Code::Left,
            (true, 0x4d) => Code::Right,
            (true, 0x48) => Code::Up,
            (true, 0x50) => Code::Down,
            (true, 0x47) => Code::Home,
            (true, 0x4f) => Code::End,
            (true, 0x53) => Code::Delete,
            (_, 0x1c) => Code::Enter,
            (false, 0x01) => Code::Escape,
            (false, 0x0e) => Code::Backspace,
            (false, 0x0f) => Code::Tab,
            (false, 0x39) => Code::Space,
            (false, 0x3b..=0x44) => Code::Function(scan - 0x3a),
            (false, 0x57..=0x58) => Code::Function(scan - 0x4c),
            (false, scan) => Code::Character(printable(scan, shift)?),
            (true, 0x35) => Code::Character(b'/'),
            _ => return None,
        };
        Some(Key {
            code,
            shift,
            control: self.modifiers & 12 != 0,
            alt: self.modifiers & 48 != 0,
            super_key: self.modifiers & 192 != 0,
        })
    }
}

fn printable(scan: u8, shift: bool) -> Option<u8> {
    const ROWS: &[(u8, &[u8], &[u8])] = &[
        (0x02, b"1234567890-=", b"!@#$%^&*()_+"),
        (0x10, b"qwertyuiop[]", b"QWERTYUIOP{}"),
        (0x1e, b"asdfghjkl;'\x60", b"ASDFGHJKL:\"~"),
        (0x2b, b"\\zxcvbnm,./", b"|ZXCVBNM<>?"),
    ];
    for &(start, plain, upper) in ROWS {
        let row = if shift { upper } else { plain };
        if let Some(value) = scan
            .checked_sub(start)
            .and_then(|index| row.get(usize::from(index)))
        {
            return Some(*value);
        }
    }
    None
}
