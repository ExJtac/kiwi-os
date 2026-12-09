#![no_std]
#![no_main]

mod desktop;
mod disk;
mod firmware;
mod headless;
mod input;
mod keyboard;
#[cfg(feature = "linux-pilot")]
mod linux;
#[cfg(feature = "section1-probe")]
mod net;
mod nvme;
mod package;
mod privacy;
#[cfg(feature = "section1-probe")]
mod probe;
mod process;
mod serial;
mod storage;
mod uefi;
mod usb;
mod video;
mod virtio;
mod x86;

use core::arch::asm;
use core::ffi::c_void;
use core::panic::PanicInfo;

/// UEFI entry point.
///
/// # Safety
///
/// Firmware must pass the live image handle and system table for this boot.
#[no_mangle]
pub unsafe extern "efiapi" fn efi_main(image: *mut c_void, system_table: *const c_void) -> usize {
    serial::init();
    serial::line("Kiwi OS: loader started");
    // Move the kernel before any static holds an address in this image.
    match unsafe { x86::kaslr::randomize(system_table) } {
        Ok(copy) => unsafe { copy.enter(start, image, system_table) },
        Err(message) => {
            serial::write("Kiwi OS: kernel address not randomized: ");
            serial::line(message);
            unsafe { start(image, system_table, 0, 0) }
        }
    }
}

/// Pages in the kernel's own stack: four times the stack UEFI provides.
const STACK_PAGES: usize = 128;

/// Take the machine from firmware. This runs in the randomized copy of the
/// kernel when `previous` is the base of the copy that firmware loaded.
unsafe extern "efiapi" fn start(
    image: *mut c_void,
    system_table: *const c_void,
    previous: usize,
    source: usize,
) -> ! {
    let base = match x86::image::Image::locate() {
        Ok(image) => image.base,
        Err(message) => fail(message),
    };
    if previous != 0 {
        let Some(source) = x86::kaslr::Source::from_code(source).filter(|_| base != previous)
        else {
            fail("the kernel did not move to its random address");
        };
        serial::write("Kiwi OS: kernel address randomized (");
        serial::write(source.describe());
        serial::line(")");
    }
    // Only lab builds disclose the address.
    #[cfg(feature = "section1-probe")]
    {
        serial::write("Kiwi OS: kernel base ");
        serial::decimal(base as u64);
        serial::line("");
    }
    let mut screen = unsafe { uefi::framebuffer(system_table) };
    // Firmware enters this image once and supplies a live handle and system table.
    let map = match unsafe { firmware::handoff::exit_boot_services(image, system_table) } {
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
    x86::interrupts::disable();
    if let Err(message) = x86::memory::initialize(&map) {
        fail(message);
    }
    serial::line("Kiwi OS: kernel page tables active");
    if previous != 0 {
        if let Err(message) = unsafe { x86::memory::retire(previous) } {
            fail(message);
        }
    }
    // Leave the firmware's stack for one that has an unmapped page below it.
    let stack = match x86::memory::guarded_stack(STACK_PAGES) {
        Ok(stack) => stack,
        Err(message) => fail(message),
    };
    let screen = &raw mut screen as usize;
    unsafe { x86::interrupts::kiwi_enter(stack, kernel, screen) }
}

/// The kernel after the stack switch. `screen` points at the framebuffer
/// choice, which stays on the firmware's stack and is read once.
extern "sysv64" fn kernel(screen: usize) -> ! {
    let screen = unsafe { (screen as *mut Option<video::FrameBuffer>).read() };
    if let Err(message) = x86::interrupts::initialize() {
        fail(message);
    }
    if let Err(message) = process::verify() {
        fail(message);
    }
    serial::line("Kiwi OS: isolated processes passed timer preemption, IPC and fault recovery");
    if let Err(message) = x86::protection::verify() {
        fail(message);
    }
    x86::interrupts::enable();
    let mut devices = virtio::Devices::discover();
    let mut native_disks = nvme::discover();
    let mut data = None;
    let mut ambiguous_volume = false;
    let disks = devices
        .blocks
        .iter_mut()
        .flatten()
        .map(|disk| disk as &mut dyn storage::Device)
        .chain(
            native_disks
                .iter_mut()
                .flatten()
                .map(|disk| disk as &mut dyn storage::Device),
        );
    for disk in disks {
        match storage::Store::mount(disk) {
            Ok(Some(mut store)) => {
                if let Err(message) = store.list() {
                    serial::write("Kiwi OS: data volume skipped: ");
                    serial::line(message);
                    continue;
                }
                serial::line("Kiwi OS: Kiwi data volume mounted");
                if data.replace(store).is_some() {
                    ambiguous_volume = true;
                }
            }
            Ok(None) => {}
            Err(message) => {
                serial::write("Kiwi OS: disk skipped: ");
                serial::line(message);
            }
        }
    }
    if ambiguous_volume {
        serial::line("Kiwi OS: more than one Kiwi data volume; storage is unavailable");
        data = None;
    }
    #[cfg(feature = "section1-probe")]
    if let Some(store) = data.as_mut() {
        if store.writable() {
            if let Err(message) = probe::storage(store) {
                fail(message);
            }
        }
    }
    if devices.network.is_some() {
        serial::line("Kiwi OS: VirtIO Ethernet ready");
        #[cfg(feature = "section1-probe")]
        if let Some(Err(message)) = devices.network.as_mut().map(probe::network) {
            fail(message);
        }
    }
    serial::line("Kiwi OS: kernel checkpoint reached");
    if let Some(screen) = screen {
        let (width, height) = screen.size();
        serial::write("Kiwi OS: framebuffer ");
        serial::decimal(width as u64);
        serial::write("x");
        serial::decimal(height as u64);
        serial::line("");
        desktop::run(screen, data);
    }
    serial::line("Kiwi OS: no framebuffer; serial diagnostics active");
    headless::run(data);
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    serial::line("Kiwi OS: kernel panic");
    halt()
}

fn fail(message: &str) -> ! {
    serial::write("Kiwi OS: ");
    serial::line(message);
    halt()
}

fn halt() -> ! {
    unsafe { asm!("cli", "2: hlt", "jmp 2b", options(nomem, nostack, noreturn)) }
}
