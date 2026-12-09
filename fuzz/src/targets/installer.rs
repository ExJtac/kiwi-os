//! The install image and the journal sector the installer reads back from
//! the target drive to continue an interrupted installation.
//!
//! Input: one switch byte, the last sector number of the drive, the journal
//! sector, then the install image. The image is compiled into the installer,
//! so only the journal sector and the drive size come from outside. The image
//! is fuzzed as well because every later step trusts what `parse` accepts.
use super::{switched, Class};
use crate::disk::{crc, SECTOR};
use crate::engine::Target;
use crate::layout::{Layout, Payload, JOURNAL_LBA};

const REPAIR_IMAGE: u8 = 1;
const WRITE_JOURNAL: u8 = 2;
const HEADER: usize = 48;
const RECORD: usize = 8 + SECTOR;
const PREFIX: usize = 1 + 8 + SECTOR;

pub const TARGET: Target = Target {
    name: "installer",
    covers: "Install image and resume journal. Input: the target drive.",
    seeds,
    run,
    limit: PREFIX + HEADER + 5 * RECORD,
};

fn image(records: &[(u64, &[u8])]) -> Vec<u8> {
    let mut bytes = b"KIWIIMG3".to_vec();
    for field in [200u64, 299, 300, 400] {
        bytes.extend_from_slice(&field.to_le_bytes());
    }
    bytes.extend_from_slice(&(records.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&[0; 4]);
    for (lba, start) in records {
        let mut sector = [0; SECTOR];
        sector[..start.len()].copy_from_slice(start);
        bytes.extend_from_slice(&lba.to_le_bytes());
        bytes.extend_from_slice(&sector);
    }
    let checksum = crc(&bytes[HEADER..]);
    bytes[44..48].copy_from_slice(&checksum.to_le_bytes());
    bytes
}

fn seeds() -> Vec<Vec<u8>> {
    let small = image(&[(200, b"\xeb\x3c\x90"), (300, b"KIWIFS01")]);
    let filed = image(&[
        (200, b"\xeb"),
        (250, b"x"),
        (300, b"KIWIFS01"),
        (301, b"KIWIFILE"),
    ]);
    let mut inputs = Vec::new();
    for (image, last) in [(&small, 2048u64), (&filed, 434), (&small, 40)] {
        let mut input = last.to_le_bytes().to_vec();
        input.extend_from_slice(&[0; SECTOR]);
        input[8 + 16..8 + 24].copy_from_slice(&0x1234_5678u64.to_le_bytes());
        input.extend_from_slice(image);
        inputs.push(input);
    }
    switched(inputs, REPAIR_IMAGE | WRITE_JOURNAL)
}

fn run(input: &[u8]) -> u64 {
    let mut class = Class::new();
    if input.len() < PREFIX {
        return class.finish();
    }
    let switches = input[0];
    let last = u64::from_le_bytes(input[1..9].try_into().unwrap());
    let mut sector = input[9..PREFIX].to_vec();
    let mut image = input[PREFIX..].to_vec();
    if switches & REPAIR_IMAGE != 0 && image.len() >= HEADER {
        let checksum = crc(&image[HEADER..]);
        image[44..48].copy_from_slice(&checksum.to_le_bytes());
    }
    // The installer holds its image for the whole run. `payload` does not
    // outlive `image` here.
    let image: &'static [u8] = unsafe { &*(&image[..] as *const [u8]) };
    let Some(payload) = Payload::parse(image) else {
        return class.text("invalid image").finish();
    };
    assert!(
        payload.esp_start > JOURNAL_LBA,
        "the image overlaps the journal"
    );
    assert!(payload.esp_start < payload.esp_end && payload.esp_end < payload.data_start);
    assert!(payload.data_start < payload.data_end);
    let mut prior = None;
    for (lba, bytes) in payload.sectors() {
        assert!(prior < Some(lba), "image sectors are not in rising order");
        assert_eq!(
            payload.find(lba),
            Some(bytes),
            "a listed sector is not found"
        );
        assert!(lba >= payload.esp_start && lba <= payload.data_start + 1);
        prior = Some(lba);
    }
    // The installer offers a drive only when the image fits on it.
    if !payload.fits(last) {
        return class.text("drive too small").finish();
    }
    if switches & WRITE_JOURNAL != 0 {
        let seed = u64::from_le_bytes(sector[16..24].try_into().unwrap());
        sector = Layout::new(&payload, last, seed).journal.to_vec();
    }
    let resumed = Layout::resume(&payload, last, &sector);
    assert!(
        resumed.is_some() || switches & WRITE_JOURNAL == 0,
        "the installer does not know its own journal"
    );
    let layout = resumed.unwrap_or_else(|| Layout::new(&payload, last, 7));
    let places = layout.populated_metadata(true).map(|(lba, _)| lba);
    assert!(
        places.iter().all(|&lba| lba <= last),
        "metadata past the end of the drive"
    );
    assert!(
        layout.backup_entries() > payload.data_end,
        "the backup partition table overlaps the data partition"
    );
    class
        .number(payload.sectors().count() as u64)
        .number(u64::from(switches & WRITE_JOURNAL != 0))
        .finish()
}
