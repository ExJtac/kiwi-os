use super::{
    style::{button, label, Style},
    text::Text,
};
use crate::{
    keyboard::{Code, Key},
    package::{self, Identity, Package},
    privacy::{self, Decision, FileName, Policy},
    process::{AppEvent, Application},
    serial,
    storage::{FileInfo, Store, MAX_FILES, MAX_FILE_BYTES},
    video::{Canvas, Point, Rect},
    x86::interrupts,
};
use core::fmt::Write;

#[derive(Clone, Copy)]
enum Command {
    Run,
    #[cfg(feature = "linux-pilot")]
    BusyBox,
    Revoke,
    Inspect,
}

const ACTIONS: &[(Command, &str)] = &[
    (Command::Run, "Run app"),
    #[cfg(feature = "linux-pilot")]
    (Command::BusyBox, "BusyBox wc"),
    (Command::Revoke, "Revoke saved"),
    (Command::Inspect, "Check integrity"),
];

#[cfg(not(feature = "privacy-probe"))]
const DAY: u64 = interrupts::FREQUENCY * 86_400;
#[cfg(feature = "privacy-probe")]
const DAY: u64 = interrupts::FREQUENCY * 3;

struct Run {
    code: Application,
    app: Identity,
    file: Option<FileName>,
    declared: u16,
    requests: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    Running,
    Ask,
    Result(u64),
    Blocked,
    Failed,
}

pub struct Privacy {
    policy: Policy,
    state: State,
    files: [Option<FileName>; MAX_FILES],
    selected: usize,
    run: Option<Run>,
    app: Text<32>,
    message: &'static str,
    integrity: &'static str,
    next_scan: u64,
    action: Option<u64>,
    word_count: bool,
    focus: usize,
}

impl Privacy {
    pub fn new(mut store: Option<&mut Store<'_>>) -> Self {
        let policy = Policy::load(store.as_deref_mut());
        let mut privacy = Self {
            policy,
            state: State::Idle,
            files: [None; MAX_FILES],
            selected: 0,
            run: None,
            app: Text::new("Document Inspector"),
            message: "",
            integrity: "No offline package loaded.",
            next_scan: DAY,
            action: None,
            word_count: false,
            focus: 0,
        };
        privacy.scan(store);
        privacy
    }

    pub fn refresh(&mut self, files: &[Option<FileInfo>; MAX_FILES]) {
        if self.state == State::Ask || self.state == State::Running {
            return;
        }
        self.files = [None; MAX_FILES];
        for (destination, source) in self.files.iter_mut().zip(
            files
                .iter()
                .flatten()
                .filter_map(|file| FileName::new(file.name())),
        ) {
            *destination = Some(source);
        }
        self.selected = self.selected.min(self.file_count().saturating_sub(1));
    }

    pub fn asking(&self) -> bool {
        self.state == State::Ask
    }

    pub fn key(&mut self, key: Key, store: Option<&mut Store<'_>>) {
        if self.asking() {
            if key.control || key.alt || key.super_key {
                return;
            }
            let action = match key.code {
                Code::Character(b'1') => Some(0),
                Code::Character(b'2') => Some(1),
                Code::Character(b'3') => Some(2),
                Code::Enter | Code::Space => Some(self.focus),
                Code::Escape => {
                    self.answer(2, store, false);
                    return;
                }
                Code::Right | Code::Tab => {
                    self.focus = (self.focus + if key.shift { 2 } else { 1 }) % 3;
                    None
                }
                Code::Left => {
                    self.focus = (self.focus + 2) % 3;
                    None
                }
                _ => None,
            };
            if let Some(action) = action {
                self.answer(action, store, true);
            }
            return;
        }
        match key.code {
            Code::Up => self.selected = self.selected.saturating_sub(1),
            Code::Down => {
                self.selected = (self.selected + 1).min(self.file_count().saturating_sub(1))
            }
            Code::Enter | Code::Character(b'r' | b'R') => self.start(store),
            #[cfg(feature = "linux-pilot")]
            Code::Character(b'l' | b'L') => self.start_linux(),
            #[cfg(feature = "linux-pilot-probe")]
            Code::Character(b'k' | b'K') => self.start_linux_fault(),
            Code::Character(b'v' | b'V') => self.revoke(store),
            Code::Character(b'i' | b'I') => self.scan(store),
            _ => {}
        }
    }

    pub fn click(&mut self, body: Rect, point: Point, store: Option<&mut Store<'_>>) {
        if self.asking() {
            for index in 0..3 {
                if option_rect(body, index, 3).contains(point) {
                    self.answer(index, store, true);
                    return;
                }
            }
        } else {
            for (index, &(command, _)) in ACTIONS.iter().enumerate() {
                if option_rect(body, index, ACTIONS.len() as i32).contains(point) {
                    match command {
                        Command::Run => self.start(store),
                        #[cfg(feature = "linux-pilot")]
                        Command::BusyBox => self.start_linux(),
                        Command::Revoke => self.revoke(store),
                        Command::Inspect => self.scan(store),
                    }
                    return;
                }
            }
            let (start, rows) = self.visible(body);
            for index in 0..rows {
                if file_rect(body, index).contains(point)
                    && self.files.get(start + index).is_some_and(Option::is_some)
                {
                    self.selected = start + index;
                    return;
                }
            }
        }
    }

    pub fn stop(&mut self) {
        self.run = None;
        self.state = State::Idle;
        self.action = None;
        self.message = "";
    }

    fn revoke(&mut self, store: Option<&mut Store<'_>>) {
        self.stop();
        self.message = match self.policy.clear(store) {
            Ok(()) => {
                serial::line("Kiwi OS: saved file permissions revoked");
                "Saved file permissions revoked."
            }
            Err(message) => message,
        };
    }

    fn file_count(&self) -> usize {
        self.files.iter().flatten().count()
    }

    fn visible(&self, body: Rect) -> (usize, usize) {
        let rows = ((body.h - 174) / 24).clamp(1, MAX_FILES as i32) as usize;
        (self.selected.saturating_sub(rows - 1), rows)
    }

    fn start(&mut self, mut store: Option<&mut Store<'_>>) {
        if self.state == State::Running {
            return;
        }
        self.message = "";
        self.action = None;
        self.state = State::Idle;
        let file = self.files[self.selected];
        let mut bytes = [0; MAX_FILE_BYTES];
        let signed = store
            .as_deref_mut()
            .map_or(Ok(None), |store| store.read(package::INBOX, &mut bytes));
        self.word_count = matches!(signed, Ok(None));
        let (name, identity, declared, process) = match signed {
            Ok(None) => {
                if file.is_none() {
                    self.message = "Save a document first, then come back to select it.";
                    return;
                }
                let (name, identity, process) = privacy::demonstrate();
                (name, identity, package::READ_FILE, process)
            }
            Ok(Some(size)) => match Package::read(&bytes[..size]) {
                Ok(app) => {
                    serial::line("Kiwi OS: offline app signature verified");
                    (
                        app.name,
                        app.identity,
                        app.declared,
                        Application::new(app.code),
                    )
                }
                Err(reason) => {
                    self.fail(reason);
                    return;
                }
            },
            Err(reason) => {
                self.fail(reason);
                return;
            }
        };
        let Some(code) = process else {
            self.fail("The app could not be started.");
            return;
        };
        self.launch(name, code, identity, declared, file);
    }

    #[cfg(feature = "linux-pilot")]
    fn start_linux(&mut self) {
        if self.state == State::Running {
            return;
        }
        let Some(file) = self.files[self.selected] else {
            self.message = "Save a document and select it to use BusyBox wc.";
            return;
        };
        self.stop();
        match Application::busybox() {
            Ok((code, identity)) => {
                self.word_count = true;
                self.launch(
                    crate::linux::LABEL,
                    code,
                    identity,
                    package::READ_FILE,
                    Some(file),
                );
                serial::line("Kiwi OS: reviewed Linux BusyBox ready for file consent");
            }
            Err(reason) => self.fail(reason),
        }
    }

    #[cfg(feature = "linux-pilot-probe")]
    fn start_linux_fault(&mut self) {
        if self.state == State::Running {
            return;
        }
        self.stop();
        match Application::linux_fault_fixture() {
            Ok(code) => self.launch("Linux fault fixture", code, [0; 32], 0, None),
            Err(reason) => self.fail(reason),
        }
    }

    fn launch(
        &mut self,
        name: &str,
        code: Application,
        identity: Identity,
        declared: u16,
        file: Option<FileName>,
    ) {
        self.app = Text::new(name);
        self.run = Some(Run {
            code,
            app: identity,
            file,
            declared,
            requests: 0,
        });
        self.state = State::Running;
        self.message = "Application is running in its own process.";
        serial::line("Kiwi OS: isolated app started");
    }

    pub fn scan(&mut self, store: Option<&mut Store<'_>>) {
        let mut bytes = [0; MAX_FILE_BYTES];
        self.integrity =
            match store.map_or(Ok(None), |store| store.read(package::INBOX, &mut bytes)) {
                Ok(None) => "No offline app package installed.",
                Ok(Some(size)) => match Package::read(&bytes[..size]) {
                    Ok(_) => "Offline app signature verified.",
                    Err(_) => "Offline package failed verification. Launch is blocked.",
                },
                Err(_) => "Offline app package could not be read.",
            };
        self.next_scan = interrupts::ticks().saturating_add(DAY);
        serial::write("Kiwi OS: integrity check: ");
        serial::line(self.integrity);
    }

    pub fn tick(&mut self, now: u64, active: bool, mut store: Option<&mut Store<'_>>) -> bool {
        let scanned = now >= self.next_scan;
        if scanned {
            self.scan(store.as_deref_mut());
        }
        if !active || self.state != State::Running {
            return scanned;
        }
        let Some(run) = self.run.as_mut() else {
            return scanned;
        };
        match run.code.run() {
            AppEvent::Request(kind) => {
                run.requests = run.requests.saturating_add(1);
                if run.requests > 12 {
                    self.fail("Too many permission requests. The app was closed.");
                    return true;
                }
                self.action = Some(kind);
                if kind != 1 || !privacy::declared(run.declared, kind) || run.file.is_none() {
                    self.run = None;
                    self.state = State::Blocked;
                    self.message = "Blocked. The app cannot access this capability.";
                    serial::write("Kiwi OS: denied app capability: ");
                    serial::line(privacy::action(kind));
                } else {
                    self.state = State::Ask;
                    self.focus = 2;
                    self.message = "";
                    let saved = run.file.and_then(|file| self.policy.choice(&run.app, file));
                    match saved {
                        Some(Decision::Allow) => self.answer(0, store, false),
                        Some(Decision::Block) => self.answer(2, store, false),
                        None => serial::line("Kiwi OS: app is paused for file permission"),
                    }
                }
            }
            AppEvent::Report(value) => {
                self.run = None;
                self.state = State::Result(value);
                self.message = "App result";
                serial::line("Kiwi OS: isolated app returned a result");
            }
            AppEvent::Finished(code) => {
                self.run = None;
                self.state = if code == 0 {
                    State::Idle
                } else {
                    State::Failed
                };
                self.message = if code == 0 {
                    "Application closed."
                } else {
                    "Application returned an error."
                };
            }
            AppEvent::Fault => {
                self.fail("Kiwi stopped the app when it tried a protected operation.")
            }
            AppEvent::TimedOut => self.fail("Kiwi stopped the app when its time limit expired."),
            AppEvent::Ready => return scanned,
        }
        true
    }

    fn answer(&mut self, choice: usize, mut store: Option<&mut Store<'_>>, persist: bool) {
        let Some(run) = self.run.as_mut() else {
            return;
        };
        let Some(file) = run.file else {
            self.fail("There is no selected file to share.");
            return;
        };
        if choice == 2 {
            if persist {
                self.message = match self
                    .policy
                    .store_choice(store, run.app, file, Decision::Block)
                {
                    Ok(()) => "Blocked. Kiwi will remember this decision.",
                    Err(_) => "Blocked for this run.",
                };
            } else {
                self.message = "Blocked. The app did not receive the file.";
            }
            self.run = None;
            self.state = State::Blocked;
            serial::line("Kiwi OS: selected file blocked");
            return;
        }
        let mut bytes = [0; MAX_FILE_BYTES];
        let result = store
            .as_deref_mut()
            .map_or(Ok(None), |store| store.read(file.text(), &mut bytes));
        let Ok(Some(size)) = result else {
            self.fail("The selected file is unavailable.");
            return;
        };
        if choice == 1 {
            if let Err(reason) = self
                .policy
                .store_choice(store, run.app, file, Decision::Allow)
            {
                self.message = reason;
                return;
            }
        }
        run.code.reply(Some(&bytes[..size]));
        self.state = State::Running;
        self.message = "Kiwi gave the app a read-only copy of the selected file.";
        serial::line(match (choice, persist) {
            (1, _) => "Kiwi OS: selected file allowed and remembered",
            (_, false) => "Kiwi OS: matching saved file permission applied",
            _ => "Kiwi OS: selected file allowed once",
        });
    }

    fn fail(&mut self, reason: &'static str) {
        self.state = State::Failed;
        self.run = None;
        self.message = reason;
        serial::write("Kiwi OS: app stopped: ");
        serial::line(reason);
    }

    pub fn draw(&self, canvas: &mut Canvas, body: Rect, style: Style, active: bool) {
        let p = style.palette();
        let text = |canvas: &mut Canvas, y, value, emphasis| {
            label(
                canvas,
                Rect::new(body.x + 16, body.y + y, body.w - 32, 26),
                value,
                style.font(if emphasis { 19 } else { 14 }, emphasis),
                if emphasis { p.text } else { p.quiet },
            );
        };
        if let Some(file) = self
            .run
            .as_ref()
            .filter(|_| self.asking())
            .and_then(|run| run.file)
        {
            text(canvas, 12, "This app wants you to", true);
            text(canvas, 50, self.app.as_str(), false);
            text(canvas, 76, "1. Read the contents of this file", false);
            text(canvas, 102, file.text(), true);
            if body.h >= 242 {
                text(
                    canvas,
                    132,
                    "This gives the app a read-only copy of this file.",
                    false,
                );
            }
            text(canvas, body.h - 71, self.message, false);
            for (index, name) in ["1  Allow once", "2  Always allow", "3  Block"]
                .into_iter()
                .enumerate()
            {
                button(
                    canvas,
                    option_rect(body, index, 3),
                    name,
                    style,
                    active && self.focus == index,
                );
            }
            return;
        }

        text(canvas, 8, "App permissions", true);
        text(
            canvas,
            37,
            "Choose a file to use with an isolated app.",
            false,
        );
        let (first, rows) = self.visible(body);
        for (row, file) in self.files.iter().skip(first).take(rows).enumerate() {
            let Some(file) = file else { break };
            let r = file_rect(body, row);
            if first + row == self.selected {
                canvas.rounded(r, 5, p.accent_bg);
            }
            label(
                canvas,
                Rect::new(r.x + 8, r.y, r.w - 12, r.h),
                file.text(),
                style.font(14, false),
                p.text,
            );
        }
        let mut details = Text::<112>::empty();
        match self.state {
            State::Result(value) if self.word_count => {
                let _ = write!(details, "{} counted {value} words.", self.app.as_str());
            }
            State::Result(value) => {
                let _ = write!(details, "{} returned {value}", self.app.as_str());
            }
            State::Blocked if self.action.is_some_and(|kind| kind != 1) => {
                let _ = write!(
                    details,
                    "Blocked request: {}",
                    privacy::action(self.action.unwrap())
                );
            }
            _ => {
                let _ = details.write_str(self.message);
            }
        }
        if details.as_str().is_empty() {
            let _ = details.write_str("Sensitive access is blocked by default.");
        }
        text(canvas, body.h - 96, details.as_str(), false);
        text(canvas, body.h - 75, self.integrity, false);
        for (index, &(_, name)) in ACTIONS.iter().enumerate() {
            button(
                canvas,
                option_rect(body, index, ACTIONS.len() as i32),
                name,
                style,
                false,
            );
        }
    }
}

fn option_rect(body: Rect, column: usize, columns: i32) -> Rect {
    let width = (body.w - 42) / columns;
    Rect::new(
        body.x + 16 + column as i32 * (width + 5),
        body.bottom() - 43,
        width,
        30,
    )
}

fn file_rect(body: Rect, row: usize) -> Rect {
    Rect::new(body.x + 16, body.y + 67 + row as i32 * 24, body.w - 32, 23)
}
