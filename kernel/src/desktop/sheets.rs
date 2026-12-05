use super::{
    style::{button, label, Style},
    text::Text,
};
use crate::{
    keyboard::{Code, Key},
    serial,
    storage::{Store, MAX_FILE_BYTES},
    video::{Canvas, Point, Rect},
};
use core::fmt::Write;
use core::ops::Range;

pub const FILE: &str = "workbook.ksheet";
const EXPORT: &str = "workbook.csv";
const COLUMNS: usize = 4;
const ROWS: usize = 6;
const CELLS: usize = COLUMNS * ROWS;
const FIELD: usize = 16;

pub struct Sheets {
    cells: [Text<FIELD>; CELLS],
    selected: usize,
    editing: bool,
    draft: Text<FIELD>,
    dirty: bool,
    status: &'static str,
}

impl Sheets {
    pub fn new() -> Self {
        Self {
            cells: [Text::empty(); CELLS],
            selected: 0,
            editing: false,
            draft: Text::empty(),
            dirty: false,
            status: "Enter edits a cell. Try =A1+B1 or =SUM(A1:B3).",
        }
    }

    pub fn open(&mut self, store: Option<&mut Store<'_>>) {
        if self.dirty || self.editing {
            return;
        }
        let Some(store) = store else { return };
        let mut bytes = [0; MAX_FILE_BYTES];
        match store.read(FILE, &mut bytes) {
            Ok(Some(length)) => {
                let parsed = core::str::from_utf8(&bytes[..length])
                    .ok()
                    .and_then(parse_csv);
                if let Some(cells) = parsed {
                    self.cells = cells;
                    self.status = "Opened workbook.ksheet.";
                    serial::line("Kiwi OS: spreadsheet opened from disk");
                } else {
                    self.status = "The workbook is outside Kiwi Sheets' supported CSV format.";
                }
            }
            Ok(None) => {}
            Err(reason) => self.status = reason,
        }
    }

    fn save(&mut self, store: Option<&mut Store<'_>>, export: bool) {
        self.commit();
        let Some(store) = store else {
            self.status = "Attach a writable Kiwi volume to save.";
            return;
        };
        let mut content = Text::<MAX_FILE_BYTES>::empty();
        for (index, cell) in self.cells.iter().enumerate() {
            let raw = cell.as_str();
            let exported = if export && raw.starts_with('=') {
                if let Some(value) = self.value(index, 0) {
                    write!(content, "{value}")
                } else {
                    content.write_str("#ERR")
                }
            } else {
                // Spreadsheet readers interpret some leading characters as formulas.
                let escape = export
                    && raw.trim_start().starts_with(['+', '-', '@'])
                    && raw.parse::<i64>().is_err();
                if escape {
                    content
                        .write_char('\'')
                        .and_then(|_| content.write_str(raw))
                } else {
                    content.write_str(raw)
                }
            };
            let separator = if index % COLUMNS == COLUMNS - 1 {
                '\n'
            } else {
                ','
            };
            if exported
                .and_then(|_| content.write_char(separator))
                .is_err()
            {
                self.status = "Computed values exceed the capacity of the Kiwi volume.";
                return;
            }
        }
        match store.write(
            if export { EXPORT } else { FILE },
            content.as_str().as_bytes(),
        ) {
            Ok(()) if export => {
                self.status = "Exported computed values to workbook.csv.";
                serial::line("Kiwi OS: spreadsheet exported as CSV");
            }
            Ok(()) => {
                self.dirty = false;
                self.status = "Saved workbook.ksheet on the Kiwi volume.";
                serial::line("Kiwi OS: spreadsheet saved");
            }
            Err(message) => self.status = message,
        }
    }

    fn commit(&mut self) {
        if self.editing {
            self.cells[self.selected] = self.draft;
            self.editing = false;
            self.dirty = true;
            self.status = "Cell updated.";
            serial::line("Kiwi OS: spreadsheet cell committed");
        }
    }

    pub fn key(&mut self, key: Key, store: Option<&mut Store<'_>>) {
        if key.control && matches!(key.code, Code::Character(b's' | b'S')) {
            self.save(store, false);
            return;
        }
        if key.control && matches!(key.code, Code::Character(b'e' | b'E')) {
            self.save(store, true);
            return;
        }
        if key.control && matches!(key.code, Code::Character(b'o' | b'O')) {
            self.open(store);
            return;
        }
        if self.editing {
            match key.code {
                Code::Enter => self.commit(),
                Code::Escape => {
                    self.editing = false;
                }
                Code::Backspace => {
                    self.draft.backspace();
                }
                _ => {
                    if let Some(byte) = key.text().filter(|&byte| safe(byte)) {
                        let _ = self.draft.write_char(char::from(byte));
                    }
                }
            }
            return;
        }
        match key.code {
            Code::Enter => {
                self.draft = self.cells[self.selected];
                self.editing = true;
            }
            Code::Delete | Code::Backspace => {
                self.cells[self.selected] = Text::empty();
                self.dirty = true;
            }
            Code::Left if self.selected % COLUMNS > 0 => self.selected -= 1,
            Code::Right if self.selected % COLUMNS + 1 < COLUMNS => self.selected += 1,
            Code::Up if self.selected >= COLUMNS => self.selected -= COLUMNS,
            Code::Down if self.selected + COLUMNS < CELLS => self.selected += COLUMNS,
            _ => {
                if let Some(byte) = key.text().filter(|&byte| safe(byte)) {
                    self.draft = Text::empty();
                    let _ = self.draft.write_char(char::from(byte));
                    self.editing = true;
                }
            }
        }
    }

    pub fn editing(&self) -> bool {
        self.editing
    }

    pub fn has_unsaved(&self) -> bool {
        self.dirty || self.editing
    }

    pub fn click(&mut self, body: Rect, at: Point, store: Option<&mut Store<'_>>) {
        if save_button(body).contains(at) {
            self.save(store, false);
            return;
        }
        for index in 0..CELLS {
            if cell_box(body, index).contains(at) {
                self.commit();
                self.selected = index;
                return;
            }
        }
    }

    pub fn draw(&self, canvas: &mut Canvas, body: Rect, style: Style, active: bool) {
        let p = style.palette();
        let cell = self.cells[self.selected];
        let raw = if self.editing {
            self.draft.as_str()
        } else {
            cell.as_str()
        };
        let mut formula = Text::<48>::empty();
        let _ = write!(
            formula,
            "{}{}   {}",
            char::from(b'A' + (self.selected % COLUMNS) as u8),
            self.selected / COLUMNS + 1,
            raw
        );
        label(
            canvas,
            Rect::new(body.x + 13, body.y + 8, body.w - 142, 31),
            formula.as_str(),
            style.font(14, self.editing),
            p.text,
        );
        button(canvas, save_button(body), "Save", style, false);
        for (column, name) in ["A", "B", "C", "D"].into_iter().enumerate() {
            let rect = cell_box(body, column);
            label(
                canvas,
                Rect::new(rect.x + 7, body.y + 40, rect.w - 9, 26),
                name,
                style.font(14, true),
                p.quiet,
            );
        }
        for (index, entry) in self.cells.iter().enumerate() {
            let rect = cell_box(body, index);
            let selected = active && index == self.selected;
            canvas.panel(
                rect,
                4,
                if selected { p.accent_bg } else { p.raised },
                if selected { p.accent } else { p.edge },
            );
            let mut number = Text::<24>::empty();
            let raw = entry.as_str();
            let display = if raw.starts_with('=') {
                if let Some(value) = self.value(index, 0) {
                    let _ = write!(number, "{value}");
                    number.as_str()
                } else {
                    "#ERR"
                }
            } else {
                raw
            };
            label(
                canvas,
                Rect::new(rect.x + 6, rect.y, rect.w - 8, rect.h),
                display,
                style.font(14, false),
                p.text,
            );
            if index % COLUMNS == 0 {
                let mut row = Text::<4>::empty();
                let _ = write!(row, "{}", index / COLUMNS + 1);
                label(
                    canvas,
                    Rect::new(body.x + 7, rect.y, 23, rect.h),
                    row.as_str(),
                    style.font(14, false),
                    p.quiet,
                );
            }
        }
        label(
            canvas,
            Rect::new(body.x + 14, body.bottom() - 34, body.w - 25, 29),
            self.status,
            style.font(14, false),
            p.quiet,
        );
    }

    fn value(&self, index: usize, visiting: u32) -> Option<i64> {
        let bit = 1 << index;
        if visiting & bit != 0 {
            return None;
        }
        let visiting = visiting | bit;
        let raw = self.cells[index].as_str();
        let Some(expression) = raw.strip_prefix('=') else {
            return raw.parse().ok().or_else(|| raw.is_empty().then_some(0));
        };
        let expression = expression.trim();
        let operand = |value: &str| {
            let value = value.trim();
            value
                .parse::<i64>()
                .ok()
                .or_else(|| self.value(reference(value)?, visiting))
        };
        if let Some(range) = expression
            .get(..4)
            .filter(|prefix| prefix.eq_ignore_ascii_case("SUM("))
            .and_then(|_| expression[4..].strip_suffix(')'))
        {
            let (start, end) = range.split_once(':')?;
            let (start, end) = (reference(start)?, reference(end)?);
            let rows = ordered(start / COLUMNS, end / COLUMNS)?;
            let columns = ordered(start % COLUMNS, end % COLUMNS)?;
            let mut sum = 0i64;
            for row in rows {
                for column in columns.clone() {
                    sum = sum.checked_add(self.value(row * COLUMNS + column, visiting)?)?;
                }
            }
            return Some(sum);
        }
        let pair = expression
            .bytes()
            .enumerate()
            .skip(1)
            .find(|(_, byte)| b"+-*/".contains(byte));
        if let Some((at, op)) = pair {
            let (left, right) = (operand(&expression[..at])?, operand(&expression[at + 1..])?);
            return match op {
                b'+' => left.checked_add(right),
                b'-' => left.checked_sub(right),
                b'*' => left.checked_mul(right),
                _ => left.checked_div(right),
            };
        }
        operand(expression)
    }
}

fn ordered(first: usize, last: usize) -> Option<Range<usize>> {
    (first <= last).then_some(first..last + 1)
}

fn reference(name: &str) -> Option<usize> {
    let &[column, row] = name.trim().as_bytes() else {
        return None;
    };
    let column = usize::from(column.to_ascii_uppercase().checked_sub(b'A')?);
    let row = usize::from(row.checked_sub(b'1')?);
    (column < COLUMNS && row < ROWS).then_some(row * COLUMNS + column)
}

fn safe(byte: u8) -> bool {
    (b' '..=b'~').contains(&byte) && !b",\"".contains(&byte)
}

fn parse_csv(data: &str) -> Option<[Text<FIELD>; CELLS]> {
    let mut result = [Text::empty(); CELLS];
    let mut lines = data.split_terminator('\n');
    for row in result.chunks_exact_mut(COLUMNS) {
        let mut cells = lines.next()?.split(',');
        for cell in row {
            let value = cells.next()?;
            if value.len() > FIELD || !value.bytes().all(safe) {
                return None;
            }
            *cell = Text::new(value);
        }
        if cells.next().is_some() {
            return None;
        }
    }
    lines.next().is_none().then_some(result)
}

fn save_button(body: Rect) -> Rect {
    Rect::new(body.right() - 113, body.y + 9, 100, 30)
}

fn cell_box(body: Rect, index: usize) -> Rect {
    let width = (body.w - 53) / COLUMNS as i32;
    let height = ((body.h - 104) / ROWS as i32).max(14);
    Rect::new(
        body.x + 32 + (index % COLUMNS) as i32 * (width + 2),
        body.y + 65 + (index / COLUMNS) as i32 * height,
        width,
        height - 2,
    )
}
