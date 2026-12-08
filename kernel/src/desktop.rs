//! Kiwi's first native desktop. The shell owns focus, input routing and
//! composition. Built-in system tools share its trusted process boundary.
mod apps;
mod privacy;
mod sheets;
mod style;
mod text;
mod windows;

use crate::{
    input::{Event, Input},
    keyboard::{Code, Key},
    serial,
    storage::Store,
    video::{Canvas, FrameBuffer, Point, Rect, HEIGHT, WIDTH},
    x86::interrupts,
};
use apps::{draw_settings, settings_row, Action, Apps};
use style::{centered, label, Icon, Style};
use text::Text;
use windows::{App, Control, Place, Windows, APPS, WORK};

const TOP: Rect = Rect::new(24, 10, 912, 42);
const LAUNCHER: Rect = Rect::new(260, 88, 440, 436);
const QUICK: Rect = Rect::new(577, 61, 359, 244);
const INBOX: Rect = Rect::new(559, 61, 377, 187);
const DOCK: Rect = Rect::new(162, 566, 636, 64);
const DOCK_ITEMS: [Option<App>; 6] = [
    None,
    Some(App::Files),
    Some(App::Editor),
    Some(App::Terminal),
    Some(App::Settings),
    Some(App::Catalog),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    None,
    Launcher,
    Quick,
    Inbox,
}

#[derive(Clone, Copy)]
struct Gesture {
    app: App,
    at: Point,
    origin: Rect,
    resize: bool,
    moved: bool,
}

#[derive(Clone, Copy)]
struct KeyboardGesture {
    app: App,
    origin: windows::Window,
    resize: bool,
}

/// Adapt the launch animation to measured in-memory frame times.
#[derive(Default)]
struct FrameTiming {
    samples: u8,
    mean: u64,
}

impl FrameTiming {
    fn observe(&mut self, ticks: u64) {
        let observed = ticks.min(16) * 16;
        self.mean = if self.samples == 0 {
            observed
        } else {
            (self.mean * 7 + observed) / 8
        };
        self.samples = self.samples.saturating_add(1);
    }

    fn slow(&self) -> bool {
        self.samples >= 8 && self.mean >= 32
    }
}

struct Desktop<'a> {
    windows: Windows,
    apps: Apps<'a>,
    style: Style,
    panel: Panel,
    query: Text<36>,
    choice: usize,
    quick_row: usize,
    dock_focus: Option<usize>,
    notices: [Option<&'static str>; 4],
    toast_until: u64,
    cursor: Point,
    left: bool,
    gesture: Option<Gesture>,
    keyboard_gesture: Option<KeyboardGesture>,
    animation: Option<(App, u64)>,
    timing: FrameTiming,
}

pub fn run(screen: FrameBuffer, data: Option<Store<'_>>) -> ! {
    let Some(mut canvas) = Canvas::new(screen) else {
        crate::fail("not enough memory for the desktop framebuffer");
    };
    let mut apps = Apps::new(data);
    let style = apps.preferences();
    let mut desktop = Desktop {
        windows: Windows::new(),
        apps,
        style,
        panel: Panel::None,
        query: Text::empty(),
        choice: 0,
        quick_row: 0,
        dock_focus: None,
        notices: [None; 4],
        toast_until: 0,
        cursor: Point::new(WIDTH / 2, HEIGHT / 2),
        left: false,
        gesture: None,
        keyboard_gesture: None,
        animation: None,
        timing: FrameTiming::default(),
    };
    let mut input = Input::new();
    let pointer = input.has_pointer();
    desktop.draw(&mut canvas, pointer, 0);
    serial::line("Kiwi OS: graphical desktop ready");
    serial::line("Kiwi OS: view home");
    let mut last_frame = interrupts::ticks();
    let mut redraw = false;
    let mut reported_pointer = false;
    loop {
        for _ in 0..24 {
            let Some(event) = input.poll() else { break };
            redraw = true;
            match event {
                Event::Key(key) => {
                    desktop.key(key);
                }
                Event::Pointer { dx, dy, left } => {
                    desktop.pointer(dx, dy, left);
                    if !reported_pointer && (dx != 0 || dy != 0) {
                        reported_pointer = true;
                        // Report the displayed result only after the new frame.
                        desktop.draw(&mut canvas, pointer, interrupts::ticks());
                        serial::line("Kiwi OS: pointer motion displayed");
                    }
                }
            }
        }
        let now = interrupts::ticks();
        let privacy_active =
            desktop.windows.active() == Some(App::Privacy) && desktop.panel == Panel::None;
        redraw |= desktop.apps.tick(now, privacy_active);
        let animating = desktop.animation.is_some();
        if desktop.animation.is_some_and(|(_, end)| now >= end) {
            desktop.animation = None;
        }
        if desktop.toast_until != 0 && now >= desktop.toast_until {
            desktop.toast_until = 0;
            redraw = true;
        }
        if now != last_frame && (redraw || animating) {
            let started = interrupts::ticks();
            desktop.draw(&mut canvas, pointer, now);
            if desktop.style.adaptive_motion {
                desktop
                    .timing
                    .observe(interrupts::ticks().wrapping_sub(started));
            }
            redraw = false;
            last_frame = now;
        }
        interrupts::wait();
    }
}

impl Desktop<'_> {
    fn show(&mut self, app: App) {
        let opening = !self.windows.get(app).visible;
        self.windows.focus(app);
        self.panel = Panel::None;
        self.dock_focus = None;
        self.animation = if opening
            && !self.style.reduced_motion
            && !(self.style.adaptive_motion && self.timing.slow())
        {
            Some((app, interrupts::ticks() + 12))
        } else {
            None
        };
        log_app(
            if opening {
                "window opened "
            } else {
                "window focused "
            },
            app,
        );
        match app {
            App::Home => serial::line("Kiwi OS: view home"),
            App::Catalog => {
                serial::line("Kiwi OS: view apps");
                self.apps.announce_project();
            }
            App::Privacy => {
                serial::line("Kiwi OS: view privacy");
                if let Err(message) = self.apps.refresh_files() {
                    self.notice(message);
                }
            }
            App::Sheets => self.apps.open_sheets(),
            App::Files => {
                if let Err(message) = self.apps.refresh_files() {
                    self.notice(message);
                }
            }
            _ => {}
        }
    }

    fn notice(&mut self, message: &'static str) {
        self.notices.rotate_right(1);
        self.notices[0] = Some(message);
        self.toast_until = interrupts::ticks() + 340;
        serial::line("Kiwi OS: notification posted");
    }

    fn action(&mut self, action: Action) {
        match action {
            Action::None => (),
            Action::Open(app) => self.show(app),
            Action::Notice(message) => self.notice(message),
            Action::Settings(row) => self.toggle_setting(row),
        }
    }

    fn toggle_setting(&mut self, row: usize) {
        let marker = match row {
            0 => {
                self.style.scale = (self.style.scale + 1) % 3;
                [
                    "Kiwi OS: text size 100%",
                    "Kiwi OS: text size 125%",
                    "Kiwi OS: text size 150%",
                ][self.style.scale]
            }
            1 => {
                self.style.contrast = !self.style.contrast;
                if self.style.contrast {
                    "Kiwi OS: high contrast on"
                } else {
                    "Kiwi OS: high contrast off"
                }
            }
            2 => {
                self.style.reduced_motion = !self.style.reduced_motion;
                if self.style.reduced_motion {
                    self.animation = None;
                }
                if self.style.reduced_motion {
                    "Kiwi OS: reduced motion on"
                } else {
                    "Kiwi OS: reduced motion off"
                }
            }
            3 => {
                self.style.adaptive_motion = !self.style.adaptive_motion;
                self.timing = FrameTiming::default();
                if self.style.adaptive_motion {
                    "Kiwi OS: local performance tuning on"
                } else {
                    "Kiwi OS: local performance tuning off"
                }
            }
            _ => return,
        };
        if let Err(message) = self.apps.write_preferences(self.style) {
            self.notice(message);
        }
        serial::line(marker);
    }

    fn toggle_panel(&mut self, panel: Panel) {
        self.panel = if self.panel == panel {
            Panel::None
        } else {
            panel
        };
        self.dock_focus = None;
        if self.panel == Panel::Launcher {
            self.query.erase();
            self.choice = 0;
            serial::line("Kiwi OS: app search opened");
        }
        if self.panel == Panel::Quick {
            serial::line("Kiwi OS: quick settings opened");
        }
        if self.panel == Panel::Inbox {
            self.toast_until = 0;
            serial::line("Kiwi OS: notifications opened");
        }
    }

    fn close(&mut self, app: App) {
        if app == App::Sheets && self.apps.sheets.has_unsaved() {
            self.notice("Save your spreadsheet before closing it.");
            return;
        }
        if app == App::Editor && self.apps.document.dirty {
            self.windows.hide(app);
            log_app("window minimized ", app);
            self.notice("Draft kept in Editor for this session.");
        } else {
            if app == App::Privacy {
                self.apps.privacy.stop();
            }
            self.windows.close(app);
            log_app("window closed ", app);
        }
    }

    fn snap(&mut self, app: App, place: Place) {
        self.windows.place(app, place);
        serial::line(match place {
            Place::Left => "Kiwi OS: window snapped left",
            Place::Right => "Kiwi OS: window snapped right",
            Place::Full => "Kiwi OS: window maximized",
            Place::Floating => "Kiwi OS: window restored",
        });
    }

    fn maximize(&mut self, app: App) {
        let place = if self.windows.get(app).place == Place::Full {
            Place::Floating
        } else {
            Place::Full
        };
        self.snap(app, place);
    }

    fn key(&mut self, key: Key) {
        if self.windows.active() == Some(App::Privacy) && self.apps.privacy.asking() {
            let _ = self.apps.key(App::Privacy, key);
            return;
        }
        if self.gesture.is_some() {
            self.gesture = None;
        }
        if let Some(gesture) = self.keyboard_gesture {
            self.geometry_key(key, gesture);
            return;
        }
        if key.alt && key.code == Code::Tab {
            self.panel = Panel::None;
            if let Some(app) = self.windows.switch(key.shift) {
                log_app("window focused ", app);
            }
            return;
        }
        if let Some(app) = self.windows.active() {
            if key.alt && key.code == Code::Function(4) {
                self.close(app);
                return;
            }
            if key.alt && matches!(key.code, Code::Function(7 | 8)) {
                self.panel = Panel::None;
                self.animation = None;
                self.keyboard_gesture = Some(KeyboardGesture {
                    app,
                    origin: self.windows.get(app),
                    resize: key.code == Code::Function(8),
                });
                self.windows.place(app, Place::Floating);
                self.notice("Arrow keys adjust the window. Enter applies. Esc cancels.");
                return;
            }
            if key.super_key {
                match key.code {
                    Code::Left => {
                        self.snap(app, Place::Left);
                        return;
                    }
                    Code::Right => {
                        self.snap(app, Place::Right);
                        return;
                    }
                    Code::Up => {
                        self.maximize(app);
                        return;
                    }
                    Code::Down => {
                        self.snap(app, Place::Floating);
                        return;
                    }
                    _ => {}
                }
            }
            if key.code == Code::Function(10) {
                self.windows.hide(app);
                log_app("window minimized ", app);
                return;
            }
            if key.code == Code::Function(11) {
                self.maximize(app);
                return;
            }
        }
        match key.code {
            Code::Function(1) => return self.show(App::Home),
            Code::Function(2) => return self.toggle_panel(Panel::Launcher),
            Code::Function(3) => return self.show(App::Files),
            Code::Function(4) => return self.show(App::Editor),
            Code::Function(5) => return self.show(App::Terminal),
            Code::Function(6) => return self.show(App::Settings),
            Code::Function(7) => return self.toggle_panel(Panel::Quick),
            Code::Function(8) => return self.toggle_panel(Panel::Inbox),
            Code::Function(9) => return self.show(App::Sheets),
            Code::Escape
                if self.windows.active() == Some(App::Sheets) && self.apps.sheets.editing() =>
            {
                let _ = self.apps.key(App::Sheets, key);
                return;
            }
            Code::Escape if self.panel != Panel::None => {
                self.panel = Panel::None;
                return;
            }
            Code::Escape => return self.show(App::Home),
            _ => {}
        }
        if self.panel == Panel::Launcher {
            self.launcher_key(key);
            return;
        }
        if self.panel == Panel::Quick {
            match key.code {
                Code::Up => self.quick_row = self.quick_row.saturating_sub(1),
                Code::Down => self.quick_row = (self.quick_row + 1).min(3),
                Code::Tab => self.quick_row = (self.quick_row + if key.shift { 3 } else { 1 }) % 4,
                Code::Enter | Code::Space => self.toggle_setting(self.quick_row),
                _ => {}
            }
            return;
        }
        if self.panel == Panel::Inbox {
            return;
        }

        let active = self.windows.active();
        #[cfg(feature = "linux-xedit")]
        if active == Some(App::Privacy) && self.apps.privacy.graphical_active() {
            let _ = self.apps.key(App::Privacy, key);
            return;
        }
        if key.code == Code::Tab
            && matches!(active, None | Some(App::Home | App::Privacy | App::Catalog))
        {
            self.dock_focus = Some(self.dock_focus.map_or(0, |index| {
                (index + if key.shift { DOCK_ITEMS.len() - 1 } else { 1 }) % DOCK_ITEMS.len()
            }));
            return;
        }
        if let Some(index) = self.dock_focus.take() {
            if key.code == Code::Enter || key.code == Code::Space {
                self.dock_open(index);
                return;
            }
        }
        if matches!(active, None | Some(App::Home | App::Catalog | App::Privacy))
            && !key.control
            && !key.alt
        {
            match key.code {
                Code::Character(b'1') => return self.show(App::Home),
                Code::Character(b'2') => return self.show(App::Catalog),
                Code::Character(b'3') => return self.show(App::Privacy),
                _ => {}
            }
        }
        if let Some(app) = active {
            let next = self.apps.key(app, key);
            self.action(next);
        }
    }

    fn geometry_key(&mut self, key: Key, gesture: KeyboardGesture) {
        let unit = if key.shift { 3 } else { 16 };
        let (dx, dy) = match key.code {
            Code::Left => (-unit, 0),
            Code::Right => (unit, 0),
            Code::Up => (0, -unit),
            Code::Down => (0, unit),
            Code::Enter => {
                self.keyboard_gesture = None;
                serial::line(if gesture.resize {
                    "Kiwi OS: window resized with keyboard"
                } else {
                    "Kiwi OS: window moved with keyboard"
                });
                return;
            }
            Code::Escape => {
                self.windows.restore(gesture.app, gesture.origin);
                self.keyboard_gesture = None;
                return;
            }
            _ => return,
        };
        let origin = self.windows.get(gesture.app).floating;
        if gesture.resize {
            self.windows.resize(gesture.app, origin, dx, dy);
        } else {
            self.windows.drag(gesture.app, origin, dx, dy);
        }
    }

    fn launcher_key(&mut self, key: Key) {
        let count = self.search().count();
        match key.code {
            Code::Up => self.choice = self.choice.saturating_sub(1),
            Code::Down | Code::Tab => self.choice = (self.choice + 1).min(count.saturating_sub(1)),
            Code::Enter => {
                let choice = self.search().nth(self.choice);
                if let Some(app) = choice {
                    self.show(app);
                }
            }
            Code::Backspace => {
                self.query.backspace();
                self.choice = 0;
            }
            _ => {
                if let Some(value) = key.text() {
                    self.query.insert(value);
                    self.choice = 0;
                }
            }
        }
    }

    fn search(&self) -> impl Iterator<Item = App> + '_ {
        let query = self.query.bytes();
        APPS.into_iter().filter(move |app| {
            query.is_empty()
                || [app.name(), app.description()].into_iter().any(|value| {
                    value
                        .as_bytes()
                        .windows(query.len())
                        .any(|part| part.eq_ignore_ascii_case(query))
                })
        })
    }

    fn dock_open(&mut self, index: usize) {
        if let Some(app) = DOCK_ITEMS[index] {
            self.show(app);
        } else {
            self.toggle_panel(Panel::Launcher);
        }
    }

    fn pointer(&mut self, dx: i16, dy: i16, left: bool) {
        self.cursor.x = (self.cursor.x + i32::from(dx)).clamp(0, WIDTH - 13);
        self.cursor.y = (self.cursor.y + i32::from(dy)).clamp(0, HEIGHT - 16);
        let old = core::mem::replace(&mut self.left, left);
        if let Some(mut gesture) = self.gesture {
            let x = self.cursor.x - gesture.at.x;
            let y = self.cursor.y - gesture.at.y;
            if x.abs() > 2 || y.abs() > 2 {
                gesture.moved = true;
            }
            if gesture.moved {
                if gesture.resize {
                    self.windows.resize(gesture.app, gesture.origin, x, y);
                } else {
                    self.windows.drag(gesture.app, gesture.origin, x, y);
                }
            }
            if left {
                self.gesture = Some(gesture);
            } else {
                self.gesture = None;
                if gesture.moved && gesture.resize {
                    serial::line("Kiwi OS: window resized");
                }
                if gesture.moved && !gesture.resize {
                    if let Some(place) = self.edge() {
                        self.snap(gesture.app, place);
                    } else {
                        serial::line("Kiwi OS: window moved");
                    }
                }
            }
        } else if left && !old {
            self.click(self.cursor);
        }
    }

    fn edge(&self) -> Option<Place> {
        if self.cursor.y < TOP.bottom() + 5 {
            Some(Place::Full)
        } else if self.cursor.x < 18 {
            Some(Place::Left)
        } else if self.cursor.x > WIDTH - 30 {
            Some(Place::Right)
        } else {
            None
        }
    }

    fn click(&mut self, point: Point) {
        if self.windows.active() == Some(App::Privacy) && self.apps.privacy.asking() {
            let window = self.windows.get(App::Privacy);
            self.apps.click(
                App::Privacy,
                Control::Content.bounds(window.bounds()),
                point,
                self.style,
            );
            return;
        }
        self.keyboard_gesture = None;
        self.dock_focus = None;
        if quick_button().contains(point) {
            self.toggle_panel(Panel::Quick);
            return;
        }
        if inbox_button().contains(point) {
            self.toggle_panel(Panel::Inbox);
            return;
        }
        if brand_button().contains(point) {
            self.show(App::Home);
            return;
        }
        for index in 0..DOCK_ITEMS.len() {
            if dock_item(index).contains(point) {
                self.dock_open(index);
                return;
            }
        }
        if self.panel != Panel::None {
            match self.panel {
                Panel::Launcher if LAUNCHER.contains(point) => {
                    let choice = self
                        .search()
                        .enumerate()
                        .find_map(|(row, app)| launch_row(row).contains(point).then_some(app));
                    if let Some(app) = choice {
                        self.show(app);
                    }
                }
                Panel::Quick if QUICK.contains(point) => {
                    for index in 0..4 {
                        if settings_row(QUICK, index).contains(point) {
                            self.quick_row = index;
                            self.toggle_setting(index);
                            break;
                        }
                    }
                }
                Panel::Inbox if INBOX.contains(point) => (),
                _ => {
                    self.panel = Panel::None;
                }
            }
            return;
        }
        let Some(app) = self.windows.at(point) else {
            return;
        };
        self.windows.focus(app);
        self.animation = None;
        let window = self.windows.get(app);
        let control = Control::hit(point, window);
        match control {
            Control::Hide => {
                self.windows.hide(app);
                log_app("window minimized ", app);
            }
            Control::Maximize => self.maximize(app),
            Control::Close => self.close(app),
            Control::Title | Control::Resize => {
                let mut origin = window.floating;
                if window.place != Place::Floating {
                    origin.x = (point.x - origin.w / 2).clamp(WORK.x, WORK.right() - origin.w);
                    origin.y = (point.y - 20).clamp(WORK.y, WORK.bottom() - origin.h);
                }
                self.gesture = Some(Gesture {
                    app,
                    at: point,
                    origin,
                    resize: control == Control::Resize,
                    moved: false,
                });
            }
            Control::Content => {
                let next = self
                    .apps
                    .click(app, control.bounds(window.bounds()), point, self.style);
                self.action(next);
            }
        }
    }

    fn draw(&self, canvas: &mut Canvas, pointer: bool, now: u64) {
        let style = self.style;
        let p = style.palette();
        canvas.begin(style.contrast);
        let active = self.windows.active();
        for app in self.windows.order {
            let window = self.windows.get(app);
            if !window.visible {
                continue;
            }
            let mut rect = window.bounds();
            if let Some((moving, end)) = self.animation {
                if moving == app {
                    rect.y += end.saturating_sub(now) as i32;
                }
            }
            let foreground = active == Some(app);
            canvas.rounded(
                Rect::new(rect.x + 2, rect.y + 5, rect.w, rect.h),
                15,
                0x0b1212,
            );
            canvas.panel(rect, 15, p.base, if foreground { p.accent } else { p.edge });
            canvas.rounded(
                Rect::new(rect.x + 2, rect.y + 2, rect.w - 4, 42),
                13,
                p.panel,
            );
            app_icon(app).draw(
                canvas,
                Point::new(rect.x + 13, rect.y + 12),
                if foreground { p.accent } else { p.quiet },
            );
            let title = app.name();
            #[cfg(feature = "linux-xedit")]
            let title = if app == App::Privacy && self.apps.privacy.graphical_active() {
                "Xedit"
            } else {
                title
            };
            label(
                canvas,
                Rect::new(rect.x + 40, rect.y, rect.w - 155, 45),
                title,
                style.font(16, true),
                p.text,
            );
            for (control, symbol) in [
                (Control::Hide, "-"),
                (Control::Maximize, "+"),
                (Control::Close, "x"),
            ] {
                let button = control.bounds(rect);
                let hover = pointer && button.contains(self.cursor) && self.panel == Panel::None;
                if hover {
                    canvas.rounded(button, 6, p.raised);
                }
                centered(
                    canvas,
                    button,
                    symbol,
                    style.font(16, true),
                    if hover && control == Control::Close {
                        p.danger
                    } else {
                        p.text
                    },
                );
            }
            if window.place == Place::Floating {
                canvas.line(
                    Point::new(rect.right() - 12, rect.bottom() - 4),
                    Point::new(rect.right() - 4, rect.bottom() - 12),
                    1,
                    p.edge,
                );
            }
            let body = Control::Content.bounds(rect);
            canvas.set_clip(body);
            self.apps.draw(canvas, app, body, style, foreground);
            canvas.set_clip(Rect::new(0, 0, WIDTH, HEIGHT));
        }
        if self
            .gesture
            .is_some_and(|gesture| gesture.moved && !gesture.resize)
        {
            if let Some(place) = self.edge() {
                let rect = place.bounds(WORK).inset(2);
                for edge in [
                    Rect::new(rect.x, rect.y, rect.w, 2),
                    Rect::new(rect.x, rect.bottom() - 2, rect.w, 2),
                    Rect::new(rect.x, rect.y, 2, rect.h),
                    Rect::new(rect.right() - 2, rect.y, 2, rect.h),
                ] {
                    canvas.rect(edge, p.accent);
                }
            }
        }

        self.draw_chrome(canvas);
        match self.panel {
            Panel::None if self.toast_until != 0 => {
                if let Some(message) = self.notices[0] {
                    let toast = Rect::new(537, 61, 399, 47);
                    canvas.panel(toast, 11, p.panel, p.accent);
                    label(
                        canvas,
                        toast.inset(10),
                        message,
                        style.font(14, false),
                        p.text,
                    );
                }
            }
            Panel::None => {}
            Panel::Launcher => self.draw_launcher(canvas),
            Panel::Quick => {
                canvas.panel(QUICK, 13, p.panel, p.accent);
                label(
                    canvas,
                    Rect::new(QUICK.x + 12, QUICK.y + 4, QUICK.w - 24, 42),
                    "Quick settings",
                    style.font(19, true),
                    p.text,
                );
                draw_settings(canvas, QUICK, style, Some(self.quick_row));
            }
            Panel::Inbox => {
                canvas.panel(INBOX, 13, p.panel, p.accent);
                label(
                    canvas,
                    Rect::new(INBOX.x + 12, INBOX.y + 4, INBOX.w - 24, 42),
                    "Notifications",
                    style.font(19, true),
                    p.text,
                );
                if self.notices[0].is_none() {
                    label(
                        canvas,
                        Rect::new(INBOX.x + 12, INBOX.y + 50, INBOX.w - 24, 30),
                        "You're all caught up.",
                        style.font(14, false),
                        p.quiet,
                    );
                }
                for (row, notice) in self.notices.into_iter().flatten().enumerate() {
                    label(
                        canvas,
                        Rect::new(
                            INBOX.x + 12,
                            INBOX.y + 48 + row as i32 * 31,
                            INBOX.w - 24,
                            29,
                        ),
                        notice,
                        style.font(14, false),
                        p.text,
                    );
                }
            }
        }
        if pointer {
            draw_cursor(canvas, self.cursor);
        }
        canvas.present();
    }

    fn draw_chrome(&self, canvas: &mut Canvas) {
        let style = self.style;
        let p = style.palette();
        canvas.panel(TOP, 13, p.base, p.edge);
        canvas.rounded(Rect::new(TOP.x + 7, TOP.y + 6, 31, 30), 8, p.accent);
        Icon::Leaf.draw(canvas, Point::new(TOP.x + 13, TOP.y + 11), 0x15241a);
        label(
            canvas,
            Rect::new(TOP.x + 48, TOP.y, 136, TOP.h),
            "Kiwi OS",
            style.font(16, true),
            p.text,
        );
        for (rect, icon, name, selected) in [
            (
                inbox_button(),
                Icon::Bell,
                "Notifications",
                self.panel == Panel::Inbox,
            ),
            (
                quick_button(),
                Icon::Dial,
                "Quick settings",
                self.panel == Panel::Quick,
            ),
        ] {
            if selected {
                canvas.panel(rect, 8, p.accent_bg, p.accent);
            }
            icon.draw(canvas, Point::new(rect.x + 7, rect.y + 6), p.accent);
            label(
                canvas,
                Rect::new(rect.x + 31, rect.y, rect.w - 32, rect.h),
                name,
                style.font(14, false),
                p.text,
            );
        }
        canvas.panel(DOCK, 16, p.base, p.edge);
        for (index, app) in DOCK_ITEMS.into_iter().enumerate() {
            let rect = dock_item(index);
            let selected = app.is_some() && app == self.windows.active()
                || app.is_none() && self.panel == Panel::Launcher;
            let focused = self.dock_focus == Some(index);
            if selected || focused {
                canvas.panel(rect, 10, p.accent_bg, p.accent);
            }
            let (icon, name) = app.map_or((Icon::Grid, "Apps"), |app| (app_icon(app), app.name()));
            icon.draw(
                canvas,
                Point::new(rect.x + (rect.w - 20) / 2, rect.y + 7),
                p.accent,
            );
            let caption = if app == Some(App::Catalog) {
                "Catalog"
            } else {
                name
            };
            centered(
                canvas,
                Rect::new(rect.x + 3, rect.y + 30, rect.w - 6, 22),
                caption,
                style.font(14, false),
                p.text,
            );
        }
    }

    fn draw_launcher(&self, canvas: &mut Canvas) {
        let p = self.style.palette();
        canvas.panel(LAUNCHER, 15, p.panel, p.accent);
        let font = self.style.font(16, false);
        let entry = Rect::new(LAUNCHER.x + 13, LAUNCHER.y + 12, LAUNCHER.w - 26, 44);
        canvas.panel(entry, 9, p.base, p.accent);
        label(
            canvas,
            entry.inset(10),
            if self.query.as_str().is_empty() {
                "Search apps"
            } else {
                self.query.as_str()
            },
            font,
            p.text,
        );
        for (index, app) in self.search().enumerate() {
            let rect = launch_row(index);
            if index == self.choice {
                canvas.panel(rect, 8, p.accent_bg, p.accent);
            }
            app_icon(app).draw(canvas, Point::new(rect.x + 10, rect.y + 11), p.accent);
            label(
                canvas,
                Rect::new(rect.x + 42, rect.y, rect.w - 46, rect.h),
                app.name(),
                self.style.font(16, true),
                p.text,
            );
        }
        if self.search().next().is_none() {
            label(
                canvas,
                Rect::new(LAUNCHER.x + 17, LAUNCHER.y + 83, LAUNCHER.w - 34, 32),
                "No matching apps",
                font,
                p.quiet,
            );
        }
    }
}

fn draw_cursor(canvas: &mut Canvas, p: Point) {
    canvas.line(p, Point::new(p.x, p.y + 14), 3, 0x040809);
    canvas.line(p, Point::new(p.x + 10, p.y + 9), 3, 0x040809);
    for row in 1..12 {
        canvas.rect(Rect::new(p.x + 1, p.y + row, row.min(9), 1), 0xf1fff7);
    }
    canvas.rect(Rect::new(p.x + 3, p.y + 9, 3, 5), 0xf1fff7);
}
fn brand_button() -> Rect {
    Rect::new(TOP.x, TOP.y, 142, TOP.h)
}
fn quick_button() -> Rect {
    Rect::new(TOP.right() - 195, TOP.y + 5, 189, 32)
}
fn inbox_button() -> Rect {
    Rect::new(TOP.right() - 380, TOP.y + 5, 179, 32)
}
fn dock_item(i: usize) -> Rect {
    Rect::new(DOCK.x + 6 + i as i32 * 104, DOCK.y + 5, 102, 54)
}
fn launch_row(i: usize) -> Rect {
    Rect::new(
        LAUNCHER.x + 14,
        LAUNCHER.y + 66 + i as i32 * 45,
        LAUNCHER.w - 28,
        41,
    )
}
fn app_icon(app: App) -> Icon {
    match app {
        App::Home => Icon::Leaf,
        App::Files => Icon::Folder,
        App::Editor => Icon::Pencil,
        App::Terminal => Icon::Prompt,
        App::Settings => Icon::Dial,
        App::Catalog => Icon::Layers,
        App::Privacy => Icon::Shield,
        App::Sheets => Icon::Grid,
    }
}
fn log_app(action: &str, app: App) {
    serial::write("Kiwi OS: ");
    serial::write(action);
    serial::line(app.name());
}
