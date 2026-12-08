//! An immutable, bounded namespace of build-selected Xedit dependencies.
const BUNDLE: &[u8] = include_bytes!(env!("KIWI_XEDIT_BUNDLE"));
const MAX: usize = 14 * 1024 * 1024;
const HEADER: &[u8; 8] = b"KIWIXED1";

#[derive(Clone, Copy)]
pub struct File {
    pub name: &'static [u8],
    pub bytes: &'static [u8],
    pub code: bool,
}

pub struct Bundle;

struct Files {
    left: usize,
    next: &'static [u8],
}

impl Files {
    fn read() -> Option<Self> {
        let mut next = BUNDLE.strip_prefix(HEADER)?;
        let left = u16::from_le_bytes(next.get(..2)?.try_into().ok()?) as usize;
        next = &next[2..];
        (BUNDLE.len() <= MAX && (16..=96).contains(&left)).then_some(Self { left, next })
    }

    fn item(&mut self) -> Option<File> {
        if self.left == 0 {
            return None;
        }
        let header = self.next.get(..6)?;
        let length = usize::from(header[0]);
        let size = u32::from_le_bytes(header[2..6].try_into().ok()?) as usize;
        let offset = 6 + length;
        let end = offset.checked_add(size)?;
        let name = self.next.get(6..offset)?;
        let bytes = self.next.get(offset..end)?;
        if !(2..=120).contains(&length)
            || size == 0
            || header[1] > 1
            || name[0] != b'/'
            || name
                .split(|b| *b == b'/')
                .any(|part| part == b".." || part == b".")
            || !name
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"/_.+-".contains(b))
        {
            return None;
        }
        self.left -= 1;
        self.next = &self.next[end..];
        Some(File {
            name,
            bytes,
            code: header[1] == 1,
        })
    }
}

impl Bundle {
    pub fn validate() -> Option<Self> {
        let mut files = Files::read()?;
        let mut previous: &[u8] = &[];
        while files.left > 0 {
            let file = files.item()?;
            if file.name <= previous {
                return None;
            }
            previous = file.name;
        }
        files.next.is_empty().then_some(Self)
    }

    pub fn find(&self, name: &[u8]) -> Option<File> {
        let mut files = Files::read()?;
        while let Some(file) = files.item() {
            match file.name.cmp(name) {
                core::cmp::Ordering::Equal => return Some(file),
                core::cmp::Ordering::Greater => break,
                _ => {}
            }
        }
        None
    }

    pub fn identity(&self) -> crate::package::Identity {
        crate::package::identity(BUNDLE)
    }
}
