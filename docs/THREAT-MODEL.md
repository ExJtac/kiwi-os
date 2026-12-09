# Kiwi OS threat model

This document states what Kiwi OS 0.2.0 defends, against whom, how each defense is checked, and what stays open. It describes the x86-64 source build on QEMU Q35 with OVMF. The ARM64 build is a boot preview and has none of these defenses.

Kiwi is a preview. Do not use it to protect data that matters.

## What Kiwi protects

1. **The kernel.** No program, file, device or network peer may run code in the kernel, read kernel memory or change it.
2. **Your files.** An app reads a file on the Kiwi volume only after you allow that app to read that file. An app never writes a file without a prompt.
3. **The boot chain.** With Secure Boot enforced and your key enrolled, the firmware starts only a kernel that you signed. The recovery selector starts only a release that carries a valid release signature.
4. **App identity.** Kiwi runs a native app only when its package carries a valid Ed25519 signature from the trusted app key.
5. **Quiet startup.** The standard image writes no disk and sends no network traffic at startup.

## What Kiwi trusts

Kiwi cannot defend against a fault in any of these.

- The CPU and the UEFI firmware. Firmware runs before Kiwi and hands over the memory map, the framebuffer and the Secure Boot state.
- The machine owner and the owner's Secure Boot key, release key and app signing key.
- The build host, the Rust toolchain, and the pinned `ed25519-dalek` and `sha2` libraries.
- The kernel image itself. The kernel reads its own PE section table and relocation table at boot. Under Secure Boot the firmware checks the image before it runs. Without Secure Boot nothing checks it.
- The contents of the Kiwi volume, for saved privacy choices and the enrolled setup key. See "Raw disk access" below.

## Attackers and entry points

Each row names one way in, what stands in the way and how the project checks it. The fuzz targets are in [`fuzz/`](../fuzz). The tests are in [`tests/`](../tests).

| Attacker | Controls | Defense | Check |
| --- | --- | --- | --- |
| A native app | Its own code in ring 3, the `int 0x80` calls | Private address space with one code page and one non-executable stack page. Four services. File reads go through the broker and need your consent. No device, network, clipboard or write access. SMEP, SMAP and UMIP stop the kernel from running or reading app memory by mistake | `tests/boot.py`, `tests/private_apps.py`, the per-boot protection proof |
| An unsigned or changed app package | A file on the Kiwi volume | The Ed25519 signature is checked on startup, before each run, on request and every 24 hours of uptime. Declared capabilities are part of the signed header | `package` fuzz target, `tests/private_apps.py` |
| A Linux pilot program | Its own code in ring 3, a small set of Linux system calls, an X11 byte stream | The pilot is off in the standard image. The program gets a fixed argument list, a snapshot of one approved file and no ambient file or network calls. A fault ends the program and leaves the desktop running | `elf` and `x11` fuzz targets, `tests/linux_pilot.py`, `tests/linux_xedit.py` |
| A crafted disk | Every sector of any attached drive | GPT header and table checksums and partition extents are checked before use. File records carry a checksum and a generation number. The installer refuses a drive whose layout it does not understand and changes nothing | `storage`, `installer`, `sheets`, `privacy` and `text` fuzz targets, `tests/section1.py`, `tests/install.py` |
| A network peer | Ethernet frames on the link | The network stack is in the lab build only. It answers ARP and accepts IPv4 UDP from one configured peer address and port. It checks lengths and checksums before it reads a field. The standard image sends and accepts nothing | `net` fuzz target, `tests/section1.py` |
| A USB or PS/2 device | Descriptors, reports, scan codes | The USB driver accepts only a boot-protocol keyboard or mouse and checks each descriptor length. A device can type and click. Nothing stops that: a keyboard is trusted to be a keyboard | `usb-hid` and `ps2` fuzz targets, `tests/physical.py` |
| Someone at the serial port | The serial line of a machine with no framebuffer | The setup console accepts a few fixed commands and one `ssh-ed25519` public key line. It writes the key only on an explicit command. Whoever holds the serial line can enroll a key. Remote login does not exist yet, so the key grants nothing today | `serial-setup` fuzz target |
| Someone who changes the boot media | The files on the EFI partition | With Secure Boot enforced, the firmware refuses an unsigned kernel, a kernel signed with another key and a signed kernel changed after signing. The recovery selector refuses a release changed after its manifest was sealed and falls back to the known-good release | `tests/secure_boot.py`, `tests/system_integrity.py` |

## Kernel self-protection

These defenses limit what a kernel bug gives an attacker. Each boot tests them and stops if a test fails.

- **No page is both writable and executable.** The kernel maps its code read-only and executable, its constants read-only, and its data and all other memory writable and non-executable. A kernel image with a writable code section stops the boot. Page zero is unmapped.
- **SMEP, SMAP and UMIP** are on when the CPU has them. Interrupt entry clears the flag that suspends SMAP. On a CPU without them the boot continues and the boot log says which are missing.
- **The kernel runs at a random address.** The loader moves the kernel to a random page below 4 GiB and erases the firmware's copy.
- **Each kernel stack has a guard page.** The main stack, the interrupt stack and the fault stack are separate. An overflow stops the kernel with `kernel stack overflow` and does not write over other memory.
- **Arithmetic and bounds.** The kernel is Rust. Slice indexing is checked. A failed check stops the kernel. It does not continue with bad state.

## Known gaps

These are open. Each one is a real limit of this version.

- **Identity map.** All physical memory below 4 GiB is mapped at its own address in the kernel. The random kernel address hides kernel code and data. It does not hide other memory.
- **Predictable frame allocator.** Frames are handed out in address order. An attacker who knows the boot sequence can predict where a kernel allocation lands.
- **Weak fallback for the random address.** The address comes from RDSEED, then RDRAND. A CPU with neither uses the time stamp counter, which someone who can time the boot can narrow down. The boot log says which source was used.
- **The address leaks on a fatal fault.** A fatal kernel fault prints the faulting instruction address on the serial port. Lab builds also print the kernel base at boot.
- **Early boot window.** Before Kiwi installs its own interrupt table, a fault is handled by the firmware's table, not by Kiwi.
- **No stack canaries.** The stable Rust UEFI target has no stack protector. Guard pages catch an overflow that runs off the end of a stack. They do not catch an overwrite inside a stack.
- **No IOMMU.** A device that can do DMA can read and write all memory. This includes a malicious PCIe or Thunderbolt device.
- **No defense against speculative-execution or timing side channels.**
- **One CPU.** The kernel runs on one core. Nothing here was designed or tested for more.
- **Raw disk access.** The Kiwi volume is not encrypted or authenticated. Someone who can write the disk offline can read every file, change saved privacy choices and replace the enrolled key. A checksum detects damage. It does not detect a deliberate change.
- **Secure Boot is proven in OVMF only.** No test enrolls keys in physical firmware. Kiwi does not manage firmware keys or revocation lists.
- **No rollback protection.** The recovery selector accepts any release with a valid signature, old or new.
- **Denial of service.** A crafted disk, a flood of frames or a hostile device can make Kiwi refuse to mount, slow down or stop. Kiwi aims to stop safely. It does not aim to stay available.
- **Drivers and system calls are not fuzzed.** See below.

## What the fuzzing covers and what it does not

The harness in `fuzz/` compiles the kernel's own parser source files into a host program and runs each one on mutated input. Every pull request runs 200,000 inputs for each of 13 targets.

It reports a panic, an arithmetic overflow, a failed assertion, a parser that stops making progress, and a result that differs from a plain reading of the same bytes where the target has one.

Limits:

- The engine does not measure code coverage. It keeps an input when the parser reports a result it has not reported before. A branch with no visible result can stay unreached.
- Guard pages around the test buffers catch an out-of-bounds write close to a buffer. A silent out-of-bounds access in `unsafe` code that lands in mapped memory is not seen.
- Not fuzzed: drivers that read device registers or DMA memory (VirtIO, xHCI transfer rings, NVMe), the system call handlers, the page table code, and drawing on the canvas. Data fixed at build time, such as the app catalog, is not an attack surface and is not fuzzed.
- The kernel image target lifts the 4 GiB limit, because the host loads the harness above it.
- The saved-permissions target builds on x86-64 only.

To test the harness itself, 14 known bugs were planted in a copy of the kernel, one at a time, one for each target and two for X11. The harness found all 14. This was a single check and is not part of the pull request run.

Finding so far: an X11 `ListFonts` request made the kernel copy a 57-byte font name record into a 56-byte buffer and stop. Any Linux pilot program could send it. It is fixed, and the X11 target now also checks the length of every reply.

## Reporting a problem

Open an issue at <https://github.com/ExJtac/kiwi-os/issues>. For a problem that lets an attacker cross one of the boundaries above, describe the entry point and the input that triggers it.
