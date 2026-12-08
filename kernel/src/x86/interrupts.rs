//! GDT, task state, exception entry, and the reference PC's PIT interrupt.
use crate::{process, serial};
use core::arch::{asm, global_asm};
use core::ptr::{addr_of, addr_of_mut, write_unaligned};
use core::sync::atomic::{AtomicU64, Ordering};

use super::memory;
use super::port::write8;

global_asm!(include_str!("interrupts.S"));

const KERNEL_CODE: u16 = 8;
const USER_DATA: u64 = 24 | 3;
const USER_CODE: u64 = 32 | 3;
pub const CLOCK: u64 = 32;
const COM1: u64 = 36;
pub const SYSCALL: u64 = 128;
pub const FREQUENCY: u64 = 100;

static TICKS: AtomicU64 = AtomicU64::new(0);

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Frame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error: u64,
    pub rip: u64,
    pub cs: u64,
    pub flags: u64,
    pub rsp: u64,
    pub ss: u64,
}
const _: () = {
    assert!(core::mem::offset_of!(Frame, vector) == 15 * 8);
    assert!(core::mem::size_of::<Frame>() == 22 * 8);
};

impl Frame {
    pub fn user(entry: u64, stack: u64) -> Self {
        Self {
            rip: entry,
            rsp: stack,
            cs: USER_CODE,
            ss: USER_DATA,
            flags: 0x202,
            ..Self::default()
        }
    }
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub struct FloatingPoint([u8; 512]);

impl FloatingPoint {
    pub const fn new() -> Self {
        let mut bytes = [0; 512];
        bytes[0] = 0x7f;
        bytes[1] = 0x03; // x87 control word
        bytes[24] = 0x80;
        bytes[25] = 0x1f; // MXCSR
        Self(bytes)
    }
}

#[repr(C, packed)]
struct DescriptorTable {
    limit: u16,
    address: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Gate {
    low: u16,
    selector: u16,
    ist: u8,
    kind: u8,
    middle: u16,
    high: u32,
    reserved: u32,
}

impl Gate {
    const EMPTY: Self = Self {
        low: 0,
        selector: 0,
        ist: 0,
        kind: 0,
        middle: 0,
        high: 0,
        reserved: 0,
    };

    fn new(handler: unsafe extern "sysv64" fn(), user: bool, ist: u8) -> Self {
        let address = handler as usize as u64;
        Self {
            low: address as u16,
            selector: KERNEL_CODE,
            ist,
            kind: if user { 0xee } else { 0x8e },
            middle: (address >> 16) as u16,
            high: (address >> 32) as u32,
            reserved: 0,
        }
    }
}

/// Pages in the interrupt stack and in the double-fault stack.
const STACK_PAGES: usize = 8;
static mut TSS: [u8; 104] = [0; 104];
static mut GDT: [u64; 7] = [
    0,
    0x00af_9b00_0000_ffff,
    0x00cf_9300_0000_ffff,
    0x00cf_f300_0000_ffff,
    0x00af_fb00_0000_ffff,
    0,
    0,
];
static mut IDT: [Gate; 256] = [Gate::EMPTY; 256];

macro_rules! vectors {
    ($($handler:ident),+ $(,)?) => {
        extern "sysv64" { $(fn $handler();)+ }
        const EXCEPTIONS: [unsafe extern "sysv64" fn(); 32] = [$($handler),+];
    };
}
vectors!(
    kiwi_vector_0,
    kiwi_vector_1,
    kiwi_vector_2,
    kiwi_vector_3,
    kiwi_vector_4,
    kiwi_vector_5,
    kiwi_vector_6,
    kiwi_vector_7,
    kiwi_vector_8,
    kiwi_vector_9,
    kiwi_vector_10,
    kiwi_vector_11,
    kiwi_vector_12,
    kiwi_vector_13,
    kiwi_vector_14,
    kiwi_vector_15,
    kiwi_vector_16,
    kiwi_vector_17,
    kiwi_vector_18,
    kiwi_vector_19,
    kiwi_vector_20,
    kiwi_vector_21,
    kiwi_vector_22,
    kiwi_vector_23,
    kiwi_vector_24,
    kiwi_vector_25,
    kiwi_vector_26,
    kiwi_vector_27,
    kiwi_vector_28,
    kiwi_vector_29,
    kiwi_vector_30,
    kiwi_vector_31,
);
extern "sysv64" {
    fn kiwi_vector_32();
    fn kiwi_vector_36();
    fn kiwi_vector_128();
    fn kiwi_vector_255();
    fn kiwi_load_tables(gdt: *const DescriptorTable, idt: *const DescriptorTable);
    pub fn kiwi_run_user(frame: *const Frame, fp: *const FloatingPoint);
    fn kiwi_probe_read(address: usize) -> u64;
    fn kiwi_probe_write(address: usize) -> u64;
    fn kiwi_probe_execute(address: usize) -> u64;
    fn kiwi_probe_push(stack: usize) -> u64;
    /// Continue at `entry(argument)` on a new stack. The old stack is not used again.
    pub fn kiwi_enter(stack: usize, entry: extern "sysv64" fn(usize) -> !, argument: usize) -> !;
    static mut kiwi_fixup: u64;
}

const DOUBLE_FAULT: u64 = 8;
const PAGE_FAULT: u64 = 14;
/// The vector and error code of the fault that the last probe caused.
static mut REFUSED: (u64, u64) = (0, 0);

#[derive(Clone, Copy)]
pub enum Access {
    Read,
    Write,
    Execute,
}

/// Try one kernel-mode access that the page tables must refuse. Return the
/// page-fault error code, or `None` if the CPU allowed the access.
///
/// # Safety
///
/// Interrupt tables are loaded and interrupts are masked. For `Execute`, the
/// address holds a RET instruction if it is mapped at all.
pub unsafe fn refused(access: Access, address: usize) -> Option<u64> {
    let allowed = unsafe {
        match access {
            Access::Read => kiwi_probe_read(address),
            Access::Write => kiwi_probe_write(address),
            Access::Execute => kiwi_probe_execute(address),
        }
    };
    (allowed == 0 && unsafe { REFUSED.0 } == PAGE_FAULT).then_some(unsafe { REFUSED.1 })
}

/// Push once onto a guarded stack that has no room left. A kernel that
/// overflows its stack cannot take the page fault on that stack, so the CPU
/// must raise a double fault on the separate fault stack. Return true if it did.
///
/// # Safety
///
/// Interrupt tables are loaded and interrupts are masked. `lowest` is the
/// lowest mapped address of a stack, and the page below it is unmapped.
pub unsafe fn overflow_caught(lowest: usize) -> bool {
    unsafe { kiwi_probe_push(lowest) == 0 && REFUSED.0 == DOUBLE_FAULT }
}

pub fn initialize() -> Result<(), &'static str> {
    disable();
    // Each stack sits above an unmapped page. Interrupts from user mode use
    // the first. A double fault uses the second, which stays usable when the
    // interrupted stack has overflowed.
    let kernel_stack = memory::guarded_stack(STACK_PAGES)? as u64;
    let fault_stack = memory::guarded_stack(STACK_PAGES)? as u64;
    unsafe {
        let tss = addr_of_mut!(TSS).cast::<u8>();
        write_unaligned(tss.add(4).cast(), kernel_stack);
        write_unaligned(tss.add(36).cast(), fault_stack);
        // No I/O permission bitmap: CPL 3 cannot access hardware ports.
        write_unaligned(tss.add(102).cast(), 104_u16);
        let base = tss as u64;
        GDT[5] = 103 | ((base & 0xff_ffff) << 16) | (0x89 << 40) | ((base & 0xff00_0000) << 32);
        GDT[6] = base >> 32;
        let gates = addr_of_mut!(IDT).cast::<Gate>();
        for index in 0..256 {
            gates.add(index).write(Gate::new(kiwi_vector_255, false, 0));
        }
        for (index, handler) in EXCEPTIONS.into_iter().enumerate() {
            gates
                .add(index)
                .write(Gate::new(handler, false, u8::from(index == 8)));
        }
        gates
            .add(CLOCK as usize)
            .write(Gate::new(kiwi_vector_32, false, 0));
        gates
            .add(COM1 as usize)
            .write(Gate::new(kiwi_vector_36, false, 0));
        gates
            .add(SYSCALL as usize)
            .write(Gate::new(kiwi_vector_128, true, 0));
        let gdt = DescriptorTable {
            limit: 55,
            address: addr_of!(GDT) as u64,
        };
        let idt = DescriptorTable {
            limit: 4095,
            address: addr_of!(IDT) as u64,
        };
        kiwi_load_tables(&gdt, &idt);
    }
    initialize_timer();
    Ok(())
}

pub fn disable() {
    unsafe { asm!("cli", options(nostack)) };
}

pub fn enable() {
    unsafe { asm!("sti", options(nostack)) };
}

pub fn wait() {
    unsafe { asm!("hlt", options(nostack)) };
}

pub fn enable_serial() {
    let mask = super::port::read8(0x21);
    write8(0x21, mask & !(1 << (COM1 - CLOCK)));
}

pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

fn initialize_timer() {
    // The Q35 single-core profile uses the legacy pair of 8259 PICs and PIT.
    for (port, value) in [
        (0x20, 0x11),
        (0xa0, 0x11),
        (0x21, 0x20),
        (0xa1, 0x28),
        (0x21, 4),
        (0xa1, 2),
        (0x21, 1),
        (0xa1, 1),
        (0x21, 0xfe),
        (0xa1, 0xff),
    ] {
        write8(port, value);
        write8(0x80, 0);
    }
    let divisor = (1_193_182 / FREQUENCY) as u16;
    write8(0x43, 0x36);
    write8(0x40, divisor as u8);
    write8(0x40, (divisor >> 8) as u8);
}

#[no_mangle]
extern "sysv64" fn kiwi_dispatch(frame: &mut Frame, fp: &mut FloatingPoint) -> u64 {
    if frame.vector == COM1 {
        serial::receive_interrupt();
        write8(0x20, 0x20);
        return 1;
    }
    if frame.vector == CLOCK {
        TICKS.fetch_add(1, Ordering::Relaxed);
        write8(0x20, 0x20);
    }
    if frame.cs & 3 == 3 {
        return u64::from(process::dispatch(frame, fp));
    }
    if frame.vector == CLOCK {
        return 1;
    }
    // A protection probe armed a resume address for the one access it tries.
    let fixup = unsafe { kiwi_fixup };
    if matches!(frame.vector, DOUBLE_FAULT | PAGE_FAULT) && fixup != 0 {
        unsafe {
            kiwi_fixup = 0;
            REFUSED = (frame.vector, frame.error);
        }
        frame.rip = fixup;
        return 1;
    }
    if matches!(frame.vector, DOUBLE_FAULT | PAGE_FAULT) {
        let address: usize;
        unsafe { asm!("mov {}, cr2", out(reg) address, options(nostack, preserves_flags)) };
        if memory::guards().any(|guard| (guard..guard + memory::PAGE).contains(&address)) {
            serial::line("Kiwi OS: kernel stack overflow");
        }
    }
    serial::write("Kiwi OS: fatal kernel interrupt ");
    serial::decimal(frame.vector);
    serial::write(", error ");
    serial::decimal(frame.error);
    serial::write(", RIP ");
    serial::decimal(frame.rip);
    serial::line("");
    crate::halt()
}
