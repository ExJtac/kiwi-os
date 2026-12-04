use super::{disk, SECTOR};
use crate::firmware::{BootServices, Guid, Handle, SystemTable, Time};
use core::{fmt, ptr, slice};

const BLOCK_IO: Guid = Guid(
    0x964e5b21,
    0x6459,
    0x11d2,
    [0x8e, 0x39, 0, 0xa0, 0xc9, 0x69, 0x72, 0x3b],
);
const LOADED_IMAGE: Guid = Guid(
    0x5b1b31a1,
    0x9562,
    0x11d2,
    [0x8e, 0x3f, 0, 0xa0, 0xc9, 0x69, 0x72, 0x3b],
);
const DEVICE_PATH: Guid = Guid(
    0x09576e91,
    0x6d3f,
    0x11d2,
    [0x8e, 0x39, 0, 0xa0, 0xc9, 0x69, 0x72, 0x3b],
);
const PATH_TO_TEXT: Guid = Guid(
    0x8b843e20,
    0x8132,
    0x4852,
    [0x90, 0xcc, 0x55, 0x1a, 0x4e, 0x4a, 0x7f, 0x1c],
);
const NOT_READY: usize = (1 << (usize::BITS - 1)) | 6;
pub const CHUNK: usize = 128 * 1024;

#[repr(C)]
struct TextInput {
    reset: usize,
    read_key: unsafe extern "efiapi" fn(*mut Self, *mut Key) -> usize,
}

#[repr(C)]
#[derive(Default)]
struct Key {
    scan: u16,
    unicode: u16,
}

#[repr(C)]
struct TextOutput {
    reset: usize,
    output: unsafe extern "efiapi" fn(*mut Self, *const u16) -> usize,
}

pub struct Console<'a> {
    input: *mut TextInput,
    output: *mut TextOutput,
    boot: &'a BootServices,
}

impl<'a> Console<'a> {
    pub fn new(system: &'a SystemTable, boot: &'a BootServices) -> Option<Self> {
        if system.console_in.is_null() || system.console_out.is_null() {
            return None;
        }
        Some(Self {
            input: system.console_in.cast(),
            output: system.console_out.cast(),
            boot,
        })
    }

    pub fn read_line<'b>(&mut self, line: &'b mut [u8]) -> Option<&'b str> {
        let mut count = 0;
        loop {
            let mut key = Key::default();
            let status = unsafe { ((*self.input).read_key)(self.input, &mut key) };
            match status {
                NOT_READY => {
                    unsafe { (self.boot.stall)(10_000) };
                    continue;
                }
                0 => {}
                _ => return None,
            }
            match (key.scan, key.unicode) {
                (0x17, _) | (_, 27) => return None,
                (_, 13) => {
                    let _ = fmt::Write::write_str(self, "\n");
                    return core::str::from_utf8(&line[..count]).ok();
                }
                (_, 8) if count != 0 => {
                    count -= 1;
                    self.print_units(&[8, 32, 8, 0]);
                }
                (_, code @ 32..=126) if count < line.len() => {
                    line[count] = code as u8;
                    count += 1;
                    self.print_units(&[code, 0]);
                }
                _ => {}
            }
        }
    }

    fn print_units(&mut self, utf16: &[u16]) {
        unsafe { ((*self.output).output)(self.output, utf16.as_ptr()) };
    }

    pub fn identity(&mut self, target: Target) {
        let mut result = ptr::null_mut();
        let status =
            unsafe { (self.boot.locate_protocol)(&PATH_TO_TEXT, ptr::null_mut(), &mut result) };
        if status == 0 && !result.is_null() {
            let converter = unsafe { &*result.cast::<PathConverter>() };
            let name = unsafe { (converter.path)(target.path.as_ptr(), 0, 0) };
            if !name.is_null() {
                unsafe {
                    ((*self.output).output)(self.output, name);
                    (self.boot.free_pool)(name.cast());
                }
                return;
            }
        }
        let _ = fmt::Write::write_fmt(
            self,
            format_args!("firmware device {:08x}", disk::crc(target.path)),
        );
    }
}

impl fmt::Write for Console<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let mut line = [0u16; 128];
        let mut used = 0;
        for unit in text.encode_utf16() {
            if unit == 10 {
                line[used] = 13;
                used += 1;
            }
            line[used] = unit;
            used += 1;
            if used >= line.len() - 2 {
                line[used] = 0;
                self.print_units(&line);
                used = 0;
            }
        }
        if used != 0 {
            line[used] = 0;
            self.print_units(&line);
        }
        Ok(())
    }
}

#[repr(C)]
struct PathConverter {
    node: usize,
    path: unsafe extern "efiapi" fn(*const u8, u8, u8) -> *mut u16,
}

#[repr(C)]
struct Image {
    revision: u32,
    parent: Handle,
    system: *const SystemTable,
    device: Handle,
}

#[repr(C)]
struct Media {
    id: u32,
    removable: u8,
    present: u8,
    partition: u8,
    read_only: u8,
    write_caching: u8,
    sector: u32,
    alignment: u32,
    last: u64,
}

#[repr(C)]
struct BlockIo {
    revision: u64,
    media: *const Media,
    reset: usize,
    read: unsafe extern "efiapi" fn(*mut Self, u32, u64, usize, *mut u8) -> usize,
    write: unsafe extern "efiapi" fn(*mut Self, u32, u64, usize, *const u8) -> usize,
    flush: unsafe extern "efiapi" fn(*mut Self) -> usize,
}

pub struct Targets<'a> {
    boot: &'a BootServices,
    pointer: *mut Handle,
    length: usize,
    source: &'a [u8],
}

impl<'a> Targets<'a> {
    pub fn open(boot: &'a BootServices, image: Handle) -> Option<Self> {
        let loaded = protocol::<Image>(boot, image, &LOADED_IMAGE)?;
        let source = device_path(boot, unsafe { (*loaded).device })?;
        let mut length = 0;
        let mut pointer = ptr::null_mut();
        let status = unsafe {
            (boot.locate_handle_buffer)(2, &BLOCK_IO, ptr::null_mut(), &mut length, &mut pointer)
        };
        (status == 0 && !pointer.is_null()).then_some(Self {
            boot,
            pointer,
            length,
            source,
        })
    }

    pub fn source_bus(&self) -> &'static str {
        bus(self.source)
    }

    pub fn list(&self) -> impl Iterator<Item = Target<'_>> {
        (0..self.length).filter_map(|index| {
            let handle = unsafe { *self.pointer.add(index) };
            let io = protocol::<BlockIo>(self.boot, handle, &BLOCK_IO)?;
            let media = unsafe { (*io).media.as_ref()? };
            let path = device_path(self.boot, handle)?;
            if media.partition != 0
                || media.present == 0
                || self.source.starts_with(path)
                || path.starts_with(self.source)
            {
                return None;
            }
            Some(Target {
                path,
                io,
                id: media.id,
                last: media.last,
                sector: media.sector,
                alignment: media.alignment,
                read_only: media.read_only != 0,
                removable: media.removable != 0,
            })
        })
    }
}

impl Drop for Targets<'_> {
    fn drop(&mut self) {
        unsafe { (self.boot.free_pool)(self.pointer.cast()) };
    }
}

#[derive(Clone, Copy)]
pub struct Target<'a> {
    path: &'a [u8],
    io: *mut BlockIo,
    id: u32,
    pub last: u64,
    pub sector: u32,
    alignment: u32,
    pub read_only: bool,
    pub removable: bool,
}

impl Target<'_> {
    pub fn readable(self) -> bool {
        self.sector == SECTOR as u32
            && self.alignment <= 4096
            && (self.alignment <= 1 || self.alignment.is_power_of_two())
    }

    pub fn supported(self) -> bool {
        self.readable() && !self.read_only && !self.removable && self.last < u64::from(u32::MAX)
    }

    pub fn bus(self) -> &'static str {
        bus(self.path)
    }

    pub fn seed(self, system: &SystemTable, boot: &BootServices) -> u64 {
        let mut count = 0;
        let mut time = Time::default();
        unsafe {
            (boot.get_next_monotonic_count)(&mut count);
            if let Some(runtime) = system.runtime_services.as_ref() {
                (runtime.get_time)(&mut time, ptr::null_mut());
            }
        }
        let seconds = u64::from(time.year) * 33_000_000
            + u64::from(time.month) * 2_678_400
            + u64::from(time.day) * 86_400
            + u64::from(time.hour) * 3600
            + u64::from(time.minute) * 60
            + u64::from(time.second);
        seconds.rotate_left(23)
            ^ u64::from(time.nanosecond)
            ^ count
            ^ u64::from(disk::crc(self.path))
    }

    fn check(self, lba: u64, bytes: usize) -> Result<(), &'static str> {
        let media = unsafe { (*self.io).media.as_ref() }.ok_or("drive disappeared")?;
        if !self.readable()
            || media.present == 0
            || media.id != self.id
            || media.last != self.last
            || media.sector != self.sector
            || media.alignment != self.alignment
            || bytes == 0
            || bytes % SECTOR != 0
            || lba > self.last
            || (bytes / SECTOR - 1) as u64 > self.last - lba
        {
            return Err("drive changed or the I/O range is invalid");
        }
        Ok(())
    }

    pub fn read(self, lba: u64, destination: &mut [u8]) -> Result<(), &'static str> {
        self.check(lba, destination.len())?;
        let status = unsafe {
            ((*self.io).read)(
                self.io,
                self.id,
                lba,
                destination.len(),
                destination.as_mut_ptr(),
            )
        };
        status_result(status, "firmware could not read the drive")
    }

    pub fn write(self, lba: u64, source: &[u8]) -> Result<(), &'static str> {
        self.check(lba, source.len())?;
        self.writable()?;
        let status =
            unsafe { ((*self.io).write)(self.io, self.id, lba, source.len(), source.as_ptr()) };
        status_result(status, "firmware could not write the drive")
    }

    pub fn flush(self) -> Result<(), &'static str> {
        self.check(0, SECTOR)?;
        self.writable()?;
        let status = unsafe { ((*self.io).flush)(self.io) };
        status_result(status, "firmware could not flush the drive")
    }
    fn writable(self) -> Result<(), &'static str> {
        let media = unsafe { (*self.io).media.as_ref() }.ok_or("drive disappeared")?;
        if !self.supported() || media.read_only != 0 || media.removable != 0 || media.partition != 0
        {
            return Err("drive is no longer writable");
        }
        Ok(())
    }
}

#[repr(align(4096))]
pub struct Buffer(pub [u8; CHUNK]);

fn protocol<T>(boot: &BootServices, handle: Handle, guid: &Guid) -> Option<*mut T> {
    let mut result = ptr::null_mut();
    let status = unsafe { (boot.handle_protocol)(handle, guid, &mut result) };
    (status == 0 && !result.is_null()).then_some(result.cast())
}

fn device_path<'a>(boot: &'a BootServices, handle: Handle) -> Option<&'a [u8]> {
    let path = protocol::<u8>(boot, handle, &DEVICE_PATH)?;
    let mut offset = 0;
    while offset <= 4092 {
        let header = unsafe { slice::from_raw_parts(path.add(offset), 4) };
        let length = usize::from(u16::from_le_bytes([header[2], header[3]]));
        if header[0] == 0x7f {
            return (header[1] == 0xff && length == 4)
                .then(|| unsafe { slice::from_raw_parts(path, offset) })
                .filter(|path| !path.is_empty());
        }
        if length < 4 {
            return None;
        }
        offset += length;
    }
    None
}

fn status_result(status: usize, message: &'static str) -> Result<(), &'static str> {
    if status == 0 {
        Ok(())
    } else {
        Err(message)
    }
}

fn bus(mut path: &[u8]) -> &'static str {
    let mut bus = "firmware block device";
    while !path.is_empty() {
        let len = u16::from_le_bytes([path[2], path[3]]) as usize;
        bus = match (path[0], path[1]) {
            (3, 5 | 15 | 16) => "USB",
            (3, 0x12) => "SATA",
            (3, 0x17) => "NVMe",
            (3, 2) => "SCSI",
            _ => bus,
        };
        path = &path[len..];
    }
    bus
}

pub struct Capabilities {
    gop: bool,
    usb: bool,
    network: bool,
}

impl Capabilities {
    pub fn read(boot: &BootServices) -> Self {
        Self {
            gop: has_protocol(boot, crate::firmware::GRAPHICS_OUTPUT),
            usb: has_protocol(
                boot,
                Guid(
                    0x2b2f68d6,
                    0x0cd2,
                    0x44cf,
                    [0x8e, 0x8b, 0xbb, 0xa2, 0x0b, 0x1b, 0x5b, 0x75],
                ),
            ),
            network: has_protocol(
                boot,
                Guid(
                    0xa19832b9,
                    0xac25,
                    0x11d3,
                    [0x9a, 0x2d, 0x00, 0x90, 0x27, 0x3f, 0xc1, 0x4d],
                ),
            ),
        }
    }
}

impl fmt::Display for Capabilities {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn present(value: bool) -> &'static str {
            if value {
                "present"
            } else {
                "unavailable"
            }
        }
        write!(
            out,
            "graphics {}; USB {}; network {}",
            present(self.gop),
            present(self.usb),
            present(self.network)
        )
    }
}

fn has_protocol(boot: &BootServices, guid: Guid) -> bool {
    let mut output = ptr::null_mut();
    unsafe { (boot.locate_protocol)(&guid, ptr::null_mut(), &mut output) == 0 && !output.is_null() }
}
