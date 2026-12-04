//! Native ARM64 UEFI kernel checkpoint for the QEMU virt board.
#![no_main]
#![no_std]

#[path = "../firmware.rs"]
mod firmware;

use core::{
    arch::asm,
    fmt::{self, Write},
    panic::PanicInfo,
    ptr,
};
use firmware::{handoff, Handle, SystemTable};

#[no_mangle]
extern "efiapi" fn efi_main(image: Handle, system: *const SystemTable) -> usize {
    let _ = writeln!(Pl011, "Kiwi OS ARM64: native UEFI entry");
    match unsafe { handoff::exit_boot_services(image, system.cast()) } {
        Ok(map) => {
            let pages = map.conventional_pages().unwrap_or(0);
            let _ = writeln!(
                Pl011,
                "Kiwi OS ARM64: kernel running after ExitBootServices"
            );
            let _ = writeln!(Pl011, "Kiwi OS ARM64: conventional 4 KiB pages = {pages}");
        }
        Err(status) => {
            let _ = writeln!(Pl011, "Kiwi OS ARM64: firmware handoff error {status}");
        }
    }
    idle()
}

struct Pl011;

impl Write for Pl011 {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            if byte == b'\n' {
                send(b'\r');
            }
            send(byte);
        }
        Ok(())
    }
}

fn send(byte: u8) {
    const DATA: *mut u32 = 0x0900_0000 as *mut u32;
    const FLAGS: *const u32 = 0x0900_0018 as *const u32;
    unsafe {
        while ptr::read_volatile(FLAGS) & (1 << 5) != 0 {
            core::hint::spin_loop();
        }
        ptr::write_volatile(DATA, u32::from(byte));
    }
}

fn idle() -> ! {
    unsafe { asm!("msr daifset, #0xf", options(nomem, nostack)) };
    loop {
        unsafe { asm!("wfe", options(nomem, nostack)) };
    }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    idle()
}
