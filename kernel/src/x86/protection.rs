//! Boot-time proof that the CPU enforces the kernel's memory protections.
//! Each check tries the forbidden access and requires the page fault.
use super::interrupts::{overflow_caught, refused, Access};
use super::memory::{self, AddressSpace, SMAP, SMEP, UMIP, USER_ENTRY};
use crate::{process, serial};
use core::ptr::addr_of;

const RETURN: u8 = 0xc3;
static CONSTANT: u8 = RETURN;
static mut DATA: u8 = RETURN;

// sub rsp, 16; sgdt [rsp]; mov eax, 3; xor edi, edi; int 0x80; ud2
const READ_DESCRIPTOR_TABLE: [u8; 19] = [
    0x48, 0x83, 0xec, 0x10, 0x0f, 0x01, 0x04, 0x24, 0xb8, 0x03, 0x00, 0x00, 0x00, 0x31, 0xff, 0xcd,
    0x80, 0x0f, 0x0b,
];

pub fn verify() -> Result<(), &'static str> {
    let (executable, writable_code) = memory::audit();
    if executable == 0 || writable_code != 0 {
        return Err("the kernel page tables allow writable code");
    }
    serial::write("Kiwi OS: kernel W^X active: ");
    serial::decimal(executable as u64);
    serial::line(" executable pages, none writable");

    // Page-fault error bits: 0 present, 1 write, 2 user, 4 instruction fetch.
    let write_protected = |error: u64| error & 0b111 == 0b011;
    let fetch_refused = |error: u64| error & 0b1_0101 == 0b1_0001;
    let frame = memory::allocate(1).ok_or("no memory for the protection self-test")?;
    unsafe {
        (frame as *mut u8).write(RETURN);
        let code = refused(Access::Write, verify as *const () as usize);
        let constant = refused(Access::Write, addr_of!(CONSTANT) as usize);
        let data = refused(Access::Execute, addr_of!(DATA) as usize);
        let heap = refused(Access::Execute, frame);
        let null = refused(Access::Read, 0);
        memory::release(frame, 1);
        if !code.is_some_and(write_protected) || !constant.is_some_and(write_protected) {
            return Err("kernel code or constants are writable");
        }
        if !data.is_some_and(fetch_refused) || !heap.is_some_and(fetch_refused) {
            return Err("kernel data is executable");
        }
        if !null.is_some_and(|error| error & 1 == 0) {
            return Err("the null page is mapped");
        }
    }

    // A user page holding one RET. Without SMEP the kernel can call it, and
    // without SMAP the kernel can read it, so each result must match CR4.
    let active = memory::protections();
    let space = AddressSpace::new(&[RETURN]).ok_or("no memory for the protection self-test")?;
    let (execute, read) = unsafe {
        memory::activate(space.root());
        let results = (
            refused(Access::Execute, USER_ENTRY as usize),
            refused(Access::Read, USER_ENTRY as usize),
        );
        memory::restore_kernel();
        results
    };
    drop(space);
    if execute.is_some_and(fetch_refused) != (active & SMEP != 0) {
        return Err("SMEP does not stop the kernel executing user memory");
    }
    if read.is_some_and(|error| error & 0b111 == 0b001) != (active & SMAP != 0) {
        return Err("SMAP does not stop the kernel reading user memory");
    }
    // UMIP turns a user-mode SGDT into a general protection fault.
    if (process::fault_vector(&READ_DESCRIPTOR_TABLE) == Some(13)) != (active & UMIP != 0) {
        return Err("UMIP does not hide descriptor tables from user mode");
    }

    // Fill each kernel stack and push once more. The CPU must stop the push.
    let mut stacks = 0;
    for guard in memory::guards() {
        let guarded = unsafe {
            refused(Access::Read, guard).is_some_and(|error| error & 1 == 0)
                && overflow_caught(guard + memory::PAGE)
        };
        if !guarded {
            return Err("a kernel stack can overflow into other memory");
        }
        stacks += 1;
    }
    if stacks != 3 {
        return Err("a kernel stack has no guard page");
    }
    serial::line("Kiwi OS: kernel stack guard pages verified");

    for (label, wanted) in [
        ("Kiwi OS: CPU protections active:", true),
        ("Kiwi OS: CPU protections missing:", false),
    ] {
        let names = [(SMEP, " SMEP"), (SMAP, " SMAP"), (UMIP, " UMIP")];
        if names.iter().any(|(bit, _)| (active & bit != 0) == wanted) {
            serial::write(label);
            for (_, name) in names
                .iter()
                .filter(|(bit, _)| (active & bit != 0) == wanted)
            {
                serial::write(name);
            }
            serial::line("");
        }
    }
    serial::line("Kiwi OS: kernel memory protections verified");
    Ok(())
}
