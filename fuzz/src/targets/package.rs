//! A signed application package, as read from `app.kapp` on the data volume.
//!
//! The first input byte holds one switch: sign the mutated package with the
//! test key. A mutated field then reaches the code behind the signature test.
use super::{switched, Class};
use crate::engine::Target;
use crate::package::{Package, DECLARATIONS};
use ed25519_dalek::{Signer, SigningKey};
use std::sync::OnceLock;

const SIGN: u8 = 1;
const SIGNATURE: usize = 64;

pub const TARGET: Target = Target {
    name: "package",
    covers: "Signed application package. Input: a file on the data volume.",
    seeds,
    run,
    limit: 1 + 16 + 32 + 600 + SIGNATURE,
};

/// The private half of the key that `build.rs` gives the verifier.
fn key() -> &'static SigningKey {
    static KEY: OnceLock<SigningKey> = OnceLock::new();
    KEY.get_or_init(|| SigningKey::from_bytes(&[0x4b; 32]))
}

fn sign(body: &[u8]) -> Vec<u8> {
    [body, &key().sign(body).to_bytes()[..]].concat()
}

fn package(name: &str, code: &[u8], declared: u16) -> Vec<u8> {
    let mut body = b"KIWIAPP1\x01\x01".to_vec();
    body.extend_from_slice(&[name.len() as u8, 0]);
    body.extend_from_slice(&declared.to_le_bytes());
    body.extend_from_slice(&(code.len() as u16).to_le_bytes());
    body.extend_from_slice(name.as_bytes());
    body.extend_from_slice(code);
    sign(&body)
}

fn seeds() -> Vec<Vec<u8>> {
    let packages = vec![
        package("Inspector", &[0x90; 40], 1),
        package("a", &[0xc3], DECLARATIONS),
        package("A name of thirty-two characters.", &[0xcc; 300], 0),
    ];
    for bytes in &packages {
        assert!(Package::read(bytes).is_ok(), "a seed package must verify");
    }
    switched(packages, SIGN)
}

fn run(input: &[u8]) -> u64 {
    let mut class = Class::new();
    let Some((&switches, bytes)) = input.split_first() else {
        return class.finish();
    };
    let signed;
    let bytes = if switches & SIGN != 0 {
        signed = sign(&bytes[..bytes.len().saturating_sub(SIGNATURE)]);
        &signed[..]
    } else {
        bytes
    };
    match Package::read(bytes) {
        Ok(package) => {
            assert!(
                (1..=32).contains(&package.name.len()),
                "package name length"
            );
            assert!(!package.code.is_empty(), "an accepted package has no code");
            assert_eq!(package.declared & !DECLARATIONS, 0, "unknown declaration");
            assert_eq!(
                16 + package.name.len() + package.code.len() + SIGNATURE,
                bytes.len(),
                "an accepted package has bytes outside its name and code"
            );
            class
                .text("accepted")
                .number(u64::from(package.declared.count_ones()))
                .finish()
        }
        Err(reason) => class.text(reason).finish(),
    }
}
