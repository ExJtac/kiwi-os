//! Independently bootable verifier for two offline Kiwi system images.
#![no_main]
#![no_std]

#[path = "../firmware.rs"]
mod firmware;

use core::{fmt::Write, panic::PanicInfo, ptr};
use ed25519_dalek::{Signature, VerifyingKey};
use firmware::{console::Console, BootServices, Handle, SystemTable};
use sha2::{Digest, Sha256};

const TRUST: &[u8; 32] = include_bytes!(env!("KIWI_RELEASE_KEY_FILE"));
const MAGIC: &[u8; 8] = b"KIWISYS1";
const HEADER: usize = 52;
const SIGNATURE: usize = 64;
const CURRENT: Image = Image {
    label: "Known-good",
    bytes: include_bytes!(env!("KIWI_CURRENT_IMAGE")),
    manifest: include_bytes!(env!("KIWI_CURRENT_MANIFEST")),
};
const CANDIDATE: Image = Image {
    label: "Candidate",
    bytes: include_bytes!(env!("KIWI_CANDIDATE_IMAGE")),
    manifest: include_bytes!(env!("KIWI_CANDIDATE_MANIFEST")),
};

struct Image {
    label: &'static str,
    bytes: &'static [u8],
    manifest: &'static [u8],
}

impl Image {
    fn verify(&self, key: &VerifyingKey) -> Option<u32> {
        if self.manifest.len() != HEADER + SIGNATURE || &self.manifest[..8] != MAGIC {
            return None;
        }
        let generation = u32::from_le_bytes(self.manifest[8..12].try_into().ok()?);
        let length = u64::from_le_bytes(self.manifest[12..20].try_into().ok()?);
        if generation == 0 || length != self.bytes.len() as u64 {
            return None;
        }
        let signature = Signature::from_bytes(self.manifest[HEADER..].try_into().ok()?);
        key.verify_strict(&self.manifest[..HEADER], &signature)
            .ok()?;
        let actual: [u8; 32] = Sha256::digest(self.bytes).into();
        (actual == self.manifest[20..HEADER]).then_some(generation)
    }

    fn boot(&self, boot: &BootServices, parent: Handle) -> usize {
        let mut child = ptr::null_mut();
        let status = unsafe {
            (boot.load_image)(
                0,
                parent,
                ptr::null(),
                self.bytes.as_ptr().cast(),
                self.bytes.len(),
                &mut child,
            )
        };
        if status != 0 || child.is_null() {
            let error = status;
            if !child.is_null() {
                unsafe {
                    (boot.unload_image)(child);
                }
            }
            return error;
        }
        let mut length = 0;
        let mut details = ptr::null_mut();
        let status = unsafe { (boot.start_image)(child, &mut length, &mut details) };
        if !details.is_null() {
            unsafe {
                (boot.free_pool)(details.cast());
            }
        }
        // A returned Kiwi image did not complete its kernel handoff.
        unsafe {
            (boot.unload_image)(child);
        }
        status
    }
}

#[no_mangle]
extern "efiapi" fn efi_main(image: Handle, system: *const SystemTable) -> usize {
    let Some(system) = (unsafe { system.as_ref() }) else {
        return 1;
    };
    let Some(boot) = (unsafe { system.boot_services.as_ref() }) else {
        return 1;
    };
    let Some(mut console) = Console::new(system, boot) else {
        return 1;
    };
    let _ = writeln!(console, "\nKiwi recovery | Offline system verification\n");
    let Ok(key) = VerifyingKey::from_bytes(TRUST) else {
        return 1;
    };
    let current = CURRENT.verify(&key);
    let candidate = CANDIDATE
        .verify(&key)
        .filter(|candidate| current.is_some_and(|active| *candidate > active));
    for (entry, generation) in [(&CURRENT, current), (&CANDIDATE, candidate)] {
        if let Some(generation) = generation {
            let _ = writeln!(
                console,
                "{} system verified, release {generation}.",
                entry.label
            );
        } else {
            let _ = writeln!(console, "{} system failed verification.", entry.label);
        }
    }
    let Some(current) = current else {
        let _ = writeln!(
            console,
            "No verified known-good system is available. No image was launched."
        );
        return 1;
    };
    let _ = writeln!(
        console,
        "Press Enter for the known-good system or type 2 and Enter to try the candidate."
    );
    let use_candidate = console.read_line(&mut [0u8; 8]) == Some("2");
    if use_candidate {
        if let Some(generation) = candidate {
            let _ = writeln!(console, "Booting candidate release {generation}.");
            let status = CANDIDATE.boot(boot, image);
            let _ = writeln!(
                console,
                "Candidate returned status {status:#x}. Booting the known-good system."
            );
        } else {
            let _ = writeln!(
                console,
                "Candidate launch blocked. Booting the known-good system."
            );
        }
    }
    let _ = writeln!(console, "Booting known-good release {current}.");
    let status = CURRENT.boot(boot, image);
    let _ = writeln!(
        console,
        "Known-good system returned to firmware with status {status:#x}."
    );
    1
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
