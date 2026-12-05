//! Local application permissions bound to exact package bytes and a selected file.
use crate::{
    package::{self, Identity},
    process,
    storage::{Store, MAX_FILE_BYTES},
};
use core::arch::global_asm;

pub const POLICY: &str = "kiwi-privacy.cfg";
pub const MAX_NAME: usize = 32;
const SLOTS: usize = 4;
const RECORD: usize = 1 + 32 + MAX_NAME;
const MAGIC: &[u8; 8] = b"KIWIPOL1";
const BYTES: usize = 8 + SLOTS * RECORD;
const CLAIMS: [&str; 9] = [
    "Read the selected file",
    "Record video from your camera",
    "Record sound from your microphone",
    "Record audio playing through your speakers",
    "Capture what is on your screen",
    "Read your location",
    "Read from your clipboard",
    "Connect to the internet",
    "Write to your files",
];

#[derive(Clone, Copy)]
pub struct FileName {
    bytes: [u8; MAX_NAME],
    length: usize,
}

impl FileName {
    pub fn new(name: &str) -> Option<Self> {
        if !shareable(name)
            || name.is_empty()
            || name.len() > MAX_NAME
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        {
            return None;
        }
        let mut bytes = [0; MAX_NAME];
        bytes[..name.len()].copy_from_slice(name.as_bytes());
        Some(Self {
            bytes,
            length: name.len(),
        })
    }

    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.length]).unwrap()
    }
}

pub fn shareable(name: &str) -> bool {
    !matches!(
        name,
        POLICY | package::INBOX | "kiwi-admin.pub" | "kiwi-prefs.cfg" | "." | ".."
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Block,
}

#[derive(Clone, Copy)]
struct Entry {
    app: Identity,
    file: FileName,
    choice: Decision,
}

pub struct Policy([Option<Entry>; SLOTS]);

impl Policy {
    pub const fn new() -> Self {
        Self([None; SLOTS])
    }

    pub fn load(store: Option<&mut Store<'_>>) -> Self {
        let mut policy = Self::new();
        let Some(store) = store else { return policy };
        let mut bytes = [0; MAX_FILE_BYTES];
        if store.read(POLICY, &mut bytes) != Ok(Some(BYTES)) || &bytes[..8] != MAGIC {
            return policy;
        }
        for (record, entry) in bytes[8..BYTES].chunks_exact(RECORD).zip(&mut policy.0) {
            let choice = match record[0] {
                1 => Decision::Allow,
                2 => Decision::Block,
                _ => continue,
            };
            let name = &record[33..];
            let length = name.iter().position(|byte| *byte == 0).unwrap_or(MAX_NAME);
            if name[length..].iter().any(|byte| *byte != 0) {
                continue;
            }
            let Some(file) = core::str::from_utf8(&name[..length])
                .ok()
                .and_then(FileName::new)
            else {
                continue;
            };
            *entry = Some(Entry {
                app: record[1..33].try_into().unwrap(),
                file,
                choice,
            });
        }
        policy
    }

    pub fn choice(&self, app: &Identity, file: FileName) -> Option<Decision> {
        let mut matches = self
            .0
            .iter()
            .flatten()
            .filter(|entry| entry.app == *app && entry.file.bytes == file.bytes);
        let first = matches.next()?.choice;
        Some(if matches.next().is_some() {
            Decision::Block
        } else {
            first
        })
    }

    pub fn store_choice(
        &mut self,
        store: Option<&mut Store<'_>>,
        app: Identity,
        file: FileName,
        choice: Decision,
    ) -> Result<(), &'static str> {
        let mut draft = self.0;
        let matching = draft.iter().position(|slot| {
            slot.is_some_and(|entry| entry.app == app && entry.file.bytes == file.bytes)
        });
        let slot = matching
            .or_else(|| draft.iter().position(Option::is_none))
            .ok_or("Saved permissions are full. Reset them before adding another.")?;
        draft[slot] = Some(Entry { app, file, choice });
        Self(draft).save(store)?;
        self.0 = draft;
        Ok(())
    }

    pub fn clear(&mut self, store: Option<&mut Store<'_>>) -> Result<(), &'static str> {
        let empty = Self::new();
        empty.save(store)?;
        *self = empty;
        Ok(())
    }

    fn save(&self, store: Option<&mut Store<'_>>) -> Result<(), &'static str> {
        let store = store.ok_or("There is no writable Kiwi volume for saved permissions.")?;
        let mut bytes = [0; BYTES];
        bytes[..8].copy_from_slice(MAGIC);
        for (slot, record) in self.0.iter().zip(bytes[8..].chunks_exact_mut(RECORD)) {
            if let Some(entry) = slot {
                record[0] = if entry.choice == Decision::Allow {
                    1
                } else {
                    2
                };
                record[1..33].copy_from_slice(&entry.app);
                record[33..].copy_from_slice(&entry.file.bytes);
            }
        }
        store.write(POLICY, &bytes)
    }
}

pub fn action(number: u64) -> &'static str {
    number
        .checked_sub(1)
        .and_then(|n| usize::try_from(n).ok())
        .and_then(|n| CLAIMS.get(n))
        .copied()
        .unwrap_or("Use an unknown system capability")
}

pub fn declared(bits: u16, number: u64) -> bool {
    (1..=CLAIMS.len() as u64).contains(&number) && bits & (1 << (number - 1)) != 0
}

pub fn demonstrate() -> (&'static str, [u8; 32], Option<process::Application>) {
    let image = unsafe {
        let start = core::ptr::addr_of!(kiwi_inspector);
        let end = core::ptr::addr_of!(kiwi_inspector_end);
        core::slice::from_raw_parts(start, end as usize - start as usize)
    };
    (
        "Document Inspector",
        package::identity(image),
        process::Application::new(image),
    )
}

global_asm!(include_str!("../../sdk/examples/inspector.s"));
extern "C" {
    static kiwi_inspector: u8;
    static kiwi_inspector_end: u8;
}
