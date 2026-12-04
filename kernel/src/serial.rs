// Polled 16550 UART on the first serial port of the reference PC.
use crate::x86::port::{read8, write8};

const COM1: u16 = 0x3f8;
const LINE_STATUS: u16 = COM1 + 5;
const TRANSMIT_READY: u8 = 1 << 5;

pub fn init() {
    write8(COM1 + 1, 0x00); // Disable UART interrupts.
    write8(COM1 + 3, 0x80); // Select the divisor registers.
    write8(COM1, 0x01); // 115200 baud with the standard UART clock.
    write8(COM1 + 1, 0x00);
    write8(COM1 + 3, 0x03); // 8 data bits, no parity, one stop bit.
    write8(COM1 + 2, 0x07); // Enable and clear the FIFOs.
    write8(COM1 + 4, 0x03); // Assert DTR and RTS.
}

pub fn write(text: &str) {
    for byte in text.bytes() {
        transmit(byte);
    }
}

pub fn line(text: &str) {
    write(text);
    transmit(b'\r');
    transmit(b'\n');
}

pub fn decimal(mut value: u64) {
    let mut digits = [0u8; 20];
    let mut start = digits.len();
    loop {
        start -= 1;
        digits[start] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    for &digit in &digits[start..] {
        transmit(digit);
    }
}

fn transmit(byte: u8) {
    for _ in 0..100_000 {
        if read8(LINE_STATUS) & TRANSMIT_READY != 0 {
            write8(COM1, byte);
            return;
        }
        core::hint::spin_loop();
    }
}
