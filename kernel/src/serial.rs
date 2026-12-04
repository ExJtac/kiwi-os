// Polled 16550 UART on the first serial port of the reference PC.
use crate::x86::{
    interrupts,
    port::{read8, write8},
};
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

const COM1: u16 = 0x3f8;
const LINE_STATUS: u16 = COM1 + 5;
const RECEIVE_READY: u8 = 1;
const RECEIVE_ERROR: u8 = 0x1e;
const RECEIVE_CAPACITY: usize = 256;

// A single CPU moves bytes from the UART into this queue in IRQ4.
// The headless console is the sole reader.
static RECEIVE: [AtomicU8; RECEIVE_CAPACITY] = [const { AtomicU8::new(0) }; RECEIVE_CAPACITY];
static HEAD: AtomicUsize = AtomicUsize::new(0);
static TAIL: AtomicUsize = AtomicUsize::new(0);
static LOST: AtomicBool = AtomicBool::new(false);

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

pub fn enable_input() {
    write8(COM1 + 2, 0x07); // Clear old input and interrupt for the first byte.
    write8(COM1 + 4, 0x0b); // Enable OUT2 to gate the UART's IRQ.
    write8(COM1 + 1, 0x05); // Receive and line-status interrupts.
    interrupts::enable_serial();
}

pub fn receive_interrupt() {
    // Limit each IRQ to the 16550 FIFO depth. New input will raise its own IRQ.
    for _ in 0..16 {
        let status = line_status();
        if status & RECEIVE_READY == 0 {
            break;
        }
        let byte = read8(COM1);
        let head = HEAD.load(Ordering::Relaxed);
        let next = (head + 1) % RECEIVE_CAPACITY;
        if next == TAIL.load(Ordering::Acquire) {
            LOST.store(true, Ordering::Relaxed);
            continue;
        }
        RECEIVE[head].store(byte, Ordering::Relaxed);
        HEAD.store(next, Ordering::Release);
    }
}

pub fn read() -> Option<u8> {
    let tail = TAIL.load(Ordering::Relaxed);
    if tail == HEAD.load(Ordering::Acquire) {
        return None;
    }
    let byte = RECEIVE[tail].load(Ordering::Relaxed);
    TAIL.store((tail + 1) % RECEIVE_CAPACITY, Ordering::Release);
    Some(byte)
}

pub fn input_lost() -> bool {
    LOST.swap(false, Ordering::Relaxed)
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

pub fn transmit(byte: u8) {
    for _ in 0..100_000 {
        if line_status() & TRANSMIT_READY != 0 {
            write8(COM1, byte);
            return;
        }
        core::hint::spin_loop();
    }
}

fn line_status() -> u8 {
    let status = read8(LINE_STATUS);
    if status & RECEIVE_ERROR != 0 {
        LOST.store(true, Ordering::Relaxed);
    }
    status
}
