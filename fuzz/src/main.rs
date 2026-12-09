//! Fuzz the Kiwi kernel parsers on the build host.
//!
//! Each target compiles the kernel's own source file and calls the same
//! function the kernel calls. See `engine.rs` for what a run can and cannot
//! find.
mod engine;
mod targets;

// The kernel's own source files, compiled for the build host. They name each
// other through `crate::`, so they sit at the root of this crate as well.
#[allow(dead_code)]
#[path = "../../kernel/src/disk.rs"]
mod disk;
#[allow(dead_code)]
#[path = "../../kernel/src/linux/elf.rs"]
mod elf;
#[allow(dead_code)]
#[path = "../../kernel/src/headless.rs"]
mod headless;
#[allow(dead_code)]
#[path = "../../kernel/src/input.rs"]
mod input;
#[allow(dead_code)]
#[path = "../../kernel/src/keyboard.rs"]
mod keyboard;
#[allow(dead_code)]
#[path = "../../kernel/src/installer/layout.rs"]
mod layout;
#[allow(dead_code)]
#[path = "../../kernel/src/net.rs"]
mod net;
#[allow(dead_code)]
#[path = "../../kernel/src/package.rs"]
mod package;
#[cfg(target_arch = "x86_64")]
#[allow(dead_code)]
#[path = "../../kernel/src/privacy.rs"]
mod privacy;
#[allow(dead_code)]
#[path = "../../kernel/src/storage/mod.rs"]
mod storage;
#[allow(dead_code)]
#[path = "../../kernel/src/usb/mod.rs"]
mod usb;
#[allow(dead_code)]
#[path = "../../kernel/src/video.rs"]
mod video;
#[allow(dead_code)]
#[path = "../../kernel/src/linux/graphical/x11.rs"]
mod x11;

// Host stand-ins for what those files call below them.
mod desktop;
mod image_host;
mod serial;
mod virtio;
mod x86;

/// `privacy.rs` names the process type only to start its example program.
#[cfg(target_arch = "x86_64")]
mod process {
    pub struct Application;

    impl Application {
        pub fn new(_image: &[u8]) -> Option<Self> {
            None
        }
    }
}

/// The installer names the sector size through its own crate root.
use disk::SECTOR;

use engine::{execute, fuzz, Failure, Target};
use std::{
    env, fs,
    path::PathBuf,
    process::ExitCode,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const USAGE: &str = "\
Usage: kiwi-fuzz [options]
  --list               Name each target and the kernel code it covers
  --target NAME        Fuzz one target. Give it again for more.
  --iterations N       Inputs for each target (default 200000)
  --seed N|random      Start of the mutation sequence (default 1)
  --stall SECONDS      Longest time one input may take (default 10)
  --artifacts DIR      Where to save a failing input (default fuzz-failures)
  --replay FILE        Run one saved input against its --target";

struct Options {
    targets: Vec<&'static Target>,
    iterations: u64,
    seed: u64,
    stall: Duration,
    artifacts: PathBuf,
    replay: Option<PathBuf>,
    list: bool,
}

fn options() -> Result<Options, String> {
    let mut parsed = Options {
        targets: Vec::new(),
        iterations: 200_000,
        seed: 1,
        stall: Duration::from_secs(10),
        artifacts: PathBuf::from("fuzz-failures"),
        replay: None,
        list: false,
    };
    let mut arguments = env::args().skip(1);
    while let Some(flag) = arguments.next() {
        if flag == "--list" {
            parsed.list = true;
            continue;
        }
        let value = arguments
            .next()
            .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))?;
        let number = || {
            value
                .parse::<u64>()
                .map_err(|_| format!("{flag} needs a whole number"))
        };
        match flag.as_str() {
            "--target" => parsed.targets.push(
                targets::ALL
                    .iter()
                    .find(|target| target.name == value)
                    .ok_or_else(|| format!("Unknown target {value}. Use --list."))?,
            ),
            "--iterations" => parsed.iterations = number()?,
            "--seed" if value == "random" => {
                parsed.seed = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(1, |time| time.as_nanos() as u64);
            }
            "--seed" => parsed.seed = number()?,
            "--stall" => parsed.stall = Duration::from_secs(number()?.max(1)),
            "--artifacts" => parsed.artifacts = PathBuf::from(value),
            "--replay" => parsed.replay = Some(PathBuf::from(value)),
            _ => return Err(format!("Unknown option {flag}\n{USAGE}")),
        }
    }
    if parsed.targets.is_empty() {
        parsed.targets = targets::ALL.iter().collect();
    }
    Ok(parsed)
}

fn save(failure: &Failure, options: &Options) {
    let path = options.artifacts.join(format!("{}.bin", failure.target));
    let saved = fs::create_dir_all(&options.artifacts)
        .and_then(|()| fs::write(&path, &failure.input))
        .is_ok();
    eprintln!(
        "FAIL: {} at input {} of seed {}: {}",
        failure.target, failure.iteration, options.seed, failure.reason
    );
    let shown = &failure.input[..failure.input.len().min(256)];
    let hex: String = shown.iter().map(|byte| format!("{byte:02x}")).collect();
    eprintln!(
        "Input, {} bytes{}: {hex}",
        failure.input.len(),
        if shown.len() < failure.input.len() {
            ", first 256 shown"
        } else {
            ""
        }
    );
    if saved {
        eprintln!(
            "Saved the input. Run it again with: --target {} --replay {}",
            failure.target,
            path.display()
        );
    }
}

/// The stand-ins repeat a few kernel constants. Stop when the kernel has
/// changed one, so a target never tests against a stale limit.
fn stand_ins_match_kernel() {
    let copied = [
        (
            include_str!("../../kernel/src/x86/memory.rs"),
            "pub const PAGE: usize = 4096;",
        ),
        (
            include_str!("../../kernel/src/x86/memory.rs"),
            "pub const IDENTITY_END: usize = 1 << 32;",
        ),
        (
            include_str!("../../kernel/src/x86/interrupts.rs"),
            "pub const FREQUENCY: u64 = 100;",
        ),
        (
            include_str!("../../kernel/src/virtio/net.rs"),
            "pub const FRAME_MAX: usize = 1514;",
        ),
        (
            include_str!("../../kernel/src/linux/graphical/x11.rs"),
            "const QUEUE: usize = 32 * 1024;",
        ),
        (
            include_str!("../../kernel/src/x86/memory/linux.rs"),
            "pub const ELF_WINDOW: Range<usize> = 0x40_0000..0x60_0000;",
        ),
    ];
    for (source, line) in copied {
        assert!(
            source.contains(line),
            "the kernel no longer has `{line}`. Update the stand-in."
        );
    }
}

fn main() -> ExitCode {
    stand_ins_match_kernel();
    let options = match options() {
        Ok(options) => options,
        Err(reason) => {
            eprintln!("{reason}");
            return ExitCode::from(2);
        }
    };
    if options.list {
        for target in targets::ALL {
            println!("{:<22} {}", target.name, target.covers);
        }
        return ExitCode::SUCCESS;
    }
    if let Some(file) = &options.replay {
        let [target] = options.targets[..] else {
            eprintln!("--replay needs exactly one --target");
            return ExitCode::from(2);
        };
        let input = match fs::read(file) {
            Ok(input) => input,
            Err(error) => {
                eprintln!("Cannot read {}: {error}", file.display());
                return ExitCode::from(2);
            }
        };
        return match execute(target, &input) {
            Ok(class) => {
                println!("{}: no failure, result class {class:#x}", target.name);
                ExitCode::SUCCESS
            }
            Err(reason) => {
                eprintln!("FAIL: {}: {reason}", target.name);
                ExitCode::FAILURE
            }
        };
    }
    println!(
        "Seed {}. {} inputs for each of {} targets.",
        options.seed,
        options.iterations,
        options.targets.len()
    );
    let mut total = 0;
    for target in &options.targets {
        match fuzz(target, options.seed, options.iterations, options.stall) {
            Ok(report) => {
                total += report.iterations;
                println!(
                    "ok   {:<22} {:>6} result classes, {:>4} inputs kept, {:.1} s",
                    target.name,
                    report.classes,
                    report.corpus,
                    report.elapsed.as_secs_f32()
                );
            }
            Err(failure) => {
                save(&failure, &options);
                // A stalled parser still holds its thread. Leave now.
                std::process::exit(1);
            }
        }
    }
    println!(
        "PASS: {total} mutated inputs across {} parser targets, no panic, overflow or stall",
        options.targets.len()
    );
    ExitCode::SUCCESS
}
