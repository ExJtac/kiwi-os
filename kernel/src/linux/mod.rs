//! A single-program Linux x86-64 pilot with no ambient host descriptors.
pub mod elf;

use crate::{
    package,
    process::AppEvent,
    x86::{
        interrupts::Frame,
        memory::{
            linux::{LinuxSpace, HEAP_END, HEAP_START, STACK_BYTES, STACK_TOP},
            PAGE,
        },
    },
};
use core::arch::{asm, x86_64::__cpuid};
use elf::Elf;

pub const LABEL: &str = "BusyBox wc";
pub const BUSYBOX: &[u8] = include_bytes!(env!("KIWI_LINUX_BUSYBOX"));
const EXPECTED: [u8; 32] = [
    0x7a, 0xe9, 0x5c, 0x26, 0x06, 0x22, 0x41, 0x2c, 0xeb, 0xa6, 0xeb, 0x9f, 0x45, 0xd6, 0x8f, 0x61,
    0x6c, 0xdc, 0x09, 0x1a, 0x1d, 0x71, 0xd6, 0xc0, 0xa0, 0x8b, 0x58, 0x75, 0xbb, 0x2c, 0x31, 0xdd,
];
#[cfg(feature = "linux-pilot-probe")]
pub const FAULT: &[u8] = include_bytes!(env!("KIWI_LINUX_FAULT_FIXTURE"));

const ENOENT: i64 = -2;
const EIO: i64 = -5;
const EBADF: i64 = -9;
const EACCES: i64 = -13;
const EFAULT: i64 = -14;
const EINVAL: i64 = -22;
const ENOSYS: i64 = -38;
const UID: u64 = 1000;

pub struct Process {
    memory: LinuxSpace,
    heap_end: usize,
    fs: u64,
    input_used: usize,
    stdout: [u8; 128],
    stdout_len: usize,
    stderr_used: usize,
}

impl Process {
    pub fn busybox() -> Result<(Self, Frame, package::Identity), &'static str> {
        let digest = package::identity(BUSYBOX);
        if digest != EXPECTED {
            return Err("BusyBox does not match the reviewed Debian build for this pilot.");
        }
        let (process, frame) = Self::load(BUSYBOX)?;
        Ok((process, frame, digest))
    }

    #[cfg(feature = "linux-pilot-probe")]
    pub fn fault_fixture() -> Result<(Self, Frame), &'static str> {
        Self::load(FAULT)
    }

    fn load(bytes: &'static [u8]) -> Result<(Self, Frame), &'static str> {
        let elf = Elf::parse(bytes)?;
        let memory = LinuxSpace::load(&elf)?;
        let stack = initial_stack(&elf, &memory)?;
        let process = Self {
            memory,
            heap_end: HEAP_START,
            fs: 0,
            input_used: 0,
            stdout: [0; 128],
            stdout_len: 0,
            stderr_used: 0,
        };
        Ok((process, Frame::user(elf.entry as u64, stack as u64)))
    }

    pub fn root(&self) -> usize {
        self.memory.root()
    }

    pub fn fs(&self) -> u64 {
        self.fs
    }

    /// Treat an actual Linux SYSCALL instruction as an isolated ABI request.
    /// Other user exceptions stay on the ordinary process-fault path.
    pub fn dispatch(&mut self, frame: &mut Frame, input: Option<&[u8]>) -> Option<AppEvent> {
        if frame.vector != 6 || !self.memory.is_syscall(frame.rip as usize) {
            #[cfg(feature = "linux-pilot-probe")]
            {
                crate::serial::write("Kiwi OS: Linux process fault vector ");
                crate::serial::decimal(frame.vector);
                crate::serial::line("");
            }
            return Some(AppEvent::Fault);
        }
        frame.rip += 2;
        frame.rcx = frame.rip;
        frame.r11 = frame.flags;
        if matches!(frame.rax, 60 | 231) {
            return Some(self.exit(frame.rdi));
        }
        let result = self.syscall(frame, input);
        #[cfg(feature = "linux-pilot-probe")]
        if result == ENOSYS {
            crate::serial::write("Kiwi OS: unavailable Linux service ");
            crate::serial::decimal(frame.rax);
            crate::serial::line("");
        } else if frame.rax == 0 && result == EACCES {
            crate::serial::line("Kiwi OS: Linux stdin denied without a file grant");
        }
        frame.rax = result as u64;
        None
    }

    fn exit(&self, status: u64) -> AppEvent {
        if status != 0 {
            return AppEvent::Finished(status);
        }
        let count = core::str::from_utf8(&self.stdout[..self.stdout_len])
            .ok()
            .and_then(|value| value.trim_ascii().parse::<u64>().ok());
        if let Some(count) = count {
            #[cfg(feature = "linux-pilot-probe")]
            {
                crate::serial::write("Kiwi OS: BusyBox wc stdout words ");
                crate::serial::decimal(count);
                crate::serial::line("");
            }
            AppEvent::Report(count)
        } else {
            AppEvent::Finished(1)
        }
    }

    fn syscall(&mut self, frame: &Frame, input: Option<&[u8]>) -> i64 {
        let (first, second, third, fourth) = (
            frame.rdi as usize,
            frame.rsi as usize,
            frame.rdx as usize,
            frame.r10 as usize,
        );
        match frame.rax {
            0 => self.read(first, second, third, input),
            1 => self.write(first, second, third),
            5 => self.stat(first, second),
            10 if third == 1 => {
                if self.memory.seal_data(first, second) {
                    0
                } else {
                    EACCES
                }
            }
            12 => {
                if (HEAP_START..=HEAP_END).contains(&first) {
                    self.heap_end = first;
                }
                self.heap_end as i64
            }
            102 | 104 | 107 | 108 => UID as i64,
            105 | 106 => {
                if first as u64 == UID {
                    0
                } else {
                    EACCES
                }
            }
            157 if first == 16 => copy_out(&self.memory, second, b"busybox\0\0\0\0\0\0\0\0\0"),
            158 if first == 0x1002 && self.memory.writable(second, 8) => {
                self.fs = second as u64;
                unsafe { set_fs(self.fs) };
                0
            }
            // No other process or shared futex can observe these startup hooks.
            218 => 1,
            273 if second == 24 && self.memory.writable(first, second) => 0,
            262 => ENOENT,
            267 => self.readlink(first, second, third, fourth),
            302 if first == 0 && second == 3 && third == 0 => {
                let mut limit = [0; 16];
                let size = (STACK_BYTES as u64).to_le_bytes();
                limit[..8].copy_from_slice(&size);
                limit[8..].copy_from_slice(&size);
                copy_out(&self.memory, fourth, &limit)
            }
            318 if third & !1 == 0 && second <= 64 => {
                let mut random = [0; 64];
                if entropy(&mut random[..second]) {
                    let status = copy_out(&self.memory, first, &random[..second]);
                    if status == 0 {
                        second as i64
                    } else {
                        status
                    }
                } else {
                    EIO
                }
            }
            _ => ENOSYS,
        }
    }

    fn stat(&self, fd: usize, address: usize) -> i64 {
        if fd > 2 {
            return EBADF;
        }
        let mut record = [0u8; 144];
        record[16..24].copy_from_slice(&1u64.to_le_bytes()); // st_nlink
        record[24..28].copy_from_slice(&0o10600u32.to_le_bytes()); // st_mode, FIFO
        record[28..32].copy_from_slice(&(UID as u32).to_le_bytes()); // st_uid
        record[32..36].copy_from_slice(&(UID as u32).to_le_bytes()); // st_gid
        record[56..64].copy_from_slice(&(PAGE as u64).to_le_bytes()); // st_blksize
        copy_out(&self.memory, address, &record)
    }

    fn readlink(&self, dir: usize, address: usize, result: usize, capacity: usize) -> i64 {
        if dir as u32 != (-100i32) as u32 {
            return ENOENT;
        }
        let mut observed = [0u8; 15];
        if !self.memory.read(address, &mut observed) {
            return EFAULT;
        }
        if observed != *b"/proc/self/exe\0" {
            return ENOENT;
        }
        let name = b"/busybox";
        if capacity == 0 {
            return EINVAL;
        }
        let count = capacity.min(name.len());
        let status = copy_out(&self.memory, result, &name[..count]);
        if status == 0 {
            count as i64
        } else {
            status
        }
    }

    fn read(&mut self, fd: usize, address: usize, length: usize, input: Option<&[u8]>) -> i64 {
        if fd != 0 {
            return EBADF;
        }
        let Some(input) = input else { return EACCES };
        let count = length.min(input.len() - self.input_used);
        if !self
            .memory
            .write(address, &input[self.input_used..self.input_used + count])
        {
            return EFAULT;
        }
        self.input_used += count;
        count as i64
    }

    fn write(&mut self, fd: usize, address: usize, length: usize) -> i64 {
        if !matches!(fd, 1 | 2) {
            return EBADF;
        }
        let used = if fd == 1 {
            self.stdout_len
        } else {
            self.stderr_used
        };
        let count = length.min(self.stdout.len() - used);
        if count == 0 && length != 0 {
            return EIO;
        }
        let mut bytes = [0u8; 128];
        if !self.memory.read(address, &mut bytes[..count]) {
            return EFAULT;
        }
        if fd == 1 {
            self.stdout[used..used + count].copy_from_slice(&bytes[..count]);
            self.stdout_len += count;
        } else {
            self.stderr_used += count;
        }
        count as i64
    }
}

fn copy_out(memory: &LinuxSpace, address: usize, bytes: &[u8]) -> i64 {
    if memory.write(address, bytes) {
        0
    } else {
        EFAULT
    }
}

/// A fixed argv and empty environment give BusyBox only the wc applet.
fn initial_stack(elf: &Elf, memory: &LinuxSpace) -> Result<usize, &'static str> {
    let random_at = STACK_TOP - 16;
    let args_at = random_at - 32;
    let mut random = [0; 16];
    if !entropy(&mut random) {
        return Err("The Linux pilot requires hardware randomness for its Linux startup stack.");
    }
    if !memory.write(random_at, &random) || !memory.write(args_at, b"/busybox\0wc\0-w\0x86_64\0") {
        return Err("Could not construct the Linux startup stack.");
    }
    let words = [
        3,
        args_at,
        args_at + 9,
        args_at + 12,
        0, // argv
        0, // environment
        3,
        elf.program_headers,
        4,
        56,
        5,
        elf.program_count,
        6,
        PAGE,
        9,
        elf.entry,
        11,
        UID as usize,
        12,
        UID as usize,
        13,
        UID as usize,
        14,
        UID as usize,
        15,
        args_at + 15,
        17,
        100,
        23,
        0,
        25,
        random_at,
        31,
        args_at,
        0,
        0,
    ];
    let stack = (args_at - core::mem::size_of_val(&words)) & !15;
    let bytes = unsafe {
        core::slice::from_raw_parts(words.as_ptr().cast(), core::mem::size_of_val(&words))
    };
    if !memory.write(stack, bytes) {
        return Err("Could not install the Linux startup arguments.");
    }
    Ok(stack)
}

fn entropy(out: &mut [u8]) -> bool {
    if unsafe { __cpuid(1) }.ecx & (1 << 30) == 0 {
        return false;
    }
    for chunk in out.chunks_mut(8) {
        let Some(value) = random_word() else {
            return false;
        };
        chunk.copy_from_slice(&value.to_le_bytes()[..chunk.len()]);
    }
    true
}

fn random_word() -> Option<u64> {
    for _ in 0..10 {
        let (value, valid): (u64, u8);
        unsafe {
            asm!("rdrand {value}", "setc {valid}", value = out(reg) value,
                valid = out(reg_byte) valid, options(nomem, nostack));
        }
        if valid != 0 {
            return Some(value);
        }
    }
    None
}

/// The caller owns the active user context and masks interrupts during switching.
pub unsafe fn set_fs(value: u64) {
    unsafe {
        asm!("wrmsr", in("ecx") 0xc000_0100u32, in("eax") value as u32,
            in("edx") (value >> 32) as u32, options(nomem, nostack));
    }
}
