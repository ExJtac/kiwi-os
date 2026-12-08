use crate::video::{Canvas, Font, Point, Rect};

#[derive(Clone, Copy)]
pub struct Style {
    pub scale: usize,
    pub contrast: bool,
    pub reduced_motion: bool,
    pub adaptive_motion: bool,
}

impl Style {
    pub const fn new() -> Self {
        Self {
            scale: 0,
            contrast: false,
            reduced_motion: false,
            adaptive_motion: false,
        }
    }

    pub fn font(self, size: i32, strong: bool) -> Font {
        Font::new(size * [100, 125, 150][self.scale] / 100, strong)
    }

    pub fn palette(self) -> Palette {
        if self.contrast {
            Palette {
                base: 0x000000,
                panel: 0x080808,
                raised: 0x191919,
                edge: 0xf2fff5,
                text: 0xffffff,
                quiet: 0xf2fff5,
                accent: 0xd6ff75,
                accent_bg: 0x273814,
                danger: 0xffa6a6,
            }
        } else {
            Palette {
                base: 0x10191a,
                panel: 0x142121,
                raised: 0x1e2d2d,
                edge: 0x455b55,
                text: 0xf1f7ec,
                quiet: 0xb1c6b9,
                accent: 0xbef48a,
                accent_bg: 0x283e2e,
                danger: 0xffb3a7,
            }
        }
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub base: u32,
    pub panel: u32,
    pub raised: u32,
    pub edge: u32,
    pub text: u32,
    pub quiet: u32,
    pub accent: u32,
    pub accent_bg: u32,
    pub danger: u32,
}

pub fn label(canvas: &mut Canvas, rect: Rect, text: &str, font: Font, color: u32) {
    canvas.text(
        rect.x,
        rect.y + (rect.h - font.size()) / 2,
        text,
        font,
        color,
        rect.right(),
    );
}

pub fn centered(canvas: &mut Canvas, rect: Rect, text: &str, font: Font, color: u32) {
    let x = rect.x + ((rect.w - font.width(text)) / 2).max(0);
    label(
        canvas,
        Rect::new(x, rect.y, rect.right() - x, rect.h),
        text,
        font,
        color,
    );
}

pub fn button(canvas: &mut Canvas, rect: Rect, text: &str, style: Style, selected: bool) {
    let p = style.palette();
    canvas.panel(
        rect,
        9,
        if selected { p.accent_bg } else { p.raised },
        if selected { p.accent } else { p.edge },
    );
    centered(
        canvas,
        rect.inset(6),
        text,
        style.font(14, true),
        if selected { p.accent } else { p.text },
    );
}

#[derive(Clone, Copy)]
pub enum Icon {
    Leaf,
    Grid,
    Folder,
    Pencil,
    Prompt,
    Dial,
    Layers,
    Shield,
    Bell,
}

impl Icon {
    pub fn draw(self, canvas: &mut Canvas, origin: Point, color: u32) {
        let mut line = |a: (i32, i32), b: (i32, i32)| {
            canvas.line(
                Point::new(origin.x + a.0, origin.y + a.1),
                Point::new(origin.x + b.0, origin.y + b.1),
                2,
                color,
            );
        };
        type Segment = ((i32, i32), (i32, i32));
        let segments: &[Segment] = match self {
            Self::Leaf => &[
                ((3, 16), (5, 7)),
                ((5, 7), (16, 3)),
                ((16, 3), (15, 12)),
                ((15, 12), (11, 16)),
                ((11, 16), (3, 16)),
                ((3, 18), (13, 8)),
            ],
            Self::Grid => &[
                ((4, 5), (7, 5)),
                ((12, 5), (15, 5)),
                ((4, 10), (7, 10)),
                ((12, 10), (15, 10)),
                ((4, 15), (7, 15)),
                ((12, 15), (15, 15)),
            ],
            Self::Folder => &[
                ((3, 16), (3, 5)),
                ((3, 5), (8, 5)),
                ((8, 5), (10, 8)),
                ((10, 8), (17, 8)),
                ((17, 8), (17, 16)),
                ((17, 16), (3, 16)),
            ],
            Self::Pencil => &[
                ((4, 15), (4, 11)),
                ((4, 11), (13, 3)),
                ((13, 3), (16, 6)),
                ((16, 6), (7, 15)),
                ((7, 15), (4, 15)),
                ((4, 18), (17, 18)),
            ],
            Self::Prompt => &[((3, 5), (8, 10)), ((8, 10), (3, 15)), ((10, 15), (17, 15))],
            Self::Dial => &[
                ((3, 5), (17, 5)),
                ((3, 10), (17, 10)),
                ((3, 15), (17, 15)),
                ((7, 3), (7, 7)),
                ((13, 8), (13, 12)),
                ((9, 13), (9, 17)),
            ],
            Self::Layers => &[
                ((3, 8), (10, 3)),
                ((10, 3), (17, 8)),
                ((17, 8), (10, 13)),
                ((10, 13), (3, 8)),
                ((4, 13), (10, 17)),
                ((10, 17), (16, 13)),
            ],
            Self::Shield => &[
                ((10, 3), (16, 5)),
                ((16, 5), (16, 11)),
                ((16, 11), (10, 17)),
                ((10, 17), (4, 11)),
                ((4, 11), (4, 5)),
                ((4, 5), (10, 3)),
                ((7, 10), (9, 12)),
                ((9, 12), (13, 8)),
            ],
            Self::Bell => &[
                ((3, 14), (17, 14)),
                ((5, 14), (6, 7)),
                ((6, 7), (10, 3)),
                ((10, 3), (14, 7)),
                ((14, 7), (15, 14)),
                ((9, 17), (11, 17)),
            ],
        };
        for &(start, end) in segments {
            line(start, end);
        }
    }
}
