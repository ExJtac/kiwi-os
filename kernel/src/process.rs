//! Small single-core scheduler. A process owns its address space, CPU state,
//! and one bounded mailbox. The initial raw-image ABI uses one code page,
//! one stack page, and register-only system calls through interrupt 0x80.
use crate::storage::MAX_FILE_BYTES;
use crate::x86::{
    interrupts::{self, FloatingPoint, Frame},
    memory::{self, AddressSpace, USER_ENTRY, USER_STACK},
};
use core::arch::global_asm;

const CAPACITY: usize = 4;
const YIELD: u64 = 0;
const SEND: u64 = 1;
const RECEIVE: u64 = 2;
const EXIT: u64 = 3;

#[derive(Clone, Copy)]
enum Running {
    Kernel,
    Reference(*mut Scheduler),
    Application(*mut Application),
}

static mut ACTIVE: Running = Running::Kernel;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Runnable,
    Exited(u64),
    Fault { vector: u64, error: u64 },
}

struct Task {
    space: AddressSpace,
    frame: Frame,
    fp: FloatingPoint,
    status: Status,
    inbox: Option<(usize, u64)>,
}

struct Scheduler {
    tasks: [Option<Task>; CAPACITY],
    running: usize,
    preemptions: u64,
}

impl Scheduler {
    fn new() -> Self {
        Self {
            tasks: [const { None }; CAPACITY],
            running: 0,
            preemptions: 0,
        }
    }

    fn spawn(&mut self, image: &[u8]) -> Option<usize> {
        let id = self.tasks.iter().position(Option::is_none)?;
        self.tasks[id] = Some(Task {
            space: AddressSpace::new(image)?,
            frame: Frame::user(USER_ENTRY, USER_STACK),
            fp: FloatingPoint::new(),
            status: Status::Runnable,
            inbox: None,
        });
        Some(id)
    }

    fn next(&self, from: usize) -> Option<usize> {
        (1..=CAPACITY)
            .map(|offset| (from + offset) % CAPACITY)
            .find(|&id| {
                self.tasks[id]
                    .as_ref()
                    .is_some_and(|task| task.status == Status::Runnable)
            })
    }

    fn run(&mut self) {
        interrupts::disable();
        let Some(first) = self.next(CAPACITY - 1) else {
            return;
        };
        self.running = first;
        // The kernel stack is suspended while this pointer is live. Only
        // interrupt gates enter the scheduler, with interrupts masked.
        unsafe { ACTIVE = Running::Reference(self) };
        let task = self.tasks[first].as_ref().unwrap();
        unsafe {
            memory::activate(task.space.root());
            interrupts::kiwi_run_user(&task.frame, &task.fp);
            ACTIVE = Running::Kernel;
        }
    }

    fn event(&mut self, frame: &mut Frame, fp: &mut FloatingPoint) -> bool {
        let id = self.running;
        match frame.vector {
            interrupts::CLOCK => {
                self.preemptions += 1;
            }
            interrupts::SYSCALL => {
                if !self.syscall(id, frame) {
                    return true;
                }
            }
            vector => {
                self.tasks[id].as_mut().unwrap().status = Status::Fault {
                    vector,
                    error: frame.error,
                };
            }
        }
        let old = self.tasks[id].as_mut().unwrap();
        old.frame = *frame;
        old.fp = *fp;
        let Some(next) = self.next(id) else {
            unsafe { memory::restore_kernel() };
            return false;
        };
        self.running = next;
        let task = self.tasks[next].as_ref().unwrap();
        *frame = task.frame;
        *fp = task.fp;
        if id != next {
            unsafe { memory::activate(task.space.root()) };
        }
        true
    }

    /// Return true when the caller gives up its time slice.
    fn syscall(&mut self, sender: usize, frame: &mut Frame) -> bool {
        match frame.rax {
            YIELD => {
                frame.rax = 0;
                true
            }
            SEND => {
                let recipient = frame.rdi as usize;
                let target = self.tasks.get_mut(recipient).and_then(Option::as_mut);
                let delivered = target.is_some_and(|target| {
                    if target.status != Status::Runnable || target.inbox.is_some() {
                        return false;
                    }
                    target.inbox = Some((sender, frame.rsi));
                    true
                });
                frame.rax = u64::from(delivered);
                false
            }
            RECEIVE => {
                let message = self.tasks[sender].as_mut().unwrap().inbox.take();
                frame.rdx = u64::from(message.is_some());
                if let Some((from, value)) = message {
                    frame.rdi = from as u64;
                    frame.rax = value;
                }
                false
            }
            EXIT => {
                self.tasks[sender].as_mut().unwrap().status = Status::Exited(frame.rdi);
                true
            }
            _ => {
                frame.rax = u64::MAX;
                false
            }
        }
    }
}

pub fn dispatch(frame: &mut Frame, fp: &mut FloatingPoint) -> bool {
    // Only the boot CPU can switch active tasks. Every entry into dispatch
    // comes through an interrupt gate while kernel interrupts are masked.
    unsafe {
        match ACTIVE {
            Running::Reference(scheduler) => (&mut *scheduler).event(frame, fp),
            Running::Application(process) => (&mut *process).event(frame, fp),
            Running::Kernel => crate::fail("user interrupt without an active process"),
        }
    }
}

const REQUEST: u64 = 16;
const READ_BYTE: u64 = 17;
const REPORT: u64 = 18;
const MAX_SLICES: u8 = 30;
const UNAVAILABLE: u64 = u64::MAX;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AppEvent {
    Ready,
    Request(u64),
    #[cfg(feature = "linux-xedit")]
    Save,
    Report(u64),
    Finished(u64),
    Fault,
    TimedOut,
}

// Kiwi has no heap, so the Linux process state lives inline in its slot.
#[allow(clippy::large_enum_variant)]
enum Space {
    Kiwi(AddressSpace),
    #[cfg(feature = "linux-pilot")]
    Linux(crate::linux::Process),
}

impl Space {
    fn root(&self) -> usize {
        match self {
            Self::Kiwi(space) => space.root(),
            #[cfg(feature = "linux-pilot")]
            Self::Linux(process) => process.root(),
        }
    }
}

pub struct Application {
    space: Space,
    frame: Frame,
    fp: FloatingPoint,
    state: AppEvent,
    file: [u8; MAX_FILE_BYTES],
    granted: Option<usize>,
    slices: u8,
}

impl Application {
    pub fn new(image: &[u8]) -> Option<Self> {
        Some(Self::with_space(
            Space::Kiwi(AddressSpace::new(image)?),
            Frame::user(USER_ENTRY, USER_STACK),
            AppEvent::Ready,
        ))
    }

    #[cfg(feature = "linux-pilot")]
    pub fn busybox() -> Result<(Self, crate::package::Identity), &'static str> {
        let (process, frame, identity) = crate::linux::Process::busybox()?;
        Ok((
            Self::with_space(Space::Linux(process), frame, AppEvent::Request(1)),
            identity,
        ))
    }

    #[cfg(feature = "linux-xedit")]
    pub fn xedit() -> Result<(Self, crate::package::Identity), &'static str> {
        let (process, frame, identity) = crate::linux::Process::xedit()?;
        Ok((
            Self::with_space(Space::Linux(process), frame, AppEvent::Request(1)),
            identity,
        ))
    }

    #[cfg(feature = "linux-xedit")]
    pub fn save_data(&self) -> Option<(&[u8], &[u8])> {
        let original = &self.file[..self.granted?];
        Some((original, self.graphical()?.pending_save()?))
    }

    #[cfg(feature = "linux-xedit")]
    pub fn finish_save(&mut self, allowed: bool) {
        if self.state != AppEvent::Save {
            return;
        }
        let Space::Linux(process) = &mut self.space else {
            return;
        };
        let Some(graphical) = process.graphical_mut() else {
            return;
        };
        if allowed {
            if let Some(bytes) = graphical.pending_save() {
                self.file.fill(0);
                self.file[..bytes.len()].copy_from_slice(bytes);
                self.granted = Some(bytes.len());
            }
        }
        graphical.finish_save();
        self.frame.rax = if allowed { 0 } else { (-13i64) as u64 };
        self.state = AppEvent::Ready;
    }

    #[cfg(feature = "linux-xedit-probe")]
    pub fn fault_graphical_fixture(&mut self) -> bool {
        if !self.graphical().is_some_and(|session| session.visible())
            || self.state != AppEvent::Ready
        {
            return false;
        }
        // The real Xedit address space has an unmapped guard at this address.
        self.frame.rip = USER_ENTRY;
        true
    }

    #[cfg(feature = "linux-xedit")]
    pub fn graphical(&self) -> Option<&crate::linux::Graphical> {
        let Space::Linux(process) = &self.space else {
            return None;
        };
        process.graphical()
    }

    #[cfg(feature = "linux-xedit")]
    pub fn graphical_mut(&mut self) -> Option<&mut crate::linux::Graphical> {
        let Space::Linux(process) = &mut self.space else {
            return None;
        };
        process.graphical_mut()
    }

    #[cfg(feature = "linux-pilot-probe")]
    pub fn linux_fault_fixture() -> Result<Self, &'static str> {
        let (process, frame) = crate::linux::Process::fault_fixture()?;
        Ok(Self::with_space(
            Space::Linux(process),
            frame,
            AppEvent::Ready,
        ))
    }

    fn with_space(space: Space, frame: Frame, state: AppEvent) -> Self {
        Self {
            space,
            frame,
            state,
            fp: FloatingPoint::new(),
            file: [0; MAX_FILE_BYTES],
            granted: None,
            slices: 0,
        }
    }

    pub fn run(&mut self) -> AppEvent {
        if self.state != AppEvent::Ready {
            return self.state;
        }
        interrupts::disable();
        // The shell owns this Application for the entire synchronous slice.
        // Any return from the user task restores the kernel page table first.
        unsafe {
            #[cfg(feature = "linux-pilot")]
            if let Space::Linux(process) = &self.space {
                crate::linux::set_fs(process.fs());
            }
            ACTIVE = Running::Application(self);
            memory::activate(self.space.root());
            interrupts::kiwi_run_user(&self.frame, &self.fp);
            #[cfg(feature = "linux-pilot")]
            if matches!(self.space, Space::Linux(_)) {
                crate::linux::set_fs(0);
            }
            ACTIVE = Running::Kernel;
        }
        interrupts::enable();
        self.state
    }

    pub fn reply(&mut self, contents: Option<&[u8]>) {
        if !matches!(self.state, AppEvent::Request(_)) {
            return;
        }
        self.file.fill(0);
        self.granted = None;
        if matches!(self.state, AppEvent::Request(1)) {
            if let Some(contents) = contents.filter(|bytes| bytes.len() <= self.file.len()) {
                self.file[..contents.len()].copy_from_slice(contents);
                self.granted = Some(contents.len());
            }
        }
        self.frame.rax = self.granted.map_or(UNAVAILABLE, |length| length as u64);
        self.state = AppEvent::Ready;
    }

    fn event(&mut self, frame: &mut Frame, fp: &mut FloatingPoint) -> bool {
        #[cfg(feature = "linux-pilot")]
        if frame.vector != interrupts::CLOCK {
            if let Space::Linux(process) = &mut self.space {
                let input = self.granted.map(|length| &self.file[..length]);
                let Some(next) = process.dispatch(frame, input) else {
                    return true;
                };
                #[cfg(feature = "linux-xedit")]
                if matches!(next, AppEvent::Ready) {
                    self.slices = 0;
                }
                return self.finish_slice(frame, fp, next);
            }
        }
        let next = match frame.vector {
            interrupts::CLOCK => {
                self.slices += 1;
                #[cfg(feature = "linux-xedit")]
                let limit = if matches!(&self.space, Space::Linux(process) if process.graphical().is_some())
                {
                    200
                } else {
                    MAX_SLICES
                };
                #[cfg(not(feature = "linux-xedit"))]
                let limit = MAX_SLICES;
                if self.slices >= limit {
                    #[cfg(feature = "linux-xedit-probe")]
                    {
                        crate::serial::write("Kiwi OS: app timeout address ");
                        crate::serial::decimal(frame.rip);
                        crate::serial::line("");
                    }
                    AppEvent::TimedOut
                } else {
                    AppEvent::Ready
                }
            }
            interrupts::SYSCALL => match frame.rax {
                REQUEST => {
                    self.file.fill(0);
                    self.granted = None;
                    AppEvent::Request(frame.rdi)
                }
                READ_BYTE => {
                    frame.rax = self
                        .granted
                        .filter(|length| frame.rdi < *length as u64)
                        .map_or(UNAVAILABLE, |_| u64::from(self.file[frame.rdi as usize]));
                    return true;
                }
                REPORT => {
                    frame.rax = 0;
                    AppEvent::Report(frame.rdi)
                }
                EXIT => AppEvent::Finished(frame.rdi),
                _ => {
                    // Reference IPC and every other kernel service are private.
                    frame.rax = UNAVAILABLE;
                    return true;
                }
            },
            _ => AppEvent::Fault,
        };
        self.finish_slice(frame, fp, next)
    }

    fn finish_slice(&mut self, frame: &Frame, fp: &FloatingPoint, next: AppEvent) -> bool {
        self.state = next;
        self.frame = *frame;
        self.fp = *fp;
        unsafe { memory::restore_kernel() };
        false
    }
}

// These tiny reference programs exercise the same ABI as future native
// applications. The receiving process cannot progress until timer preemption.
global_asm!(
    ".text",
    ".globl kiwi_receiver, kiwi_receiver_end, kiwi_sender, kiwi_sender_end",
    "kiwi_receiver:",
    "mov qword ptr [rsp - 8], 117",
    "1:",
    "mov eax, 2",
    "int 0x80",
    "test rdx, rdx",
    "jz 1b",
    "cmp rdi, 1",
    "jne 2f",
    "cmp rax, 42",
    "jne 2f",
    "cmp qword ptr [rsp - 8], 117",
    "jne 2f",
    "mov edi, 23",
    "jmp 3f",
    "2:",
    "mov edi, 1",
    "3:",
    "mov eax, 3",
    "int 0x80",
    "ud2",
    "kiwi_receiver_end:",
    "kiwi_sender:",
    "cmp qword ptr [rsp - 8], 0",
    "jne 4f",
    "xor edi, edi",
    "mov esi, 42",
    "mov eax, 1",
    "int 0x80",
    "cmp rax, 1",
    "jne 4f",
    "mov eax, 0x100000",
    "mov al, [rax]",
    "4:",
    "mov edi, 2",
    "mov eax, 3",
    "int 0x80",
    "ud2",
    "kiwi_sender_end:",
);
extern "C" {
    static kiwi_receiver: u8;
    static kiwi_receiver_end: u8;
    static kiwi_sender: u8;
    static kiwi_sender_end: u8;
}

/// Run one reference task alone. Return the exception that stopped it, or
/// `None` if it exited or could not start.
pub fn fault_vector(image: &[u8]) -> Option<u64> {
    let mut scheduler = Scheduler::new();
    let id = scheduler.spawn(image)?;
    scheduler.run();
    match scheduler.tasks[id].as_ref()?.status {
        Status::Fault { vector, .. } => Some(vector),
        _ => None,
    }
}

pub fn verify() -> Result<(), &'static str> {
    let mut scheduler = Scheduler::new();
    unsafe {
        for (start, end) in [
            (
                core::ptr::addr_of!(kiwi_receiver),
                core::ptr::addr_of!(kiwi_receiver_end),
            ),
            (
                core::ptr::addr_of!(kiwi_sender),
                core::ptr::addr_of!(kiwi_sender_end),
            ),
        ] {
            let image = core::slice::from_raw_parts(start, end as usize - start as usize);
            scheduler
                .spawn(image)
                .ok_or("could not load the reference process")?;
        }
    }
    scheduler.run();
    let receiver = scheduler.tasks[0].as_ref().unwrap().status;
    let sender = scheduler.tasks[1].as_ref().unwrap().status;
    // Page-fault bits P=1 and U/S=1 prove rejection of a ring-3 read of a
    // present supervisor page. The surviving process verifies its own stack.
    if scheduler.preemptions == 0
        || receiver != Status::Exited(23)
        || !matches!(sender, Status::Fault { vector: 14, error } if error & 7 == 5)
    {
        return Err("preemption, IPC, or user memory isolation failed");
    }
    Ok(())
}
