#![no_main]
#![no_std]

mod boot_option;
#[path = "../disk.rs"]
mod disk;
#[path = "../firmware.rs"]
mod firmware;
mod layout;
mod platform;
mod shared;

use core::{fmt::Write, panic::PanicInfo, ptr};
use disk::SECTOR;
use firmware::{console::Console, Handle, SystemTable};
use layout::{Layout, Payload, JOURNAL_LBA};
use platform::{Buffer, Target, Targets, CHUNK};

enum Outcome {
    Installed,
    Alongside,
    Cancelled,
    Inspected,
    BootEntry,
}

enum Mode {
    Blank,
    Alongside,
    Inspect,
    BootEntry,
}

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
        Ok(Outcome::Installed) => {
            let _ = writeln!(console, "Install complete. Shut down, remove the installer media, and boot the target drive.");
        }
        Ok(Outcome::Cancelled) => {
            let _ = writeln!(console, "Install cancelled. No changes were made.");
        }
        Ok(Outcome::Alongside) => {
            let _ = writeln!(console, "Install complete. Remove the installation media and choose Kiwi OS from the UEFI boot menu.");
        }
        Ok(Outcome::BootEntry) => {
            let _ = writeln!(console, "Kiwi OS is registered in the UEFI boot menu.");
        }
        Ok(Outcome::Inspected) => {
            let _ = writeln!(console, "Preflight complete. No changes were made.");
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
) -> Result<Outcome, &'static str> {
    let boot = unsafe { &*system.boot_services };
    let payload = Payload::parse(PAYLOAD).ok_or("The Kiwi install image is invalid.")?;
    let devices = Targets::open(boot, image)
        .ok_or("The installer could not identify its boot media or find any drives.")?;
    let can_install = |target: Target<'_>| target.supported() && payload.fits(target.last);
    let _ = writeln!(
        console,
        "UEFI {} | {} | Boot media: {}",
        if cfg!(target_arch = "aarch64") {
            "ARM64"
        } else {
            "x86-64"
        },
        boot_option::secure_boot(system),
        devices.source_bus()
    );
    let _ = writeln!(
        console,
        "Firmware protocols detected: {}",
        platform::Capabilities::read(boot)
    );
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
        platform::identity(console, boot, drive);
        let _ = write!(console, " ({})", drive.bus());
        if !can_install(drive) {
            let _ = write!(
                console,
                " [whole fixed writable drive of sufficient size required]"
            );
        }
        let _ = writeln!(console);
    }
    let _ = writeln!(console, "Choose target number (Esc cancels):");
    let _ = writeln!(
        console,
        "  Number = blank drive   P number = read-only disk preflight"
    );
    if cfg!(target_arch = "x86_64") {
        let _ = writeln!(
            console,
            "  A number = install alongside   R number = repair Kiwi boot entry"
        );
    }
    let mut input = [0; 32];
    let Some(choice) = console.read_line(&mut input) else {
        return Ok(Outcome::Cancelled);
    };
    let (mode, number) = match choice.split_once(' ') {
        Some(("A", number)) => (Mode::Alongside, number),
        Some(("P", number)) => (Mode::Inspect, number),
        Some(("R", number)) => (Mode::BootEntry, number),
        _ => (Mode::Blank, choice),
    };
    let index = number
        .parse::<usize>()
        .ok()
        .and_then(|number| number.checked_sub(1))
        .ok_or("Choose a listed drive number. No changes were made.")?;
    let target = devices
        .list()
        .nth(index)
        .ok_or("That drive is unavailable. No changes were made.")?;
    if matches!(mode, Mode::Inspect) {
        if !target.readable() {
            let _ = writeln!(
                console,
                "This disk does not expose supported 512-byte whole-drive reads."
            );
        } else {
            match shared::Table::inspect(target, buffer) {
                Ok(table) => table.describe(&mut *console),
                Err(reason) => {
                    let _ = writeln!(console, "{reason}");
                }
            }
        }
        return Ok(Outcome::Inspected);
    }
    if !can_install(target) {
        return Err("That drive cannot be used for installation. No changes were made.");
    }
    if !matches!(mode, Mode::Blank) {
        if !cfg!(target_arch = "x86_64") {
            return Err("Shared installation and boot-entry repair require the x86-64 preview.");
        }
        return shared_install(
            mode,
            (system, boot),
            console,
            &payload,
            (target, index + 1),
            buffer,
        );
    }
    let _ = writeln!(console, "Checking the selected drive for existing data...");
    target.read(JOURNAL_LBA, &mut buffer[..SECTOR])?;
    let resume = Layout::resume(&payload, target.last, &buffer[..SECTOR]);
    let is_resume = resume.is_some();
    let layout =
        resume.unwrap_or_else(|| Layout::new(&payload, target.last, target.seed(system, boot)));
    scan(target, &payload, &layout, is_resume, buffer)?;
    let _ = write!(console, "Selected drive {}: ", index + 1);
    platform::identity(console, boot, target);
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
    if !confirm(console, "INSTALL", index + 1) {
        return Ok(Outcome::Cancelled);
    }
    // Recheck the chosen disk after waiting for confirmation, before writing its first byte.
    scan(target, &payload, &layout, is_resume, buffer)?;
    apply(target, &payload, &layout, is_resume, console, buffer)
        .map_err(|_| "Installation stopped during a write or verification. Boot the same installer to check whether the drive can be resumed.")?;
    Ok(Outcome::Installed)
}

fn confirm(console: &mut Console<'_>, word: &str, index: usize) -> bool {
    let _ = writeln!(console, "Type {word} {index} to apply (Esc cancels):");
    let mut input = [0; 32];
    console
        .read_line(&mut input)
        .and_then(|text| text.split_once(' '))
        .is_some_and(|(verb, number)| {
            verb == word
                && !number.starts_with('0')
                && number.bytes().all(|byte| byte.is_ascii_digit())
                && number.parse::<usize>().ok() == Some(index)
        })
}

fn shared_install(
    mode: Mode,
    (system, boot): (&SystemTable, &firmware::BootServices),
    console: &mut Console<'_>,
    payload: &Payload,
    (target, number): (Target<'_>, usize),
    buffer: &mut [u8],
) -> Result<Outcome, &'static str> {
    let mut table = shared::Table::inspect(target, buffer)?;
    if matches!(mode, Mode::BootEntry) {
        let (partition, offset) = table.kiwi_boot(payload)?;
        let verify_loader = |buffer: &mut [u8]| {
            verify(
                target,
                payload
                    .sectors()
                    .filter(|(lba, _)| *lba <= payload.esp_end)
                    .map(|(lba, bytes)| (lba + offset, bytes)),
                buffer,
            )
            .map_err(|_| "This installer could not verify the existing Kiwi loader.")
        };
        verify_loader(buffer)?;
        let _ = writeln!(
            console,
            "Restore Kiwi OS in the UEFI boot menu using partition {}.",
            partition.number
        );
        if !confirm(console, "REPAIR", number) {
            return Ok(Outcome::Cancelled);
        }
        table.unchanged(target, buffer)?;
        verify_loader(buffer)?;
        boot_option::register(system, partition)?;
        return Ok(Outcome::BootEntry);
    }
    let placement = table.placement(payload)?;
    scan_empty_range(target, placement.first, placement.last, buffer)?;
    let _ = writeln!(
        console,
        "Install alongside on drive {number}. Existing partitions:"
    );
    platform::identity(console, boot, target);
    let _ = writeln!(console);
    table.describe(&mut *console);
    let _ = writeln!(
        console,
        "  Create Kiwi boot (EFI/FAT32), sectors {} to {}",
        placement.first,
        placement.offset + payload.esp_end
    );
    let _ = writeln!(
        console,
        "  Create Kiwi files, sectors {} to {}",
        placement.offset + payload.data_start,
        placement.last
    );
    let _ = writeln!(console, "Kiwi uses verified empty sectors, updates both GPT copies, and appends its own UEFI boot entry.");
    let _ = writeln!(
        console,
        "Keep a separate backup and any recovery keys. Use this preview on disposable disks."
    );
    if !confirm(console, "ALONGSIDE", number) {
        return Ok(Outcome::Cancelled);
    }
    table.unchanged(target, buffer)?;
    scan_empty_range(target, placement.first, placement.last, buffer)?;
    let partition = table.add(payload, placement, target.seed(system, boot))?;
    write_payload(target, payload, placement.offset, buffer)
        .map_err(|_| "Kiwi file writes stopped before publishing the new partitions. Existing GPT copies were kept.")?;
    let interrupted = |_| {
        "Updating the GPT stopped. Use your backup or a GPT recovery tool before attempting another install."
    };
    table
        .publish(target, placement, shared::GptCopy::Backup, buffer)
        .map_err(interrupted)?;
    #[cfg(feature = "installer-interrupt")]
    pause_fixture(
        console,
        "Test interruption point: shared backup GPT verified, primary GPT unchanged.",
    );
    table
        .publish(target, placement, shared::GptCopy::Primary, buffer)
        .map_err(interrupted)?;
    if let Err(reason) = boot_option::register(system, partition) {
        let _ = writeln!(console, "{reason}");
        return Err("Kiwi partitions were installed. Use boot-entry repair or choose the Kiwi loader in firmware.");
    }
    Ok(Outcome::Alongside)
}

fn scan_empty_range(
    target: Target<'_>,
    mut first: u64,
    last: u64,
    buffer: &mut [u8],
) -> Result<(), &'static str> {
    while first <= last {
        let count = (last + 1 - first).min((buffer.len() / SECTOR) as u64);
        let bytes = &mut buffer[..count as usize * SECTOR];
        target.read(first, bytes)?;
        if bytes.iter().any(|byte| *byte != 0) {
            return Err("The unallocated range contains existing data. No changes were made.");
        }
        first += count;
    }
    Ok(())
}

fn write_payload(
    target: Target<'_>,
    payload: &Payload,
    offset: u64,
    buffer: &mut [u8],
) -> Result<(), &'static str> {
    for (lba, bytes) in payload.sectors() {
        write_sector(target, lba + offset, bytes, buffer)?;
    }
    target.flush()?;
    verify(
        target,
        payload.sectors().map(|(lba, bytes)| (lba + offset, bytes)),
        buffer,
    )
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
    write_payload(target, payload, 0, buffer)?;

    #[cfg(feature = "installer-interrupt")]
    if !resume {
        pause_fixture(
            console,
            "Test interruption point: file writes verified, partition table pending.",
        );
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

#[cfg(feature = "installer-interrupt")]
fn pause_fixture(console: &mut Console<'_>, marker: &str) {
    let _ = writeln!(console, "{marker}");
    while console.read_line(&mut [0; 1]).is_some() {}
    loop {
        core::hint::spin_loop();
    }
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
