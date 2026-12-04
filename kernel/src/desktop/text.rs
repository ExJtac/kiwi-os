use core::fmt::{self, Write};

#[derive(Clone, Copy)]
pub struct Text<const N: usize> {
    bytes: [u8; N],
    len: usize,
    cursor: usize,
    selected: bool,
}

impl<const N: usize> Text<N> {
    pub const fn empty() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
            cursor: 0,
            selected: false,
        }
    }

    pub fn new(value: &str) -> Self {
        let mut text = Self::empty();
        let _ = text.write_str(value);
        text
    }

    pub fn from_bytes(value: &[u8]) -> Option<Self> {
        if value.len() > N || !value.iter().all(|&byte| valid(byte)) {
            return None;
        }
        let mut data = Self::empty();
        data.bytes[..value.len()].copy_from_slice(value);
        data.len = value.len();
        data.cursor = data.len;
        Some(data)
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(self.bytes()).unwrap()
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
    pub fn cursor(&self) -> usize {
        self.cursor
    }
    pub fn select_all(&mut self) {
        self.selected = self.len != 0;
    }
    pub fn selection_visible(&self) -> bool {
        self.selected
    }

    pub fn move_to(&mut self, index: usize) {
        self.cursor = index.min(self.len);
        self.selected = false;
    }

    pub fn vertical(&mut self, up: bool) {
        let pos = self.cursor;
        let text = self.bytes();
        let line = text[..pos]
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |i| i + 1);
        let column = pos - line;
        if up {
            if line == 0 {
                return;
            }
            let end = line - 1;
            let prior = text[..end]
                .iter()
                .rposition(|&b| b == b'\n')
                .map_or(0, |i| i + 1);
            self.move_to((prior + column).min(end));
        } else if let Some(end) = text[pos..].iter().position(|&b| b == b'\n') {
            let next = pos + end + 1;
            let limit = text[next..]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(self.len, |i| next + i);
            self.move_to((next + column).min(limit));
        }
    }

    pub fn insert(&mut self, byte: u8) -> bool {
        if !valid(byte) {
            return false;
        }
        if self.selected {
            self.erase();
        }
        if self.len >= N {
            return false;
        }
        self.bytes
            .copy_within(self.cursor..self.len, self.cursor + 1);
        self.bytes[self.cursor] = byte;
        self.cursor += 1;
        self.len += 1;
        true
    }

    pub fn delete(&mut self) -> bool {
        if self.selected {
            self.erase();
            return true;
        }
        if self.cursor == self.len {
            return false;
        }
        self.bytes
            .copy_within(self.cursor + 1..self.len, self.cursor);
        self.len -= 1;
        true
    }

    pub fn backspace(&mut self) -> bool {
        if self.selected {
            self.erase();
            return true;
        }
        if self.cursor == 0 {
            return false;
        }
        self.cursor -= 1;
        self.delete()
    }

    pub fn left(&mut self) {
        self.move_to(if self.selected {
            0
        } else {
            self.cursor.saturating_sub(1)
        });
    }
    pub fn right(&mut self) {
        self.move_to(if self.selected {
            self.len
        } else {
            self.cursor + 1
        });
    }
    pub fn home(&mut self) {
        self.selected = false;
        self.cursor = self.bytes()[..self.cursor]
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |n| n + 1);
    }
    pub fn end(&mut self) {
        self.selected = false;
        self.cursor += self.bytes()[self.cursor..]
            .iter()
            .position(|&b| b == b'\n')
            .unwrap_or(self.len - self.cursor);
    }
    pub fn erase(&mut self) {
        self.len = 0;
        self.cursor = 0;
        self.selected = false;
    }
}

impl<const N: usize> Write for Text<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for byte in s.bytes() {
            if !self.insert(byte) {
                return Err(fmt::Error);
            }
        }
        Ok(())
    }
}

fn valid(byte: u8) -> bool {
    byte == b'\n' || (b' '..=b'~').contains(&byte)
}
