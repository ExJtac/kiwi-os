use crate::keyboard::{Key, Keyboard};
use crate::serial;
use crate::video::FrameBuffer;
use core::arch::asm;

const CATALOG: &str = include_str!("../../catalog/projects.tsv");
const BACK: u32 = 0x0b1119;
const RAIL: u32 = 0x121d27;
const CARD: u32 = 0x172634;
const CARD_DARK: u32 = 0x121f2b;
const BORDER: u32 = 0x2a4151;
const INK: u32 = 0xf0f6f3;
const MUTE: u32 = 0xacbfc6;
const BRIGHT: u32 = 0xc6f57c;
const DEEP: u32 = 0x263a29;
const BLUE: u32 = 0x8bceec;
const VISIBLE_ROWS: usize = 6;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    Apps,
    Privacy,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Self::Home => "Overview",
            Self::Apps => "CAS-TX apps",
            Self::Privacy => "Privacy",
        }
    }

    fn serial(self) -> &'static str {
        match self {
            Self::Home => "Kiwi OS: view home",
            Self::Apps => "Kiwi OS: view apps",
            Self::Privacy => "Kiwi OS: view privacy",
        }
    }

    fn move_by(self, forward: bool) -> Self {
        match (self, forward) {
            (Self::Home, true) | (Self::Privacy, false) => Self::Apps,
            (Self::Apps, true) | (Self::Home, false) => Self::Privacy,
            (Self::Privacy, true) | (Self::Apps, false) => Self::Home,
        }
    }
}

#[derive(PartialEq, Eq)]
struct State {
    page: Page,
    project: usize,
}

fn project_count() -> usize {
    CATALOG.lines().count()
}

fn project(index: usize) -> (&'static str, &'static str) {
    let mut fields = CATALOG.lines().nth(index).unwrap_or("").split('\t');
    fields.next();
    (fields.next().unwrap_or(""), fields.next().unwrap_or(""))
}

pub fn run(mut screen: FrameBuffer) -> ! {
    let mut state = State {
        page: Page::Home,
        project: 0,
    };
    let mut keyboard = Keyboard::new();
    // This preview polls the reference PC keyboard while interrupt handlers
    // are still outside the kernel's boot checkpoint.
    unsafe { asm!("cli", options(nomem, nostack)) };
    state.draw(&mut screen);
    serial::line("Kiwi OS: graphical desktop ready");
    serial::line(state.page.serial());
    loop {
        let Some(key) = keyboard.poll() else {
            core::hint::spin_loop();
            continue;
        };
        if state.update(key) {
            state.draw(&mut screen);
            serial::line(state.page.serial());
            if state.page == Page::Apps {
                serial::write("Kiwi OS: selected ");
                serial::line(project(state.project).0);
            }
        }
    }
}

impl State {
    fn update(&mut self, key: Key) -> bool {
        let old_page = self.page;
        let old_project = self.project;
        match key {
            Key::Home | Key::Back => self.page = Page::Home,
            Key::Apps => self.page = Page::Apps,
            Key::Privacy => self.page = Page::Privacy,
            Key::Left => self.page = self.page.move_by(false),
            Key::Right => self.page = self.page.move_by(true),
            Key::Enter if self.page == Page::Home => self.page = Page::Apps,
            Key::Up if self.page == Page::Apps => self.project = self.project.saturating_sub(1),
            Key::Down if self.page == Page::Apps => {
                self.project = (self.project + 1).min(project_count().saturating_sub(1));
            }
            _ => {}
        }
        self.page != old_page || self.project != old_project
    }

    fn draw(&self, screen: &mut FrameBuffer) {
        screen.clear(BACK);
        screen.rounded(12, 10, 936, 620, 20, BORDER);
        screen.rounded(13, 11, 934, 618, 19, BACK);
        screen.rounded(24, 23, 199, 594, 13, RAIL);
        screen.rounded(43, 46, 46, 46, 14, BRIGHT);
        screen.text(53, 54, "K", 4, 0x152315);
        screen.text(102, 49, "Kiwi OS", 2, INK);
        screen.text(103, 72, "BOOT PREVIEW", 1, MUTE);
        screen.rect(42, 114, 161, 1, BORDER);
        for (index, page) in [Page::Home, Page::Apps, Page::Privacy]
            .into_iter()
            .enumerate()
        {
            let y = 137 + index * 51;
            let selected = self.page == page;
            if selected {
                screen.rounded(40, y, 167, 39, 7, DEEP);
                screen.rounded(42, y + 9, 3, 21, 1, BRIGHT);
            }
            let key = ["1", "2", "3"][index];
            screen.text(54, y + 16, key, 1, if selected { BRIGHT } else { MUTE });
            screen.text(
                73,
                y + 13,
                page.label(),
                2,
                if selected { BRIGHT } else { INK },
            );
        }
        screen.rect(42, 542, 161, 1, BORDER);
        screen.rounded(43, 565, 8, 8, 4, BRIGHT);
        screen.text(58, 565, "OFFLINE PREVIEW", 1, BRIGHT);
        screen.text(43, 588, "X86-64  /  UEFI", 1, MUTE);

        match self.page {
            Page::Home => home(screen),
            Page::Apps => self.apps(screen),
            Page::Privacy => privacy(screen),
        }
        screen.rect(249, 565, 672, 1, BORDER);
        screen.text(249, 586, "1 2 3  Switch view", 2, MUTE);
        let keys = match self.page {
            Page::Home => "Enter  Browse apps",
            Page::Apps => "Up / Down  Select",
            Page::Privacy => "Esc  Back to overview",
        };
        screen.text(625, 586, keys, 2, MUTE);
    }

    fn apps(&self, screen: &mut FrameBuffer) {
        heading(
            screen,
            "CAS-TX apps",
            "Browse the open-source catalog included with Kiwi.",
        );
        let count = project_count();
        let first = self.project.saturating_sub(VISIBLE_ROWS - 1);
        for (row, index) in (first..count).take(VISIBLE_ROWS).enumerate() {
            let y = 153 + row * 59;
            let active = index == self.project;
            screen.rounded(249, y, 318, 51, 9, if active { DEEP } else { CARD_DARK });
            if active {
                screen.rounded(250, y + 10, 3, 31, 1, BRIGHT);
            }
            let (name, _) = project(index);
            let color = if active { BRIGHT } else { INK };
            if name.len() <= 22 {
                screen.text(270, y + 18, name, 2, color);
            } else {
                paragraph(screen, 270, y + 9, name, 22, 2, 2, color);
            }
        }

        screen.rounded(584, 153, 337, 347, 12, CARD);
        screen.text(602, 176, "PROJECT DETAILS", 1, BLUE);
        let (name, summary) = project(self.project);
        paragraph(screen, 602, 199, name, 24, 2, 2, INK);
        screen.rect(602, 245, 301, 1, BORDER);
        paragraph(screen, 602, 267, summary, 24, 6, 2, MUTE);
        screen.rounded(602, 408, 301, 69, 8, DEEP);
        screen.text(615, 421, "Get it on your computer", 2, BRIGHT);
        screen.text(615, 449, "Open CAS-TX Apps.html from the download.", 1, INK);
        screen.text(
            249,
            518,
            "Host downloads are listed in the included catalog.",
            2,
            MUTE,
        );
    }
}

fn heading(screen: &mut FrameBuffer, title: &str, subtitle: &str) {
    screen.text(249, 46, title, 4, INK);
    screen.text(249, 96, subtitle, 2, MUTE);
}

fn home(screen: &mut FrameBuffer) {
    heading(
        screen,
        "Welcome to Kiwi",
        "An original desktop OS in development.",
    );
    screen.rounded(249, 148, 672, 180, 13, DEEP);
    screen.rounded(249, 148, 672, 5, 2, BRIGHT);
    screen.text(272, 175, "CAS-TX OPEN SOURCE", 1, BRIGHT);
    screen.text(272, 203, "Explore the apps", 4, INK);
    screen.text(272, 248, "Browse guides and downloads.", 2, MUTE);
    screen.rounded(272, 281, 246, 29, 6, BRIGHT);
    screen.text(286, 289, "Enter  Browse apps", 2, 0x16251b);

    // A small desktop and a kiwi-green status mark.
    screen.rounded(763, 185, 110, 83, 11, 0x121f1a);
    screen.rounded(772, 194, 92, 61, 6, 0x355141);
    screen.rounded(792, 204, 53, 22, 7, BRIGHT);
    screen.rect(804, 269, 26, 7, 0x121f1a);
    screen.rect(788, 275, 58, 4, 0x121f1a);

    screen.rounded(249, 350, 325, 164, 12, CARD);
    screen.text(272, 375, "System", 3, INK);
    screen.text(272, 420, "Original Rust kernel", 2, BLUE);
    screen.text(272, 452, "UEFI handoff complete.", 2, MUTE);

    screen.rounded(591, 350, 330, 164, 12, CARD);
    screen.text(614, 375, "Privacy", 3, INK);
    screen.text(614, 420, "No network driver yet", 2, BRIGHT);
    screen.text(614, 452, "Offline app catalog.", 2, MUTE);
}

fn privacy(screen: &mut FrameBuffer) {
    heading(
        screen,
        "Privacy",
        "What is available in this developer preview.",
    );
    for (index, (label, description)) in [
        ("Network", "Kiwi has no networking driver in this preview."),
        (
            "Camera and audio",
            "Capture devices have no drivers in this preview.",
        ),
        (
            "Applications",
            "App isolation is planned for a later preview.",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let y = 147 + index * 112;
        screen.rounded(249, y, 672, 97, 12, CARD);
        screen.text(272, y + 20, label, 3, INK);
        paragraph(screen, 272, y + 55, description, 51, 2, 2, MUTE);
    }
}

fn paragraph(
    screen: &mut FrameBuffer,
    x: usize,
    y: usize,
    mut text: &str,
    columns: usize,
    rows: usize,
    scale: usize,
    color: u32,
) {
    for row in 0..rows {
        if text.is_empty() {
            break;
        }
        let end = if text.len() <= columns {
            text.len()
        } else {
            text[..columns + 1]
                .rfind(' ')
                .filter(|pos| *pos > 0)
                .unwrap_or(columns)
        };
        screen.text(x, y + row * 10 * scale, &text[..end], scale, color);
        text = text[end..].trim_start();
    }
}
