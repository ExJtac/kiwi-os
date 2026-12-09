//! Give the package verifier a trust key, as a release build does. The key
//! pair comes from a fixed seed, so the package target can sign its inputs.
use ed25519_dalek::SigningKey;

fn main() {
    let key = SigningKey::from_bytes(&[0x4b; 32]).verifying_key();
    let hex: String = key
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    println!("cargo:rustc-env=KIWI_APP_PUBLIC_KEY={hex}");
    println!("cargo:rerun-if-changed=build.rs");
}
