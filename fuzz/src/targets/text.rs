//! The text field behind every editor in the desktop, driven by edit steps.
//!
//! Each input byte is one step. A plain list of bytes is kept beside the
//! field, and the two must agree after every step.
use super::Class;
use crate::desktop::text::Text;
use crate::engine::Target;

const CAPACITY: usize = 24;

pub const TARGET: Target = Target {
    name: "text",
    covers: "Text field edit steps. Input: keys typed and files opened.",
    seeds,
    run,
    limit: 400,
};

fn seeds() -> Vec<Vec<u8>> {
    vec![
        b"ab\ncd\nef"
            .iter()
            .flat_map(|&byte| [0, byte])
            .chain([7, 7, 5, 8, 6, 1, 2])
            .collect(),
        (0..30)
            .flat_map(|index| [0, b'a' + index % 26])
            .chain([9, 0, b'x', 3, 3, 2])
            .collect(),
        vec![0, b'q', 9, 3, 4, 9, 2, 9, 1, 10, 200, 11],
    ]
}

fn valid(byte: u8) -> bool {
    byte == b'\n' || (b' '..=b'~').contains(&byte)
}

fn run(input: &[u8]) -> u64 {
    assert_eq!(
        Text::<CAPACITY>::from_bytes(input).is_some(),
        input.len() <= CAPACITY && input.iter().all(|&byte| valid(byte)),
        "a text field accepted or refused the wrong bytes"
    );
    let mut text = Text::<CAPACITY>::empty();
    let (mut model, mut cursor, mut selected) = (Vec::new(), 0usize, false);
    let mut steps = input.iter().copied();
    let mut full = false;
    while let Some(step) = steps.next() {
        match step % 12 {
            0 => {
                let byte = steps.next().unwrap_or(b'a');
                let fits = valid(byte) && (selected || model.len() < CAPACITY);
                if valid(byte) && selected {
                    (model, cursor, selected) = (Vec::new(), 0, false);
                }
                if fits {
                    model.insert(cursor, byte);
                    cursor += 1;
                }
                assert_eq!(text.insert(byte), fits, "insert result");
                full |= model.len() == CAPACITY;
            }
            step @ (1 | 2) => {
                let changed = if selected {
                    (model, cursor, selected) = (Vec::new(), 0, false);
                    true
                } else if step == 1 && cursor < model.len() {
                    model.remove(cursor);
                    true
                } else if step == 2 && cursor > 0 {
                    cursor -= 1;
                    model.remove(cursor);
                    true
                } else {
                    false
                };
                let result = if step == 1 {
                    text.delete()
                } else {
                    text.backspace()
                };
                assert_eq!(result, changed, "delete result");
            }
            3 => {
                cursor = if selected {
                    0
                } else {
                    cursor.saturating_sub(1)
                };
                selected = false;
                text.left();
            }
            4 => {
                cursor = if selected {
                    model.len()
                } else {
                    (cursor + 1).min(model.len())
                };
                selected = false;
                text.right();
            }
            step @ 5..=8 => {
                match step {
                    5 => text.home(),
                    6 => text.end(),
                    _ => text.vertical(step == 7),
                }
                // Movement inside lines is checked by its limits alone.
                let line = |at: usize| model[..at].iter().filter(|&&byte| byte == b'\n').count();
                let moved = line(text.cursor().min(model.len())) as i64 - line(cursor) as i64;
                assert!(
                    matches!((step, moved), (5 | 6, 0) | (7, -1 | 0) | (8, 0 | 1)),
                    "step {step} moved the cursor {moved} lines"
                );
                cursor = text.cursor();
                selected &= step > 6 && text.selection_visible();
            }
            9 => {
                selected = !model.is_empty();
                text.select_all();
            }
            10 => {
                cursor = usize::from(steps.next().unwrap_or(0)).min(model.len());
                selected = false;
                text.move_to(cursor);
            }
            _ => {
                (model, cursor, selected) = (Vec::new(), 0, false);
                text.erase();
            }
        }
        assert_eq!(text.bytes(), &model[..], "text after step {step}");
        assert_eq!(text.as_str().as_bytes(), &model[..]);
        assert_eq!(text.cursor(), cursor, "cursor after step {step}");
        assert_eq!(
            text.selection_visible(),
            selected,
            "selection after step {step}"
        );
    }
    Class::new()
        .number(model.len().min(3) as u64)
        .number(u64::from(full))
        .number(u64::from(selected))
        .number(model.iter().filter(|&&byte| byte == b'\n').count().min(3) as u64)
        .finish()
}
