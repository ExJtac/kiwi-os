//! The Xedit-only X11 transport. Resources and display pixels belong to one process.
use crate::{
    keyboard::{Code, Key},
    video::{Canvas, Point, Rect},
    x86::memory::{allocate, release, PAGE},
};

const W: usize = 640;
const H: usize = 260;
const SCREEN: Rect = Rect::new(0, 0, W as i32, H as i32);
const ROOT: u32 = 0x100;
const COLORMAP: u32 = 0x101;
const VISUAL: u32 = 0x102;
const RESOURCE: u32 = 0x200000;
const VERSION: u16 = 11;
const QUEUE: usize = 32 * 1024;
const PAGES: usize = (2 * QUEUE + W * H * 4).div_ceil(PAGE);
const WINDOW_LIMIT: usize = 64;
const GRAPHICS_LIMIT: usize = 64;
const ATOM_LIMIT: usize = 64;
const KEY_FIRST: u8 = 8;
const KEY_LAST: u8 = 127;
const KEY_LAYOUT: &[(u8, &[u8], &[u8])] = &[
    (10, b"1234567890-=", b"!@#$%^&*()_+"),
    (24, b"qwertyuiop[]", b"QWERTYUIOP{}"),
    (38, b"asdfghjkl;'\x60", b"ASDFGHJKL:\"~"),
    (51, b"\\zxcvbnm,./", b"|ZXCVBNM<>?"),
    (65, b" ", b" "),
];
const SPECIAL: &[(u8, u32)] = &[
    (9, 0xff1b),
    (22, 0xff08),
    (23, 0xff09),
    (36, 0xff0d),
    (37, 0xffe3),
    (50, 0xffe1),
    (64, 0xffe9),
    (67, 0xffbe),
    (68, 0xffbf),
    (69, 0xffc0),
    (70, 0xffc1),
    (71, 0xffc2),
    (72, 0xffc3),
    (73, 0xffc4),
    (74, 0xffc5),
    (75, 0xffc6),
    (76, 0xffc7),
    (95, 0xffc8),
    (96, 0xffc9),
    (110, 0xff50),
    (111, 0xff52),
    (112, 0xff55),
    (113, 0xff51),
    (114, 0xff53),
    (115, 0xff57),
    (116, 0xff54),
    (117, 0xff56),
    (119, 0xffff),
];

#[derive(Clone, Copy)]
struct Window {
    id: u32,
    parent: u32,
    bounds: Rect,
    background: u32,
    border: i32,
    event: u32,
    mapped: bool,
}

impl Window {
    const EMPTY: Self = Self {
        id: 0,
        parent: 0,
        bounds: Rect::new(0, 0, 0, 0),
        background: 0xffffff,
        border: 0,
        event: 0,
        mapped: false,
    };
}

#[derive(Clone, Copy)]
struct Graphics {
    id: u32,
    foreground: u32,
    clip: Option<Rect>,
}

impl Graphics {
    const EMPTY: Self = Self {
        id: 0,
        foreground: 0,
        clip: None,
    };
}

#[derive(Clone, Copy)]
struct Atom {
    bytes: [u8; 64],
    length: u8,
}

impl Atom {
    const EMPTY: Self = Self {
        bytes: [0; 64],
        length: 0,
    };
}

pub struct Display {
    backing: usize,
    consumed: usize,
    queued: usize,
    received: usize,
    connected: bool,
    started: bool,
    broken: bool,
    dirty: bool,
    presented: bool,
    sequence: u16,
    windows: [Window; WINDOW_LIMIT],
    graphics: [Graphics; GRAPHICS_LIMIT],
    atoms: [Atom; ATOM_LIMIT],
    mouse: Point,
    active_text: u32,
}

impl Display {
    pub fn new() -> Option<Self> {
        let backing = allocate(PAGES)?;
        let mut windows = [Window::EMPTY; WINDOW_LIMIT];
        windows[0] = Window {
            id: ROOT,
            bounds: SCREEN,
            mapped: true,
            ..Window::EMPTY
        };
        Some(Self {
            backing,
            consumed: 0,
            queued: 0,
            received: 0,
            connected: false,
            started: false,
            broken: false,
            dirty: false,
            presented: false,
            sequence: 0,
            windows,
            graphics: [Graphics::EMPTY; GRAPHICS_LIMIT],
            atoms: [Atom::EMPTY; ATOM_LIMIT],
            mouse: Point::new(0, 0),
            active_text: 0,
        })
    }

    pub fn connect(&mut self) -> bool {
        if self.connected {
            return false;
        }
        self.connected = true;
        true
    }

    pub fn ready(&self) -> bool {
        self.consumed < self.queued
    }

    pub fn broken(&self) -> bool {
        self.broken
    }

    pub fn visible(&self) -> bool {
        self.presented
    }

    pub fn take_dirty(&mut self) -> bool {
        core::mem::take(&mut self.dirty)
    }

    pub fn output(&self) -> &[u8] {
        unsafe {
            core::slice::from_raw_parts(
                (self.backing + QUEUE + self.consumed) as *const u8,
                self.queued - self.consumed,
            )
        }
    }

    pub fn consume(&mut self, length: usize) {
        self.consumed += length;
        if self.consumed == self.queued {
            self.consumed = 0;
            self.queued = 0;
        }
    }

    fn emit(&mut self, bytes: &[u8]) {
        if bytes.len() > QUEUE - self.queued && self.consumed != 0 {
            let buffer = (self.backing + QUEUE) as *mut u8;
            unsafe {
                core::ptr::copy(
                    buffer.add(self.consumed),
                    buffer,
                    self.queued - self.consumed,
                )
            };
            self.queued -= self.consumed;
            self.consumed = 0;
        }
        if bytes.len() > QUEUE - self.queued {
            self.broken = true;
            return;
        }
        unsafe {
            core::ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                (self.backing + QUEUE + self.queued) as *mut u8,
                bytes.len(),
            )
        };
        self.queued += bytes.len();
    }

    pub fn ingest(&mut self, bytes: &[u8]) -> bool {
        if !self.connected || self.broken || bytes.len() > QUEUE - self.received {
            return false;
        }
        let input = self.backing as *mut u8;
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), input.add(self.received), bytes.len())
        };
        self.received += bytes.len();
        let remaining = unsafe { core::slice::from_raw_parts(input, self.received) };
        let mut offset = 0;
        if !self.started {
            if remaining.len() < 12 {
                return true;
            }
            if remaining[0] != b'l' || u16_at(remaining, 2) != VERSION || u32_at(remaining, 6) != 0
            {
                self.broken = true;
                return false;
            }
            self.setup();
            self.started = true;
            offset = 12;
        }
        while let Some(header) = remaining.get(offset..offset + 4) {
            let length = usize::from(u16_at(header, 2)) * 4;
            if !(4..=QUEUE).contains(&length) {
                self.broken = true;
                return false;
            }
            let Some(request) = remaining.get(offset..offset + length) else {
                break;
            };
            self.sequence = self.sequence.wrapping_add(1);
            self.request(request);
            offset += length;
            if self.broken {
                return false;
            }
        }
        unsafe { core::ptr::copy(input.add(offset), input, self.received - offset) };
        self.received -= offset;
        true
    }

    fn setup(&mut self) {
        let vendor = b"Kiwi";
        let mut reply = [0u8; 128];
        reply[0] = 1;
        put16(&mut reply, 2, VERSION);
        put16(&mut reply, 6, 30);
        put32(&mut reply, 8, 1);
        put32(&mut reply, 12, RESOURCE);
        put32(&mut reply, 16, RESOURCE - 1);
        put16(&mut reply, 24, vendor.len() as u16);
        put16(&mut reply, 26, (QUEUE / 4) as u16);
        reply[28..36].copy_from_slice(&[1, 2, 0, 0, 32, 32, KEY_FIRST, KEY_LAST]);
        reply[40..44].copy_from_slice(vendor);
        reply[44..47].copy_from_slice(&[1, 1, 32]);
        reply[52..55].copy_from_slice(&[24, 32, 32]);
        let root = &mut reply[60..];
        put32(root, 0, ROOT);
        put32(root, 4, COLORMAP);
        put32(root, 8, 0xffffff);
        put16(root, 20, W as u16);
        put16(root, 22, H as u16);
        put16(root, 24, (W * 254 / 960) as u16);
        put16(root, 26, (H * 254 / 960) as u16);
        put16(root, 28, 1);
        put16(root, 30, 1);
        put32(root, 32, VISUAL);
        root[38] = 24;
        root[39] = 1;
        root[40] = 24;
        put16(root, 42, 1);
        put32(root, 48, VISUAL);
        root[52] = 4;
        root[53] = 8;
        put16(root, 54, 256);
        put32(root, 56, 0xff0000);
        put32(root, 60, 0x00ff00);
        put32(root, 64, 0x0000ff);
        // The true-color visual includes four trailing pad bytes.
        let tail = [0u8; 4];
        put16(&mut reply, 6, 31);
        self.emit(&reply);
        self.emit(&tail);
    }

    fn response(&self, detail: u8, extra: usize) -> [u8; 32] {
        let mut reply = [0; 32];
        reply[0] = 1;
        reply[1] = detail;
        put16(&mut reply, 2, self.sequence);
        put32(&mut reply, 4, extra as u32 / 4);
        reply
    }

    fn request(&mut self, data: &[u8]) {
        let opcode = data[0];
        let id = u32_at(data, 4);
        match opcode {
            1 => self.create(data),
            2 => self.change(data),
            3 => self.attributes(id),
            4 => self.destroy(id),
            7 => {
                let parent = u32_at(data, 8);
                if self.window(parent).is_some() && self.ancestry(parent, id).is_none() {
                    if let Some(window) = self.window_mut(id) {
                        window.parent = parent;
                        window.bounds.x = signed_at(data, 12);
                        window.bounds.y = signed_at(data, 14);
                    }
                }
            }
            8 | 10 => self.map(id, opcode == 8),
            9 | 11 => {
                for index in 1..self.windows.len() {
                    let child = self.windows[index];
                    if child.id != 0 && child.parent == id {
                        self.map(child.id, opcode == 9);
                    }
                }
            }
            12 => self.configure(data),
            14 => self.geometry(id),
            15 => self.tree(id),
            16 => self.intern(data),
            20 | 21 | 23 | 31 | 40 | 98 => {
                let reply = self.response(0, 0);
                self.emit(&reply);
            }
            38 => self.pointer(id),
            43 => {
                let mut reply = self.response(0, 0);
                put32(&mut reply, 8, self.active_text);
                self.emit(&reply);
            }
            47 => self.font(),
            49 => self.font_names(u16_at(data, 4)),
            55 | 56 => self.change_gc(data, opcode == 55),
            59 => self.clip_gc(data),
            60 => {
                if let Some(found) = self.graphics.iter_mut().find(|gc| gc.id == id) {
                    *found = Graphics::EMPTY;
                }
            }
            61 => self.clear(data),
            62 => self.copy_area(data),
            65 => self.polyline(data, false),
            66 => self.polyline(data, true),
            67 | 70 => self.rectangles(data, opcode == 70),
            74 | 76 => self.text(data, opcode == 76),
            84 | 85 | 92 => self.color(data),
            101 => self.keymap(data),
            103 => {
                let mut reply = self.response(0, 0);
                reply[8..12].copy_from_slice(&[0, 0, 0, 0]);
                self.emit(&reply);
            }
            119 => {
                let reply = self.response(1, 8);
                self.emit(&reply);
                self.emit(&[50, 0, 37, 64, 0, 0, 0, 0]);
            }
            // The reviewed client also creates cursors and monochrome pixmaps.
            // These requests affect optional adornments, not the text surface.
            18
            | 19
            | 22
            | 25..=29
            | 32..=37
            | 41
            | 42
            | 45
            | 46
            | 53
            | 54
            | 57
            | 58
            | 63
            | 64
            | 68
            | 69
            | 71
            | 72
            | 93..=96
            | 100
            | 104
            | 127 => {}
            _ => {
                #[cfg(feature = "linux-xedit-probe")]
                {
                    crate::serial::write("Kiwi OS: unsupported X11 opcode ");
                    crate::serial::decimal(u64::from(opcode));
                    crate::serial::line("");
                }
                let mut error = [0; 32];
                error[1] = 17; // BadImplementation
                put16(&mut error, 2, self.sequence);
                error[10] = opcode;
                self.emit(&error);
            }
        }
    }

    fn create(&mut self, data: &[u8]) {
        if data.len() < 32 {
            return;
        }
        let id = u32_at(data, 4);
        let parent = u32_at(data, 8);
        if !(RESOURCE..2 * RESOURCE).contains(&id)
            || self.window(id).is_some()
            || self.window(parent).is_none()
        {
            return;
        }
        let Some(slot) = self.windows.iter_mut().find(|window| window.id == 0) else {
            return;
        };
        let values = &data[32..];
        let mask = u32_at(data, 28);
        *slot = Window {
            id,
            parent,
            bounds: Rect::new(
                signed_at(data, 12),
                signed_at(data, 14),
                i32::from(u16_at(data, 16)),
                i32::from(u16_at(data, 18)),
            ),
            border: i32::from(u16_at(data, 20)),
            background: value(mask, 1, values).unwrap_or(0xffffff),
            event: value(mask, 11, values).unwrap_or(0),
            ..Window::EMPTY
        };
    }

    fn change(&mut self, data: &[u8]) {
        let Some(values) = data.get(12..) else {
            return;
        };
        let mask = u32_at(data, 8);
        if let Some(window) = self.window_mut(u32_at(data, 4)) {
            if let Some(color) = value(mask, 1, values) {
                window.background = color;
            }
            if let Some(event) = value(mask, 11, values) {
                window.event = event;
            }
        }
    }

    fn configure(&mut self, data: &[u8]) {
        let Some(values) = data.get(12..) else {
            return;
        };
        let mask = u32::from(u16_at(data, 8));
        let id = u32_at(data, 4);
        let Some(window) = self.window_mut(id) else {
            return;
        };
        let prior = window.bounds;
        for (index, field) in [
            &mut window.bounds.x,
            &mut window.bounds.y,
            &mut window.bounds.w,
            &mut window.bounds.h,
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(number) = value(mask, index as u32, values) {
                *field = if index < 2 {
                    i32::from(number as i16)
                } else {
                    i32::from(number as u16)
                };
            }
        }
        if let Some(border) = value(mask, 4, values) {
            window.border = i32::from(border as u16);
        }
        if window.bounds != prior && window.mapped {
            self.expose(id);
        }
    }

    fn map(&mut self, id: u32, mapped: bool) {
        let Some(window) = self
            .window_mut(id)
            .filter(|window| window.id != ROOT && window.mapped != mapped)
        else {
            return;
        };
        window.mapped = mapped;
        let window = *window;
        if window.event & (1 << 17) != 0 {
            let mut event = self.event(if mapped { 19 } else { 18 }, 0);
            put32(&mut event, 4, id);
            put32(&mut event, 8, id);
            self.emit(&event);
        }
        if mapped {
            self.refresh_subtree(id);
        } else {
            self.refresh_subtree(window.parent);
        }
    }

    fn refresh_subtree(&mut self, id: u32) {
        if !self.windows.iter().any(|window| window.id == id) {
            return;
        }
        for depth in 0..WINDOW_LIMIT {
            let mut advanced = false;
            for index in 0..self.windows.len() {
                let window = self.windows[index];
                if window.id == 0 || self.ancestry(window.id, id) != Some(depth) {
                    continue;
                }
                advanced = true;
                if let Some((_, clip)) = self.region(window.id) {
                    self.fill(clip, window.background);
                    self.expose(window.id);
                }
            }
            if !advanced {
                break;
            }
        }
    }

    fn ancestry(&self, id: u32, ancestor: u32) -> Option<usize> {
        let mut next = id;
        for depth in 0..WINDOW_LIMIT {
            if next == ancestor {
                return Some(depth);
            }
            next = self.window(next)?.parent;
        }
        None
    }

    fn destroy(&mut self, id: u32) {
        if id == ROOT {
            return;
        }
        let Some(parent) = self.window(id).map(|window| window.parent) else {
            return;
        };
        for depth in (0..WINDOW_LIMIT).rev() {
            for index in 1..self.windows.len() {
                if self.ancestry(self.windows[index].id, id) == Some(depth) {
                    self.windows[index] = Window::EMPTY;
                }
            }
        }
        self.refresh_subtree(parent);
    }

    fn event(&self, kind: u8, detail: u8) -> [u8; 32] {
        let mut event = [0; 32];
        event[0] = kind;
        event[1] = detail;
        put16(&mut event, 2, self.sequence);
        event
    }

    fn expose(&mut self, id: u32) {
        let Some(window) = self
            .window(id)
            .copied()
            .filter(|window| window.event & 0x8000 != 0)
        else {
            return;
        };
        if self.region(id).is_none() {
            return;
        }
        let mut event = self.event(12, 0);
        put32(&mut event, 4, id);
        put16(&mut event, 12, window.bounds.w as u16);
        put16(&mut event, 14, window.bounds.h as u16);
        self.emit(&event);
    }

    fn window(&self, id: u32) -> Option<&Window> {
        (id != 0).then_some(())?;
        self.windows.iter().find(|window| window.id == id)
    }

    fn window_mut(&mut self, id: u32) -> Option<&mut Window> {
        (id != 0).then_some(())?;
        self.windows.iter_mut().find(|window| window.id == id)
    }

    fn region(&self, id: u32) -> Option<(Point, Rect)> {
        let window = self.window(id).filter(|window| window.mapped)?;
        let mut ox = window.bounds.x + window.border;
        let mut oy = window.bounds.y + window.border;
        let mut clip = Rect::new(ox, oy, window.bounds.w, window.bounds.h);
        let mut parent = window.parent;
        for _ in 0..WINDOW_LIMIT {
            if parent == 0 {
                return Some((Point::new(ox, oy), intersection(clip, SCREEN)));
            }
            let owner = self.window(parent).filter(|window| window.mapped)?;
            clip = intersection(clip, Rect::new(0, 0, owner.bounds.w, owner.bounds.h));
            let dx = owner.bounds.x + owner.border;
            let dy = owner.bounds.y + owner.border;
            ox += dx;
            oy += dy;
            clip.x += dx;
            clip.y += dy;
            parent = owner.parent;
        }
        None
    }

    fn attributes(&mut self, id: u32) {
        let mut reply = self.response(0, 12);
        let mut tail = [0; 12];
        put32(&mut reply, 8, VISUAL);
        put16(&mut reply, 12, 1);
        reply[24] = 1;
        reply[26] = if self.region(id).is_some() { 2 } else { 0 };
        put32(&mut reply, 28, COLORMAP);
        if let Some(window) = self.window(id) {
            put32(&mut tail, 0, window.event);
            put32(&mut tail, 4, window.event);
        }
        self.emit(&reply);
        self.emit(&tail);
    }

    fn geometry(&mut self, id: u32) {
        let mut reply = self.response(24, 0);
        put32(&mut reply, 8, ROOT);
        let window = self.window(id).cloned().unwrap_or(Window::EMPTY);
        put16(&mut reply, 12, window.bounds.x as u16);
        put16(&mut reply, 14, window.bounds.y as u16);
        put16(&mut reply, 16, window.bounds.w.max(1) as u16);
        put16(&mut reply, 18, window.bounds.h.max(1) as u16);
        put16(&mut reply, 20, window.border as u16);
        self.emit(&reply);
    }

    fn tree(&mut self, id: u32) {
        let mut children = [0u8; WINDOW_LIMIT * 4];
        let mut count = 0;
        for window in self
            .windows
            .iter()
            .filter(|window| window.id != 0 && window.parent == id)
        {
            put32(&mut children, count * 4, window.id);
            count += 1;
        }
        let mut reply = self.response(0, count * 4);
        put32(&mut reply, 8, ROOT);
        put32(
            &mut reply,
            12,
            self.window(id).map_or(0, |window| window.parent),
        );
        put16(&mut reply, 16, count as u16);
        self.emit(&reply);
        self.emit(&children[..count * 4]);
    }

    fn intern(&mut self, data: &[u8]) {
        let mut reply = self.response(0, 0);
        let length = u16_at(data, 4) as usize;
        if let Some(name) = data
            .get(8..8 + length)
            .filter(|name| (1..=64).contains(&name.len()))
        {
            let found = self
                .atoms
                .iter()
                .position(|atom| atom.length as usize == length && atom.bytes[..length] == *name);
            let index = found.or_else(|| {
                if data[1] != 0 {
                    return None;
                }
                let index = self.atoms.iter().position(|atom| atom.length == 0)?;
                self.atoms[index].length = length as u8;
                self.atoms[index].bytes[..length].copy_from_slice(name);
                Some(index)
            });
            if let Some(index) = index {
                put32(&mut reply, 8, 128 + index as u32);
            }
        }
        self.emit(&reply);
    }

    fn pointer(&mut self, id: u32) {
        let start = self.region(id).map_or(Point::new(0, 0), |(start, _)| start);
        let mut reply = self.response(1, 0);
        put32(&mut reply, 8, ROOT);
        put16(&mut reply, 16, self.mouse.x as u16);
        put16(&mut reply, 18, self.mouse.y as u16);
        put16(&mut reply, 20, (self.mouse.x - start.x) as u16);
        put16(&mut reply, 22, (self.mouse.y - start.y) as u16);
        self.emit(&reply);
    }

    fn font(&mut self) {
        let mut reply = self.response(0, 28 + 256 * 12);
        let mut extension = [0; 28];
        let mut metric = [0; 12];
        put16(&mut metric, 2, 7);
        put16(&mut metric, 4, 7);
        put16(&mut metric, 6, 11);
        put16(&mut metric, 8, 2);
        reply[8..20].copy_from_slice(&metric);
        reply[24..32].copy_from_slice(&metric[..8]);
        extension[..4].copy_from_slice(&metric[8..]);
        put16(&mut extension, 10, 255);
        extension[19] = 1;
        put16(&mut extension, 20, 11);
        put16(&mut extension, 22, 2);
        put32(&mut extension, 24, 256);
        self.emit(&reply);
        self.emit(&extension);
        for _ in 0..256 {
            self.emit(&metric);
        }
    }

    fn font_names(&mut self, limit: u16) {
        const FONT: &[u8] = b"-misc-fixed-medium-r-normal--13-120-75-75-c-70-iso8859-1";
        // One length byte, the name, then padding to whole words.
        let mut encoded = [0; (1 + FONT.len()).next_multiple_of(4)];
        let mut reply = self.response(0, if limit > 0 { encoded.len() } else { 0 });
        if limit > 0 {
            put16(&mut reply, 8, 1);
            encoded[0] = FONT.len() as u8;
            encoded[1..1 + FONT.len()].copy_from_slice(FONT);
        }
        self.emit(&reply);
        if limit > 0 {
            self.emit(&encoded);
        }
    }

    fn change_gc(&mut self, data: &[u8], create: bool) {
        let id = u32_at(data, 4);
        let offset = if create { 12 } else { 8 };
        let Some(values) = data.get(offset + 4..) else {
            return;
        };
        if id == 0 {
            return;
        }
        let index = self
            .graphics
            .iter()
            .position(|gc| gc.id == if create { 0 } else { id });
        let Some(index) = index else {
            return;
        };
        let gc = &mut self.graphics[index];
        gc.id = id;
        let mask = u32_at(data, offset);
        if let Some(color) = value(mask, 2, values) {
            gc.foreground = color;
        }
        if value(mask, 19, values) == Some(0) {
            gc.clip = None;
        }
    }

    fn clip_gc(&mut self, data: &[u8]) {
        let id = u32_at(data, 4);
        if let Some(gc) = self.graphics.iter_mut().find(|gc| gc.id == id && id != 0) {
            gc.clip = (data.len() >= 20).then(|| {
                let mut rect = rect_at(data, 12);
                rect.x += signed_at(data, 8);
                rect.y += signed_at(data, 10);
                rect
            });
        }
    }

    fn drawing(&self, data: &[u8]) -> Option<(Point, Rect, u32)> {
        let id = u32_at(data, 4);
        let (origin, mut clip) = self.region(id)?;
        let gc = self
            .graphics
            .iter()
            .find(|gc| gc.id == u32_at(data, 8) && gc.id != 0)?;
        if let Some(bounds) = gc.clip {
            clip = intersection(clip, translate(bounds, origin));
        }
        Some((origin, clip, gc.foreground))
    }

    fn clear(&mut self, data: &[u8]) {
        let id = u32_at(data, 4);
        let Some((origin, clip)) = self.region(id) else {
            return;
        };
        let Some(window) = self.window(id).copied() else {
            return;
        };
        let mut rect = rect_at(data, 8);
        if rect.w == 0 {
            rect.w = window.bounds.w - rect.x;
        }
        if rect.h == 0 {
            rect.h = window.bounds.h - rect.y;
        }
        self.fill(
            intersection(clip, translate(rect, origin)),
            window.background,
        );
        if data[1] != 0 {
            self.expose(id);
        }
    }

    fn rectangles(&mut self, data: &[u8], solid: bool) {
        let Some((origin, clip, color)) = self.drawing(data) else {
            return;
        };
        let Some(records) = data.get(12..) else {
            return;
        };
        for record in records.chunks_exact(8) {
            let rect = translate(rect_at(record, 0), origin);
            if solid {
                self.fill(intersection(clip, rect), color);
            } else {
                for edge in [
                    Rect::new(rect.x, rect.y, rect.w + 1, 1),
                    Rect::new(rect.x, rect.bottom(), rect.w + 1, 1),
                    Rect::new(rect.x, rect.y, 1, rect.h),
                    Rect::new(rect.right(), rect.y, 1, rect.h),
                ] {
                    self.fill(intersection(clip, edge), color);
                }
            }
        }
    }

    fn polyline(&mut self, data: &[u8], segmented: bool) {
        let Some((origin, clip, color)) = self.drawing(data) else {
            return;
        };
        let Some(records) = data.get(12..) else {
            return;
        };
        let mut prior = None;
        for record in records.chunks_exact(4) {
            let mut point = Point::new(
                origin.x + signed_at(record, 0),
                origin.y + signed_at(record, 2),
            );
            if let Some(previous) = prior {
                let previous: Point = previous;
                if data[1] != 0 && !segmented {
                    point.x += previous.x - origin.x;
                    point.y += previous.y - origin.y;
                }
                // The toolkits use axis-aligned divider and caret segments.
                if previous.x == point.x || previous.y == point.y {
                    let rect = Rect::new(
                        point.x.min(previous.x),
                        point.y.min(previous.y),
                        (point.x - previous.x).abs() + 1,
                        (point.y - previous.y).abs() + 1,
                    );
                    self.fill(intersection(clip, rect), color);
                }
                prior = (!segmented).then_some(point);
            } else {
                prior = Some(point);
            }
        }
    }

    fn copy_area(&mut self, data: &[u8]) {
        if data.len() < 28 {
            return;
        }
        let Some((origin, old)) = self.region(u32_at(data, 4)) else {
            return;
        };
        let Some((target, new)) = self.region(u32_at(data, 8)) else {
            return;
        };
        let source = translate(rect_at(data, 16), origin);
        let destination = Point::new(
            target.x + signed_at(data, 20),
            target.y + signed_at(data, 22),
        );
        let size = Point::new(i32::from(u16_at(data, 24)), i32::from(u16_at(data, 26)));
        let dx = destination.x - source.x;
        let dy = destination.y - source.y;
        let source = intersection(
            intersection(old, Rect::new(source.x, source.y, size.x, size.y)),
            translate(new, Point::new(-dx, -dy)),
        );
        if source.w <= 0 || source.h <= 0 {
            return;
        }
        let pixels = self.pixels_mut();
        for count in 0..source.h {
            let row = if dy > 0 {
                source.bottom() - 1 - count
            } else {
                source.y + count
            };
            let beginning = row as usize * W + source.x as usize;
            let end = beginning + source.w as usize;
            let destination = (row + dy) as usize * W + (source.x + dx) as usize;
            pixels.copy_within(beginning..end, destination);
        }
        self.dirty = true;
    }

    fn text(&mut self, data: &[u8], image: bool) {
        let Some((origin, clip, color)) = self.drawing(data) else {
            return;
        };
        let Some(mut text) = data.get(16..) else {
            return;
        };
        let mut x = origin.x + signed_at(data, 12);
        let y = origin.y + signed_at(data, 14);
        if image {
            if let Some(bytes) = text.get(..usize::from(data[1])) {
                self.glyphs(clip, x, y, color, bytes);
            }
            return;
        }
        while text.len() >= 2 {
            let len = text[0] as usize;
            if len == 255 {
                let Some(rest) = text.get(5..) else { break };
                text = rest;
                continue;
            }
            let Some(bytes) = text.get(2..2 + len) else {
                break;
            };
            x += i32::from(text[1] as i8);
            self.glyphs(clip, x, y, color, bytes);
            x += 7 * len as i32;
            text = &text[2 + len..];
        }
    }

    fn glyphs(&mut self, clip: Rect, x: i32, y: i32, color: u32, bytes: &[u8]) {
        if clip.w <= 0 || clip.h <= 0 || y <= clip.y - 3 || y - 11 >= clip.bottom() {
            return;
        }
        let pixels = self.pixels_mut();
        for (index, &byte) in bytes.iter().enumerate() {
            let start = x + 7 * index as i32;
            if start < clip.x - 7 || start >= clip.right() {
                continue;
            }
            crate::video::mono_glyph(byte, |dx, dy, alpha| {
                let point = Point::new(start + dx, y - 11 + dy);
                if clip.contains(point) {
                    let index = point.y as usize * W + point.x as usize;
                    pixels[index] = blend(pixels[index], color, alpha);
                }
            });
        }
        self.dirty = true;
        if !self.presented
            && self
                .windows
                .iter()
                .any(|window| window.parent == ROOT && window.mapped && window.id != ROOT)
        {
            self.presented = true;
            #[cfg(feature = "linux-xedit-probe")]
            crate::serial::line("Kiwi OS: Xedit drew text in its Kiwi window");
        }
    }

    fn fill(&mut self, rect: Rect, color: u32) {
        let rect = intersection(rect, SCREEN);
        if rect.w <= 0 || rect.h <= 0 {
            return;
        }
        let pixels = self.pixels_mut();
        for y in rect.y as usize..rect.bottom() as usize {
            pixels[y * W + rect.x as usize..y * W + rect.right() as usize].fill(color & 0xffffff);
        }
        self.dirty = true;
    }

    fn pixels_mut(&mut self) -> &mut [u32] {
        unsafe { core::slice::from_raw_parts_mut((self.backing + 2 * QUEUE) as *mut u32, W * H) }
    }

    pub fn draw(&self, canvas: &mut Canvas, destination: Rect) {
        let pixels =
            unsafe { core::slice::from_raw_parts((self.backing + 2 * QUEUE) as *const u32, W * H) };
        canvas.image(destination, W, H, pixels);
    }

    fn keymap(&mut self, data: &[u8]) {
        let first = data.get(4).copied().unwrap_or(0);
        let count = data.get(5).copied().unwrap_or(0);
        let reply = self.response(2, usize::from(count) * 8);
        self.emit(&reply);
        for index in 0..count {
            let (plain, shifted) = keysyms(first.saturating_add(index));
            self.emit(&plain.to_le_bytes());
            self.emit(&shifted.to_le_bytes());
        }
    }

    fn color(&mut self, data: &[u8]) {
        if data[0] == 84 {
            let (red, green, blue) = (u16_at(data, 8), u16_at(data, 10), u16_at(data, 12));
            let mut reply = self.response(0, 0);
            put16(&mut reply, 8, red);
            put16(&mut reply, 10, green);
            put16(&mut reply, 12, blue);
            put32(&mut reply, 16, rgb(red, green, blue));
            self.emit(&reply);
            return;
        }
        let length = usize::from(u16_at(data, 8));
        let name = data.get(12..12 + length).unwrap_or(&[]);
        let shade = named_color(name);
        let components = [
            ((shade >> 16) & 255) as u16,
            ((shade >> 8) & 255) as u16,
            (shade & 255) as u16,
        ];
        let mut reply = self.response(0, 0);
        let offset = if data[0] == 85 {
            put32(&mut reply, 8, shade);
            12
        } else {
            8
        };
        for (index, component) in components.into_iter().enumerate() {
            put16(&mut reply, offset + 2 * index, component * 257);
            put16(&mut reply, offset + 6 + 2 * index, component * 257);
        }
        self.emit(&reply);
    }

    pub fn key(&mut self, key: Key) -> bool {
        if !self.presented {
            return false;
        }
        let (code, explicit_shift) = match key.code {
            Code::Character(byte) => {
                let mut found = None;
                for &(start, plain, shifted) in KEY_LAYOUT {
                    if let Some(index) = plain.iter().position(|&entry| entry == byte) {
                        found = Some((start + index as u8, false));
                        break;
                    }
                    if let Some(index) = shifted.iter().position(|&entry| entry == byte) {
                        found = Some((start + index as u8, true));
                        break;
                    }
                }
                let Some(found) = found else {
                    return true;
                };
                found
            }
            other => (
                match other {
                    Code::Escape => 9,
                    Code::Backspace => 22,
                    Code::Tab => 23,
                    Code::Enter => 36,
                    Code::Space => 65,
                    Code::Home => 110,
                    Code::Up => 111,
                    Code::Left => 113,
                    Code::Right => 114,
                    Code::End => 115,
                    Code::Down => 116,
                    Code::Delete => 119,
                    Code::Function(index @ 1..=10) => 66 + index,
                    Code::Function(11) => 95,
                    Code::Function(12) => 96,
                    _ => return true,
                },
                false,
            ),
        };
        let target = if self.active_text != 0 {
            self.active_text
        } else {
            self.keyboard_target()
        };
        let mask = u16::from(key.shift || explicit_shift)
            | (u16::from(key.control) << 2)
            | (u16::from(key.alt) << 3);
        self.input(2, code, target, mask);
        self.input(3, code, target, mask);
        true
    }

    fn keyboard_target(&self) -> u32 {
        self.windows
            .iter()
            .filter(|window| window.event & 1 != 0)
            .filter_map(|window| self.region(window.id).map(|(_, clip)| (window.id, clip)))
            .filter(|(_, clip)| clip.h > 38 && clip.w > 90 && clip.y < H as i32 - 40)
            .max_by_key(|(_, clip)| (clip.y, clip.w))
            .map_or(ROOT, |(id, _)| id)
    }

    pub fn click(&mut self, point: Point, destination: Rect) -> bool {
        if !self.presented || !destination.contains(point) {
            return false;
        }
        self.mouse = Point::new(
            (point.x - destination.x) * W as i32 / destination.w,
            (point.y - destination.y) * H as i32 / destination.h,
        );
        let target = self
            .windows
            .iter()
            .filter(|window| window.event & 4 != 0)
            .filter_map(|window| self.region(window.id).map(|(_, clip)| (window, clip)))
            .filter(|(_, clip)| clip.contains(self.mouse))
            .min_by_key(|(_, clip)| clip.w * clip.h)
            .map(|(window, _)| *window);
        if let Some(window) = target {
            if window.event & 1 != 0 {
                self.active_text = window.id;
            }
            self.input(4, 1, window.id, 0);
            self.input(5, 1, window.id, 1 << 8);
        }
        true
    }

    fn input(&mut self, kind: u8, detail: u8, id: u32, mask: u16) {
        let Some((origin, _)) = self.region(id) else {
            return;
        };
        let mut event = self.event(kind, detail);
        put32(&mut event, 4, crate::x86::interrupts::ticks() as u32 * 10);
        put32(&mut event, 8, ROOT);
        put32(&mut event, 12, id);
        put16(&mut event, 20, self.mouse.x as u16);
        put16(&mut event, 22, self.mouse.y as u16);
        put16(&mut event, 24, (self.mouse.x - origin.x) as u16);
        put16(&mut event, 26, (self.mouse.y - origin.y) as u16);
        put16(&mut event, 28, mask);
        event[30] = 1;
        self.emit(&event);
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        unsafe { release(self.backing, PAGES) };
    }
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    bytes
        .get(offset..offset + 2)
        .map_or(0, |value| u16::from_le_bytes(value.try_into().unwrap()))
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    bytes
        .get(offset..offset + 4)
        .map_or(0, |value| u32::from_le_bytes(value.try_into().unwrap()))
}

fn signed_at(bytes: &[u8], offset: usize) -> i32 {
    i32::from(u16_at(bytes, offset) as i16)
}

fn put16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn value(mask: u32, index: u32, bytes: &[u8]) -> Option<u32> {
    let bit = 1 << index;
    if mask & bit == 0 {
        return None;
    }
    let offset = ((mask & (bit - 1)).count_ones() * 4) as usize;
    Some(u32_at(bytes, offset))
}

fn rect_at(bytes: &[u8], offset: usize) -> Rect {
    Rect::new(
        signed_at(bytes, offset),
        signed_at(bytes, offset + 2),
        i32::from(u16_at(bytes, offset + 4)),
        i32::from(u16_at(bytes, offset + 6)),
    )
}

fn intersection(first: Rect, second: Rect) -> Rect {
    let x = first.x.max(second.x);
    let y = first.y.max(second.y);
    Rect::new(
        x,
        y,
        first.right().min(second.right()) - x,
        first.bottom().min(second.bottom()) - y,
    )
}

fn translate(rect: Rect, point: Point) -> Rect {
    Rect::new(rect.x + point.x, rect.y + point.y, rect.w, rect.h)
}

fn rgb(red: u16, green: u16, blue: u16) -> u32 {
    (u32::from(red >> 8) << 16) | (u32::from(green >> 8) << 8) | u32::from(blue >> 8)
}

fn named_color(name: &[u8]) -> u32 {
    if name.eq_ignore_ascii_case(b"white") {
        return 0xffffff;
    }
    if name.eq_ignore_ascii_case(b"red") {
        return 0xd22832;
    }
    if name.eq_ignore_ascii_case(b"blue") {
        return 0x2454b2;
    }
    if name.eq_ignore_ascii_case(b"grey") || name.eq_ignore_ascii_case(b"gray") {
        return 0xbebebe;
    }
    if name.eq_ignore_ascii_case(b"lightgray") || name.eq_ignore_ascii_case(b"lightgrey") {
        return 0xd3d3d3;
    }
    if let Some(percent) = name
        .strip_prefix(b"gray")
        .or_else(|| name.strip_prefix(b"grey"))
        .and_then(|bytes| core::str::from_utf8(bytes).ok())
        .and_then(|digits| digits.parse::<u32>().ok())
    {
        return 0x010101 * (percent.min(100) * 255 / 100);
    }
    0
}

fn blend(background: u32, foreground: u32, alpha: u8) -> u32 {
    let a = u32::from(alpha);
    let mut value = 0;
    for shift in [0, 8, 16] {
        let prev = (background >> shift) & 255;
        let next = (foreground >> shift) & 255;
        value |= ((prev * (255 - a) + next * a) / 255) << shift;
    }
    value
}

fn keysyms(code: u8) -> (u32, u32) {
    for &(start, plain, shifted) in KEY_LAYOUT {
        if let Some(index) = code
            .checked_sub(start)
            .filter(|index| usize::from(*index) < plain.len())
        {
            return (
                u32::from(plain[index as usize]),
                u32::from(shifted[index as usize]),
            );
        }
    }
    let symbol = SPECIAL
        .iter()
        .find(|entry| entry.0 == code)
        .map_or(0, |entry| entry.1);
    (symbol, symbol)
}
