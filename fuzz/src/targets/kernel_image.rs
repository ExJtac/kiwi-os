//! The kernel's reader for its own loaded PE image: the section list that
//! sets page permissions and the relocation table that address
//! randomization applies to the moved copy.
//!
//! The input is the loaded image. An address slot marked `KIWI` in its high
//! half gets the image base added first, as firmware does when it loads the
//! kernel. Under Secure Boot the firmware checks this image before it runs.
use super::Class;
use crate::engine::Target;
use crate::image_host::{image::Image, load, CAPACITY};

const MARK: u64 = 0x4b49_5749 << 32;
const GUARD: usize = 64;

pub const TARGET: Target = Target {
    name: "kernel-image",
    covers: "Kernel PE sections and relocation table. Input: the kernel file.",
    seeds,
    run,
    limit: 0x600,
};

fn put(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn seeds() -> Vec<Vec<u8>> {
    let build = |slots: &[u16]| {
        let mut image = vec![0; 0x520];
        let (pe, header) = (0x40, 0x58);
        image[..2].copy_from_slice(b"MZ");
        put(&mut image, 0x3c, pe as u32);
        put(&mut image, pe, 0x4550);
        image[pe + 6] = 2; // Sections.
        image[pe + 20] = 240; // Optional header bytes.
        image[header..header + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        put(&mut image, header + 32, 0x1000); // Section alignment.
        put(&mut image, header + 56, 0x3000); // Image size.
        put(&mut image, header + 60, 0x400); // Header size.
        put(&mut image, header + 108, 16); // Directory count.
        put(&mut image, header + 112 + 5 * 8, 0x400);
        put(
            &mut image,
            header + 112 + 5 * 8 + 4,
            8 + 2 * slots.len() as u32,
        );
        for (index, flags) in [0x6000_0020u32, 0xc000_0040].into_iter().enumerate() {
            let section = header + 240 + index * 40;
            put(&mut image, section + 8, 0x1000);
            put(&mut image, section + 12, 0x1000 + 0x1000 * index as u32);
            put(&mut image, section + 36, flags);
        }
        put(&mut image, 0x400, 0); // Relocation block for page zero.
        put(&mut image, 0x404, 8 + 2 * slots.len() as u32);
        for (index, slot) in slots.iter().enumerate() {
            image[0x408 + 2 * index..][..2].copy_from_slice(&slot.to_le_bytes());
            if slot >> 12 == 10 {
                let at = usize::from(slot & 0xfff);
                image[at..at + 8].copy_from_slice(&(MARK | (0x1000 + at as u64)).to_le_bytes());
            }
        }
        image
    };
    vec![
        build(&[0xa500, 0xa508, 0xa518, 0]),
        build(&[0xa510, 0]),
        build(&[]),
    ]
}

fn run(input: &[u8]) -> u64 {
    let mut class = Class::new();
    let loaded = load(input);
    let base = loaded.as_ptr() as usize;
    for slot in loaded.chunks_exact_mut(8) {
        let value = u64::from_le_bytes((&*slot).try_into().unwrap());
        if value & !0xffff_ffff == MARK {
            slot.copy_from_slice(&(base as u64 + (value & 0xffff_ffff)).to_le_bytes());
        }
    }
    let image = match Image::locate() {
        Ok(image) => image,
        Err(reason) => return class.text(reason).finish(),
    };
    assert_eq!(
        image.base, base,
        "the image is not where the linker symbol is"
    );
    // Firmware maps the whole image. The buffer here holds sixteen pages.
    if image.size > CAPACITY {
        return class.text("larger than the test buffer").finish();
    }
    // One class for each set of section kinds, not for each section order.
    let (mut kinds, mut fault) = (0u64, None);
    for section in image.sections() {
        match section {
            Ok(section) => {
                assert!(
                    base <= section.start
                        && section.start <= section.end
                        && section.end <= base + image.size,
                    "a section lies outside the image"
                );
                kinds |= 1 << (u64::from(section.writable) | u64::from(section.executable) << 1);
            }
            Err(reason) => fault = fault.or(Some(reason)),
        }
    }
    class.number(kinds).text(fault.unwrap_or("sections read"));
    let mut copy = vec![0xa5u8; GUARD + image.size + GUARD];
    copy[GUARD..GUARD + image.size].copy_from_slice(&loaded[..image.size]);
    let moved = copy.as_mut_ptr() as usize + GUARD;
    let result = unsafe { image.rebase(moved) };
    assert!(
        copy[..GUARD]
            .iter()
            .chain(&copy[GUARD + image.size..])
            .all(|&byte| byte == 0xa5),
        "a relocation wrote outside the copied image"
    );
    match result {
        Ok(()) => {
            let changed = (0..image.size)
                .filter(|&at| copy[GUARD + at] != loaded[at])
                .count();
            class
                .text("moved")
                .number(changed.div_ceil(8).min(4) as u64)
        }
        Err(reason) => class.text(reason),
    };
    class.finish()
}
