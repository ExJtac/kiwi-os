//! Register only the Kiwi loader and append it to the existing boot order.
use super::layout::{put32, put64};
use crate::firmware::{Guid, RuntimeServices, SystemTable};
use core::ptr;

const GLOBAL: Guid = Guid(
    0x8be4df61,
    0x93ca,
    0x11d2,
    [0xaa, 0x0d, 0x00, 0xe0, 0x98, 0x03, 0x2b, 0x8c],
);
const NOT_FOUND: usize = 1 << (usize::BITS - 1) | 14;
const BUFFER_TOO_SMALL: usize = 1 << (usize::BITS - 1) | 5;
const ATTRIBUTES: u32 = 7; // non-volatile, boot-service and runtime access
const BOOT_ORDER: [u16; 10] = [66, 111, 111, 116, 79, 114, 100, 101, 114, 0];
const SECURE_BOOT: [u16; 11] = [83, 101, 99, 117, 114, 101, 66, 111, 111, 116, 0];
const DIGITS: &[u8; 16] = b"0123456789ABCDEF";

#[derive(Clone, Copy)]
pub struct Partition {
    pub number: u32,
    pub start: u64,
    pub end: u64,
    pub id: [u8; 16],
}

pub fn secure_boot(system: &SystemTable) -> &'static str {
    let Some(runtime) = (unsafe { system.runtime_services.as_ref() }) else {
        return "Secure Boot state unavailable";
    };
    let mut value = [0];
    match read(runtime, &SECURE_BOOT, &mut value) {
        Ok(Some(1)) if value[0] == 1 => "Secure Boot firmware variable is enabled",
        Ok(Some(1)) if value[0] == 0 => "Secure Boot firmware variable is disabled",
        _ => "Secure Boot state unavailable",
    }
}

pub fn register(system: &SystemTable, partition: Partition) -> Result<(), &'static str> {
    let runtime =
        unsafe { system.runtime_services.as_ref() }.ok_or("UEFI variables unavailable")?;
    let mut order = [0u8; 1024];
    let length = read(runtime, &BOOT_ORDER, &mut order)?.unwrap_or(0);
    if length % 2 != 0 || length + 2 > order.len() {
        return Err("UEFI boot order is invalid or has no room");
    }
    let contains = |number: u16| {
        order[..length]
            .chunks_exact(2)
            .any(|id| id == number.to_le_bytes())
    };
    let mut option = [0u8; 128];
    let expected = encode(partition, &mut option);
    let mut free = None;
    let mut scratch = [0u8; 128];
    let mut found = None;
    for number in 0..512u16 {
        let name = variable(number);
        match read(runtime, &name, &mut scratch) {
            Ok(Some(size)) if &scratch[..size] == expected => {
                if contains(number) {
                    return Ok(());
                }
                found = Some(number);
                break;
            }
            Ok(None) if free.is_none() && !contains(number) => free = Some(number),
            _ => {}
        }
    }
    let number = if let Some(number) = found {
        number
    } else {
        let number = free.ok_or("No free UEFI boot entry slot was found")?;
        write(runtime, &variable(number), expected)?;
        if read(runtime, &variable(number), &mut scratch)? != Some(expected.len())
            || &scratch[..expected.len()] != expected
        {
            return Err("Firmware did not retain the Kiwi boot entry");
        }
        number
    };
    order[length..length + 2].copy_from_slice(&number.to_le_bytes());
    write(runtime, &BOOT_ORDER, &order[..length + 2])?;
    let mut observed = [0; 1024];
    if read(runtime, &BOOT_ORDER, &mut observed)? != Some(length + 2)
        || observed[..length + 2] != order[..length + 2]
    {
        return Err("Firmware did not retain the boot order");
    }
    Ok(())
}

fn variable(number: u16) -> [u16; 9] {
    let mut name = [66, 111, 111, 116, 0, 0, 0, 0, 0];
    for (index, shift) in [12, 8, 4, 0].into_iter().enumerate() {
        name[4 + index] = u16::from(DIGITS[usize::from((number >> shift) & 15)]);
    }
    name
}

fn encode(partition: Partition, bytes: &mut [u8; 128]) -> &[u8] {
    let file = if cfg!(target_arch = "aarch64") {
        "\\EFI\\BOOT\\BOOTAA64.EFI"
    } else {
        "\\EFI\\BOOT\\BOOTX64.EFI"
    };
    let file_node = (file.len() + 1) * 2 + 4;
    let device_path = 42 + file_node + 4;
    put32(bytes, 0, 1); // LOAD_OPTION_ACTIVE
    bytes[4..6].copy_from_slice(&(device_path as u16).to_le_bytes());
    append_utf16(&mut bytes[6..22], "Kiwi OS");
    let path = &mut bytes[22..22 + device_path];
    path[..4].copy_from_slice(&[4, 1, 42, 0]);
    put32(path, 4, partition.number);
    put64(path, 8, partition.start);
    put64(path, 16, partition.end - partition.start + 1);
    path[24..40].copy_from_slice(&partition.id);
    path[40..42].copy_from_slice(&[2, 2]); // GPT partition and GUID signature
    path[42..46].copy_from_slice(&[4, 4, file_node as u8, 0]);
    append_utf16(&mut path[46..42 + file_node], file);
    path[42 + file_node..].copy_from_slice(&[0x7f, 0xff, 4, 0]);
    &bytes[..22 + device_path]
}

fn append_utf16(bytes: &mut [u8], value: &str) {
    for (unit, position) in value.encode_utf16().zip(bytes.chunks_exact_mut(2)) {
        position.copy_from_slice(&unit.to_le_bytes());
    }
}

fn read(
    runtime: &RuntimeServices,
    name: &[u16],
    bytes: &mut [u8],
) -> Result<Option<usize>, &'static str> {
    let mut size = bytes.len();
    match unsafe {
        (runtime.get_variable)(
            name.as_ptr(),
            &GLOBAL,
            ptr::null_mut(),
            &mut size,
            bytes.as_mut_ptr().cast(),
        )
    } {
        0 if size <= bytes.len() => Ok(Some(size)),
        NOT_FOUND => Ok(None),
        BUFFER_TOO_SMALL => Err("UEFI variable exceeds the supported size"),
        _ => Err("Firmware could not read its boot variables"),
    }
}

fn write(runtime: &RuntimeServices, name: &[u16], data: &[u8]) -> Result<(), &'static str> {
    let status = unsafe {
        (runtime.set_variable)(
            name.as_ptr(),
            &GLOBAL,
            ATTRIBUTES,
            data.len(),
            data.as_ptr().cast(),
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err("Firmware refused to write the Kiwi boot entry")
    }
}
