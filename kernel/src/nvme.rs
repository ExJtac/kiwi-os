//! Native polled NVMe for the reference PCIe class, one namespace per controller.
//! DMA pages stay pinned while the controller can access them.
use crate::{
    disk::{u32_at, u64_at, SECTOR},
    serial, storage,
    x86::{interrupts, memory, pci},
};
use core::{
    ptr::{copy_nonoverlapping, read_volatile, write_volatile},
    sync::atomic::{fence, Ordering},
};

const CAP: usize = 0;
const INT_MASK: usize = 0x0c;
const CC: usize = 0x14;
const CSTS: usize = 0x1c;
const ADMIN_ATTRS: usize = 0x24;
const ADMIN_SQ: usize = 0x28;
const ADMIN_CQ: usize = 0x30;
const DOORBELL: usize = 0x1000;
const MMIO_BYTES: usize = 0x4000;
const PAGES: usize = 5;
const MAX_ENTRIES: u16 = 16;

type Result<T> = core::result::Result<T, &'static str>;

pub fn discover() -> [Option<Controller>; 2] {
    let mut disks = [None, None];
    pci::discover(|device, class| {
        if class != 0x010802 {
            return;
        }
        let Some(slot) = disks.iter_mut().find(|slot| slot.is_none()) else {
            return;
        };
        match Controller::initialize(device) {
            Ok(disk) => {
                serial::line("Kiwi OS: native NVMe namespace ready");
                *slot = Some(disk);
            }
            Err(reason) => {
                serial::write("Kiwi OS: NVMe controller skipped: ");
                serial::line(reason);
            }
        }
    });
    disks
}

#[derive(Clone, Copy)]
struct Registers {
    base: usize,
    timeout: u64,
    stride: usize,
}

impl Registers {
    fn read(self, offset: usize) -> u32 {
        unsafe { read_volatile((self.base + offset) as *const u32) }
    }

    fn write(self, offset: usize, value: u32) {
        unsafe { write_volatile((self.base + offset) as *mut u32, value) };
    }

    fn write_addr(self, offset: usize, address: usize) {
        self.write(offset, address as u32);
        self.write(offset + 4, (address >> 32) as u32);
    }

    fn doorbell(self, queue: u16, completion: bool, value: u16) {
        let index = usize::from(queue) * 2 + usize::from(completion);
        self.write(DOORBELL + index * self.stride, u32::from(value));
    }

    fn wait_ready(self, ready: bool) -> Result<()> {
        let started = interrupts::ticks();
        loop {
            let status = self.read(CSTS);
            if status & 1 != u32::from(ready) {
                if interrupts::ticks().wrapping_sub(started) >= self.timeout {
                    return Err("controller reset or startup timed out");
                }
                interrupts::wait();
                continue;
            }
            return if ready && status & 2 != 0 {
                Err("controller reported a fatal status")
            } else {
                Ok(())
            };
        }
    }
}

pub struct Controller {
    registers: Registers,
    io: Queue,
    buffer: usize,
    namespace: u32,
    sectors: u64,
    writable: bool,
    online: bool,
}

impl Controller {
    fn initialize(pci: pci::Function) -> Result<Self> {
        let address = pci.memory_bar0().ok_or("no assigned memory BAR")?;
        if address % memory::PAGE as u64 != 0 {
            return Err("unaligned memory BAR");
        }
        let base =
            memory::map_mmio(address, MMIO_BYTES).ok_or("cannot map controller registers")?;
        pci.enable_memory_dma();
        let mut registers = Registers {
            base,
            timeout: interrupts::FREQUENCY,
            stride: 4,
        };
        let cap = u64::from(registers.read(CAP)) | (u64::from(registers.read(CAP + 4)) << 32);
        let depth = ((cap & 0xffff) + 1).min(u64::from(MAX_ENTRIES)) as u16;
        registers.stride = 4 << ((cap >> 32) & 0xf);
        registers.timeout = (((cap >> 24) & 0xff) + 1) * interrupts::FREQUENCY / 2;
        if depth < 2
            || cap & (1 << 37) == 0
            || (cap >> 48) & 0xf != 0
            || DOORBELL + 3 * registers.stride + 4 > MMIO_BYTES
        {
            return Err("unsupported queue, page size or NVM command set");
        }
        registers.write(INT_MASK, u32::MAX);
        registers.write(CC, 0);
        registers.wait_ready(false)?;
        let dma = memory::allocate(PAGES).ok_or("no queue or DMA memory")?;
        match Self::start(registers, depth, dma) {
            Ok(disk) => Ok(disk),
            Err(reason) => {
                registers.write(CC, 0);
                if registers.wait_ready(false).is_ok() {
                    unsafe { memory::release(dma, PAGES) };
                }
                Err(reason)
            }
        }
    }

    fn start(r: Registers, depth: u16, dma: usize) -> Result<Self> {
        let admin_sq = dma;
        let admin_cq = dma + memory::PAGE;
        let io_sq = dma + 2 * memory::PAGE;
        let io_cq = dma + 3 * memory::PAGE;
        let buffer = dma + 4 * memory::PAGE;
        let mut admin = Queue::new(0, depth, admin_sq, admin_cq);
        r.write(ADMIN_ATTRS, u32::from(depth - 1) * 0x1_0001);
        r.write_addr(ADMIN_SQ, admin_sq);
        r.write_addr(ADMIN_CQ, admin_cq);
        r.write(CC, (6 << 16) | (4 << 20) | 1);
        r.wait_ready(true)?;

        // Identify the first active namespace, then require 512-byte LBAs
        // without metadata or protection information.
        admin.submit(r, command(0x06, 0, buffer, 2, 0))?;
        let identify = unsafe { core::slice::from_raw_parts(buffer as *const u8, memory::PAGE) };
        let namespace = u32_at(identify, 0);
        if namespace == 0 || namespace == u32::MAX {
            return Err("no active namespace");
        }
        admin.submit(r, command(0x06, namespace, buffer, 0, 0))?;
        let identify = unsafe { core::slice::from_raw_parts(buffer as *const u8, memory::PAGE) };
        let sectors = u64_at(identify, 0);
        let format_index = usize::from((identify[26] & 0xf) | ((identify[26] & 0x60) >> 1));
        let format = u32_at(identify, 128 + format_index * 4);
        if sectors == 0
            || format_index > usize::from(identify[25])
            || format & 0x00ff_ffff != 9 << 16
            || identify[29] & 7 != 0
        {
            return Err("namespace does not use plain 512-byte sectors");
        }
        let writable = identify[99] & 1 == 0;

        // Ask for one I/O submission queue and one I/O completion queue.
        admin.submit(r, command(0x09, 0, 0, 0x07, 0))?;
        let queue = u32::from(depth - 1) << 16 | 1;
        admin.submit(r, command(0x05, 0, io_cq, queue, 1))?;
        admin.submit(r, command(0x01, 0, io_sq, queue, (1 << 16) | 1))?;
        Ok(Self {
            registers: r,
            io: Queue::new(1, depth, io_sq, io_cq),
            buffer,
            namespace,
            sectors,
            writable,
            online: true,
        })
    }

    fn request(&mut self, op: u8, lba: u64) -> Result<()> {
        if !self.online || lba >= self.sectors {
            return Err("NVMe request is outside an available namespace");
        }
        let buffer = if op == 0 { 0 } else { self.buffer };
        let result = self.io.submit(
            self.registers,
            command(op, self.namespace, buffer, lba as u32, (lba >> 32) as u32),
        );
        if result.is_err() {
            self.online = false;
        }
        result
    }
}

impl storage::Device for Controller {
    fn writable(&self) -> bool {
        self.writable && self.online
    }

    fn capacity(&self) -> u64 {
        self.sectors
    }

    fn read(&mut self, lba: u64, out: &mut [u8; SECTOR]) -> Result<()> {
        self.request(0x02, lba)?;
        unsafe { copy_nonoverlapping(self.buffer as *const u8, out.as_mut_ptr(), SECTOR) };
        Ok(())
    }

    fn write(&mut self, lba: u64, data: &[u8; SECTOR]) -> Result<()> {
        if !self.writable() {
            return Err("NVMe namespace is read-only or offline");
        }
        unsafe { copy_nonoverlapping(data.as_ptr(), self.buffer as *mut u8, SECTOR) };
        self.request(0x01, lba)
    }

    fn flush(&mut self) -> Result<()> {
        if !self.writable() {
            return Err("NVMe namespace is read-only or offline");
        }
        self.request(0x00, 0)
    }
}

fn command(op: u8, namespace: u32, page: usize, dword10: u32, dword11: u32) -> [u32; 16] {
    let mut entry = [0u32; 16];
    entry[0] = u32::from(op);
    entry[1] = namespace;
    entry[6] = page as u32;
    entry[7] = (page >> 32) as u32;
    entry[10] = dword10;
    entry[11] = dword11;
    entry
}

struct Queue {
    id: u16,
    depth: u16,
    sq: *mut [u32; 16],
    cq: *const [u32; 4],
    tail: u16,
    head: u16,
    cycle: u32,
    command: u16,
}

impl Queue {
    fn new(id: u16, depth: u16, submission: usize, completion: usize) -> Self {
        Self {
            id,
            depth,
            sq: submission as *mut _,
            cq: completion as *const _,
            tail: 0,
            head: 0,
            cycle: 1,
            command: 0,
        }
    }

    fn submit(&mut self, registers: Registers, mut entry: [u32; 16]) -> Result<()> {
        self.command = self.command.wrapping_add(1);
        entry[0] |= u32::from(self.command) << 16;
        unsafe { write_volatile(self.sq.add(usize::from(self.tail)), entry) };
        fence(Ordering::Release);
        self.tail = (self.tail + 1) % self.depth;
        registers.doorbell(self.id, false, self.tail);
        let start = interrupts::ticks();
        let completion = unsafe { self.cq.add(usize::from(self.head)).cast::<u32>() };
        let status = loop {
            let word = unsafe { read_volatile(completion.add(3)) };
            if (word >> 16) & 1 == self.cycle {
                break word;
            }
            if registers.read(CSTS) & 2 != 0
                || interrupts::ticks().wrapping_sub(start) >= registers.timeout
            {
                return Err("NVMe command timed out or the controller stopped");
            }
            interrupts::wait();
        };
        fence(Ordering::Acquire);
        let origin = unsafe { read_volatile(completion.add(2)) };
        self.head = (self.head + 1) % self.depth;
        if self.head == 0 {
            self.cycle ^= 1;
        }
        registers.doorbell(self.id, true, self.head);
        if status as u16 != self.command || origin >> 16 != u32::from(self.id) {
            return Err("NVMe returned a mismatched command completion");
        }
        if ((status >> 17) & 0x7ff) != 0 {
            return Err("NVMe reported a command error");
        }
        Ok(())
    }
}
