use super::{
    privacy::Privacy,
    sheets::{self, Sheets},
    style::{button, label, Icon, Style},
    text::Text,
    windows::App,
};
use crate::{
    keyboard::{Code, Key},
    serial,
    storage::{FileInfo, Store, MAX_FILES, MAX_FILE_BYTES},
    video::{Canvas, Font, Point, Rect},
    x86::interrupts,
};
use core::fmt::Write;

const CATALOG: &str = include_str!("../../../catalog/projects.tsv");
const PREFS: &str = "kiwi-prefs.cfg";
const DEFAULT_NAME: &str = "notes.txt";
const EMPTY_VOLUME: &str = "Attach a Kiwi data volume to save files.";

pub enum Action {
    None,
    Open(App),
    Notice(&'static str),
    Settings(usize),
}

pub struct Apps<'a> {
    data: Option<Store<'a>>,
    files: [Option<FileInfo>; MAX_FILES],
    selected: usize,
    project: usize,
    pub document: Document,
    pub privacy: Privacy,
    pub sheets: Sheets,
    terminal: Terminal,
    pub settings_row: usize,
}

impl<'a> Apps<'a> {
    pub fn new(mut data: Option<Store<'a>>) -> Self {
        let privacy = Privacy::new(data.as_mut());
        let mut apps = Self {
            data,
            files: [None; MAX_FILES],
            selected: 0,
            project: 0,
            document: Document::new(),
            privacy,
            sheets: Sheets::new(),
            terminal: Terminal::new(),
            settings_row: 0,
        };
        let _ = apps.refresh_files();
        apps
    }

    pub fn preferences(&mut self) -> Style {
        let mut result = Style::new();
        let mut scratch = [0; MAX_FILE_BYTES];
        if let Some(store) = self.data.as_mut() {
            let result_length = store.read(PREFS, &mut scratch);
            if matches!(result_length, Ok(Some(3 | 4)))
                && scratch[0] < 3
                && scratch[1] < 2
                && scratch[2] < 2
            {
                result.scale = usize::from(scratch[0]);
                result.contrast = scratch[1] != 0;
                result.reduced_motion = scratch[2] != 0;
                result.adaptive_motion = result_length == Ok(Some(4)) && scratch[3] == 1;
            }
        }
        result
    }

    pub fn write_preferences(&mut self, style: Style) -> Result<(), &'static str> {
        let data = self.data.as_mut().ok_or(EMPTY_VOLUME)?;
        if !data.writable() {
            return Err("Settings changed for this session. The disk is read-only.");
        }
        let bytes = [
            style.scale as u8,
            u8::from(style.contrast),
            u8::from(style.reduced_motion),
            u8::from(style.adaptive_motion),
        ];
        data.write(PREFS, &bytes[..if style.adaptive_motion { 4 } else { 3 }])
    }

    pub fn refresh_files(&mut self) -> Result<(), &'static str> {
        self.files = [None; MAX_FILES];
        if let Some(data) = self.data.as_mut() {
            for (next, file) in self.files.iter_mut().zip(
                data.list()?
                    .into_iter()
                    .flatten()
                    .filter(|file| crate::privacy::shareable(file.name())),
            ) {
                *next = Some(file);
            }
        }
        self.selected = self.selected.min(self.file_count().saturating_sub(1));
        self.privacy.refresh(&self.files);
        Ok(())
    }

    fn file_count(&self) -> usize {
        self.files.iter().flatten().count()
    }

    fn file_window(&self, body: Rect) -> (usize, usize) {
        let rows = ((body.h - 114) / 35).max(1) as usize;
        (self.selected.saturating_sub(rows - 1), rows)
    }

    fn store_writable(&self) -> bool {
        self.data.as_ref().is_some_and(Store::writable)
    }

    fn storage_label(&self) -> &'static str {
        if self.store_writable() {
            "Kiwi data volume"
        } else if self.data.is_some() {
            "Kiwi data volume is read-only"
        } else {
            "No Kiwi data volume"
        }
    }

    fn selected_document(&mut self) -> Action {
        let Some(file) = self.files[self.selected] else {
            return Action::None;
        };
        if file.name() == sheets::FILE {
            return Action::Open(App::Sheets);
        }
        if self.document.dirty && self.document.name.as_str() != file.name() {
            return Action::Notice("Save the current document before opening another file.");
        }
        if self.document.dirty {
            return Action::Open(App::Editor);
        }
        let mut contents = [0; MAX_FILE_BYTES];
        let result = self.data.as_mut().unwrap().read(file.name(), &mut contents);
        match result {
            Ok(Some(size)) => {
                let Some(text) = Text::from_bytes(&contents[..size]) else {
                    return Action::Notice("The editor can open plain ASCII text files.");
                };
                self.document = Document::new();
                self.document.name = Text::new(file.name());
                self.document.original = self.document.name;
                self.document.body = text;
                self.document.existing = true;
                serial::line("Kiwi OS: document opened from disk");
                Action::Open(App::Editor)
            }
            Ok(None) => Action::Notice("The file is unavailable."),
            Err(message) => Action::Notice(message),
        }
    }

    fn new_document(&mut self) -> Action {
        if self.document.dirty {
            return Action::Notice("Save the current document before creating another file.");
        }
        self.document = Document::new();
        if self
            .files
            .iter()
            .flatten()
            .any(|file| file.name() == DEFAULT_NAME)
        {
            self.document.name.erase();
            self.document.focus = DocumentField::Name;
        }
        Action::Open(App::Editor)
    }

    pub fn save(&mut self) -> Action {
        let name = self.document.name.as_str();
        if !crate::privacy::shareable(name) || name.is_empty() {
            return Action::Notice("Enter a valid file name first.");
        }
        if self.files.iter().flatten().any(|file| file.name() == name)
            && (!self.document.existing || self.document.original.as_str() != name)
        {
            return Action::Notice(
                "That file already exists. Open it in Files or choose another name.",
            );
        }
        let Some(store) = self.data.as_mut() else {
            return Action::Notice(EMPTY_VOLUME);
        };
        match store.write(name, self.document.body.bytes()) {
            Ok(()) => {
                self.document.original = self.document.name;
                self.document.existing = true;
                self.document.dirty = false;
                let _ = self.refresh_files();
                serial::line("Kiwi OS: document safely saved");
                Action::Notice("File saved to the Kiwi data volume.")
            }
            Err(message) => Action::Notice(message),
        }
    }

    pub fn open_sheets(&mut self) {
        self.sheets.open(self.data.as_mut());
    }

    pub fn tick(&mut self, now: u64, privacy_active: bool) -> bool {
        self.privacy.tick(now, privacy_active, self.data.as_mut())
    }

    pub fn key(&mut self, app: App, key: Key) -> Action {
        match app {
            App::Home if key.code == Code::Enter => Action::Open(App::Catalog),
            App::Home if key.code == Code::Right => Action::Open(App::Catalog),
            App::Home if key.code == Code::Left => Action::Open(App::Privacy),
            App::Files => match key.code {
                Code::Up => {
                    self.selected = self.selected.saturating_sub(1);
                    Action::None
                }
                Code::Down => {
                    self.selected = (self.selected + 1).min(self.file_count().saturating_sub(1));
                    Action::None
                }
                Code::Enter => self.selected_document(),
                Code::Character(b'n' | b'N') if key.control => self.new_document(),
                _ => Action::None,
            },
            App::Editor => {
                if key.control && matches!(key.code, Code::Character(b's' | b'S'))
                    || key.code == Code::Enter && self.document.focus == DocumentField::Save
                {
                    self.save()
                } else if key.control && matches!(key.code, Code::Character(b'o' | b'O')) {
                    Action::Open(App::Files)
                } else {
                    self.document.input(key);
                    Action::None
                }
            }
            App::Terminal => {
                if key.code == Code::Enter {
                    self.execute_command();
                } else {
                    edit(&mut self.terminal.prompt, key, false);
                }
                Action::None
            }
            App::Settings => match key.code {
                Code::Up => {
                    self.settings_row = self.settings_row.saturating_sub(1);
                    Action::None
                }
                Code::Down => {
                    self.settings_row = (self.settings_row + 1).min(3);
                    Action::None
                }
                Code::Tab => {
                    self.settings_row = (self.settings_row + if key.shift { 3 } else { 1 }) % 4;
                    Action::None
                }
                Code::Enter | Code::Space => Action::Settings(self.settings_row),
                _ => Action::None,
            },
            App::Catalog => match key.code {
                Code::Left => Action::Open(App::Home),
                Code::Right => Action::Open(App::Privacy),
                Code::Down => {
                    self.select_project((self.project + 1).min(project_count().saturating_sub(1)));
                    Action::None
                }
                Code::Up => {
                    self.select_project(self.project.saturating_sub(1));
                    Action::None
                }
                _ => Action::None,
            },
            App::Privacy if key.code == Code::Left && self.privacy.navigation_shortcuts() => {
                Action::Open(App::Catalog)
            }
            App::Privacy if key.code == Code::Right && self.privacy.navigation_shortcuts() => {
                Action::Open(App::Home)
            }
            App::Sheets => {
                self.sheets.key(key, self.data.as_mut());
                Action::None
            }
            App::Privacy => {
                self.privacy.key(key, self.data.as_mut());
                Action::None
            }
            _ => Action::None,
        }
    }

    pub fn click(&mut self, app: App, body: Rect, point: Point, style: Style) -> Action {
        match app {
            App::Home => {
                if home_button(body, 0).contains(point) {
                    Action::Open(App::Files)
                } else if home_button(body, 1).contains(point) {
                    Action::Open(App::Catalog)
                } else {
                    Action::None
                }
            }
            App::Files => {
                if field_button(body, 0).contains(point) {
                    return self.new_document();
                }
                if field_button(body, 1).contains(point) {
                    return self.selected_document();
                }
                let (skip, rows) = self.file_window(body);
                for index in skip..(skip + rows).min(self.file_count()) {
                    if file_row(body, index - skip).contains(point) {
                        self.selected = index;
                        break;
                    }
                }
                Action::None
            }
            App::Editor => {
                if field_button(body, 1).contains(point) {
                    self.document.focus = DocumentField::Save;
                    self.save()
                } else {
                    self.document.point(body, point, style.font(14, false));
                    Action::None
                }
            }
            App::Settings => {
                for index in 0..4 {
                    if settings_row(body, index).contains(point) {
                        self.settings_row = index;
                        return Action::Settings(index);
                    }
                }
                Action::None
            }
            App::Catalog => {
                let (skip, rows) = catalog_window(body, self.project);
                for index in skip..(skip + rows).min(project_count()) {
                    if catalog_row(body, index - skip).contains(point) {
                        self.select_project(index);
                        break;
                    }
                }
                Action::None
            }
            App::Sheets => {
                self.sheets.click(body, point, self.data.as_mut());
                Action::None
            }
            App::Privacy => {
                self.privacy.click(body, point, self.data.as_mut());
                Action::None
            }
            _ => Action::None,
        }
    }

    fn select_project(&mut self, project: usize) {
        self.project = project;
        self.announce_project();
    }

    pub fn announce_project(&self) {
        serial::write("Kiwi OS: selected ");
        serial::line(catalog(self.project).0);
    }

    fn execute_command(&mut self) {
        let input = self.terminal.prompt;
        self.terminal.prompt.erase();
        let mut echo = Text::new("> ");
        let _ = echo.write_str(input.as_str());
        self.terminal.log(echo);
        let command = input.as_str().trim();
        let (verb, value) = command
            .split_once(' ')
            .map_or((command, ""), |(verb, value)| (verb, value.trim_start()));
        match verb {
            "" => (),
            "clear" => self.terminal.lines = [Text::empty(); 12],
            "help" => self
                .terminal
                .message("help   ls   cat FILE   echo TEXT   uptime   clear"),
            "echo" => self.terminal.message(value),
            "uptime" => {
                let mut text = Text::empty();
                let _ = write!(
                    text,
                    "{} seconds since startup",
                    interrupts::ticks() / interrupts::FREQUENCY
                );
                self.terminal.log(text);
            }
            "ls" => {
                let _ = self.refresh_files();
                if self.file_count() == 0 {
                    self.terminal.message("No files on the Kiwi data volume.");
                }
                for file in self.files.into_iter().flatten() {
                    self.terminal.message(file.name());
                }
            }
            "cat" if !value.is_empty() && value != PREFS => {
                let mut buffer = [0; MAX_FILE_BYTES];
                match self
                    .data
                    .as_mut()
                    .map(|store| store.read(value, &mut buffer))
                {
                    Some(Ok(Some(size))) => {
                        if let Ok(text) = core::str::from_utf8(&buffer[..size]) {
                            for line in text.split('\n') {
                                self.terminal.message(line);
                            }
                        } else {
                            self.terminal
                                .message("The file is not supported plain text.");
                        }
                    }
                    Some(Err(message)) => self.terminal.message(message),
                    _ => self.terminal.message("File unavailable."),
                }
            }
            "cat" => self.terminal.message("Enter a file name after cat."),
            _ => self
                .terminal
                .message("Unknown command. Type help for available commands."),
        }
        if !verb.is_empty() {
            serial::line("Kiwi OS: terminal command completed");
        }
    }

    pub fn draw(&self, canvas: &mut Canvas, app: App, body: Rect, style: Style, active: bool) {
        let p = style.palette();
        let interior = body.inset(12);
        let heading = |canvas: &mut Canvas, title| {
            label(
                canvas,
                Rect::new(interior.x, body.y, interior.w, 48),
                title,
                style.font(23, true),
                p.text,
            )
        };
        match app {
            App::Home => {
                let large = body.h >= 250;
                if large {
                    let logo = Rect::new(interior.x, interior.y + 7, 50, 50);
                    canvas.rounded(logo, 13, p.accent);
                    Icon::Leaf.draw(canvas, Point::new(logo.x + 15, logo.y + 15), 0x15241a);
                }
                let title_y = if large { interior.y + 68 } else { body.y + 8 };
                label(
                    canvas,
                    Rect::new(interior.x, title_y, interior.w, 48),
                    "Welcome to Kiwi",
                    style.font(if large { 30 } else { 23 }, true),
                    p.text,
                );
                label(
                    canvas,
                    Rect::new(interior.x, title_y + 53, interior.w, 28),
                    self.storage_label(),
                    style.font(14, false),
                    p.quiet,
                );
                button(canvas, home_button(body, 0), "Browse files", style, false);
                button(canvas, home_button(body, 1), "CAS-TX apps", style, false);
                label(
                    canvas,
                    Rect::new(interior.x, body.bottom() - 37, interior.w, 26),
                    "F2  Search apps       Alt+Tab  Switch windows",
                    style.font(14, false),
                    p.quiet,
                );
            }
            App::Files => {
                heading(canvas, "Files");
                label(
                    canvas,
                    Rect::new(interior.x, body.y + 41, interior.w, 31),
                    self.storage_label(),
                    style.font(14, false),
                    p.quiet,
                );
                button(canvas, field_button(body, 0), "New", style, false);
                button(canvas, field_button(body, 1), "Open", style, false);
                if self.file_count() == 0 {
                    label(
                        canvas,
                        Rect::new(interior.x, body.y + 85, interior.w, 40),
                        "No saved files. Use New to write one.",
                        style.font(14, false),
                        p.quiet,
                    );
                }
                let (skip, rows) = self.file_window(body);
                for (index, file) in self
                    .files
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .skip(skip)
                    .take(rows)
                {
                    let rect = file_row(body, index - skip);
                    let selected = index == self.selected;
                    canvas.panel(
                        rect,
                        7,
                        if selected { p.accent_bg } else { p.raised },
                        if selected && active { p.accent } else { p.edge },
                    );
                    let mut info = Text::<24>::empty();
                    let _ = write!(info, "{} B", file.size);
                    label(
                        canvas,
                        Rect::new(rect.x + 10, rect.y, rect.w - 86, rect.h),
                        file.name(),
                        style.font(14, true),
                        p.text,
                    );
                    label(
                        canvas,
                        Rect::new(rect.right() - 71, rect.y, 64, rect.h),
                        info.as_str(),
                        style.font(14, false),
                        p.quiet,
                    );
                }
            }
            App::Editor => self
                .document
                .draw(canvas, body, style, active, self.store_writable()),
            App::Terminal => self.terminal.draw(canvas, body, style, active),
            App::Settings => {
                heading(canvas, "Accessibility");
                draw_settings(canvas, body, style, active.then_some(self.settings_row));
            }
            App::Catalog => {
                heading(canvas, "CAS-TX apps");
                label(
                    canvas,
                    Rect::new(interior.x, body.y + 41, interior.w, 29),
                    "Offline catalog",
                    style.font(14, false),
                    p.quiet,
                );
                let (skip, rows) = catalog_window(body, self.project);
                for index in skip..(skip + rows).min(project_count()) {
                    let rect = catalog_row(body, index - skip);
                    let selected = index == self.project;
                    canvas.panel(
                        rect,
                        7,
                        if selected { p.accent_bg } else { p.raised },
                        if selected && active { p.accent } else { p.edge },
                    );
                    label(
                        canvas,
                        rect.inset(8),
                        catalog(index).0,
                        style.font(14, true),
                        p.text,
                    );
                }
                label(
                    canvas,
                    Rect::new(interior.x, body.bottom() - 34, interior.w, 26),
                    catalog(self.project).1,
                    style.font(14, false),
                    p.quiet,
                );
            }
            App::Privacy => self.privacy.draw(canvas, body, style, active),
            App::Sheets => self.sheets.draw(canvas, body, style, active),
        }
    }
}

pub fn settings_row(body: Rect, index: usize) -> Rect {
    Rect::new(
        body.x + 12,
        body.y + 49 + index as i32 * 44,
        body.w - 24,
        36,
    )
}

pub fn draw_settings(canvas: &mut Canvas, body: Rect, style: Style, focused: Option<usize>) {
    let p = style.palette();
    let settings = [
        ("Text size", ["100%", "125%", "150%"][style.scale]),
        ("High contrast", if style.contrast { "On" } else { "Off" }),
        (
            "Reduce motion",
            if style.reduced_motion { "On" } else { "Off" },
        ),
        (
            "Local performance tuning",
            if style.adaptive_motion { "On" } else { "Off" },
        ),
    ];
    for (index, (name, state)) in settings.into_iter().enumerate() {
        let rect = settings_row(body, index);
        let active = focused == Some(index);
        canvas.panel(rect, 8, p.raised, if active { p.accent } else { p.edge });
        label(
            canvas,
            Rect::new(rect.x + 11, rect.y, rect.w - 100, rect.h),
            name,
            style.font(14, true),
            p.text,
        );
        label(
            canvas,
            Rect::new(rect.right() - 80, rect.y, 73, rect.h),
            state,
            style.font(14, false),
            p.accent,
        );
    }
}

fn home_button(body: Rect, i: i32) -> Rect {
    let width = (body.w - 36) / 2;
    Rect::new(
        body.x + 12 + i * (width + 12),
        body.y + if body.h >= 250 { 181 } else { 90 },
        width,
        42,
    )
}
fn field_button(body: Rect, i: i32) -> Rect {
    Rect::new(body.right() - 91 - (1 - i) * 80, body.y + 8, 74, 34)
}
fn file_row(body: Rect, i: usize) -> Rect {
    Rect::new(body.x + 12, body.y + 77 + i as i32 * 35, body.w - 24, 31)
}
fn name_field(body: Rect) -> Rect {
    Rect::new(body.x + 12, body.y + 8, body.w - 112, 34)
}
fn catalog_row(body: Rect, i: usize) -> Rect {
    Rect::new(body.x + 12, body.y + 75 + i as i32 * 36, body.w - 24, 32)
}
fn catalog_window(body: Rect, selected: usize) -> (usize, usize) {
    let rows = ((body.h - 119) / 36).max(1) as usize;
    (selected.saturating_sub(rows - 1), rows)
}
fn project_count() -> usize {
    CATALOG.lines().count()
}
fn catalog(index: usize) -> (&'static str, &'static str) {
    let mut fields = CATALOG.lines().nth(index).unwrap_or("").split('\t').skip(1);
    (fields.next().unwrap_or(""), fields.next().unwrap_or(""))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DocumentField {
    Body,
    Name,
    Save,
}

pub struct Document {
    name: Text<32>,
    original: Text<32>,
    body: Text<MAX_FILE_BYTES>,
    pub dirty: bool,
    existing: bool,
    focus: DocumentField,
}

impl Document {
    fn new() -> Self {
        Self {
            name: Text::new(DEFAULT_NAME),
            original: Text::empty(),
            body: Text::empty(),
            dirty: false,
            existing: false,
            focus: DocumentField::Body,
        }
    }

    fn input(&mut self, key: Key) {
        if key.code == Code::Tab {
            self.focus = match (self.focus, key.shift) {
                (DocumentField::Body, false) | (DocumentField::Save, true) => DocumentField::Name,
                (DocumentField::Name, false) | (DocumentField::Body, true) => DocumentField::Save,
                _ => DocumentField::Body,
            };
            return;
        }
        self.dirty |= match self.focus {
            DocumentField::Body => edit(&mut self.body, key, true),
            DocumentField::Name => edit(&mut self.name, key, false),
            DocumentField::Save => false,
        };
    }

    fn point(&mut self, body: Rect, point: Point, font: Font) {
        let name = name_field(body);
        if name.contains(point) {
            self.focus = DocumentField::Name;
            self.name
                .move_to(nearest(self.name.as_str(), font, point.x - name.x - 6));
        } else {
            self.focus = DocumentField::Body;
            let viewport = editor_paper(body).inset(12);
            if viewport.contains(point) {
                let height = font.size() + 6;
                let (first, _) = editor_rows(viewport, &self.body, font);
                let index = first + ((point.y - viewport.y) / height) as usize;
                let offset = rows(self.body.as_str(), font, viewport.w - 3)
                    .nth(index)
                    .map_or(self.body.bytes().len(), |(start, text)| {
                        start + nearest(text, font, point.x - viewport.x)
                    });
                self.body.move_to(offset);
            }
        }
    }

    fn draw(&self, canvas: &mut Canvas, body: Rect, style: Style, active: bool, writable: bool) {
        let p = style.palette();
        let focused = |field| active && self.focus == field;
        let name = name_field(body);
        canvas.panel(
            name,
            8,
            p.raised,
            if focused(DocumentField::Name) {
                p.accent
            } else {
                p.edge
            },
        );
        let font = style.font(14, false);
        label(
            canvas,
            name.inset(6),
            if self.name.as_str().is_empty() {
                "File name"
            } else {
                self.name.as_str()
            },
            font,
            p.text,
        );
        if focused(DocumentField::Name) && self.name.selection_visible() {
            canvas.rect(
                Rect::new(
                    name.x + 6,
                    name.y + 4,
                    font.width(self.name.as_str()).min(name.w - 12),
                    name.h - 8,
                ),
                p.accent_bg,
            );
            label(canvas, name.inset(6), self.name.as_str(), font, p.text);
        } else if focused(DocumentField::Name) {
            caret(
                canvas,
                name.inset(6),
                self.name.as_str(),
                self.name.cursor(),
                font,
                p.accent,
            );
        }
        button(
            canvas,
            field_button(body, 1),
            "Save",
            style,
            focused(DocumentField::Save),
        );
        let paper = editor_paper(body);
        canvas.panel(
            paper,
            10,
            p.base,
            if focused(DocumentField::Body) {
                p.accent
            } else {
                p.edge
            },
        );
        let viewport = paper.inset(12);
        if self.body.bytes().is_empty() {
            label(
                canvas,
                Rect::new(viewport.x + 8, viewport.y - 3, viewport.w - 8, 24),
                "Start writing",
                font,
                p.quiet,
            );
        }
        document_text(
            canvas,
            viewport,
            &self.body,
            font,
            style.palette(),
            focused(DocumentField::Body),
        );
        let mut status = Text::<96>::empty();
        let _ = write!(
            status,
            "{} words  |  {} characters",
            self.body.as_str().split_ascii_whitespace().count(),
            self.body.bytes().len()
        );
        let _ = status.write_str(if !writable {
            "  |  Needs a writable volume"
        } else if self.dirty {
            "  |  Unsaved changes"
        } else {
            ""
        });
        label(
            canvas,
            Rect::new(paper.x, paper.bottom() + 4, paper.w, 28),
            status.as_str(),
            style.font(14, false),
            p.quiet,
        );
    }
}

fn edit<const N: usize>(buffer: &mut Text<N>, key: Key, multiline: bool) -> bool {
    if key.control && matches!(key.code, Code::Character(b'a' | b'A')) {
        buffer.select_all();
        return false;
    }
    match key.code {
        Code::Up if multiline => buffer.vertical(true),
        Code::Down if multiline => buffer.vertical(false),
        Code::Left => buffer.left(),
        Code::Right => buffer.right(),
        Code::Home => buffer.home(),
        Code::End => buffer.end(),
        Code::Backspace => return buffer.backspace(),
        Code::Delete => return buffer.delete(),
        Code::Enter if multiline => return buffer.insert(b'\n'),
        _ => return key.text().is_some_and(|byte| buffer.insert(byte)),
    }
    false
}

fn caret(canvas: &mut Canvas, rect: Rect, text: &str, position: usize, font: Font, color: u32) {
    let x = (rect.x + font.width(&text[..position])).min(rect.right() - 1);
    canvas.rect(Rect::new(x, rect.y + 2, 2, (rect.h - 4).max(1)), color);
}

fn rows(text: &str, font: Font, width: i32) -> impl Iterator<Item = (usize, &str)> {
    let mut offset = Some(0);
    core::iter::from_fn(move || {
        let start = offset?;
        let rest = &text[start..];
        let mut line = 0;
        let mut pixels = 0;
        for (index, byte) in rest.bytes().enumerate() {
            if byte == b'\n' {
                offset = Some(start + index + 1);
                return Some((start, &rest[..index]));
            }
            pixels += font.width(&rest[index..index + 1]);
            if pixels > width && index > 0 {
                offset = Some(start + index);
                return Some((start, &rest[..index]));
            }
            line = index + 1;
        }
        offset = None;
        Some((start, &rest[..line]))
    })
}

fn editor_paper(body: Rect) -> Rect {
    Rect::new(body.x + 12, body.y + 55, body.w - 24, body.h - 92)
}

fn nearest(text: &str, font: Font, x: i32) -> usize {
    let mut pen = 0;
    for i in 0..text.len() {
        let advance = font.width(&text[i..i + 1]);
        if x < pen + advance / 2 {
            return i;
        }
        pen += advance;
    }
    text.len()
}

fn editor_rows(viewport: Rect, text: &Text<MAX_FILE_BYTES>, font: Font) -> (usize, usize) {
    let visible = (viewport.h / (font.size() + 6)).max(1) as usize;
    let on = rows(text.as_str(), font, viewport.w - 3)
        .enumerate()
        .take_while(|(_, (start, _))| *start <= text.cursor())
        .last()
        .map_or(0, |(n, _)| n);
    (on.saturating_sub(visible - 1), on)
}

fn document_text(
    canvas: &mut Canvas,
    viewport: Rect,
    text: &Text<MAX_FILE_BYTES>,
    font: Font,
    p: super::style::Palette,
    focus: bool,
) {
    let line_height = font.size() + 6;
    let visible = (viewport.h / line_height).max(1) as usize;
    let (first, on) = editor_rows(viewport, text, font);
    for (n, (start, line)) in rows(text.as_str(), font, viewport.w - 3)
        .enumerate()
        .skip(first)
        .take(visible)
    {
        let rect = Rect::new(
            viewport.x,
            viewport.y + (n - first) as i32 * line_height,
            viewport.w,
            line_height,
        );
        if focus && text.selection_visible() {
            canvas.rect(
                Rect::new(rect.x, rect.y + 2, font.width(line), rect.h - 4),
                p.accent_bg,
            );
        }
        label(canvas, rect, line, font, p.text);
        if n == on && focus && !text.selection_visible() {
            caret(
                canvas,
                rect,
                line,
                (text.cursor() - start).min(line.len()),
                font,
                p.accent,
            );
        }
    }
}

struct Terminal {
    lines: [Text<100>; 12],
    prompt: Text<96>,
}

impl Terminal {
    fn new() -> Self {
        let mut term = Self {
            lines: [Text::empty(); 12],
            prompt: Text::empty(),
        };
        term.message("Type help for available commands.");
        term
    }
    fn log(&mut self, line: Text<100>) {
        self.lines.rotate_left(1);
        self.lines[11] = line;
    }
    fn message(&mut self, message: &str) {
        self.log(Text::new(message));
    }

    fn draw(&self, canvas: &mut Canvas, body: Rect, style: Style, active: bool) {
        let p = style.palette();
        let panel = body.inset(10);
        canvas.panel(panel, 10, p.base, if active { p.accent } else { p.edge });
        let area = panel.inset(12);
        let font = style.font(14, false);
        let line_height = font.size() + 7;
        let visible = ((area.h - line_height - 10) / line_height).clamp(1, 12) as usize;
        let first = self
            .lines
            .iter()
            .position(|line| !line.bytes().is_empty())
            .unwrap_or(12)
            .max(12 - visible);
        for (row, line) in self.lines.iter().skip(first).enumerate() {
            label(
                canvas,
                Rect::new(
                    area.x,
                    area.y + row as i32 * line_height,
                    area.w,
                    line_height,
                ),
                line.as_str(),
                font,
                p.quiet,
            );
        }
        let prompt = Rect::new(
            area.x + 20,
            area.bottom() - line_height,
            area.w - 20,
            line_height,
        );
        label(
            canvas,
            Rect::new(area.x, prompt.y, 18, line_height),
            ">",
            font,
            p.accent,
        );
        label(canvas, prompt, self.prompt.as_str(), font, p.text);
        if active {
            caret(
                canvas,
                prompt,
                self.prompt.as_str(),
                self.prompt.cursor(),
                font,
                p.accent,
            );
        }
    }
}
