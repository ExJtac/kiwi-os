//! The setup console on the serial line, from the first byte to a saved key.
//!
//! Input: one switch byte, then the bytes the serial line receives. The
//! console runs until it waits for input that never comes.
use super::{storage::volume, Class};
use crate::engine::Target;
use crate::storage::{Store, MAX_FILE_BYTES};
use crate::x86::interrupts;
use crate::{headless, serial};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};

const NO_VOLUME: u8 = 1;
const LOSE_INPUT: u8 = 2;
/// Every Ed25519 public key in OpenSSH form starts with these characters.
const KEY_START: &[u8] = b"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI";
const ANSWERS: [&str; 13] = [
    "Type help for commands",
    "This console does not start",
    "too long or input was lost",
    "No Kiwi data volume",
    "A public key is saved",
    "public key file is invalid",
    "No public key is saved",
    "not an Ed25519",
    "read-only",
    "already exists",
    "Public key saved",
    "Use enroll ssh-ed25519",
    "Unknown setup command",
];

pub const TARGET: Target = Target {
    name: "serial-setup",
    covers: "Serial setup console and key enrollment. Input: the serial line.",
    seeds,
    run,
    limit: 1 + 700,
};

/// Raised in place of a wait for the next serial interrupt.
struct OutOfInput;

fn stop() {
    resume_unwind(Box::new(OutOfInput));
}

fn seeds() -> Vec<Vec<u8>> {
    let key = format!("AAAAC3NzaC1lZDI1NTE5AAAAI{}", "A".repeat(43));
    let mut inputs = Vec::new();
    for session in [
        "help\rkey-status\r\n".to_string(),
        format!("enroll ssh-ed25519 {key}\rkey-status\renroll ssh-ed25519 {key}\n"),
        format!("enroll ssh-rsa {key}\renroll ssh-ed25519 {}\r", &key[1..]),
        format!("{}\rbogus\x08\x7f \r\r", "x".repeat(200)),
    ] {
        for switches in [0, NO_VOLUME, LOSE_INPUT] {
            inputs.push([&[switches][..], session.as_bytes()].concat());
        }
    }
    inputs
}

fn run(input: &[u8]) -> u64 {
    let mut class = Class::new();
    let Some((&switches, bytes)) = input.split_first() else {
        return class.finish();
    };
    let mut disk = volume();
    let lose_at = if switches & LOSE_INPUT != 0 {
        bytes.len() / 2
    } else {
        usize::MAX
    };
    serial::script(bytes, lose_at);
    interrupts::reset(Some(stop));
    let ended = catch_unwind(AssertUnwindSafe(|| {
        let store = if switches & NO_VOLUME != 0 {
            None
        } else {
            Store::mount(&mut disk).expect("the test volume must mount")
        };
        headless::run(store)
    }));
    interrupts::reset(None);
    match ended {
        Err(reason) if reason.is::<OutOfInput>() => {}
        Err(reason) => resume_unwind(reason),
    }
    let output = String::from_utf8_lossy(&serial::output()).into_owned();
    for (index, answer) in ANSWERS.iter().enumerate() {
        if output.contains(answer) {
            class.number(index as u64);
        }
    }
    // Whatever was typed, a saved key file holds one well-formed key.
    let mut store = Store::mount(&mut disk)
        .expect("the volume must mount after the session")
        .expect("the volume must still be there");
    let mut file = [0; MAX_FILE_BYTES];
    let saved = store
        .read("kiwi-admin.pub", &mut file)
        .expect("the key file must read");
    assert_eq!(
        saved.is_some(),
        output.contains(ANSWERS[10]),
        "key saved without the answer"
    );
    if let Some(length) = saved {
        let file = &file[..length];
        assert_eq!(length, 81, "the saved key file has the wrong length");
        assert!(
            file.starts_with(KEY_START) && file.ends_with(b"\n"),
            "saved key form"
        );
        assert!(
            file[12..80]
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || b"+/".contains(byte)),
            "the saved key holds a byte outside base64"
        );
    }
    class.finish()
}
