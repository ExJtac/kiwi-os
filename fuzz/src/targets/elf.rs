//! The Linux program loader's ELF reader, for a static program and for a
//! position-independent program with its interpreter.
//!
//! The reviewed Linux programs are compiled into the kernel today. The
//! reader is fuzzed because the address space is built from what it accepts.
use super::Class;
use crate::elf::Elf;
use crate::engine::Target;
use crate::x86::memory::{linux::ELF_WINDOW, PAGE};

const PIE: u8 = 1;
const APPLICATION: u8 = 2;
const BASE: usize = 0x10_0000_0000;
const END: usize = BASE + 512 * PAGE;

pub const TARGET: Target = Target {
    name: "elf",
    covers: "Linux ELF program headers. Input: a Linux program image.",
    seeds,
    run,
    limit: 1 + 2048,
};

fn program(kind: u16, address: u64, headers: &[[u64; 7]]) -> Vec<u8> {
    let mut bytes = b"\x7fELF\x02\x01\x01\0".to_vec();
    bytes.resize(16, 0);
    bytes.extend_from_slice(&kind.to_le_bytes());
    bytes.extend_from_slice(&62u16.to_le_bytes());
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&(address + 0x180).to_le_bytes());
    bytes.extend_from_slice(&64u64.to_le_bytes());
    bytes.extend_from_slice(&[0; 12]);
    bytes.extend_from_slice(&64u16.to_le_bytes());
    bytes.extend_from_slice(&56u16.to_le_bytes());
    bytes.extend_from_slice(&(headers.len() as u16).to_le_bytes());
    bytes.resize(64, 0);
    for [kind, flags, offset, at, file, size, alignment] in headers {
        bytes.extend_from_slice(&(*kind as u32).to_le_bytes());
        bytes.extend_from_slice(&(*flags as u32).to_le_bytes());
        for field in [offset, at, at, file, size, alignment] {
            bytes.extend_from_slice(&field.to_le_bytes());
        }
    }
    bytes.resize(0x140, 0);
    bytes.extend_from_slice(b"/lib64/ld-linux-x86-64.so.2\0");
    bytes.resize(0x400, 0xcc);
    bytes
}

fn seeds() -> Vec<Vec<u8>> {
    let window = ELF_WINDOW.start as u64;
    let code = |at: u64| [1, 5, 0, at, 0x200, 0x200, 0x1000];
    let data = |at: u64| [1, 6, 0x200, at + 0x1200, 0x200, 0x3000, 0x1000];
    let stack = [0x6474_e551, 6, 0, 0, 0, 0, 16];
    let interpreter = [3, 4, 0x140, 0x140, 28, 28, 1];
    [
        (0, program(2, window, &[code(window), data(window), stack])),
        (PIE, program(3, 0, &[code(0), data(0), stack])),
        (
            PIE | APPLICATION,
            program(3, 0, &[interpreter, code(0), data(0), stack]),
        ),
    ]
    .into_iter()
    .map(|(switches, program)| [&[switches][..], &program[..]].concat())
    .collect()
}

fn run(input: &[u8]) -> u64 {
    let mut class = Class::new();
    let Some((&switches, bytes)) = input.split_first() else {
        return class.finish();
    };
    // The kernel holds its program images for its whole life. `elf` does not
    // outlive `bytes` here.
    let bytes: &'static [u8] = unsafe { &*(bytes as *const [u8]) };
    let (parsed, window) = if switches & PIE != 0 {
        (
            Elf::pie(bytes, BASE, END, switches & APPLICATION != 0),
            BASE..END,
        )
    } else {
        (Elf::parse(bytes), ELF_WINDOW)
    };
    let elf = match parsed {
        Ok(elf) => elf,
        Err(reason) => return class.text(reason).finish(),
    };
    let segments: Vec<_> = elf.segments().collect();
    assert!(!segments.is_empty(), "an accepted program has no segment");
    for (index, segment) in segments.iter().enumerate() {
        assert!(segment.size != 0 && segment.data.len() <= segment.size);
        assert!(
            window.start <= segment.address && segment.address + segment.size <= window.end,
            "a segment lies outside its address window"
        );
        assert!(
            !(segment.writable && segment.executable),
            "a writable code segment"
        );
        for other in &segments[..index] {
            assert!(
                segment.end_page() <= other.first_page()
                    || other.end_page() <= segment.first_page(),
                "two segments share a page"
            );
        }
    }
    assert!(
        segments.iter().any(|segment| segment.executable
            && (segment.address..segment.address + segment.data.len()).contains(&elf.entry)),
        "the entry point is not in code loaded from the file"
    );
    assert!(
        segments
            .iter()
            .any(|segment| segment.address <= elf.program_headers
                && elf.program_headers + elf.program_count * 56
                    <= segment.address + segment.data.len()),
        "the program headers are not in a loaded segment"
    );
    class
        .number(segments.len() as u64)
        .number(u64::from(switches & 3))
        .finish()
}
