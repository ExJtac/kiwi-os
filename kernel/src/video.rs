use core::ptr::write_volatile;

const CANVAS_W: usize = 960;
const CANVAS_H: usize = 640;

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
    canvas_w: usize,
    canvas_h: usize,
    left: usize,
    top: usize,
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
            || width < 640
            || height < 480
            || stride < width
            || required > bytes
            || base
                .checked_add(required)
                .is_none_or(|end| end > crate::x86::memory::IDENTITY_END)
            || width > 4096
            || height > 4096
        {
            return None;
        }
        let canvas_w = width.min(height * CANVAS_W / CANVAS_H).min(CANVAS_W);
        let canvas_h = canvas_w * CANVAS_H / CANVAS_W;
        Some(Self {
            pixels: base as *mut u32,
            width,
            height,
            stride,
            order,
            canvas_w,
            canvas_h,
            left: (width - canvas_w) / 2,
            top: (height - canvas_h) / 2,
        })
    }

    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    fn color(&self, rgb: u32) -> u32 {
        match self.order {
            PixelOrder::Bgr => rgb,
            PixelOrder::Rgb => (rgb & 0x00ff00) | ((rgb & 0xff0000) >> 16) | ((rgb & 0xff) << 16),
        }
    }

    fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, color: u32) {
        let last_y = (y + h).min(self.height);
        let last_x = (x + w).min(self.width);
        for row in y..last_y {
            for col in x..last_x {
                // The bounds and stride were checked against the framebuffer size.
                unsafe { write_volatile(self.pixels.add(row * self.stride + col), color) };
            }
        }
    }

    pub fn clear(&mut self, rgb: u32) {
        self.fill(0, 0, self.width, self.height, self.color(rgb));
    }

    pub fn rect(&mut self, x: usize, y: usize, w: usize, h: usize, rgb: u32) {
        let x1 = self.left + x.min(CANVAS_W) * self.canvas_w / CANVAS_W;
        let y1 = self.top + y.min(CANVAS_H) * self.canvas_h / CANVAS_H;
        let x2 = self.left + (x + w).min(CANVAS_W) * self.canvas_w / CANVAS_W;
        let y2 = self.top + (y + h).min(CANVAS_H) * self.canvas_h / CANVAS_H;
        self.fill(x1, y1, x2 - x1, y2 - y1, self.color(rgb));
    }

    pub fn rounded(&mut self, x: usize, y: usize, w: usize, h: usize, r: usize, rgb: u32) {
        let r = r.min(w / 2).min(h / 2);
        self.rect(x, y + r, w, h - r * 2, rgb);
        for row in 0..r {
            let dy = r - row - 1;
            let mut dx = 0;
            while (dx + 1) * (dx + 1) + dy * dy <= r * r {
                dx += 1;
            }
            let pad = r - dx;
            self.rect(x + pad, y + row, w - 2 * pad, 1, rgb);
            self.rect(x + pad, y + h - 1 - row, w - 2 * pad, 1, rgb);
        }
    }

    pub fn text(&mut self, x: usize, y: usize, text: &str, scale: usize, rgb: u32) {
        for (index, byte) in text.bytes().enumerate() {
            let x = x + index * 6 * scale;
            if x + 5 * scale > CANVAS_W {
                return;
            }
            for (row, bits) in glyph(byte).iter().enumerate() {
                for col in 0..5 {
                    if bits & (1 << (4 - col)) != 0 {
                        self.rect(x + col * scale, y + row * scale, scale, scale, rgb);
                    }
                }
            }
        }
    }
}

fn glyph(c: u8) -> [u8; 7] {
    match c {
        b'A' => [14, 17, 17, 31, 17, 17, 17],
        b'B' => [30, 17, 17, 30, 17, 17, 30],
        b'C' => [14, 17, 16, 16, 16, 17, 14],
        b'D' => [30, 17, 17, 17, 17, 17, 30],
        b'E' => [31, 16, 16, 30, 16, 16, 31],
        b'F' => [31, 16, 16, 30, 16, 16, 16],
        b'G' => [14, 17, 16, 23, 17, 17, 15],
        b'H' => [17, 17, 17, 31, 17, 17, 17],
        b'I' => [14, 4, 4, 4, 4, 4, 14],
        b'J' => [7, 2, 2, 2, 18, 18, 12],
        b'K' => [17, 18, 20, 24, 20, 18, 17],
        b'L' => [16, 16, 16, 16, 16, 16, 31],
        b'M' => [17, 27, 21, 21, 17, 17, 17],
        b'N' => [17, 25, 21, 19, 17, 17, 17],
        b'O' => [14, 17, 17, 17, 17, 17, 14],
        b'P' => [30, 17, 17, 30, 16, 16, 16],
        b'Q' => [14, 17, 17, 17, 21, 18, 13],
        b'R' => [30, 17, 17, 30, 20, 18, 17],
        b'S' => [15, 16, 16, 14, 1, 1, 30],
        b'T' => [31, 4, 4, 4, 4, 4, 4],
        b'U' => [17, 17, 17, 17, 17, 17, 14],
        b'V' => [17, 17, 17, 17, 17, 10, 4],
        b'W' => [17, 17, 17, 21, 21, 21, 10],
        b'X' => [17, 17, 10, 4, 10, 17, 17],
        b'Y' => [17, 17, 10, 4, 4, 4, 4],
        b'Z' => [31, 1, 2, 4, 8, 16, 31],
        b'a' => [0, 0, 14, 1, 15, 17, 15],
        b'b' => [16, 16, 30, 17, 17, 17, 30],
        b'c' => [0, 0, 14, 16, 16, 17, 14],
        b'd' => [1, 1, 15, 17, 17, 17, 15],
        b'e' => [0, 0, 14, 17, 31, 16, 14],
        b'f' => [6, 9, 8, 28, 8, 8, 8],
        b'g' => [0, 0, 15, 17, 15, 1, 14],
        b'h' => [16, 16, 30, 17, 17, 17, 17],
        b'i' => [4, 0, 12, 4, 4, 4, 14],
        b'j' => [2, 0, 6, 2, 2, 18, 12],
        b'k' => [16, 16, 18, 20, 24, 20, 18],
        b'l' => [12, 4, 4, 4, 4, 4, 14],
        b'm' => [0, 0, 26, 21, 21, 21, 21],
        b'n' => [0, 0, 30, 17, 17, 17, 17],
        b'o' => [0, 0, 14, 17, 17, 17, 14],
        b'p' => [0, 0, 30, 17, 30, 16, 16],
        b'q' => [0, 0, 15, 17, 15, 1, 1],
        b'r' => [0, 0, 22, 25, 16, 16, 16],
        b's' => [0, 0, 15, 16, 14, 1, 30],
        b't' => [8, 8, 28, 8, 8, 9, 6],
        b'u' => [0, 0, 17, 17, 17, 17, 15],
        b'v' => [0, 0, 17, 17, 17, 10, 4],
        b'w' => [0, 0, 17, 17, 21, 21, 10],
        b'x' => [0, 0, 17, 10, 4, 10, 17],
        b'y' => [0, 0, 17, 17, 15, 1, 14],
        b'z' => [0, 0, 31, 2, 4, 8, 31],
        b'0' => [14, 17, 19, 21, 25, 17, 14],
        b'1' => [4, 12, 4, 4, 4, 4, 14],
        b'2' => [14, 17, 1, 2, 4, 8, 31],
        b'3' => [30, 1, 1, 14, 1, 1, 30],
        b'4' => [2, 6, 10, 18, 31, 2, 2],
        b'5' => [31, 16, 16, 30, 1, 1, 30],
        b'6' => [14, 16, 16, 30, 17, 17, 14],
        b'7' => [31, 1, 2, 4, 8, 8, 8],
        b'8' => [14, 17, 17, 14, 17, 17, 14],
        b'9' => [14, 17, 17, 15, 1, 1, 14],
        b'.' => [0, 0, 0, 0, 0, 4, 4],
        b',' => [0, 0, 0, 0, 4, 4, 8],
        b':' => [0, 0, 4, 4, 0, 4, 4],
        b';' => [0, 0, 4, 4, 0, 4, 8],
        b'-' => [0, 0, 0, 14, 0, 0, 0],
        b'_' => [0, 0, 0, 0, 0, 0, 31],
        b'/' => [1, 2, 2, 4, 8, 8, 16],
        b'+' => [0, 4, 4, 31, 4, 4, 0],
        b'(' => [2, 4, 8, 8, 8, 4, 2],
        b')' => [8, 4, 2, 2, 2, 4, 8],
        b'&' => [12, 18, 20, 8, 21, 18, 13],
        b'\'' => [4, 4, 8, 0, 0, 0, 0],
        b'"' => [10, 10, 20, 0, 0, 0, 0],
        b'!' => [4, 4, 4, 4, 4, 0, 4],
        b'?' => [14, 17, 1, 2, 4, 0, 4],
        b'>' => [16, 8, 4, 2, 4, 8, 16],
        b'<' => [1, 2, 4, 8, 4, 2, 1],
        b' ' => [0; 7],
        _ => [14, 17, 1, 2, 4, 0, 4],
    }
}
