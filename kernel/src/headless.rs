//! Local setup over the trusted serial console.
use crate::{
    serial,
    storage::{Store, MAX_FILE_BYTES},
    x86::interrupts,
};

const KEY_FILE: &str = "kiwi-admin.pub";
const ALGORITHM: &str = "ssh-ed25519";

pub fn run(mut store: Option<Store<'_>>) -> ! {
    serial::enable_input();
    serial::line("Kiwi serial setup. Type help for commands.");
    prompt();
    let mut line = [0u8; 192];
    let mut length = 0;
    let mut overflow = false;
    let mut after_cr = false;
    loop {
        let Some(byte) = serial::read() else {
            interrupts::wait();
            continue;
        };
        overflow |= serial::input_lost();
        if byte == b'\n' && after_cr {
            after_cr = false;
            continue;
        }
        after_cr = byte == b'\r';
        match byte {
            b'\r' | b'\n' => {
                serial::line("");
                if overflow || serial::input_lost() {
                    serial::line("Serial command was too long or input was lost. Try the whole command again.");
                } else if let Ok(command) = core::str::from_utf8(&line[..length]) {
                    execute(command, store.as_mut());
                }
                length = 0;
                overflow = false;
                prompt();
            }
            8 | 127 if length > 0 => {
                length -= 1;
                serial::write("\x08 \x08");
            }
            32..=126 if length < line.len() => {
                line[length] = byte;
                length += 1;
                serial::transmit(byte);
            }
            32..=126 => overflow = true,
            _ => {}
        }
    }
}

fn prompt() {
    serial::write("kiwi setup> ");
}

fn execute(command: &str, store: Option<&mut Store<'_>>) {
    let mut words = command.split_ascii_whitespace();
    match words.next() {
        None => {}
        Some("help") => {
            serial::line("key-status             Check if a public key is saved on this disk.");
            serial::line("enroll ssh-ed25519 KEY Save your public key for future SSH support.");
            serial::line("This console does not start an SSH service.");
        }
        Some("key-status") if words.next().is_none() => {
            serial::line(key_status(store));
        }
        Some("enroll") => {
            let (Some(ALGORITHM), Some(key)) = (words.next(), words.next()) else {
                return serial::line(
                    "Use enroll ssh-ed25519 followed by the public key from your .pub file.",
                );
            };
            serial::line(enroll(store, key));
        }
        Some(_) => serial::line("Unknown setup command. Type help."),
    }
}

fn key_status(store: Option<&mut Store<'_>>) -> &'static str {
    let Some(store) = store else {
        return "No Kiwi data volume is mounted.";
    };
    let mut file = [0; MAX_FILE_BYTES];
    match store.read(KEY_FILE, &mut file) {
        Ok(Some(length)) if valid_file(&file[..length]) => {
            "A public key is saved on this disk. SSH service is offline."
        }
        Ok(Some(_)) => "The saved public key file is invalid.",
        Ok(None) => "No public key is saved on this disk.",
        Err(message) => message,
    }
}

fn enroll(store: Option<&mut Store<'_>>, key: &str) -> &'static str {
    if !valid_key(key.as_bytes()) {
        return "This is not an Ed25519 SSH public key. No key was saved.";
    }
    let Some(store) = store else {
        return "No Kiwi data volume is mounted.";
    };
    if !store.writable() {
        return "The Kiwi data volume is read-only. No key was saved.";
    }
    let mut existing = [0; MAX_FILE_BYTES];
    match store.read(KEY_FILE, &mut existing) {
        Ok(None) => {}
        Ok(Some(_)) => return "A public key file already exists. No key was changed.",
        Err(message) => return message,
    }
    let mut file = [0; 81];
    file[..12].copy_from_slice(b"ssh-ed25519 ");
    file[12..80].copy_from_slice(key.as_bytes());
    file[80] = b'\n';
    match store.write(KEY_FILE, &file) {
        Ok(()) => "Public key saved. SSH service is offline.",
        Err(message) => message,
    }
}

fn valid_file(file: &[u8]) -> bool {
    file.strip_prefix(b"ssh-ed25519 ")
        .and_then(|key| key.strip_suffix(b"\n"))
        .is_some_and(valid_key)
}

fn valid_key(encoded: &[u8]) -> bool {
    let mut wire = [0; 51];
    if encoded.len() != 68 {
        return false;
    }
    for (source, destination) in encoded.chunks_exact(4).zip(wire.chunks_exact_mut(3)) {
        let [Some(a), Some(b), Some(c), Some(d)] =
            [source[0], source[1], source[2], source[3]].map(digit)
        else {
            return false;
        };
        destination.copy_from_slice(&[a << 2 | b >> 4, b << 4 | c >> 2, c << 6 | d]);
    }
    wire.starts_with(b"\0\0\0\x0bssh-ed25519\0\0\0\x20")
}

fn digit(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}
