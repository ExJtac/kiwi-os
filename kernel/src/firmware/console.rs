use super::{BootServices, SystemTable};
use core::fmt;

const NOT_READY: usize = (1 << (usize::BITS - 1)) | 6;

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

    /// Firmware owns this NUL-terminated UTF-16 string until the call returns.
    pub unsafe fn write_firmware_text(&mut self, text: *const u16) {
        unsafe { ((*self.output).output)(self.output, text) };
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
