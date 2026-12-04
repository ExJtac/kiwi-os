#![no_main]
#![no_std]

#[path = "../disk.rs"]
mod disk;
#[path = "../firmware.rs"]
mod firmware;
mod layout;
mod platform;

use core::{fmt::Write, panic::PanicInfo, ptr};
use firmware::{Handle, SystemTable};
use layout::{Layout, Payload, JOURNAL_LBA};
use platform::{Buffer, Console, Target, Targets, CHUNK};

const SECTOR: usize = 512;
const PAYLOAD: &[u8] = include_bytes!(env!("KIWI_INSTALL_PAYLOAD"));
static mut WORK: Buffer = Buffer([0; CHUNK]);

#[no_mangle]
extern "efiapi" fn efi_main(image: Handle, system: *const SystemTable) -> usize {
    // This EFI image is single-threaded and owns WORK until it exits.
    let buffer = unsafe { &mut (*ptr::addr_of_mut!(WORK)).0 };
    let Some(system) = (unsafe { system.as_ref() }) else {
        return 1;
    };
    let Some(boot) = (unsafe { system.boot_services.as_ref() }) else {
        return 1;
    };
    let Some(mut console) = Console::new(system, boot) else {
        return 1;
    };
    unsafe { (boot.set_watchdog_timer)(0, 0, 0, ptr::null()) };
    let _ = writeln!(console, "\nKiwi OS Installer\n");
    match install(image, system, &mut console, buffer) {
        Ok(true) => {
            let _ = writeln!(console, "Install complete. Shut down, remove the installer media, and boot the target drive.");
        }
        Ok(false) => {
            let _ = writeln!(console, "Install cancelled. No changes were made.");
        }
        Err(reason) => {
            let _ = writeln!(console, "{reason}");
        }
    }
    let _ = writeln!(console, "Press Enter to return to firmware.");
    let _ = console.read_line(&mut [0; 1]);
    0
}

fn install(
    image: Handle,
    system: &SystemTable,
    console: &mut Console<'_>,
    buffer: &mut [u8],
) -> Result<bool, &'static str> {
    let boot = unsafe { &*system.boot_services };
    let payload = Payload::parse(PAYLOAD).ok_or("The Kiwi install image is invalid.")?;
    let devices = Targets::open(boot, image)
        .ok_or("The installer could not identify its boot media or find any drives.")?;
    let can_install = |target: Target<'_>| target.supported() && payload.fits(target.last);
    let mut available = false;
    for (index, drive) in devices.list().enumerate() {
        let _ = write!(
            console,
            "{}. {} MiB, {}-byte sectors, ",
            index + 1,
            drive
                .last
                .saturating_add(1)
                .saturating_mul(u64::from(drive.sector))
                / 1_048_576,
            drive.sector
        );
        console.identity(drive);
        if !can_install(drive) {
            let _ = write!(
                console,
                " [whole fixed writable drive of sufficient size required]"
            );
        }
        let _ = writeln!(console);
        available |= can_install(drive);
    }
    if !available {
        return Err("No supported target drives were found.");
    }
    let _ = writeln!(console, "Choose target number (Esc cancels):");
    let mut input = [0; 32];
    let Some(choice) = console.read_line(&mut input) else {
        return Ok(false);
    };
    let index = choice
        .parse::<usize>()
        .ok()
        .and_then(|number| number.checked_sub(1))
        .ok_or("Choose a listed drive number. No changes were made.")?;
    let target = devices
        .list()
        .nth(index)
        .filter(|target| can_install(*target))
        .ok_or("That drive is unavailable. No changes were made.")?;
    let _ = writeln!(console, "Checking the selected drive for existing data...");
    target.read(JOURNAL_LBA, &mut buffer[..SECTOR])?;
    let resume = Layout::resume(&payload, target.last, &buffer[..SECTOR]);
    let is_resume = resume.is_some();
    let layout =
        resume.unwrap_or_else(|| Layout::new(&payload, target.last, target.seed(system, boot)));
    scan(target, &payload, &layout, is_resume, buffer)?;
    let _ = write!(console, "Selected drive {}: ", index + 1);
    console.identity(target);
    let _ = writeln!(console);
    if is_resume {
        let _ = writeln!(
            console,
            "Found an interrupted installation for this Kiwi image. Resume its recorded layout."
        );
    } else {
        let _ = writeln!(
            console,
            "This drive is empty. Kiwi will create a GPT and these two partitions:"
        );
    }
    let _ = writeln!(
        console,
        "  Kiwi boot (EFI/FAT32), sectors {} to {}",
        payload.esp_start, payload.esp_end
    );
    let _ = writeln!(
        console,
        "  Kiwi files, sectors {} to {}",
        payload.data_start, payload.data_end
    );
    let _ = writeln!(console, "Kiwi will copy the OS, verify its writes, and leave the remaining usable space unallocated.");
    let _ = writeln!(
        console,
        "Type INSTALL {} to apply (Esc cancels):",
        index + 1
    );
    let Some(confirmation) = console.read_line(&mut input) else {
        return Ok(false);
    };
    if !confirmation.strip_prefix("INSTALL ").is_some_and(|number| {
        !number.starts_with('0')
            && number.bytes().all(|byte| byte.is_ascii_digit())
            && number.parse::<usize>().ok() == Some(index + 1)
    }) {
        return Ok(false);
    }
    // Recheck the chosen disk after waiting for confirmation, before writing its first byte.
    scan(target, &payload, &layout, is_resume, buffer)?;
    apply(target, &payload, &layout, is_resume, console, buffer)
        .map_err(|_| "Installation stopped during a write or verification. Boot the same installer to check whether the drive can be resumed.")?;
    Ok(true)
}

fn scan(
    target: Target<'_>,
    payload: &Payload,
    layout: &Layout,
    resume: bool,
    buffer: &mut [u8],
) -> Result<(), &'static str> {
    let metadata = layout.populated_metadata(true);
    let mut lba = 0;
    while lba <= target.last {
        let count = (target.last + 1 - lba).min((buffer.len() / SECTOR) as u64);
        let bytes = &mut buffer[..count as usize * SECTOR];
        target.read(lba, bytes)?;
        for (index, sector) in bytes.chunks_exact(SECTOR).enumerate() {
            if sector.iter().all(|byte| *byte == 0) {
                continue;
            }
            let here = lba + index as u64;
            if resume {
                let expected = metadata
                    .iter()
                    .find(|(at, _)| *at == here)
                    .map(|(_, bytes)| *bytes)
                    .or_else(|| payload.find(here));
                if expected == Some(sector) {
                    continue;
                }
            }
            if sector.starts_with(b"EFI PART") || here == 0 && sector[510..512] == [0x55, 0xaa] {
                return Err("This drive has an existing partition table. No changes were made.");
            }
            return Err("This drive contains existing or unrecognized data. No changes were made.");
        }
        lba += count;
    }
    Ok(())
}

fn apply(
    target: Target<'_>,
    payload: &Payload,
    layout: &Layout,
    resume: bool,
    console: &mut Console<'_>,
    buffer: &mut [u8],
) -> Result<(), &'static str> {
    if !resume {
        write_sector(target, JOURNAL_LBA, &layout.journal, buffer)?;
        target.flush()?;
        verify(target, [(JOURNAL_LBA, layout.journal.as_slice())], buffer)?;
    }
    let _ = writeln!(console, "Writing and verifying the Kiwi OS files...");
    for (lba, data) in payload.sectors() {
        write_sector(target, lba, data, buffer)?;
    }
    target.flush()?;
    verify(target, payload.sectors(), buffer)?;

    #[cfg(feature = "installer-interrupt")]
    if !resume {
        let _ = writeln!(
            console,
            "Test interruption point: file writes verified, partition table pending."
        );
        while console.read_line(&mut [0; 1]).is_some() {}
        loop {
            core::hint::spin_loop();
        }
    }

    for (lba, data) in [
        (layout.backup_entries(), &layout.entries),
        (target.last, &layout.backup),
        (2, &layout.entries),
        (1, &layout.primary),
        (0, &layout.mbr),
    ] {
        write_sector(target, lba, data, buffer)?;
    }
    target.flush()?;
    verify(target, layout.populated_metadata(true), buffer)?;
    write_sector(target, JOURNAL_LBA, &[0; SECTOR], buffer)?;
    target.flush()?;
    verify(target, [(JOURNAL_LBA, [0u8; SECTOR].as_slice())], buffer)
}

fn write_sector(
    target: Target<'_>,
    lba: u64,
    data: &[u8],
    buffer: &mut [u8],
) -> Result<(), &'static str> {
    let aligned = &mut buffer[..SECTOR];
    aligned.copy_from_slice(data);
    target.write(lba, aligned)
}

fn verify<'a>(
    target: Target<'_>,
    sectors: impl IntoIterator<Item = (u64, &'a [u8])>,
    buffer: &mut [u8],
) -> Result<(), &'static str> {
    let aligned = &mut buffer[..SECTOR];
    for (lba, expected) in sectors {
        target.read(lba, aligned)?;
        if aligned != expected {
            return Err("write verification failed");
        }
    }
    Ok(())
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
