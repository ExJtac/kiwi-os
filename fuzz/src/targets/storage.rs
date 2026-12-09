//! The GPT reader and the Kiwi file volume, given a whole disk.
//!
//! The first input byte holds switches. Each one recomputes a checksum after
//! mutation, so a changed field reaches the code behind the checksum test.
use super::{switched, Class};
use crate::disk::{crc, u32_at, u64_at, KIWI_DATA, SECTOR};
use crate::engine::Target;
use crate::storage::{Device, Store, MAX_FILE_BYTES};

const SECTORS: usize = 64;
const REPAIR_HEADER: u8 = 1;
const REPAIR_TABLE: u8 = 2;
const REPAIR_RECORDS: u8 = 4;
const REPAIR_BACKUP: u8 = 8;
const REUSE_NAME: u8 = 16;
const REPAIRS: u8 = REPAIR_HEADER | REPAIR_TABLE | REPAIR_RECORDS | REPAIR_BACKUP;

pub const TARGET: Target = Target {
    name: "storage",
    covers: "GPT header and table, Kiwi file volume. Input: any attached disk.",
    seeds,
    run,
    limit: 1 + SECTORS * SECTOR,
};

pub(super) struct Disk(Vec<[u8; SECTOR]>);

impl Disk {
    fn new(image: &[u8]) -> Self {
        Self(
            image
                .chunks(SECTOR)
                .map(|part| {
                    let mut sector = [0; SECTOR];
                    sector[..part.len()].copy_from_slice(part);
                    sector
                })
                .collect(),
        )
    }

    fn image(&self) -> Vec<u8> {
        self.0.concat()
    }

    fn repair(&mut self, switches: u8) {
        let capacity = self.0.len();
        if switches & REPAIR_RECORDS != 0 {
            for sector in self
                .0
                .iter_mut()
                .filter(|sector| &sector[..8] == b"KIWIFILE")
            {
                sector[16..20].fill(0);
                let checksum = crc(&sector[..]);
                sector[16..20].copy_from_slice(&checksum.to_le_bytes());
            }
        }
        if capacity < 2 {
            return;
        }
        if switches & REPAIR_BACKUP != 0 {
            self.0[1][32..40].copy_from_slice(&(capacity as u64 - 1).to_le_bytes());
        }
        if switches & REPAIR_TABLE != 0 {
            let start = u64_at(&self.0[1], 72);
            let bytes = u64::from(u32_at(&self.0[1], 80)) * 128;
            if bytes <= 128 * 128 && start < capacity as u64 {
                let table: Vec<u8> = self.0[start as usize..]
                    .concat()
                    .into_iter()
                    .chain(std::iter::repeat(0))
                    .take(bytes as usize)
                    .collect();
                let checksum = crc(&table);
                self.0[1][88..92].copy_from_slice(&checksum.to_le_bytes());
            }
        }
        if switches & REPAIR_HEADER != 0 {
            let size = u32_at(&self.0[1], 12) as usize;
            if (20..=SECTOR).contains(&size) {
                self.0[1][16..20].fill(0);
                let checksum = crc(&self.0[1][..size]);
                self.0[1][16..20].copy_from_slice(&checksum.to_le_bytes());
            }
        }
    }
}

impl Device for Disk {
    fn writable(&self) -> bool {
        true
    }

    fn capacity(&self) -> u64 {
        self.0.len() as u64
    }

    fn read(&mut self, sector: u64, out: &mut [u8; SECTOR]) -> Result<(), &'static str> {
        // A driver refuses this read. Here it is a finding: the parser used
        // a sector number from the disk without checking it.
        *out = *self
            .0
            .get(sector as usize)
            .unwrap_or_else(|| panic!("read of sector {sector} past the end of the disk"));
        Ok(())
    }

    fn write(&mut self, sector: u64, data: &[u8; SECTOR]) -> Result<(), &'static str> {
        *self
            .0
            .get_mut(sector as usize)
            .unwrap_or_else(|| panic!("write of sector {sector} past the end of the disk")) = *data;
        Ok(())
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        Ok(())
    }
}

/// A valid disk: protective sector, GPT with `partitions`, zeroed data.
fn disk(partitions: &[([u8; 16], u64, u64)]) -> Disk {
    let mut disk = Disk::new(&[0; SECTORS * SECTOR]);
    let mut table = [0; SECTOR];
    for (index, (kind, first, last)) in partitions.iter().enumerate() {
        let entry = &mut table[index * 128..(index + 1) * 128];
        entry[..16].copy_from_slice(kind);
        entry[16..32].fill(0x10 + index as u8);
        entry[32..40].copy_from_slice(&first.to_le_bytes());
        entry[40..48].copy_from_slice(&last.to_le_bytes());
    }
    disk.0[2] = table;
    let header = &mut disk.0[1];
    header[..8].copy_from_slice(b"EFI PART");
    header[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    header[12..16].copy_from_slice(&92u32.to_le_bytes());
    header[24..32].copy_from_slice(&1u64.to_le_bytes());
    header[40..48].copy_from_slice(&3u64.to_le_bytes());
    header[48..56].copy_from_slice(&(SECTORS as u64 - 3).to_le_bytes());
    header[56..72].fill(0x77);
    header[72..80].copy_from_slice(&2u64.to_le_bytes());
    header[80..84].copy_from_slice(&4u32.to_le_bytes());
    header[84..88].copy_from_slice(&128u32.to_le_bytes());
    disk.repair(REPAIRS);
    disk
}

/// A formatted, empty Kiwi volume for the targets that save a file.
pub(super) fn volume() -> Disk {
    let mut disk = disk(&[(KIWI_DATA, 6, SECTORS as u64 - 3)]);
    disk.0[6][..8].copy_from_slice(b"KIWIFS01");
    disk
}

fn seeds() -> Vec<Vec<u8>> {
    const OTHER: [u8; 16] = [0xaf; 16];
    let formatted = |files: usize| {
        let mut disk = disk(&[(OTHER, 3, 5), (KIWI_DATA, 6, SECTORS as u64 - 3)]);
        disk.0[6][..8].copy_from_slice(b"KIWIFS01");
        let mut store = Store::mount(&mut disk)
            .expect("the seed disk must mount")
            .expect("the seed disk must hold a Kiwi volume");
        for index in 0..files {
            let name = format!("file-{index}.txt");
            // Two writes leave an older copy beside the current one.
            for contents in [&b"first"[..], &[b'a' + index as u8; 40][..]] {
                store.write(&name, contents).expect("a seed file must save");
            }
        }
        disk.image()
    };
    // The newest copy of each file holds the last generation number there
    // is. Saving that file again has no next number to give.
    let mut last = Disk::new(&formatted(2));
    for sector in &mut last.0 {
        if &sector[..8] == b"KIWIFILE" && u64_at(&sector[..], 8) == 2 {
            sector[8..16].fill(0xff);
        }
    }
    let mut inputs = switched(
        vec![
            formatted(0),
            formatted(2),
            formatted(8),
            disk(&[(OTHER, 3, 40)]).image(),
            Disk::new(&[0; 8 * SECTOR]).image(),
        ],
        REPAIRS,
    );
    inputs.push([&[REPAIRS | REUSE_NAME][..], &last.image()].concat());
    inputs
}

fn run(input: &[u8]) -> u64 {
    let mut class = Class::new();
    let Some((&switches, image)) = input.split_first() else {
        return class.finish();
    };
    let mut disk = Disk::new(image);
    disk.repair(switches);
    let mut store = match Store::mount(&mut disk) {
        Ok(Some(store)) => store,
        Ok(None) => return class.text("no volume").finish(),
        Err(reason) => return class.text(reason).finish(),
    };
    let mut known = None;
    match store.list() {
        Ok(files) => {
            for file in files.iter().flatten() {
                let mut contents = [0; MAX_FILE_BYTES];
                let length = store.read(file.name(), &mut contents);
                assert_eq!(length, Ok(Some(file.size)), "a listed file must read back");
                known = Some(file.name().to_string());
            }
            class.number(files.iter().flatten().count() as u64);
        }
        Err(reason) => {
            class.text(reason);
        }
    }
    let name = known
        .filter(|_| switches & REUSE_NAME != 0)
        .unwrap_or_else(|| "fuzz.txt".to_string());
    for round in 0..2 {
        let length = (image.len() + round * 200) % (MAX_FILE_BYTES + 1);
        let contents: Vec<u8> = image.iter().rev().copied().cycle().take(length).collect();
        match store.write(&name, &contents) {
            Ok(()) => {
                let mut saved = [0; MAX_FILE_BYTES];
                let length = store.read(&name, &mut saved);
                assert_eq!(
                    length,
                    Ok(Some(contents.len())),
                    "a saved file must read back"
                );
                assert!(
                    saved[..contents.len()] == contents[..],
                    "a saved file changed"
                );
                class.number(1);
            }
            Err(reason) => {
                class.text(reason);
            }
        }
    }
    class.finish()
}
