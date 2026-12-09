//! The saved permission file on the data volume.
//!
//! Input: one switch byte, then the bytes of `kiwi-privacy.cfg`. The target
//! loads the file, compares every answer with a plain reading of the same
//! bytes, then saves one more choice and clears the file.
use super::{storage::volume, Class};
use crate::engine::Target;
use crate::privacy::{Decision, FileName, Policy, POLICY};
use crate::storage::{Store, MAX_FILE_BYTES};

const SAVE_BLOCK: u8 = 1;
const MAGIC: &[u8; 8] = b"KIWIPOL1";
const RECORD: usize = 1 + 32 + 32;
const BYTES: usize = 8 + 4 * RECORD;
const APP: [u8; 32] = [0x4b; 32];

pub const TARGET: Target = Target {
    name: "privacy",
    covers: "Saved application permissions. Input: a file on the data volume.",
    seeds,
    run,
    limit: 1 + BYTES + 16,
};

fn record(choice: u8, app: u8, name: &str) -> Vec<u8> {
    let mut bytes = vec![choice];
    bytes.extend_from_slice(&[app; 32]);
    bytes.extend_from_slice(name.as_bytes());
    bytes.resize(RECORD, 0);
    bytes
}

fn seeds() -> Vec<Vec<u8>> {
    let empty = || record(0, 0, "");
    let file = |records: [Vec<u8>; 4]| [&MAGIC[..], &records.concat()].concat();
    let files = [
        file([
            record(1, 0x4b, "notes.txt"),
            record(2, 7, "a.b"),
            empty(),
            empty(),
        ]),
        file([
            record(1, 0x4b, "notes.txt"),
            record(1, 0x4b, "notes.txt"),
            empty(),
            record(2, 1, "x"),
        ]),
        file([
            record(1, 1, "a"),
            record(2, 2, "b"),
            record(1, 3, "c"),
            record(2, 4, "d"),
        ]),
        file([
            record(1, 1, "kiwi-privacy.cfg"),
            record(3, 1, "a"),
            record(1, 1, "a/b"),
            record(1, 1, ".."),
        ]),
        b"KIWIPOL0".to_vec(),
    ];
    files
        .iter()
        .flat_map(|file| [0, SAVE_BLOCK].map(|switches| [&[switches][..], file].concat()))
        .collect()
}

/// One record read the plain way: the application, the file and the choice.
fn entry(record: &[u8]) -> Option<([u8; 32], FileName, Decision)> {
    let choice = match record[0] {
        1 => Decision::Allow,
        2 => Decision::Block,
        _ => return None,
    };
    let name = &record[33..];
    let length = name
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(name.len());
    if name[length..].iter().any(|&byte| byte != 0) {
        return None;
    }
    let file = FileName::new(core::str::from_utf8(&name[..length]).ok()?)?;
    Some((record[1..33].try_into().unwrap(), file, choice))
}

/// Two records for one application and file do not agree, so they block.
fn expected(
    entries: &[([u8; 32], FileName, Decision)],
    app: &[u8; 32],
    file: FileName,
) -> Option<Decision> {
    let mut same = entries
        .iter()
        .filter(|(other, name, _)| other == app && name.text() == file.text());
    let first = same.next()?.2;
    Some(if same.next().is_some() {
        Decision::Block
    } else {
        first
    })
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
    let stored = store.write(POLICY, file).is_ok();
    assert_eq!(
        stored,
        file.len() <= MAX_FILE_BYTES,
        "the volume refused a file that fits"
    );
    let mut policy = Policy::load(Some(&mut store));
    let records = if file.len() == BYTES && file.starts_with(MAGIC) {
        &file[8..]
    } else {
        &[]
    };
    let mut entries: Vec<_> = records.chunks_exact(RECORD).filter_map(entry).collect();
    // Every name a record could hold gets the answer the plain reading gives.
    for record in file.get(8..).unwrap_or(&[]).chunks(RECORD) {
        let text = |bytes: &[u8]| core::str::from_utf8(bytes).ok().and_then(FileName::new);
        let name = record.get(33..).unwrap_or(&[]);
        let end = name
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(name.len());
        let (Some(app), Some(name)) = (record.get(1..33), text(&name[..end])) else {
            continue;
        };
        let app: [u8; 32] = app.try_into().unwrap();
        let answer = policy.choice(&app, name);
        assert!(
            answer == expected(&entries, &app, name),
            "a loaded choice differs from the file"
        );
        class.number(answer.map_or(0, |choice| 1 + u64::from(choice == Decision::Allow)));
    }
    let notes = FileName::new("notes.txt").unwrap();
    let choice = if switches & SAVE_BLOCK != 0 {
        Decision::Block
    } else {
        Decision::Allow
    };
    let before = expected(&entries, &APP, notes);
    match policy.store_choice(Some(&mut store), APP, notes, choice) {
        Ok(()) => {
            // The saved choice takes the first matching record, else a free one.
            match entries
                .iter_mut()
                .find(|(app, name, _)| *app == APP && name.text() == "notes.txt")
            {
                Some(found) => found.2 = choice,
                None => entries.push((APP, notes, choice)),
            }
            let after = expected(&entries, &APP, notes);
            assert!(
                policy.choice(&APP, notes) == after,
                "the saved choice is not the one in use"
            );
            let reloaded = Policy::load(Some(&mut store));
            assert!(
                reloaded.choice(&APP, notes) == after,
                "the saved choice did not reach the volume"
            );
            class.text("saved");
        }
        Err(reason) => {
            assert!(
                entries.len() == 4 && before.is_none(),
                "a choice was refused with a slot free"
            );
            class.text(reason);
        }
    }
    policy
        .clear(Some(&mut store))
        .expect("clearing the choices must work");
    let cleared = Policy::load(Some(&mut store));
    assert!(
        cleared.choice(&APP, notes).is_none(),
        "a cleared choice came back"
    );
    class.finish()
}
