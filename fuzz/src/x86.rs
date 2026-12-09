//! Host stand-ins for the machine layer the kernel parsers call.
//!
//! Frames come from the host allocator with a guard page of known bytes on
//! each side. Ports and the clock are scripted by the fuzz target.

/// Bus enumeration runs as it does in the kernel, over the scripted ports.
#[allow(dead_code)]
#[path = "../../kernel/src/x86/pci.rs"]
pub mod pci;

pub mod memory {
    use std::{
        alloc::{alloc_zeroed, dealloc, Layout},
        cell::RefCell,
        collections::BTreeMap,
    };

    pub const PAGE: usize = 4096;
    pub const IDENTITY_END: usize = 1 << 32;
    const GUARD: u8 = 0xa5;
    const LARGEST: usize = 1 << 14;

    pub mod linux {
        pub const ELF_WINDOW: core::ops::Range<usize> = 0x40_0000..0x60_0000;
    }

    thread_local! {
        static LIVE: RefCell<BTreeMap<usize, usize>> = const { RefCell::new(BTreeMap::new()) };
    }

    fn layout(count: usize) -> Layout {
        Layout::from_size_align((count + 2) * PAGE, PAGE).expect("frame layout")
    }

    fn guards(base: usize, count: usize) -> [&'static [u8]; 2] {
        [base - PAGE, base + count * PAGE]
            .map(|at| unsafe { core::slice::from_raw_parts(at as *const u8, PAGE) })
    }

    fn free(base: usize, count: usize) {
        let intact = guards(base, count)
            .iter()
            .all(|guard| guard.iter().all(|&byte| byte == GUARD));
        unsafe { dealloc((base - PAGE) as *mut u8, layout(count)) };
        assert!(intact, "a write went outside {count} allocated frames");
    }

    /// Zeroed contiguous frames, as the kernel allocator returns them.
    pub fn allocate(count: usize) -> Option<usize> {
        if count == 0 || count > LARGEST {
            return None;
        }
        let raw = unsafe { alloc_zeroed(layout(count)) } as usize;
        if raw == 0 {
            return None;
        }
        let base = raw + PAGE;
        for at in [raw, base + count * PAGE] {
            unsafe { core::ptr::write_bytes(at as *mut u8, GUARD, PAGE) };
        }
        LIVE.with(|live| live.borrow_mut().insert(base, count));
        Some(base)
    }

    /// # Safety
    ///
    /// As in the kernel: the caller owns this allocation.
    pub unsafe fn release(base: usize, count: usize) {
        let known = LIVE.with(|live| live.borrow_mut().remove(&base));
        assert_eq!(
            known,
            Some(count),
            "release of frames that are not allocated"
        );
        free(base, count);
    }

    /// No register aperture exists on the host.
    pub fn map_mmio(_physical: u64, _bytes: usize) -> Option<usize> {
        None
    }

    /// Free every frame the last input left allocated and check its guards.
    /// Kernel objects do not free their frames. Returns the frame count.
    pub fn reclaim() -> usize {
        let live = LIVE.with(|live| core::mem::take(&mut *live.borrow_mut()));
        live.iter().for_each(|(&base, &count)| free(base, count));
        live.values().sum()
    }
}

pub mod interrupts {
    use std::cell::Cell;

    pub const FREQUENCY: u64 = 100;

    thread_local! {
        static TICKS: Cell<u64> = const { Cell::new(0) };
        static IDLE: Cell<Option<fn()>> = const { Cell::new(None) };
    }

    /// Time moves one tick for each reading, so every timeout ends.
    pub fn ticks() -> u64 {
        TICKS.with(|ticks| {
            ticks.set(ticks.get() + 1);
            ticks.get()
        })
    }

    pub fn wait() {
        ticks();
        if let Some(idle) = IDLE.with(Cell::get) {
            idle();
        }
    }

    /// Start the clock again and choose what an idle CPU does.
    pub fn reset(idle: Option<fn()>) {
        TICKS.with(|ticks| ticks.set(0));
        IDLE.with(|slot| slot.set(idle));
    }
}

pub mod port {
    use std::{cell::RefCell, collections::VecDeque};

    thread_local! {
        static BYTES: RefCell<VecDeque<u8>> = const { RefCell::new(VecDeque::new()) };
    }

    /// Script the bytes that the next 8-bit port reads return, in order.
    pub fn script(bytes: &[u8]) {
        BYTES.with(|queue| *queue.borrow_mut() = bytes.iter().copied().collect());
    }

    pub fn remaining() -> usize {
        BYTES.with(|queue| queue.borrow().len())
    }

    /// An absent device reads as all ones.
    pub fn read8(_port: u16) -> u8 {
        BYTES.with(|queue| queue.borrow_mut().pop_front().unwrap_or(0xff))
    }

    pub fn read32(_port: u16) -> u32 {
        u32::MAX
    }

    pub fn write8(_port: u16, _value: u8) {}
    pub fn write16(_port: u16, _value: u16) {}
    pub fn write32(_port: u16, _value: u32) {}
}
