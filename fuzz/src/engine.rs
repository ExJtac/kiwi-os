//! Seeded mutation fuzzing with result-class feedback.
//!
//! This engine does not measure code coverage. It mutates valid samples, runs
//! the parser, and keeps an input when the parser reports a result class it
//! has not reported before. A run is a pure function of the seed, so the same
//! seed finds the same failure again.
//!
//! It reports a panic, an arithmetic overflow, a failed assertion and a parser
//! that stops making progress. It cannot see a silent out-of-bounds access in
//! `unsafe` code that does not crash the host process.
use std::{
    any::Any,
    collections::HashSet,
    panic::{self, AssertUnwindSafe},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

/// One parser entry point and the samples that reach its deeper branches.
pub struct Target {
    pub name: &'static str,
    /// The kernel code under test and who controls its input.
    pub covers: &'static str,
    pub seeds: fn() -> Vec<Vec<u8>>,
    /// Run the parser. The returned number names the class of the result,
    /// for example one value for each error. It must not depend on anything
    /// but the input.
    pub run: fn(&[u8]) -> u64,
    /// Longest input the kernel can hand to this parser.
    pub limit: usize,
}

pub struct Failure {
    pub target: &'static str,
    pub iteration: u64,
    pub reason: String,
    pub input: Vec<u8>,
}

pub struct Report {
    pub iterations: u64,
    pub classes: usize,
    pub corpus: usize,
    pub elapsed: Duration,
}

/// SplitMix64. Small, fast and good enough to choose mutations.
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    /// A number below `bound`. `bound` must not be zero.
    pub fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

/// Fold a name into a seed so each target draws a different sequence.
pub fn mix(seed: u64, name: &str) -> u64 {
    name.bytes()
        .fold(seed ^ 0xcbf2_9ce4_8422_2325, |state, byte| {
            (state ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        })
}

/// Values that sit on the edges parsers get wrong.
const EDGES: [u64; 20] = [
    0,
    1,
    2,
    7,
    8,
    0x7f,
    0x80,
    0xff,
    0x100,
    0x1ff,
    0x200,
    0xfff,
    0x1000,
    0x7fff,
    0x8000,
    0xffff,
    0x7fff_ffff,
    0x8000_0000,
    0xffff_ffff,
    u64::MAX,
];

fn write(input: &mut [u8], random: &mut Random, value: u64) {
    let width = [1, 2, 4, 8][random.below(4)].min(input.len());
    let at = random.below(input.len() - width + 1);
    let bytes = if random.below(4) == 0 {
        value.to_be_bytes()[8 - width..].to_vec()
    } else {
        value.to_le_bytes()[..width].to_vec()
    };
    input[at..at + width].copy_from_slice(&bytes);
}

fn read(input: &[u8], at: usize, width: usize) -> u64 {
    let mut bytes = [0; 8];
    bytes[..width].copy_from_slice(&input[at..at + width]);
    u64::from_le_bytes(bytes)
}

fn mutate_once(input: &mut Vec<u8>, corpus: &[Vec<u8>], random: &mut Random, limit: usize) {
    if input.is_empty() {
        let length = 1 + random.below(limit.clamp(1, 64));
        input.extend((0..length).map(|_| random.next() as u8));
        return;
    }
    match random.below(13) {
        0 => {
            let at = random.below(input.len());
            input[at] ^= 1 << random.below(8);
        }
        1 => {
            let at = random.below(input.len());
            input[at] = random.next() as u8;
        }
        2 | 3 => {
            let edge = EDGES[random.below(EDGES.len())];
            write(input, random, edge);
        }
        4 => {
            // Step a little-endian field up or down by a small amount.
            let width = [1, 2, 4, 8][random.below(4)].min(input.len());
            let at = random.below(input.len() - width + 1);
            let step = 1 + random.below(16) as u64;
            let value = read(input, at, width);
            let value = if random.below(2) == 0 {
                value.wrapping_add(step)
            } else {
                value.wrapping_sub(step)
            };
            input[at..at + width].copy_from_slice(&value.to_le_bytes()[..width]);
        }
        5 => {
            let at = random.below(input.len());
            let length = 1 + random.below((input.len() - at).min(64));
            input.drain(at..at + length);
        }
        6 => {
            let at = random.below(input.len() + 1);
            let length = 1 + random.below(32);
            let fill = random.next() as u8;
            let random_fill = random.below(2) == 0;
            let block: Vec<u8> = (0..length)
                .map(|_| {
                    if random_fill {
                        random.next() as u8
                    } else {
                        fill
                    }
                })
                .collect();
            input.splice(at..at, block);
        }
        7 => {
            // Repeat a block. Repeated records and nested lengths start here.
            let from = random.below(input.len());
            let length = 1 + random.below((input.len() - from).min(64));
            let block = input[from..from + length].to_vec();
            let at = random.below(input.len() + 1);
            input.splice(at..at, block);
        }
        8 => {
            let from = random.below(input.len());
            let length = 1 + random.below((input.len() - from).min(64));
            let block = input[from..from + length].to_vec();
            let at = random.below(input.len() - length + 1);
            input[at..at + length].copy_from_slice(&block);
        }
        9 => {
            // Join the head of this input to the tail of another sample.
            let other = &corpus[random.below(corpus.len())];
            if !other.is_empty() {
                let cut = random.below(input.len() + 1);
                let from = random.below(other.len());
                input.truncate(cut);
                input.extend_from_slice(&other[from..]);
            }
        }
        10 => input.truncate(random.below(input.len() + 1)),
        11 => {
            let at = random.below(input.len());
            let length = 1 + random.below((input.len() - at).min(32));
            let fill = [0, 0xff, 0x20, random.next() as u8][random.below(4)];
            input[at..at + length].fill(fill);
        }
        _ => {
            // Swap two bytes. Reordered records and transposed digits.
            let first = random.below(input.len());
            let second = random.below(input.len());
            input.swap(first, second);
        }
    }
    input.truncate(limit);
}

fn message(payload: Box<dyn Any + Send>) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "panic without a message".to_string()
    }
}

/// Run one input and return its result class, or the reason it failed.
pub fn execute(target: &Target, input: &[u8]) -> Result<u64, String> {
    static LOCATION: Mutex<String> = Mutex::new(String::new());
    panic::set_hook(Box::new(|info| {
        if let (Some(location), Ok(mut slot)) = (info.location(), LOCATION.lock()) {
            *slot = format!("{}:{}", location.file(), location.line());
        }
    }));
    let result = panic::catch_unwind(AssertUnwindSafe(|| (target.run)(input)));
    let _ = panic::take_hook();
    result.map_err(|payload| {
        let location = LOCATION.lock().map(|slot| slot.clone()).unwrap_or_default();
        format!("panic at {location}: {}", message(payload))
    })
}

/// Fuzz one target for `iterations` inputs. A parser that takes longer than
/// `stall` on one input counts as a failure.
pub fn fuzz(
    target: &'static Target,
    seed: u64,
    iterations: u64,
    stall: Duration,
) -> Result<Report, Failure> {
    let started = Instant::now();
    let progress = Arc::new(AtomicU64::new(0));
    let current = Arc::new(Mutex::new(Vec::new()));
    let worker = {
        let (progress, current) = (Arc::clone(&progress), Arc::clone(&current));
        thread::spawn(move || work(target, seed, iterations, &progress, &current))
    };
    let mut seen = (0, Instant::now());
    while !worker.is_finished() {
        thread::sleep(Duration::from_millis(20));
        let now = progress.load(Ordering::Relaxed);
        if now != seen.0 {
            seen = (now, Instant::now());
        } else if seen.1.elapsed() > stall {
            // The worker cannot be stopped. The caller reports and exits.
            return Err(Failure {
                target: target.name,
                iteration: now,
                reason: format!("no result within {} seconds", stall.as_secs()),
                input: current
                    .lock()
                    .map(|input| input.clone())
                    .unwrap_or_default(),
            });
        }
    }
    let (classes, corpus) = worker.join().map_err(|payload| Failure {
        target: target.name,
        iteration: progress.load(Ordering::Relaxed),
        reason: format!("the fuzz engine failed: {}", message(payload)),
        input: Vec::new(),
    })??;
    Ok(Report {
        iterations,
        classes,
        corpus,
        elapsed: started.elapsed(),
    })
}

fn work(
    target: &'static Target,
    seed: u64,
    iterations: u64,
    progress: &AtomicU64,
    current: &Mutex<Vec<u8>>,
) -> Result<(usize, usize), Failure> {
    const CORPUS: usize = 512;
    let mut random = Random::new(mix(seed, target.name));
    let mut corpus = (target.seeds)();
    assert!(!corpus.is_empty(), "{} has no seed input", target.name);
    let mut classes = HashSet::new();
    let attempt = |input: &[u8], iteration: u64| {
        if let Ok(mut slot) = current.lock() {
            slot.clear();
            slot.extend_from_slice(input);
        }
        let outcome = execute(target, input).map_err(|reason| Failure {
            target: target.name,
            iteration,
            reason,
            input: input.to_vec(),
        });
        progress.fetch_add(1, Ordering::Relaxed);
        outcome
    };
    // A seed that fails is a broken harness or a real fault. Either way stop.
    for seed_input in &corpus {
        classes.insert(attempt(seed_input, 0)?);
    }
    for iteration in 1..=iterations {
        let mut input = if random.below(64) == 0 {
            let length = random.below(target.limit.min(4096) + 1);
            (0..length).map(|_| random.next() as u8).collect()
        } else {
            corpus[random.below(corpus.len())].clone()
        };
        for _ in 0..1 + random.below(6) {
            mutate_once(&mut input, &corpus, &mut random, target.limit);
        }
        if classes.insert(attempt(&input, iteration)?) && corpus.len() < CORPUS {
            corpus.push(input);
        }
    }
    Ok((classes.len(), corpus.len()))
}
