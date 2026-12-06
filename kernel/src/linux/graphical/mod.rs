//! The Xedit pilot sees an immutable library namespace and one virtual document.
mod bundle;
mod x11;

use super::{copy_out, EACCES, EBADF, EFAULT, EINVAL, ENOENT, UID};
use crate::{
    keyboard::Key,
    package::Identity,
    storage::MAX_FILE_BYTES,
    video::{Canvas, Point, Rect},
    x86::{
        interrupts::Frame,
        memory::{linux::LinuxSpace, PAGE},
    },
};
use bundle::{Bundle, File};

pub const EXECUTABLE: &[u8] = b"/usr/bin/xedit";
pub const INTERPRETER: &[u8] = b"/lib64/ld-linux-x86-64.so.2";
const DOCUMENT: &[u8] = b"/work/document.txt";
const AT_CWD: u32 = (-100i32) as u32;
const FD_BASE: usize = 3;
const MAX_PATH: usize = 256;
const ENOTTY: i64 = -25;
const ENOMEM: i64 = -12;
const EMFILE: i64 = -24;
const EROFS: i64 = -30;
const EFBIG: i64 = -27;
const EBUSY: i64 = -16;
const ECONNREFUSED: i64 = -111;
const EAGAIN: i64 = -11;
const EPIPE: i64 = -32;
const MAX_VECTOR: usize = 16;
pub const WAIT: i64 = i64::MIN;

#[derive(Clone, Copy)]
enum Node {
    Asset(File),
    Document,
    Draft,
    Display,
}

impl Node {
    fn bytes(self, input: Option<&[u8]>) -> Option<&[u8]> {
        match self {
            Self::Asset(file) => Some(file.bytes),
            Self::Document => input,
            Self::Draft | Self::Display => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Descriptor {
    node: Node,
    offset: usize,
    flags: usize,
}

struct Draft {
    bytes: [u8; MAX_FILE_BYTES],
    length: usize,
    failed: bool,
    pending: bool,
}

impl Draft {
    fn new() -> Self {
        Self {
            bytes: [0; MAX_FILE_BYTES],
            length: 0,
            failed: false,
            pending: false,
        }
    }
}

pub struct Session {
    bundle: Bundle,
    files: [Option<Descriptor>; 24],
    display: x11::Display,
    draft: Draft,
    deadline: Option<u64>,
}

impl Session {
    pub fn new() -> Result<Self, &'static str> {
        Ok(Self {
            draft: Draft::new(),
            deadline: None,
            bundle: Bundle::validate().ok_or("The bundled Xedit filesystem is invalid.")?,
            files: [None; 24],
            display: x11::Display::new()
                .ok_or("There is not enough memory for the Xedit window.")?,
        })
    }

    pub fn identity(&self) -> Identity {
        self.bundle.identity()
    }

    pub fn asset(&self, name: &[u8]) -> Result<&'static [u8], &'static str> {
        self.bundle
            .find(name)
            .filter(|file| file.code)
            .map(|file| file.bytes)
            .ok_or("A required Xedit executable is missing from the bundle.")
    }

    pub fn pending_save(&self) -> Option<&[u8]> {
        self.draft
            .pending
            .then_some(&self.draft.bytes[..self.draft.length])
    }

    pub fn finish_save(&mut self) {
        self.draft = Draft::new();
    }

    pub fn visible(&self) -> bool {
        self.display.visible()
    }
    pub fn dirty(&mut self) -> bool {
        self.display.take_dirty()
    }

    pub fn draw(&self, canvas: &mut Canvas, body: Rect) {
        self.display.draw(canvas, body);
    }

    pub fn key(&mut self, key: Key) -> bool {
        self.display.key(key)
    }

    pub fn click(&mut self, point: Point, body: Rect) -> bool {
        self.display.click(point, body)
    }

    pub fn syscall(
        &mut self,
        memory: &mut LinuxSpace,
        frame: &Frame,
        input: Option<&[u8]>,
    ) -> Option<i64> {
        let [a, b, c, d, e, f] = [
            frame.rdi, frame.rsi, frame.rdx, frame.r10, frame.r8, frame.r9,
        ]
        .map(|arg| arg as usize);
        let result = match frame.rax {
            0 if self.is_display(a) => self.receive(memory, b, c, false),
            0 => self.read(memory, a, b, c, None, input),
            1 if self.is_display(a) => self.send(memory, b, c),
            1 if a == 1 || a == 2 => self.diagnostic(memory, b, c),
            1 => self.write_draft(memory, a, b, c),
            2 => self.open(memory, AT_CWD as usize, a, b, input),
            3 => self.close(a),
            4 => self.path_stat(memory, AT_CWD as usize, a, b, 0, input),
            5 => self.fd_stat(memory, a, b, input),
            6 => self.path_stat(memory, AT_CWD as usize, a, b, 0, input),
            7 => self.poll(memory, a, b, c),
            8 => self.seek(a, b as isize, c, input),
            9 => self.mmap(memory, [a, b, c, d, e, f]),
            10 => {
                if memory.protect_dynamic(a, b, c) {
                    0
                } else {
                    EACCES
                }
            }
            11 => {
                if memory.unmap_dynamic(a, b) {
                    0
                } else {
                    EINVAL
                }
            }
            // There are no signal deliveries or other users of process state.
            13 | 14 if d == 8 => {
                let size = if frame.rax == 13 { 32 } else { 8 };
                if c == 0 {
                    0
                } else {
                    copy_out(memory, c, &[0; 32][..size])
                }
            }
            16 => ENOTTY,
            17 => self.read(memory, a, b, c, Some(d), input),
            19 if self.is_display(a) => self.vectors(memory, b, c, false),
            20 if self.is_display(a) => self.vectors(memory, b, c, true),
            21 => self.access(memory, a, b, input),
            23 | 270 => self.select(memory, a, [b, c, d], e, frame.rax == 270),
            39 | 186 => 1,
            41 if a == 1 && b & !0x80800 == 1 && c == 0 => {
                self.descriptor(Node::Display, 2 | b & 0x80800)
            }
            41 => EACCES,
            42 if self.is_display(a) => {
                let mut address = [0u8; 110];
                if !(2..=110).contains(&c) || !memory.read(b, &mut address[..c]) {
                    EINVAL
                } else {
                    let path = &address[2..c];
                    let local = path.strip_prefix(&[0]).unwrap_or(path);
                    if address[..2] == [1, 0]
                        && local.strip_suffix(&[0]).unwrap_or(local) == b"/tmp/.X11-unix/X0"
                    {
                        #[cfg(feature = "linux-xedit-probe")]
                        crate::serial::line("Kiwi OS: real Xedit reached the private X11 display");
                        if self.display.connect() {
                            0
                        } else {
                            -106
                        }
                    } else {
                        ECONNREFUSED
                    }
                }
            }
            44 if self.is_display(a) && e == 0 => self.send(memory, b, c),
            45 if self.is_display(a) && e == 0 && f == 0 => self.receive(memory, b, c, d & 2 != 0),
            46 | 47 if self.is_display(a) => self.message(memory, b, frame.rax == 46),
            51 | 52 if self.is_display(a) => self.peer(memory, b, c),
            63 => {
                let mut data = [0; 390];
                for (index, field) in [b"Linux".as_slice(), b"kiwi", b"6.12.0", b"Kiwi", b"x86_64"]
                    .into_iter()
                    .enumerate()
                {
                    data[index * 65..index * 65 + field.len()].copy_from_slice(field);
                }
                copy_out(memory, a, &data)
            }
            72 => self.fcntl(a, b, c),
            79 if b >= 6 => {
                if memory.write(a, b"/work\0") {
                    6
                } else {
                    EFAULT
                }
            }
            85 => self.open(memory, AT_CWD as usize, a, 0x241, input),
            89 => self.readlink(memory, a, b, c, input),
            96 if b == 0 => self.time(memory, a, false),
            228 if a <= 1 => self.time(memory, b, true),
            257 => self.open(memory, a, b, c, input),
            262 => self.path_stat(memory, a, b, c, d, input),
            267 if a as u32 == AT_CWD => self.readlink(memory, b, c, d, input),
            269 if a as u32 == AT_CWD => self.access(memory, b, c, input),
            _ => return None,
        };
        Some(result)
    }

    fn send(&mut self, memory: &LinuxSpace, address: usize, length: usize) -> i64 {
        if length > 32 * 1024 {
            return EINVAL;
        }
        let mut data = [0u8; 1024];
        if !memory.readable(address, length) {
            return EFAULT;
        }
        for offset in (0..length).step_by(data.len()) {
            let count = (length - offset).min(data.len());
            if !memory.read(address + offset, &mut data[..count]) {
                return EFAULT;
            }
            if !self.display.ingest(&data[..count]) {
                return EPIPE;
            }
        }
        length as i64
    }

    fn receive(&mut self, memory: &LinuxSpace, address: usize, length: usize, peek: bool) -> i64 {
        if length == 0 {
            return 0;
        }
        if self.display.broken() {
            return EPIPE;
        }
        let output = self.display.output();
        if output.is_empty() {
            return EAGAIN;
        }
        let count = length.min(output.len());
        if !memory.write(address, &output[..count]) {
            return EFAULT;
        }
        if !peek {
            self.display.consume(count);
        }
        count as i64
    }

    fn vectors(&mut self, memory: &LinuxSpace, address: usize, count: usize, send: bool) -> i64 {
        if count > MAX_VECTOR {
            return EINVAL;
        }
        let mut records = [0u8; MAX_VECTOR * 16];
        let bytes = &mut records[..count * 16];
        if !memory.read(address, bytes) {
            return EFAULT;
        }
        let mut used = 0;
        for entry in bytes.chunks_exact(16) {
            let pointer = word(entry, 0);
            let length = word(entry, 8);
            if length == 0 {
                continue;
            }
            let status = if send {
                self.send(memory, pointer, length)
            } else {
                self.receive(memory, pointer, length, false)
            };
            if status < 0 {
                return if used == 0 { status } else { used };
            }
            used += status;
            if !send && (status as usize) < length {
                break;
            }
        }
        used
    }

    fn message(&mut self, memory: &LinuxSpace, address: usize, send: bool) -> i64 {
        let mut header = [0u8; 56];
        if !memory.read(address, &mut header) || !send && !memory.writable(address, header.len()) {
            return EFAULT;
        }
        if word(&header, 0) != 0 || send && word(&header, 40) != 0 {
            return EACCES;
        }
        let result = self.vectors(memory, word(&header, 16), word(&header, 24), send);
        if result >= 0 && !send {
            header[8..12].fill(0);
            header[40..52].fill(0);
            if !memory.write(address, &header) {
                return EFAULT;
            }
        }
        result
    }

    fn peer(&self, memory: &LinuxSpace, address: usize, length: usize) -> i64 {
        let mut count = [0; 4];
        if !memory.read(length, &mut count) {
            return EFAULT;
        }
        let result = b"\x01\x00\x00/tmp/.X11-unix/X0";
        let cap = (u32::from_le_bytes(count) as usize).min(result.len());
        if !memory.writable(length, 4) || !memory.write(address, &result[..cap]) {
            return EFAULT;
        }
        copy_out(memory, length, &(result.len() as u32).to_le_bytes())
    }

    fn deadline(&mut self, ticks: Option<u64>) -> bool {
        let Some(ticks) = ticks else {
            return true;
        };
        let now = crate::x86::interrupts::ticks();
        let deadline = self
            .deadline
            .get_or_insert_with(|| now.saturating_add(ticks));
        now < *deadline
    }

    fn poll(&mut self, memory: &LinuxSpace, address: usize, count: usize, timeout: usize) -> i64 {
        if count > MAX_VECTOR {
            return EINVAL;
        }
        let mut records = [0u8; MAX_VECTOR * 8];
        let bytes = &mut records[..count * 8];
        if !memory.read(address, bytes) || !memory.writable(address, bytes.len()) {
            return EFAULT;
        }
        let mut ready = 0;
        for record in bytes.chunks_exact_mut(8) {
            let fd = i32::from_le_bytes(record[..4].try_into().unwrap());
            let events = u16::from_le_bytes(record[4..6].try_into().unwrap());
            let result = if fd < 0 {
                0
            } else if !self.is_display(fd as usize) {
                0x20
            } else if self.display.broken() {
                0x08
            } else {
                events & (4 | u16::from(self.display.ready()))
            };
            record[6..8].copy_from_slice(&result.to_le_bytes());
            if result != 0 {
                ready += 1;
            }
        }
        let ticks = ((timeout as i32) >= 0).then(|| (timeout as u32 as u64).div_ceil(10));
        if ready == 0 && self.deadline(ticks) {
            return WAIT;
        }
        self.deadline = None;
        if !memory.write(address, bytes) {
            return EFAULT;
        }
        ready
    }

    fn select(
        &mut self,
        memory: &LinuxSpace,
        count: usize,
        pointers: [usize; 3],
        timeout: usize,
        nanos: bool,
    ) -> i64 {
        if count > 64 {
            return EINVAL;
        }
        let mut state = [0u64; 3];
        for (entry, address) in state
            .iter_mut()
            .zip(pointers)
            .filter(|(_, address)| *address != 0)
        {
            let mut bytes = [0; 8];
            if !memory.read(address, &mut bytes) || !memory.writable(address, 8) {
                return EFAULT;
            }
            *entry = u64::from_le_bytes(bytes);
        }
        let mut available = [0u64; 3];
        for fd in 0..count {
            let bit = 1u64 << fd;
            if state.iter().all(|set| set & bit == 0) {
                continue;
            }
            if !self.is_display(fd) {
                return EBADF;
            }
            if self.display.ready() || self.display.broken() {
                available[0] |= state[0] & bit;
            }
            available[1] |= state[1] & bit;
        }
        let ready: u32 = available.iter().map(|set| set.count_ones()).sum();
        let ticks = if timeout == 0 {
            None
        } else {
            let mut bytes = [0; 16];
            if !memory.read(timeout, &mut bytes) {
                return EFAULT;
            }
            let secs = word(&bytes, 0) as u64;
            let scale = if nanos { 1_000_000_000 } else { 1_000_000 };
            let subs = word(&bytes, 8) as u64;
            if secs > i64::MAX as u64 || subs >= scale {
                return EINVAL;
            }
            Some(
                secs.saturating_mul(100)
                    .saturating_add(subs.div_ceil(scale / 100)),
            )
        };
        if ready == 0 && self.deadline(ticks) {
            return WAIT;
        }
        self.deadline = None;
        for (set, address) in available
            .into_iter()
            .zip(pointers)
            .filter(|(_, address)| *address != 0)
        {
            if !memory.write(address, &set.to_le_bytes()) {
                return EFAULT;
            }
        }
        ready as i64
    }

    fn time(&self, memory: &LinuxSpace, address: usize, nanos: bool) -> i64 {
        if address == 0 {
            return EFAULT;
        }
        let ticks = crate::x86::interrupts::ticks();
        let scale = if nanos { 10_000_000 } else { 10_000 };
        let mut bytes = [0; 16];
        bytes[..8].copy_from_slice(&(ticks / 100).to_le_bytes());
        bytes[8..].copy_from_slice(&((ticks % 100) * scale).to_le_bytes());
        copy_out(memory, address, &bytes)
    }

    fn path(
        &self,
        memory: &LinuxSpace,
        address: usize,
        buffer: &mut [u8; MAX_PATH],
    ) -> Result<usize, i64> {
        for (index, byte) in buffer.iter_mut().enumerate() {
            let pointer = address.checked_add(index).ok_or(EFAULT)?;
            if !memory.read(pointer, core::slice::from_mut(byte)) {
                return Err(EFAULT);
            }
            if *byte == 0 {
                return Ok(index);
            }
        }
        Err(-36)
    }

    fn lookup(&self, path: &[u8], granted: bool) -> Option<Node> {
        if granted && matches!(path, DOCUMENT | b"document.txt") {
            return Some(Node::Document);
        }
        self.bundle.find(path).map(Node::Asset)
    }

    fn open(
        &mut self,
        memory: &LinuxSpace,
        dir: usize,
        address: usize,
        flags: usize,
        input: Option<&[u8]>,
    ) -> i64 {
        if dir as u32 != AT_CWD {
            return ENOENT;
        }
        let mut path = [0; MAX_PATH];
        let length = match self.path(memory, address, &mut path) {
            Ok(length) => length,
            Err(error) => return error,
        };
        let Some(node) = self.lookup(&path[..length], input.is_some()) else {
            return ENOENT;
        };
        let access = flags & !(0x80000 | 0x20000 | 0x8000 | 0x800 | 0x100);
        // Xt opens an existing editable source read/write, but document
        // snapshots remain read-only until Xedit opens a separate save draft.
        if access == 0 || access == 2 && matches!(node, Node::Document) {
            return self.descriptor(node, flags);
        }
        if !matches!(node, Node::Document) || !matches!(access, 0x201 | 0x202 | 0x241 | 0x242) {
            return EROFS;
        }
        if self.draft.pending
            || self
                .files
                .iter()
                .flatten()
                .any(|file| matches!(file.node, Node::Draft))
        {
            return EBUSY;
        }
        self.draft = Draft::new();
        self.descriptor(Node::Draft, flags)
    }

    fn access(
        &self,
        memory: &LinuxSpace,
        address: usize,
        mode: usize,
        input: Option<&[u8]>,
    ) -> i64 {
        let mut path = [0; MAX_PATH];
        let length = match self.path(memory, address, &mut path) {
            Ok(length) => length,
            Err(error) => return error,
        };
        let node = self.lookup(&path[..length], input.is_some());
        if node.is_none() {
            if input.is_some() && matches!(&path[..length], b"/work" | b"." | b"/") {
                return 0;
            }
            return ENOENT;
        }
        if mode & 2 != 0 && !matches!(node, Some(Node::Document)) {
            return EACCES;
        }
        0
    }

    fn readlink(
        &self,
        memory: &LinuxSpace,
        path: usize,
        address: usize,
        capacity: usize,
        input: Option<&[u8]>,
    ) -> i64 {
        let mut name = [0; MAX_PATH];
        match self.path(memory, path, &mut name) {
            Ok(length) if &name[..length] == b"/proc/self/exe" => {}
            Ok(length)
                if self.lookup(&name[..length], input.is_some()).is_some()
                    || input.is_some() && matches!(&name[..length], b"/work" | b"/") =>
            {
                return EINVAL
            }
            Ok(_) => return ENOENT,
            Err(error) => return error,
        }
        let length = capacity.min(EXECUTABLE.len());
        if length == 0 {
            return EINVAL;
        }
        if memory.write(address, &EXECUTABLE[..length]) {
            length as i64
        } else {
            EFAULT
        }
    }

    fn descriptor(&mut self, node: Node, flags: usize) -> i64 {
        let Some(index) = self.files.iter().position(Option::is_none) else {
            return EMFILE;
        };
        self.files[index] = Some(Descriptor {
            node,
            offset: 0,
            flags,
        });
        (index + FD_BASE) as i64
    }

    fn get(&self, fd: usize) -> Option<Descriptor> {
        self.files.get(fd.checked_sub(FD_BASE)?).copied().flatten()
    }

    fn is_display(&self, fd: usize) -> bool {
        self.get(fd)
            .is_some_and(|descriptor| matches!(descriptor.node, Node::Display))
    }

    fn fcntl(&mut self, fd: usize, operation: usize, value: usize) -> i64 {
        let Some(mut file) = self.get(fd) else {
            return EBADF;
        };
        match operation {
            1 => return i64::from(file.flags & 0x80000 != 0),
            2 => file.flags = file.flags & !0x80000 | if value & 1 != 0 { 0x80000 } else { 0 },
            3 => return (file.flags & (3 | 0x8000 | 0x800)) as i64,
            4 => file.flags = file.flags & !0x800 | (value & 0x800),
            _ => return EINVAL,
        }
        self.files[fd - FD_BASE] = Some(file);
        0
    }

    fn close(&mut self, fd: usize) -> i64 {
        let Some(file) = self.get(fd) else {
            return EBADF;
        };
        self.files[fd - FD_BASE] = None;
        if matches!(file.node, Node::Draft) {
            if self.draft.failed {
                self.finish_save();
                return EFBIG;
            }
            self.draft.pending = true;
        }
        0
    }

    fn write_draft(&mut self, memory: &LinuxSpace, fd: usize, address: usize, count: usize) -> i64 {
        let Some(file) = self.get(fd).filter(|file| matches!(file.node, Node::Draft)) else {
            return EBADF;
        };
        let Some(end) = file
            .offset
            .checked_add(count)
            .filter(|end| *end <= MAX_FILE_BYTES)
        else {
            self.draft.failed = true;
            return EFBIG;
        };
        if !memory.read(address, &mut self.draft.bytes[file.offset..end]) {
            self.draft.failed = true;
            return EFAULT;
        }
        self.draft.length = self.draft.length.max(end);
        self.files[fd - FD_BASE] = Some(Descriptor {
            offset: end,
            ..file
        });
        count as i64
    }

    fn read(
        &mut self,
        memory: &LinuxSpace,
        fd: usize,
        address: usize,
        length: usize,
        offset: Option<usize>,
        input: Option<&[u8]>,
    ) -> i64 {
        let Some(file) = self.get(fd) else {
            return EBADF;
        };
        let Some(bytes) = file.node.bytes(input) else {
            return EBADF;
        };
        let start = offset.unwrap_or(file.offset).min(bytes.len());
        let count = length.min(bytes.len() - start);
        if !memory.write(address, &bytes[start..start + count]) {
            return EFAULT;
        }
        #[cfg(feature = "linux-xedit-probe")]
        if matches!(file.node, Node::Document) && count != 0 && start == 0 {
            crate::serial::line("Kiwi OS: Xedit read the approved document");
        }
        if offset.is_none() {
            self.files[fd - FD_BASE] = Some(Descriptor {
                offset: start + count,
                ..file
            });
        }
        count as i64
    }

    fn diagnostic(&self, memory: &LinuxSpace, address: usize, length: usize) -> i64 {
        let mut data = [0; 256];
        let count = length.min(data.len());
        if !memory.read(address, &mut data[..count]) {
            return EFAULT;
        }
        // Diagnostics may include document data, so discard the bytes here.
        count as i64
    }

    fn seek(&mut self, fd: usize, offset: isize, whence: usize, input: Option<&[u8]>) -> i64 {
        let Some(file) = self.get(fd) else {
            return EBADF;
        };
        let Some(bytes) = file.node.bytes(input) else {
            return EBADF;
        };
        let base = match whence {
            0 => 0,
            1 => file.offset,
            2 => bytes.len(),
            _ => return EINVAL,
        };
        let Some(position) = base
            .checked_add_signed(offset)
            .filter(|position| *position <= bytes.len())
        else {
            return EINVAL;
        };
        self.files[fd - FD_BASE] = Some(Descriptor {
            offset: position,
            ..file
        });
        position as i64
    }

    fn fd_stat(&self, memory: &LinuxSpace, fd: usize, address: usize, input: Option<&[u8]>) -> i64 {
        if fd <= 2 {
            return stat(memory, address, 0, 0o10600, fd as u64);
        }
        let Some(file) = self.get(fd) else {
            return EBADF;
        };
        self.node_stat(memory, file.node, address, input)
    }

    fn path_stat(
        &self,
        memory: &LinuxSpace,
        dir: usize,
        path: usize,
        address: usize,
        flags: usize,
        input: Option<&[u8]>,
    ) -> i64 {
        let mut name = [0; MAX_PATH];
        let length = match self.path(memory, path, &mut name) {
            Ok(length) => length,
            Err(error) => return error,
        };
        if length == 0 && flags & 0x1000 != 0 {
            return self.fd_stat(memory, dir, address, input);
        }
        if dir as u32 != AT_CWD {
            return ENOENT;
        }
        match self.lookup(&name[..length], input.is_some()) {
            Some(node) => self.node_stat(memory, node, address, input),
            None if &name[..length] == b"/work" && input.is_some() => {
                stat(memory, address, 0, 0o40700, 4)
            }
            None => ENOENT,
        }
    }

    fn node_stat(
        &self,
        memory: &LinuxSpace,
        node: Node,
        address: usize,
        input: Option<&[u8]>,
    ) -> i64 {
        match node {
            Node::Asset(file) => {
                let inode = file.name.iter().fold(2166136261u64, |hash, byte| {
                    hash.wrapping_mul(16777619) ^ *byte as u64
                });
                stat(
                    memory,
                    address,
                    file.bytes.len(),
                    if file.code { 0o100555 } else { 0o100444 },
                    inode,
                )
            }
            Node::Document => stat(memory, address, input.map_or(0, <[u8]>::len), 0o100600, 2),
            Node::Draft => stat(memory, address, self.draft.length, 0o100600, 2),
            Node::Display => stat(memory, address, 0, 0o140600, 3),
        }
    }

    fn mmap(
        &mut self,
        memory: &mut LinuxSpace,
        [address, bytes, prot, flags, fd, offset]: [usize; 6],
    ) -> i64 {
        if flags & 3 != 2 || flags & !(0x800 | 0x20 | 0x10 | 2) != 0 || offset % PAGE != 0 {
            return EINVAL;
        }
        let source = if flags & 0x20 == 0 {
            let Some(Descriptor {
                node: Node::Asset(file),
                ..
            }) = self.get(fd)
            else {
                return EBADF;
            };
            if prot & 4 != 0 && !file.code {
                return EACCES;
            }
            let Some(source) = file.bytes.get(offset..) else {
                return EINVAL;
            };
            Some(source)
        } else {
            None
        };
        memory
            .map_file(address, bytes, prot, flags, source)
            .map_or(ENOMEM, |base| base as i64)
    }
}

fn stat(memory: &LinuxSpace, address: usize, size: usize, mode: u32, inode: u64) -> i64 {
    let mut record = [0u8; 144];
    for (offset, value) in [
        (0, 1),
        (8, inode),
        (16, 1),
        (48, size as u64),
        (56, PAGE as u64),
        (64, size.div_ceil(512) as u64),
    ] {
        record[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }
    for (offset, value) in [(24, mode), (28, UID as u32), (32, UID as u32)] {
        record[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    copy_out(memory, address, &record)
}

fn word(bytes: &[u8], offset: usize) -> usize {
    usize::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}
