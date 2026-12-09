//! A scripted serial line. Input comes from the fuzz target. Output is kept
//! so the target can tell one answer from another.
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
};

thread_local! {
    static INPUT: RefCell<VecDeque<u8>> = const { RefCell::new(VecDeque::new()) };
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static LOSE_AT: Cell<usize> = const { Cell::new(usize::MAX) };
}

/// Script the received bytes. The line reports lost input once, when
/// `lose_at` bytes remain.
pub fn script(bytes: &[u8], lose_at: usize) {
    INPUT.with(|input| *input.borrow_mut() = bytes.iter().copied().collect());
    OUTPUT.with(|output| output.borrow_mut().clear());
    LOSE_AT.with(|slot| slot.set(lose_at));
}

pub fn output() -> Vec<u8> {
    OUTPUT.with(|output| core::mem::take(&mut *output.borrow_mut()))
}

pub fn enable_input() {}

pub fn read() -> Option<u8> {
    INPUT.with(|input| input.borrow_mut().pop_front())
}

pub fn input_lost() -> bool {
    let remaining = INPUT.with(|input| input.borrow().len());
    LOSE_AT.with(|slot| slot.get() == remaining && slot.replace(usize::MAX) == remaining)
}

pub fn transmit(byte: u8) {
    OUTPUT.with(|output| output.borrow_mut().push(byte));
}

pub fn write(text: &str) {
    text.bytes().for_each(transmit);
}

pub fn line(text: &str) {
    write(text);
    write("\r\n");
}

#[allow(dead_code)]
pub fn decimal(value: u64) {
    write(&value.to_string());
}
