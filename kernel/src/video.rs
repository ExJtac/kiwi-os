//! Firmware framebuffer and double-buffered compositor for the reference VM.
use crate::x86::memory::{self, PAGE};
use core::ptr::{copy_nonoverlapping, write_volatile};

pub const WIDTH: i32 = 960;
pub const HEIGHT: i32 = 640;
const WALL: &[u8; 480 * 360 * 3] = include_bytes!("../assets/jade-rift.rgb");
const ATLAS: &[u8] = include_bytes!("../assets/desktop-type.atlas");
const FONTS: [i32; 6] = [14, 16, 19, 23, 30, 39];
const ENTRY: usize = 9;
const ATLAS_PIXELS: usize = ENTRY * 95 * FONTS.len() * 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(self) -> i32 {
        self.y + self.h
    }

    pub fn contains(self, point: Point) -> bool {
        point.x >= self.x && point.x < self.right() && point.y >= self.y && point.y < self.bottom()
    }

    pub fn inset(self, n: i32) -> Self {
        Self::new(
            self.x + n,
            self.y + n,
            (self.w - n * 2).max(0),
            (self.h - n * 2).max(0),
        )
    }

    fn intersection(self, other: Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        Self::new(
            x,
            y,
            self.right().min(other.right()) - x,
            self.bottom().min(other.bottom()) - y,
        )
    }
}

#[derive(Clone, Copy)]
pub enum PixelOrder {
    Rgb,
    Bgr,
}

pub struct FrameBuffer {
    pixels: *mut u32,
    width: usize,
    height: usize,
    stride: usize,
    order: PixelOrder,
}

impl FrameBuffer {
    pub fn new(
        base: usize,
        bytes: usize,
        width: usize,
        height: usize,
        stride: usize,
        order: PixelOrder,
    ) -> Option<Self> {
        let required = stride.checked_mul(height)?.checked_mul(4)?;
        if base == 0
            || base % 4 != 0
            || !(640..=1920).contains(&width)
            || !(480..=1200).contains(&height)
            || stride < width
            || required > bytes
            || base
                .checked_add(required)
                .is_none_or(|end| end > memory::IDENTITY_END)
        {
            return None;
        }
        Some(Self {
            pixels: base as *mut u32,
            width,
            height,
            stride,
            order,
        })
    }

    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    fn encode(&self, rgb: u32) -> u32 {
        match self.order {
            PixelOrder::Bgr => rgb,
            PixelOrder::Rgb => (rgb & 0x00ff00) | ((rgb & 0xff0000) >> 16) | ((rgb & 0xff) << 16),
        }
    }
}

pub struct Canvas {
    front: FrameBuffer,
    back: *mut u32,
    backdrop: *mut u32,
    logical: Rect,
    clip: Rect,
    visible_width: i32,
    visible_height: i32,
    left: i32,
    top: i32,
}

impl Canvas {
    pub fn new(front: FrameBuffer) -> Option<Self> {
        let pages = (front.width * front.height * 4).div_ceil(PAGE);
        let base = memory::allocate(2 * pages)?;
        let backdrop = (base + PAGE * pages) as *mut u32;
        let visible_width = (front.width as i32).min(front.height as i32 * WIDTH / HEIGHT);
        let visible_height = visible_width * HEIGHT / WIDTH;
        let logical = Rect::new(0, 0, WIDTH, HEIGHT);
        let mut canvas = Self {
            left: (front.width as i32 - visible_width) / 2,
            top: (front.height as i32 - visible_height) / 2,
            front,
            back: base as *mut u32,
            backdrop,
            logical,
            clip: logical,
            visible_width,
            visible_height,
        };
        canvas.prepare_wallpaper();
        Some(canvas)
    }

    fn prepare_wallpaper(&mut self) {
        let (width, height) = self.front.size();
        // Fit the source across the whole display. The desktop layout keeps
        // its own aspect ratio independently, including on the smaller mode.
        let (src_width, src_height) = if width * 360 > height * 480 {
            (480, height * 480 / width)
        } else {
            (width * 360 / height, 360)
        };
        for y in 0..height {
            let row = ((360 - src_height) / 2 + y * src_height / height) * 480;
            for x in 0..width {
                let index = (row + (480 - src_width) / 2 + x * src_width / width) * 3;
                let color = (u32::from(WALL[index]) << 16)
                    | (u32::from(WALL[index + 1]) << 8)
                    | u32::from(WALL[index + 2]);
                unsafe { self.backdrop.add(y * width + x).write(color) };
            }
        }
    }

    pub fn begin(&mut self, contrast: bool) {
        self.clip = self.logical;
        let count = self.front.width * self.front.height;
        unsafe {
            if contrast {
                core::ptr::write_bytes(self.back, 0, count);
            } else {
                copy_nonoverlapping(self.backdrop, self.back, count);
            }
        }
    }

    pub fn present(&self) {
        let (width, height) = self.front.size();
        for y in 0..height {
            for x in 0..width {
                unsafe {
                    let rgb = self.back.add(y * width + x).read();
                    write_volatile(
                        self.front.pixels.add(y * self.front.stride + x),
                        self.front.encode(rgb),
                    );
                }
            }
        }
    }

    pub fn set_clip(&mut self, clip: Rect) {
        self.clip = self.logical.intersection(clip);
    }

    fn bounds(&self, rect: Rect) -> Rect {
        let visible = rect.intersection(self.clip);
        if visible.w <= 0 || visible.h <= 0 {
            return Rect::default();
        }
        let x = self.left + visible.x * self.visible_width / WIDTH;
        let y = self.top + visible.y * self.visible_height / HEIGHT;
        Rect::new(
            x,
            y,
            self.left + visible.right() * self.visible_width / WIDTH - x,
            self.top + visible.bottom() * self.visible_height / HEIGHT - y,
        )
    }

    #[cfg(feature = "linux-xedit")]
    pub fn image(&mut self, rect: Rect, width: usize, height: usize, pixels: &[u32]) {
        if rect.w <= 0 || rect.h <= 0 {
            return;
        }
        let target = self.bounds(rect);
        let x0 = self.left + rect.x * self.visible_width / WIDTH;
        let y0 = self.top + rect.y * self.visible_height / HEIGHT;
        let w = self.left + rect.right() * self.visible_width / WIDTH - x0;
        let h = self.top + rect.bottom() * self.visible_height / HEIGHT - y0;
        if w <= 0 || h <= 0 {
            return;
        }
        for y in target.y..target.bottom() {
            let row = (y - y0) as usize * height / h as usize * width;
            for x in target.x..target.right() {
                let color = pixels[row + (x - x0) as usize * width / w as usize];
                unsafe {
                    self.back
                        .add(y as usize * self.front.width + x as usize)
                        .write(color)
                };
            }
        }
    }

    pub fn rect(&mut self, rect: Rect, color: u32) {
        self.fill(rect, color, 255);
    }

    fn fill(&mut self, rect: Rect, color: u32, alpha: u8) {
        let rect = self.bounds(rect);
        for y in rect.y..rect.bottom() {
            let offset = y as usize * self.front.width;
            for x in rect.x..rect.right() {
                unsafe {
                    let pixel = self.back.add(offset + x as usize);
                    pixel.write(if alpha == 255 {
                        color
                    } else {
                        mix(pixel.read(), color, alpha)
                    });
                }
            }
        }
    }

    pub fn rounded(&mut self, rect: Rect, radius: i32, color: u32) {
        let radius = radius.min(rect.w / 2).min(rect.h / 2);
        if radius <= 0 {
            self.rect(rect, color);
            return;
        }
        self.rect(
            Rect::new(rect.x, rect.y + radius, rect.w, rect.h - 2 * radius),
            color,
        );
        for row in 0..radius {
            let dy = radius - row - 1;
            let mut dx = 0;
            while (dx + 1) * (dx + 1) + dy * dy <= radius * radius {
                dx += 1;
            }
            let inset = radius - dx;
            for y in [rect.y + row, rect.bottom() - row - 1] {
                self.rect(Rect::new(rect.x + inset, y, rect.w - 2 * inset, 1), color);
            }
        }
    }

    pub fn panel(&mut self, rect: Rect, radius: i32, fill: u32, edge: u32) {
        self.rounded(rect, radius, edge);
        self.rounded(rect.inset(1), radius - 1, fill);
    }

    pub fn line(&mut self, from: Point, to: Point, thickness: i32, color: u32) {
        let (mut x, mut y) = (from.x, from.y);
        let dx = (to.x - x).abs();
        let dy = -(to.y - y).abs();
        let sx = (to.x - x).signum();
        let sy = (to.y - y).signum();
        let mut error = dx + dy;
        loop {
            self.rect(Rect::new(x, y, thickness, thickness), color);
            if x == to.x && y == to.y {
                break;
            }
            let twice = error * 2;
            if twice >= dy {
                error += dy;
                x += sx;
            }
            if twice <= dx {
                error += dx;
                y += sy;
            }
        }
    }

    pub fn text(&mut self, x: i32, y: i32, text: &str, font: Font, color: u32, right: i32) {
        let mut pen = x;
        for character in text.chars() {
            let glyph = font.glyph(character);
            if pen + glyph.advance > right {
                break;
            }
            let baseline = y + font.size();
            for row in 0..glyph.h {
                for col in 0..glyph.w {
                    let alpha = glyph.mask[(row * glyph.w + col) as usize];
                    if alpha != 0 {
                        self.fill(
                            Rect::new(pen + glyph.x + col, baseline + glyph.y + row, 1, 1),
                            color,
                            alpha,
                        );
                    }
                }
            }
            pen += glyph.advance;
        }
    }
}

fn mix(old: u32, new: u32, alpha: u8) -> u32 {
    let a = u32::from(alpha);
    let b = 255 - a;
    let mut color = 0;
    for shift in [0, 8, 16] {
        color |= ((((old >> shift) & 255) * b + ((new >> shift) & 255) * a + 127) / 255) << shift;
    }
    color
}

#[derive(Clone, Copy)]
pub struct Font {
    index: usize,
    strong: bool,
}

impl Font {
    pub fn new(size: i32, strong: bool) -> Self {
        let index = FONTS
            .iter()
            .position(|&current| current >= size)
            .unwrap_or(FONTS.len() - 1);
        Self { index, strong }
    }

    pub fn size(self) -> i32 {
        FONTS[self.index]
    }

    pub fn width(self, text: &str) -> i32 {
        text.chars()
            .map(|character| self.glyph(character).advance)
            .sum()
    }

    fn glyph(self, character: char) -> Glyph {
        let code = if (' '..='~').contains(&character) {
            character as usize - 32
        } else {
            '?' as usize - 32
        };
        let slot = ((usize::from(self.strong) * FONTS.len() + self.index) * 95 + code) * ENTRY;
        let meta = &ATLAS[slot..slot + ENTRY];
        let start = ATLAS_PIXELS + u32::from_le_bytes(meta[..4].try_into().unwrap()) as usize;
        let (w, h) = (i32::from(meta[6]), i32::from(meta[7]));
        Glyph {
            x: i32::from(meta[4] as i8),
            y: i32::from(meta[5] as i8),
            w,
            h,
            advance: i32::from(meta[8]),
            mask: &ATLAS[start..start + (w * h) as usize],
        }
    }
}

struct Glyph {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    advance: i32,
    mask: &'static [u8],
}

#[cfg(feature = "linux-xedit")]
pub fn mono_glyph(byte: u8, mut pixel: impl FnMut(i32, i32, u8)) {
    if byte == b' ' {
        return;
    }
    let glyph = Font::new(14, false).glyph(char::from(byte));
    let left = (glyph.x - 1).max(0);
    for y in 0..glyph.h {
        for x in 0..glyph.w.min(7 - left) {
            let row = y + glyph.y + 11;
            let alpha = glyph.mask[(y * glyph.w + x) as usize];
            if alpha != 0 && (0..13).contains(&row) {
                pixel(left + x, row, alpha);
            }
        }
    }
}
