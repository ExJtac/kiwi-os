//! Verify and load a bounded Kiwi x86-64 application package from the local volume.
use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};

pub const INBOX: &str = "app.kapp";
pub const READ_FILE: u16 = 1;
pub const DECLARATIONS: u16 = 0x01ff;
const MAGIC: &[u8; 8] = b"KIWIAPP1";
const HEADER: usize = 16;
const SIGNATURE: usize = 64;

pub type Identity = [u8; 32];

pub struct Package<'a> {
    pub name: &'a str,
    pub code: &'a [u8],
    pub declared: u16,
    pub identity: Identity,
}

pub fn identity(bytes: &[u8]) -> Identity {
    Sha256::digest(bytes).into()
}

impl<'a> Package<'a> {
    pub fn read(bytes: &'a [u8]) -> Result<Self, &'static str> {
        let key =
            trust_key().ok_or("No offline app signing key is configured for this Kiwi build.")?;
        Self::verify(bytes, &key)
    }

    fn verify(bytes: &'a [u8], trust: &[u8; 32]) -> Result<Self, &'static str> {
        if bytes.len() < HEADER + SIGNATURE
            || &bytes[..8] != MAGIC
            || bytes[8] != 1
            || bytes[9] != 1
        {
            return Err("Unrecognized Kiwi package or application ABI.");
        }
        let name_len = usize::from(bytes[10]);
        let declared = u16::from_le_bytes([bytes[12], bytes[13]]);
        let image_len = usize::from(u16::from_le_bytes([bytes[14], bytes[15]]));
        let end = HEADER + name_len + image_len;
        if !(1..=32).contains(&name_len)
            || image_len == 0
            || end + SIGNATURE != bytes.len()
            || bytes[11] != 0
            || declared & !DECLARATIONS != 0
        {
            return Err("Invalid Kiwi package lengths or declarations.");
        }
        let body = &bytes[..end];
        let raw_name = &bytes[HEADER..HEADER + name_len];
        if !raw_name[0].is_ascii_alphanumeric()
            || !raw_name
                .iter()
                .all(|&byte| byte.is_ascii_alphanumeric() || b" ._-".contains(&byte))
        {
            return Err("Invalid Kiwi app name.");
        }
        let name = core::str::from_utf8(raw_name).map_err(|_| "Invalid Kiwi app name.")?;
        let signature = Signature::from_bytes(bytes[end..].try_into().unwrap());
        let key = VerifyingKey::from_bytes(trust).map_err(|_| "Invalid Kiwi app signing key.")?;
        key.verify_strict(body, &signature)
            .map_err(|_| "Kiwi package signature did not verify.")?;
        Ok(Self {
            name,
            code: &body[HEADER + name_len..],
            declared,
            identity: identity(body),
        })
    }
}

fn trust_key() -> Option<[u8; 32]> {
    let source = option_env!("KIWI_APP_PUBLIC_KEY")?.as_bytes();
    if source.len() != 64 {
        return None;
    }
    let mut key = [0; 32];
    for (byte, pair) in key.iter_mut().zip(source.chunks_exact(2)) {
        *byte = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(key)
}

fn digit(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}
