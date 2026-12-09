//! The spreadsheet file on the data volume: its CSV form, then its formulas.
//!
//! Input: one switch byte, then the bytes of `workbook.ksheet`. The target
//! opens the file, saves it again and exports the computed values.
use super::{storage::volume, Class};
use crate::desktop::sheets::{Sheets, FILE};
use crate::engine::Target;
use crate::keyboard::{Code, Key};
use crate::serial;
use crate::storage::{Store, MAX_FILE_BYTES};

const SKIP_SAVE: u8 = 1;
const EXPORT: &str = "workbook.csv";

pub const TARGET: Target = Target {
    name: "sheets",
    covers: "Spreadsheet file and formulas. Input: a file on the data volume.",
    seeds,
    run,
    limit: 1 + 430,
};

fn seeds() -> Vec<Vec<u8>> {
    let empty = ",,,\n".repeat(6);
    [
        "1,2,=A1+B1,=SUM(A1:C1)\n-4,+5,@x, =y\n=A1/A3,=B2*B2,=sum(a1:b2),=D4\n=D3,=A1-,'q,9223372036854775\n=D4+D4,=D4*2,=C5,=B5\n,,,\n",
        "=B1,=C1,=D1,=A2\n=B2,=C2,=D2,=A3\n=B3,=C3,=D3,=A4\n=B4,=C4,=D4,=A5\n=B5,=C5,=D5,=A6\n=B6,=C6,=D6,7\n",
        "=SUM(A1:D6),=SUM(B1:A1),=SUM(A2:D6),=A9\n,,,\n,,,\n,,,\n,,,\n,,,",
        // Results at the edge of the number range: each operator overflows once.
        "4294967296,1073741824,=A1*B1,=C1+C1\n=0-C1,=A2-C1,=C1,=B2-1\n=SUM(C1:C2),=A1*A1,=C1/0,=C1*2\n,,,\n,,,\n,,,\n",
        "a,b,c\n",
        &empty,
    ]
    .iter()
    .flat_map(|file| [0, SKIP_SAVE].map(|switches| [&[switches][..], file.as_bytes()].concat()))
    .collect()
}

/// The supported form, read the plain way: six lines of four cells, each of
/// `longest` bytes at most. A cell holds 16. A computed value can need 20.
fn rows(file: &[u8], longest: usize) -> Option<Vec<Vec<&str>>> {
    let text = core::str::from_utf8(file).ok()?;
    let rows: Vec<Vec<&str>> = text
        .strip_suffix('\n')
        .unwrap_or(text)
        .split('\n')
        .map(|line| line.split(',').collect())
        .collect();
    let cell = |cell: &&str| {
        cell.len() <= longest
            && cell
                .bytes()
                .all(|byte| (b' '..=b'~').contains(&byte) && byte != b'"')
    };
    (!text.is_empty()
        && rows.len() == 6
        && rows
            .iter()
            .all(|row| row.len() == 4 && row.iter().all(cell)))
    .then_some(rows)
}

fn press(letter: u8) -> Key {
    Key {
        code: Code::Character(letter),
        shift: false,
        control: true,
        alt: false,
        super_key: false,
    }
}

fn run(input: &[u8]) -> u64 {
    let mut class = Class::new();
    let Some((&switches, file)) = input.split_first() else {
        return class.finish();
    };
    let mut disk = volume();
    let mut store = Store::mount(&mut disk)
        .expect("the test volume must mount")
        .expect("the test volume must be there");
    let stored = store.write(FILE, file).is_ok();
    assert_eq!(
        stored,
        file.len() <= MAX_FILE_BYTES,
        "the volume refused a file that fits"
    );
    serial::script(&[], usize::MAX);
    let mut sheets = Sheets::new();
    sheets.open(Some(&mut store));
    if switches & SKIP_SAVE == 0 {
        sheets.key(press(b's'), Some(&mut store));
    }
    sheets.key(press(b'e'), Some(&mut store));
    assert!(
        !sheets.editing() && !sheets.has_unsaved(),
        "opening a file left an edit open"
    );
    let log = String::from_utf8_lossy(&serial::output()).into_owned();
    let opened = log.contains("spreadsheet opened");
    assert_eq!(
        opened,
        stored && rows(file, 16).is_some(),
        "the wrong files open as a workbook"
    );
    let mut content = [0; MAX_FILE_BYTES];
    if log.contains("spreadsheet saved") {
        let length = store
            .read(FILE, &mut content)
            .expect("the saved workbook must read");
        let saved = &content[..length.expect("the saved workbook is missing")];
        let again = rows(saved, 16).expect("the saved workbook does not open again");
        // A save keeps every cell of an opened workbook as it was.
        assert!(
            !opened || Some(again) == rows(file, 16),
            "a save changed the cells"
        );
        class.text("saved");
    }
    if log.contains("spreadsheet exported") {
        let length = store
            .read(EXPORT, &mut content)
            .expect("the export must read");
        let export = &content[..length.expect("the export is missing")];
        let table = rows(export, 20).expect("the export is not six lines of four cells");
        let (mut numbers, mut errors) = (0, 0);
        for cell in table.iter().flatten() {
            let number = cell.parse::<i64>().is_ok();
            // A spreadsheet program runs a cell that starts this way.
            assert!(
                number || !cell.starts_with(['=', '+', '-', '@']),
                "the export holds a live formula: {cell}"
            );
            numbers += u64::from(number);
            errors += u64::from(*cell == "#ERR");
        }
        class
            .text("exported")
            .number(numbers.min(3))
            .number(errors.min(3));
    }
    class.number(u64::from(opened)).finish()
}
