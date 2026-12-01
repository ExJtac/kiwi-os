#![no_std]
#![no_main]

mod desktop;
mod keyboard;
mod serial;
mod uefi;
mod video;

use core::arch::asm;
use core::ffi::c_void;
use core::panic::PanicInfo;

/// Firmware must pass the live image handle and system table for this boot.
#[no_mangle]
pub unsafe extern "efiapi" fn efi_main(image: *mut c_void, system_table: *const c_void) -> usize {
    serial::init();
    serial::line("Kiwi OS: loader started");
    let screen = unsafe { uefi::framebuffer(system_table) };
    // Firmware enters this image once and supplies a live handle and system table.
    let map = match unsafe { uefi::exit_boot_services(image, system_table) } {
        Ok(map) => map,
        Err(message) => {
            serial::write("Kiwi OS: boot failed: ");
            serial::line(message);
            halt();
        }
    };

    serial::line("Kiwi OS: firmware boot services exited");
    let Some(pages) = map.conventional_pages() else {
        serial::line("Kiwi OS: memory map reports an invalid page count");
        halt();
    };
    if pages == 0 {
        serial::line("Kiwi OS: memory map contains no conventional memory");
        halt();
    }
    serial::write("Kiwi OS: conventional 4 KiB pages: ");
    serial::decimal(pages);
    serial::line("");
    serial::line("Kiwi OS: kernel checkpoint reached");
    if let Some(screen) = screen {
        desktop::run(screen);
    }
    halt()
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    serial::line("Kiwi OS: kernel panic");
    halt()
}

fn halt() -> ! {
    // Kiwi has no interrupt handlers at this checkpoint.
    unsafe { asm!("cli", "2: hlt", "jmp 2b", options(nomem, nostack, noreturn)) }
}
