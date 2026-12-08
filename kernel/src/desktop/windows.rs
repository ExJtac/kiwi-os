//! Own window geometry, visibility and stacking. Painting and input use the
//! same titlebar controls and content bounds.
use crate::video::{Point, Rect};

pub const WORK: Rect = Rect::new(20, 60, 920, 486);
const BAR: i32 = 45;
pub const MIN_WIDTH: i32 = 380;
pub const MIN_HEIGHT: i32 = 245;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum App {
    Home,
    Files,
    Editor,
    Terminal,
    Settings,
    Catalog,
    Privacy,
    Sheets,
}

pub const APPS: [App; 8] = [
    App::Home,
    App::Files,
    App::Editor,
    App::Terminal,
    App::Settings,
    App::Catalog,
    App::Privacy,
    App::Sheets,
];

impl App {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Home => "Workspace",
            Self::Files => "Files",
            Self::Editor => "Editor",
            Self::Terminal => "Terminal",
            Self::Settings => "Settings",
            Self::Catalog => "CAS-TX apps",
            Self::Privacy => "Privacy",
            Self::Sheets => "Kiwi Sheets",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Home => "Return to the workspace",
            Self::Files => "Browse files on the Kiwi volume",
            Self::Editor => "Writer and plain-text documents",
            Self::Terminal => "Use the Kiwi command line",
            Self::Settings => "Adjust the desktop and accessibility",
            Self::Catalog => "Browse the offline CAS-TX catalog",
            Self::Privacy => "Control what isolated apps can access",
            Self::Sheets => "Edit cells, calculate formulas and export CSV",
        }
    }

    fn initial(self) -> Rect {
        match self {
            Self::Home => Rect::new(146, 108, 668, 388),
            Self::Files => Rect::new(78, 118, 660, 392),
            Self::Editor => Rect::new(190, 94, 691, 428),
            Self::Terminal => Rect::new(130, 149, 695, 356),
            Self::Settings => Rect::new(212, 91, 613, 437),
            Self::Catalog => Rect::new(104, 87, 752, 448),
            Self::Privacy => Rect::new(229, 143, 619, 330),
            Self::Sheets => Rect::new(132, 102, 721, 422),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Floating,
    Left,
    Right,
    Full,
}

impl Place {
    pub fn bounds(self, floating: Rect) -> Rect {
        match self {
            Self::Floating => floating,
            Self::Left => Rect::new(WORK.x, WORK.y, WORK.w / 2 - 4, WORK.h),
            Self::Right => Rect::new(WORK.x + WORK.w / 2 + 4, WORK.y, WORK.w / 2 - 4, WORK.h),
            Self::Full => WORK,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Window {
    pub floating: Rect,
    pub place: Place,
    pub visible: bool,
}

impl Window {
    pub fn bounds(self) -> Rect {
        self.place.bounds(self.floating)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Hide,
    Maximize,
    Close,
    Title,
    Resize,
    Content,
}

impl Control {
    pub fn bounds(self, window: Rect) -> Rect {
        match self {
            Self::Hide => Rect::new(window.right() - 106, window.y + 9, 28, 27),
            Self::Maximize => Rect::new(window.right() - 73, window.y + 9, 28, 27),
            Self::Close => Rect::new(window.right() - 40, window.y + 9, 28, 27),
            Self::Title => Rect::new(window.x, window.y, window.w, BAR),
            Self::Resize => Rect::new(window.right() - 17, window.bottom() - 17, 17, 17),
            Self::Content => Rect::new(
                window.x + 12,
                window.y + BAR + 10,
                window.w - 24,
                window.h - BAR - 22,
            ),
        }
    }

    pub fn hit(point: Point, window: Window) -> Self {
        let rect = window.bounds();
        [
            Self::Hide,
            Self::Maximize,
            Self::Close,
            Self::Resize,
            Self::Title,
        ]
        .into_iter()
        .find(|&control| {
            (control != Self::Resize || window.place == Place::Floating)
                && control.bounds(rect).contains(point)
        })
        .unwrap_or(Self::Content)
    }
}

pub struct Windows {
    windows: [Window; APPS.len()],
    pub order: [App; APPS.len()],
}

impl Windows {
    pub fn new() -> Self {
        let windows = APPS.map(|app| Window {
            floating: app.initial(),
            place: Place::Floating,
            visible: app == App::Home,
        });
        let mut workspace = Self {
            windows,
            order: APPS,
        };
        workspace.focus(App::Home);
        workspace
    }

    pub fn get(&self, app: App) -> Window {
        self.windows[app as usize]
    }

    pub fn active(&self) -> Option<App> {
        self.order
            .iter()
            .rev()
            .copied()
            .find(|&app| self.get(app).visible)
    }

    pub fn at(&self, point: Point) -> Option<App> {
        self.order.iter().rev().copied().find(|&app| {
            let window = self.get(app);
            window.visible && window.bounds().contains(point)
        })
    }

    pub fn focus(&mut self, app: App) {
        let index = self.order.iter().position(|&item| item == app).unwrap();
        self.order[index..].rotate_left(1);
        self.windows[app as usize].visible = true;
    }

    pub fn switch(&mut self, backwards: bool) -> Option<App> {
        let active = self.active()?;
        let mut app = active as usize;
        for _ in 1..APPS.len() {
            app = if backwards {
                (app + APPS.len() - 1) % APPS.len()
            } else {
                (app + 1) % APPS.len()
            };
            if self.windows[app].visible {
                self.focus(APPS[app]);
                return Some(APPS[app]);
            }
        }
        None
    }

    pub fn restore(&mut self, app: App, window: Window) {
        self.windows[app as usize] = window;
    }

    pub fn hide(&mut self, app: App) {
        self.windows[app as usize].visible = false;
    }

    pub fn close(&mut self, app: App) {
        self.windows[app as usize] = Window {
            floating: app.initial(),
            place: Place::Floating,
            visible: false,
        };
    }

    pub fn place(&mut self, app: App, place: Place) {
        self.windows[app as usize].place = place;
    }

    pub fn drag(&mut self, app: App, origin: Rect, dx: i32, dy: i32) {
        let window = &mut self.windows[app as usize];
        window.place = Place::Floating;
        window.floating.x = (origin.x + dx).clamp(WORK.x, WORK.right() - origin.w);
        window.floating.y = (origin.y + dy).clamp(WORK.y, WORK.bottom() - origin.h);
    }

    pub fn resize(&mut self, app: App, origin: Rect, dx: i32, dy: i32) {
        let window = &mut self.windows[app as usize];
        window.floating.w = (origin.w + dx).clamp(MIN_WIDTH, WORK.right() - origin.x);
        window.floating.h = (origin.h + dy).clamp(MIN_HEIGHT, WORK.bottom() - origin.y);
    }
}
