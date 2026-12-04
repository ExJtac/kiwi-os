use crate::x86::{
    interrupts,
    memory::{self, PAGE},
    pci,
};
use core::{
    ptr::{read_volatile, write_volatile},
    sync::atomic::{fence, Ordering},
};

const APERTURE: usize = 0x10000;
const TRBS: usize = PAGE / 16;
const MAX_SLOTS: u32 = 8;
const PORT_CHANGE: u32 = 0x00fe_0000;
const PORT_POWER: u32 = 1 << 9;
const PORT_RESET: u32 = 1 << 4;
const LINK: u32 = 6;
const COMMAND_EVENT: u32 = 33;
const TRANSFER_EVENT: u32 = 32;
const SUCCESS: u32 = 1;
const SHORT_PACKET: u32 = 13;
type Result<T> = core::result::Result<T, &'static str>;

#[derive(Clone, Copy)]
struct Registers {
    base: usize,
    op: usize,
    doorbell: usize,
    interrupter: usize,
    context: usize,
}

impl Registers {
    fn read(self, offset: usize) -> u32 {
        unsafe { read_volatile((self.base + offset) as *const u32) }
    }

    fn write(self, offset: usize, value: u32) {
        unsafe { write_volatile((self.base + offset) as *mut u32, value) };
    }

    fn pointer(self, at: usize, address: usize) {
        self.write(at, address as u32);
        self.write(at + 4, (address >> 32) as u32);
    }

    fn wait(self, register: usize, mask: u32, expected: u32) -> Result<()> {
        let start = interrupts::ticks();
        while self.read(register) & mask != expected {
            if interrupts::ticks().wrapping_sub(start) >= interrupts::FREQUENCY {
                return Err("xHCI register transition timed out");
            }
            interrupts::wait();
        }
        Ok(())
    }

    fn notify(self, slot: u8, target: u8) {
        fence(Ordering::Release);
        self.write(self.doorbell + usize::from(slot) * 4, u32::from(target));
    }

    fn claim(self, mut offset: usize) -> Result<()> {
        for _ in 0..64 {
            if offset == 0 {
                return Ok(());
            }
            if offset + 8 > APERTURE {
                return Err("xHCI capability list is outside its register window");
            }
            let cap = self.read(offset);
            if cap as u8 == 1 {
                self.write(offset, cap | (1 << 24));
                self.wait(offset, 1 << 16, 0)?;
                let control = self.read(offset + 4);
                self.write(offset + 4, (control & 0x000e_1fee) | (7 << 29));
                return Ok(());
            }
            let next = ((cap >> 8) & 255) as usize * 4;
            offset = if next == 0 { 0 } else { offset + next };
        }
        Err("xHCI capability list is too long")
    }
}

#[derive(Clone, Copy)]
struct Trb([u32; 4]);

impl Trb {
    fn new(kind: u32, address: usize, data: u32, flags: u32) -> Self {
        Self([
            address as u32,
            (address >> 32) as u32,
            data,
            (kind << 10) | flags,
        ])
    }

    fn kind(self) -> u32 {
        (self.0[3] >> 10) & 63
    }
    fn address(self) -> usize {
        self.0[0] as usize | (self.0[1] as usize) << 32
    }
    fn code(self) -> u32 {
        self.0[2] >> 24
    }
    fn slot(self) -> u8 {
        (self.0[3] >> 24) as u8
    }
    fn endpoint(self) -> u8 {
        ((self.0[3] >> 16) & 31) as u8
    }
}

struct Ring {
    base: usize,
    next: usize,
    cycle: u32,
}

impl Ring {
    fn new(base: usize) -> Self {
        Self {
            base,
            next: 0,
            cycle: 1,
        }
    }

    fn push(&mut self, trb: Trb) -> usize {
        if self.next == TRBS - 1 {
            self.store(Trb::new(LINK, self.base, 0, 1 << 1));
            self.next = 0;
            self.cycle ^= 1;
        }
        let at = self.store(trb);
        self.next += 1;
        at
    }

    fn store(&self, mut trb: Trb) -> usize {
        trb.0[3] |= self.cycle;
        let at = self.base + self.next * 16;
        unsafe {
            let ptr = at as *mut u32;
            for (index, word) in trb.0[..3].iter().enumerate() {
                write_volatile(ptr.add(index), *word);
            }
            fence(Ordering::Release);
            write_volatile(ptr.add(3), trb.0[3]);
        }
        at
    }

    fn pop_event(&mut self, registers: Registers) -> Option<Trb> {
        let at = self.base + self.next * 16;
        let flags = unsafe { read_volatile((at + 12) as *const u32) };
        if flags & 1 != self.cycle {
            return None;
        }
        fence(Ordering::Acquire);
        let entry = Trb(unsafe { read_volatile(at as *const [u32; 4]) });
        self.next += 1;
        if self.next == TRBS {
            self.next = 0;
            self.cycle ^= 1;
        }
        registers.pointer(registers.interrupter + 24, self.base + self.next * 16 | 8);
        Some(entry)
    }
}

pub struct Controller {
    registers: Registers,
    devices: [Option<Endpoint>; 2],
    dcbaa: usize,
    command: Ring,
    events: Ring,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Keyboard,
    Mouse,
}

pub enum Report {
    Keyboard([u8; 8]),
    Mouse([u8; 3]),
}

struct Endpoint {
    kind: Kind,
    slot: u8,
    dci: u8,
    bytes: u8,
    transfer: Ring,
    buffer: usize,
    pending: usize,
    port: u8,
    connected: bool,
}

impl Endpoint {
    fn queue(&mut self, r: Registers) {
        let flags = (1 << 5) | (1 << 2); // IOC and short-packet notification.
        self.pending = self
            .transfer
            .push(Trb::new(1, self.buffer, u32::from(self.bytes), flags));
        r.notify(self.slot, self.dci);
    }
}

impl Controller {
    pub fn start(function: pci::Function) -> Result<Self> {
        let physical = function
            .memory_bar0()
            .ok_or("no assigned xHCI memory BAR")?;
        if physical % PAGE as u64 != 0 {
            return Err("unaligned xHCI memory BAR");
        }
        let base = memory::map_mmio(physical, APERTURE).ok_or("cannot map xHCI registers")?;
        function.enable_memory_dma();
        let mut r = Registers {
            base,
            op: 0,
            doorbell: 0,
            interrupter: 0,
            context: 32,
        };
        r.op = (r.read(0) & 255) as usize;
        r.doorbell = (r.read(0x14) & !3) as usize;
        r.interrupter = (r.read(0x18) & !31) as usize + 0x20;
        let hcs = r.read(4);
        let hcs2 = r.read(8);
        let hcc = r.read(0x10);
        let slots = (hcs & 255).min(MAX_SLOTS);
        let ports = (hcs >> 24) as u8;
        if r.op < 0x20
            || r.op + 0x400 + usize::from(ports) * 16 > APERTURE
            || r.doorbell < r.op
            || r.doorbell + slots as usize * 4 + 4 > APERTURE
            || r.interrupter < r.op
            || r.interrupter + 32 > APERTURE
            || slots == 0
        {
            return Err("invalid xHCI register layout");
        }
        if hcc & 4 != 0 {
            r.context = 64;
        }
        r.claim((hcc >> 16) as usize * 4)?;
        r.write(r.op, 0);
        r.wait(r.op + 4, 1, 1)?;
        r.write(r.op, 2);
        r.wait(r.op, 2, 0)?;
        r.wait(r.op + 4, 1 << 11, 0)?;
        if r.read(r.op + 8) & 1 == 0 {
            return Err("xHCI requires an unsupported memory page size");
        }
        let scratch = ((hcs2 >> 27) & 31) as usize | (((hcs2 >> 21) & 31) as usize) << 5;
        if scratch > 32 {
            return Err("xHCI requires too many scratch pages for this driver");
        }
        let memory = memory::allocate(4 + usize::from(scratch != 0) + scratch)
            .ok_or("no xHCI DMA memory")?;
        let dcbaa = memory;
        let command = Ring::new(memory + PAGE);
        let events = Ring::new(memory + 2 * PAGE);
        let event_segment = memory + 3 * PAGE;
        if scratch != 0 {
            let scratch_array = memory + 4 * PAGE;
            write64(dcbaa, scratch_array);
            for index in 0..scratch {
                write64(
                    scratch_array + index * 8,
                    scratch_array + (index + 1) * PAGE,
                );
            }
        }
        write64(event_segment, events.base);
        write32(event_segment + 8, TRBS as u32);
        r.pointer(r.op + 0x30, dcbaa);
        r.pointer(r.op + 0x18, command.base | 1);
        r.write(r.op + 0x38, slots);
        r.write(r.interrupter + 8, 1);
        r.pointer(r.interrupter + 16, event_segment);
        r.pointer(r.interrupter + 24, events.base);
        r.write(r.op, 1);
        r.wait(r.op + 4, 1, 0)?;

        let mut controller = Self {
            registers: r,
            devices: [None, None],
            dcbaa,
            command,
            events,
        };
        for port in 1..=ports {
            if controller.devices.iter().all(Option::is_some) {
                break;
            }
            let status = r.read(port_register(r, port));
            if status & 1 != 0 {
                controller.attach(port, status, slots as u8);
            }
        }
        if controller.devices.iter().all(Option::is_none) {
            r.write(r.op, 0);
            if r.wait(r.op + 4, 1, 1).is_ok() {
                unsafe { memory::release(memory, 4 + usize::from(scratch != 0) + scratch) };
            }
            return Err("no directly attached boot keyboard or mouse was recognized");
        }
        for endpoint in controller.devices.iter_mut().flatten() {
            endpoint.queue(r);
        }
        Ok(controller)
    }

    pub fn keyboard(&self) -> bool {
        self.has(Kind::Keyboard)
    }

    pub fn mouse(&self) -> bool {
        self.has(Kind::Mouse)
    }

    fn has(&self, kind: Kind) -> bool {
        self.devices
            .iter()
            .flatten()
            .any(|device| device.connected && device.kind == kind)
    }

    fn attach(&mut self, port: u8, status: u32, max_slots: u8) {
        let r = self.registers;
        let register = port_register(r, port);
        // Reported standard USB2 low/full/high and USB3 SuperSpeed IDs only.
        let initial_speed = (status >> 10) & 15;
        if !(1..=4).contains(&initial_speed) {
            return;
        }
        if status & 2 == 0 || initial_speed != 4 {
            r.write(register, PORT_POWER | PORT_RESET);
            if r.wait(register, PORT_RESET, 0).is_err() {
                return;
            }
        }
        let status = r.read(register);
        if status & 3 != 3 {
            return;
        }
        r.write(register, PORT_POWER | (status & PORT_CHANGE));
        let speed = (status >> 10) & 15;
        let Ok(enabled) = self.execute(Trb::new(9, 0, 0, 0)) else {
            return;
        };
        let slot = enabled.slot();
        if slot == 0 || slot > max_slots {
            return;
        }
        let Some(dma) = memory::allocate(5) else {
            let _ = self.execute(Trb::new(10, 0, 0, u32::from(slot) << 24));
            return;
        };
        if let Ok(endpoint) = self.configure(port, speed, slot, dma) {
            let index = if endpoint.kind == Kind::Keyboard {
                0
            } else {
                1
            };
            if self.devices[index].is_none() {
                self.devices[index] = Some(endpoint);
                return;
            }
        }
        if self
            .execute(Trb::new(10, 0, 0, u32::from(slot) << 24))
            .is_ok()
        {
            write64(self.dcbaa + usize::from(slot) * 8, 0);
            unsafe { memory::release(dma, 5) };
        }
    }

    fn configure(&mut self, port: u8, speed: u32, slot: u8, dma: usize) -> Result<Endpoint> {
        let stride = self.registers.context;
        let output = dma;
        let input = dma + PAGE;
        let ep0 = dma + 2 * PAGE;
        let ep_in = dma + 3 * PAGE;
        let buffer = dma + 4 * PAGE;
        let mut control = Ring::new(ep0);
        let addressed = u32::from(slot) << 24;
        write64(self.dcbaa + usize::from(slot) * 8, output);
        write32(input + 4, 3);
        write32(input + stride, (1 << 27) | (speed << 20));
        write32(input + stride + 4, u32::from(port) << 16);
        let mut packet = match speed {
            1 | 2 => 8,
            3 => 64,
            4 => 512,
            _ => return Err("unsupported USB speed"),
        };
        endpoint_context(input + 2 * stride, ep0, 4, packet, 0, 8);
        self.execute(Trb::new(11, input, 0, addressed))?;

        let get_device = [0x80, 6, 0, 1, 0, 0, 8, 0];
        self.control(slot, &mut control, buffer, get_device)?;
        let descriptor = unsafe { core::slice::from_raw_parts(buffer as *const u8, 8) };
        if descriptor[1] != 1 {
            return Err("invalid USB device descriptor");
        }
        if speed == 1 {
            let actual = u32::from(descriptor[7]);
            if !matches!(actual, 8 | 16 | 32 | 64) {
                return Err("invalid full-speed packet size");
            }
            if actual != packet {
                packet = actual;
                clear_page(input);
                write32(input + 4, 2);
                endpoint_context(input + 2 * stride, ep0, 4, packet, 0, 8);
                self.execute(Trb::new(13, input, 0, addressed))?;
            }
        }
        self.control(slot, &mut control, buffer, [0x80, 6, 0, 2, 0, 0, 9, 0])?;
        let descriptor = unsafe { core::slice::from_raw_parts(buffer as *const u8, 9) };
        let length = u16::from_le_bytes([descriptor[2], descriptor[3]]);
        if descriptor[1] != 2 || !(9..=512).contains(&length) {
            return Err("unsupported USB configuration descriptor");
        }
        let [lo, hi] = length.to_le_bytes();
        self.control(slot, &mut control, buffer, [0x80, 6, 0, 2, 0, 0, lo, hi])?;
        let descriptor =
            unsafe { core::slice::from_raw_parts(buffer as *const u8, usize::from(length)) };
        let config = descriptor[5];
        let (kind, interface, address, max_packet, interval) = hid_endpoint(descriptor)?;
        self.control(slot, &mut control, buffer, [0, 9, config, 0, 0, 0, 0, 0])?;
        self.control(
            slot,
            &mut control,
            buffer,
            [0x21, 0x0b, 0, 0, interface, 0, 0, 0],
        )?;

        let dci = 2 * (address & 15) + 1;
        clear_page(input);
        write32(input + 4, 1 | (1 << dci));
        let slot_ctx = unsafe { read_volatile(output as *const [u32; 4]) };
        write32(
            input + stride,
            (slot_ctx[0] & 0x07ff_ffff) | (u32::from(dci) << 27),
        );
        write32(input + stride + 4, slot_ctx[1]);
        write32(input + stride + 8, slot_ctx[2]);
        let interval = if speed <= 2 {
            (u32::from(interval) * 8).ilog2().clamp(3, 10)
        } else {
            u32::from(interval).clamp(1, 16) - 1
        };
        endpoint_context(
            input + (usize::from(dci) + 1) * stride,
            ep_in,
            7,
            u32::from(max_packet),
            interval,
            u32::from(max_packet),
        );
        self.execute(Trb::new(12, input, 0, addressed))?;
        Ok(Endpoint {
            kind,
            slot,
            dci,
            bytes: max_packet,
            transfer: Ring::new(ep_in),
            buffer,
            pending: 0,
            port,
            connected: true,
        })
    }

    fn execute(&mut self, command: Trb) -> Result<Trb> {
        let at = self.command.push(command);
        self.registers.notify(0, 0);
        self.wait_event(COMMAND_EVENT, at, None)
    }

    fn control(&mut self, slot: u8, ring: &mut Ring, buffer: usize, setup: [u8; 8]) -> Result<()> {
        let length = u16::from_le_bytes([setup[6], setup[7]]);
        let in_data = length != 0;
        if in_data {
            clear_page(buffer);
        }
        let setup_trb = Trb::new(
            2,
            u64::from_le_bytes(setup) as usize,
            8,
            (1 << 6) | (if in_data { 3 << 16 } else { 0 }),
        );
        ring.push(setup_trb);
        if in_data {
            ring.push(Trb::new(3, buffer, u32::from(length), 1 << 16));
        }
        let at = ring.push(Trb::new(4, 0, 0, (1 << 5) | (u32::from(!in_data) << 16)));
        self.registers.notify(slot, 1);
        self.wait_event(TRANSFER_EVENT, at, Some(slot)).map(|_| ())
    }

    fn wait_event(&mut self, expected: u32, address: usize, slot: Option<u8>) -> Result<Trb> {
        let start = interrupts::ticks();
        let r = self.registers;
        loop {
            if let Some(event) = self.events.pop_event(r) {
                if event.kind() == expected
                    && (slot.is_some_and(|slot| event.slot() == slot)
                        || slot.is_none() && event.address() == address)
                {
                    return if event.address() == address
                        && matches!(event.code(), SUCCESS | SHORT_PACKET)
                    {
                        Ok(event)
                    } else {
                        Err("xHCI command or control transfer failed")
                    };
                }
            } else {
                interrupts::wait();
            }
            if interrupts::ticks().wrapping_sub(start) >= interrupts::FREQUENCY {
                return Err("xHCI command or control transfer timed out");
            }
        }
    }

    pub fn poll(&mut self) -> Option<Report> {
        let r = self.registers;
        for _ in 0..16 {
            let event = self.events.pop_event(r)?;
            if event.kind() != TRANSFER_EVENT {
                continue;
            }
            let Some(endpoint) = self
                .devices
                .iter_mut()
                .flatten()
                .find(|d| d.slot == event.slot() && d.dci == event.endpoint() && d.connected)
            else {
                continue;
            };
            if r.read(port_register(r, endpoint.port)) & 3 != 3
                || !matches!(event.code(), SUCCESS | SHORT_PACKET)
                || event.address() != endpoint.pending
            {
                endpoint.connected = false;
                continue;
            }
            let residual = event.0[2] & 0xff_ffff;
            let size = u32::from(endpoint.bytes)
                .checked_sub(residual)
                .unwrap_or_default();
            let report = match endpoint.kind {
                Kind::Keyboard if size >= 8 => Some(Report::Keyboard(unsafe {
                    read_volatile(endpoint.buffer as *const [u8; 8])
                })),
                Kind::Mouse if size >= 3 => Some(Report::Mouse(unsafe {
                    read_volatile(endpoint.buffer as *const [u8; 3])
                })),
                _ => None,
            };
            endpoint.queue(r);
            if report.is_some() {
                return report;
            }
        }
        None
    }
}

fn hid_endpoint(descriptor: &[u8]) -> Result<(Kind, u8, u8, u8, u8)> {
    let mut rest = descriptor;
    let mut interface = None;
    while rest.len() >= 2 {
        let len = usize::from(rest[0]);
        if len < 2 || len > rest.len() {
            break;
        }
        let item = &rest[..len];
        rest = &rest[len..];
        match item[1] {
            4 if len >= 9 => {
                interface = match (item[3], item[5], item[6], item[7]) {
                    (0, 3, 1, 1) => Some((Kind::Keyboard, item[2])),
                    (0, 3, 1, 2) => Some((Kind::Mouse, item[2])),
                    _ => None,
                };
            }
            5 if len >= 7 && item[2] & 0x8f > 0x80 && item[3] & 3 == 3 => {
                let bytes = u16::from_le_bytes([item[4], item[5]]);
                if let Some((kind, index)) = interface {
                    let minimum = if kind == Kind::Keyboard { 8 } else { 3 };
                    if (minimum..=64).contains(&bytes) && item[6] != 0 {
                        return Ok((kind, index, item[2], bytes as u8, item[6]));
                    }
                }
            }
            _ => {}
        }
    }
    Err("no supported boot keyboard or mouse interface")
}

fn endpoint_context(
    at: usize,
    ring: usize,
    endpoint_type: u32,
    packet: u32,
    interval: u32,
    avg: u32,
) {
    write32(at, interval << 16);
    write32(at + 4, (packet << 16) | (endpoint_type << 3) | (3 << 1));
    write64(at + 8, ring | 1);
    write32(
        at + 16,
        (if endpoint_type == 7 { packet << 16 } else { 0 }) | avg,
    );
}

fn port_register(r: Registers, port: u8) -> usize {
    r.op + 0x400 + (usize::from(port) - 1) * 16
}

fn write32(at: usize, value: u32) {
    unsafe { write_volatile(at as *mut u32, value) };
}

fn write64(at: usize, value: usize) {
    unsafe { write_volatile(at as *mut u64, value as u64) };
}

fn clear_page(at: usize) {
    unsafe { core::ptr::write_bytes(at as *mut u8, 0, PAGE) };
}
