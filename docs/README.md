# Kiwi OS

Kiwi is a new operating system project with an original, freestanding Rust kernel. The x86-64 UEFI preview draws its own desktop and uses a PC keyboard after firmware boot services end. The boot image uses Rust's built-in UEFI targets. The signed application and recovery loaders use pinned Ed25519 and SHA-256 libraries.

## Try the graphical preview

Download the ZIP from the [Kiwi preview release](https://github.com/ExJtac/kiwi-os/releases/tag/v0.2.0-preview.1). Open **CAS-TX Apps.html** on your current computer for a searchable copy of the public CAS-TX catalog. The included links lead to each project guide, GitHub repository, and published builds for supported host platforms. The catalog itself works offline.

Attach **Kiwi-OS-x86_64.img** to a disposable x86-64 UEFI virtual machine. The QEMU reference configuration uses a standard VGA adapter, a PC keyboard, and 512 MiB of RAM. Use **1**, **2**, or **3** to switch between Overview, CAS-TX apps, and Privacy. Use **Up** and **Down** to select a project, **Enter** on Overview to browse, and **Esc** to return home.

The tagged graphical preview has keyboard input and a firmware-provided framebuffer. The source tree also contains the kernel and virtual hardware work described below.

## Kernel hardening and security testing

The x86-64 kernel defends itself against its own bugs. Each boot tests these defenses and stops if a test fails. On a CPU without SMEP, SMAP or UMIP the boot continues and the boot log says which are missing. [The boot test](../tests/boot.py) checks the log on a current CPU model and on an older one. The [threat model](THREAT-MODEL.md) lists every attacker Kiwi considers, the defense for each one, and the gaps that remain.

- **No page is both writable and executable.** The kernel reads its own PE section table. It maps code read-only and executable, constants read-only, and data writable and non-executable. The 4 GiB identity map is non-executable data. A kernel image with a writable code section stops the boot. Page zero is unmapped.
- **SMEP, SMAP and UMIP** are enabled when the CPU reports them. Interrupt entry clears `EFLAGS.AC`, so a user task cannot suspend SMAP. At each boot the kernel tries the forbidden write, fetch and read and requires the page fault with the expected error code.
- **Random kernel address.** The loader copies the kernel to a random page-aligned address below 4 GiB, applies the base relocations and erases the firmware's copy. The number comes from RDSEED, then RDRAND, then the time stamp counter. The boot log names the source and marks the counter as weak. Only the lab build prints the address.
- **Guarded kernel stacks.** The main stack, the interrupt stack and the fault stack are separate allocations with an unmapped guard page below each one. A stack overflow stops on the fault stack with `kernel stack overflow` and does not write over kernel memory.
- **Secure Boot.** A pull request test enrolls a throwaway owner key in OVMF and proves that the firmware starts only the owner-signed kernel. See Section 5.
- **Parser fuzzing.** Every pull request runs 200,000 mutated inputs through each of 13 kernel parsers: network frames, the GPT and file volume, app packages, USB descriptors and reports, PS/2 input, the serial setup console, the install image and journal, saved permissions, spreadsheet files, Linux program headers, X11 requests, text editing, and the kernel's own PE image.

Limits: the kernel keeps an identity map, so the random address hides kernel code and data and not other memory. The frame allocator is predictable. The stable Rust UEFI target has no stack protector, so there are no stack canaries. Kiwi has no IOMMU support and no disk encryption. Secure Boot is proven in OVMF only.

### Fuzz the parsers

The harness in [`fuzz/`](../fuzz) is a host program. It compiles the kernel's own parser source files, unchanged, with small stand-ins for the hardware below them. Overflow checks and debug assertions are on, so an arithmetic overflow that would wrap in the kernel is a finding here.

```sh
cargo run --manifest-path fuzz/Cargo.toml --release --locked
cargo run --manifest-path fuzz/Cargo.toml --release --locked -- --list
cargo run --manifest-path fuzz/Cargo.toml --release --locked -- \
  --target x11 --iterations 2000000 --seed random
```

A run is a pure function of its seed. A failure prints the seed, the input in hexadecimal and the reason, and saves the input under `fuzz-failures/`. Run it again with `--target NAME --replay FILE`. The default run takes about one minute.

The engine mutates valid samples and keeps an input when the parser reports a result it has not reported before. It does not measure code coverage. It reports a panic, an overflow, a failed assertion and a parser that stops making progress. Several targets also compare the kernel's answer with a plain reading of the same bytes. Guard pages around the test buffers catch an out-of-bounds write close to a buffer. A silent out-of-bounds access in `unsafe` code that lands in mapped memory is not seen. Device drivers that read registers or DMA memory, the system call handlers and canvas drawing are not fuzzed.

The first finding was in the graphical Linux pilot: an X11 `ListFonts` request overran a kernel buffer by one byte and stopped the kernel. It is fixed, and the X11 target now checks the length of every reply. To test the harness, 14 known bugs were planted in a copy of the kernel, one at a time. The harness found all 14.

## Section 5 app privacy and offline recovery

Open **Privacy** from the launcher or press **3** from the workspace. Select a local file and run **Document Inspector** or the installed signed app. Kiwi pauses the native x86-64 process and tells you exactly which operation it requested and which file it wants. **Allow once** grants a read-only snapshot for that request. **Always allow** remembers the exact app package and file name on the Kiwi volume. **Block** denies access and remembers the decision when the volume is writable. Enter defaults to Block. Escape blocks this run. **Revoke saved** clears remembered decisions.

Saved choices trust the Kiwi volume. Apps cannot write them through the sandbox. Offline protection against someone with raw disk access is pending.

The native app runner grants file reads through the broker. It blocks camera, microphone, speaker audio, screen capture, location, clipboard, direct file writes and network access. An installed app with no declared file capability cannot use a file grant. Kiwi checks the offline app signature on startup, before execution, when you choose **Check integrity**, and every 24 hours of uptime. This scan covers the staged app package.

**Local performance tuning** is off by default. Enable it in Settings to adapt window launch animations to locally measured render times. It keeps the measurements in memory, sends no telemetry, and preserves the reduced-motion preference. Local AI models and optional IP masking are future milestones.

Use the separate recovery image to check signed system releases from a firmware-booted environment. Its menu boots the verified known-good image by default and lets you try a newer signed candidate. It refuses a damaged or unverified candidate and falls back to the known-good image. It also reports whether the firmware enforces Secure Boot. When it does, the firmware checks the owner signature of the selector and of each image before it starts. Recovery uses a copy of each system image and does not edit the installed disk or firmware keys. If a candidate fails after firmware handoff, reboot the recovery media and choose the known-good image. Automatic promotion, booting a previous slot after unattended kernel failures, disk encryption, and OS-wide tamper monitoring remain open.

## Section 6 native apps and SDK preview

**Editor** saves local plain-text documents and displays live word and character counts. **Kiwi Sheets** is available in the launcher and on **F9**. It has a six-row, four-column workbook, cell references, checked integer arithmetic, and `SUM(A1:B3)`. Use **Ctrl+S** to save the workbook, **Ctrl+O** to reopen it, and **Ctrl+E** to export computed values to CSV. The workbook and CSV share the local Kiwi volume with Editor files. Physical printing is outside this preview.

| Executable format | Kiwi status |
| --- | --- |
| Signed x86-64 Kiwi ABI 1 package | Runs offline in a separate process with brokered file access |
| Debian amd64 static BusyBox ELF | The optional Linux pilot runs `wc -w` on a user-approved local file |
| Debian amd64 Xedit ELF and its shared libraries | The optional graphical pilot runs Xedit with an isolated display and separate file read and save prompts |
| Other Linux apps, Windows PE, macOS Mach-O | Compatibility and app validation are pending |

The CAS-TX catalog remains available as an offline project and download index. Its Windows, Linux, and macOS download links are for those host systems.

### App compatibility direction

Kiwi keeps its own kernel. It is not a Linux distribution and the standard image contains no Linux, Windows, or macOS code. Debian is used only as a build host and as the source of the two optional pilot programs below.

The planned route for apps from other systems is a Kiwi hypervisor. Each foreign app runs inside a small virtual machine with its own guest system, and Kiwi brokers files, display, clipboard, and network through the same consent prompts that native apps use. This keeps the kernel small and puts foreign code behind a hardware boundary instead of a growing system-call translation layer.

| Guest | Plan |
| --- | --- |
| Linux apps | A minimal Linux guest per app. The BusyBox and Xedit pilots below test the consent model without a hypervisor and stay optional |
| Windows apps | A Linux guest running Wine first. A full Windows guest needs a Windows license supplied by the user |
| macOS apps | A macOS guest only on Apple hardware, as Apple's license requires. No support is planned on other machines |

The hypervisor is future work. Nothing in this section ships in the current preview.

### Linux compatibility pilot

The optional x86-64 pilot runs the unmodified Debian amd64 `busybox-static` package **1:1.37.0-6+b9**. Its executable has SHA-256 `7ae95c260622412ceba6eb9f45d68f616cdc091a1d71d6c0a08b5875bb2c31dd`. The repository provides the Kiwi loader and build instructions. Debian provides the executable and corresponding source. [Debian package and source](https://packages.debian.org/trixie/busybox-static)

Save a text file in **Editor**, open **Privacy**, select the file, and choose **BusyBox wc** or press **L**. Kiwi shows which file the app wants. **Allow once** passes a read-only snapshot to `busybox wc -w` as standard input. **Block** gives the program no file data. Kiwi displays the word count returned by BusyBox. The reference data volume holds up to 456 bytes per file. The app receives a fixed argument list and a small set of Linux system calls. Arbitrary file paths, networking, process creation, dynamic libraries, and other BusyBox applets are outside the pilot.

The tested machine is x86-64 QEMU Q35 with OVMF, 512 MiB of RAM, and `-cpu qemu64,+rdrand`. Kiwi needs the 4–6 MiB address window available during UEFI boot and uses RDRAND for the Linux startup stack.

Build on a machine with the existing Kiwi build dependencies, Debian's package tools, and access to the Debian **trixie** amd64 package.

```sh
kiwi_build_dir=$(mktemp -d)
(
  cd "$kiwi_build_dir"
  apt-get download 'busybox-static:amd64=1:1.37.0-6+b9'
  dpkg-deb -x ./busybox-static_*_amd64.deb debian
)
busybox_elf="$kiwi_build_dir/debian/usr/bin/busybox"
KIWI_LINUX_BUSYBOX="$busybox_elf" CARGO_TARGET_DIR="$kiwi_build_dir/build" \
  cargo build --manifest-path kernel/Cargo.toml --locked --release \
  --target x86_64-unknown-uefi --features linux-pilot --bin kiwi
python3 -B tools/package.py "$kiwi_build_dir/build/x86_64-unknown-uefi/release/kiwi.efi" \
  --output "$kiwi_build_dir/pilot"
```

The end-to-end regression tests use GNU x86-64 binutils and a separate fixture build. The fixture checks that ambient file and network calls are unavailable and that a fault in the Linux process leaves the desktop running.

```sh
python3 -B tests/linux_pilot.py --write-fault-fixture "$kiwi_build_dir/fault.elf"
KIWI_LINUX_BUSYBOX="$busybox_elf" KIWI_LINUX_FAULT_FIXTURE="$kiwi_build_dir/fault.elf" \
  CARGO_TARGET_DIR="$kiwi_build_dir/test-build" cargo build \
  --manifest-path kernel/Cargo.toml --locked --release \
  --target x86_64-unknown-uefi --features linux-pilot-probe --bin kiwi
python3 -B tools/package.py "$kiwi_build_dir/test-build/x86_64-unknown-uefi/release/kiwi.efi" \
  --output "$kiwi_build_dir/test-pilot"
python3 -B tests/linux_pilot.py \
  --package "$kiwi_build_dir/test-pilot/Kiwi-OS-0.2.0-x86_64-UEFI.zip"
```

### Graphical Linux pilot

The optional x86-64 Xedit build uses the unmodified Debian trixie amd64 **x11-apps 7.7+11+b1** executable, its X11 resources, and an explicit set of amd64 runtime libraries. Kiwi applies relocations through Debian's dynamic linker in a private process. A private X11 socket feeds Kiwi's framebuffer compositor without accessing the host display, host files, or network. This display implementation covers the core drawing and input needed by this pilot. [Debian Xedit package and source](https://packages.debian.org/trixie/x11-apps)

Save a file with **Editor**, select it in **Privacy**, and click **Xedit** or press **X**. After the read prompt, Xedit shows a copy of the approved file. Click in the editor to place the caret. Click Xedit's **Save** button or press **Ctrl+X**, then **Ctrl+S**. Kiwi pauses Xedit and asks whether to replace the contents of the selected file. **Save once** commits that edit. **Block** or **Enter** leaves the original file untouched. Close the Kiwi window with **Alt+F4** to end the session.

Use the same x86-64 QEMU profile as the BusyBox pilot. Stage a matching Debian trixie amd64 shared-library tree on the build machine. On a Debian amd64 build host with Xedit's runtime dependencies installed, the system root can supply those library paths. The script lists the exact required files and checks the Xedit executable digest. Preview media built with the optional bundle embeds those Debian binaries and resources. Refer to the Debian packages for license and corresponding source information before redistributing that media.

```sh
(
  cd "$kiwi_build_dir"
  apt-get download 'x11-apps:amd64=7.7+11+b1'
  dpkg-deb -x ./x11-apps_*_amd64.deb x11
)
python3 -B tools/xedit_bundle.py "$kiwi_build_dir/x11" --system-root / \
  --output "$kiwi_build_dir/xedit.bundle"
KIWI_LINUX_BUSYBOX="$busybox_elf" KIWI_XEDIT_BUNDLE="$kiwi_build_dir/xedit.bundle" \
  CARGO_TARGET_DIR="$kiwi_build_dir/xedit-build" cargo build \
  --manifest-path kernel/Cargo.toml --locked --release \
  --target x86_64-unknown-uefi --features linux-xedit-probe --bin kiwi
python3 -B tools/package.py "$kiwi_build_dir/xedit-build/x86_64-unknown-uefi/release/kiwi.efi" \
  --output "$kiwi_build_dir/xedit-vm"
python3 -B tests/linux_xedit.py "$kiwi_build_dir/xedit-vm/Kiwi-OS-0.2.0-x86_64-UEFI.zip"
```

Use the **linux-xedit** feature for the preview without the fault-injection test shortcut or probe diagnostics. The Kiwi volume allows at most 456 bytes per file. Xedit has access to its bundled resources and the approved document. Loading other paths, launching helper programs, connecting another X client, and using the system clipboard remain outside this pilot.

### Native app ABI 1

Build a position-independent x86-64 image with one code page and one writable, non-executable stack page. No relocations, external libraries, or ambient device access are available. A package fits one 456-byte volume record, including the 16-byte header, app name, and 64-byte Ed25519 signature. Declare the operations the app intends to request before signing. Declarations alone grant no access.

| `rax` | `rdi` | Effect |
| --- | --- | --- |
| 3 | Exit code | Exit the process |
| 16 | Capability number | Request access. File read is 1. Kiwi returns the approved snapshot length or all ones when access is unavailable |
| 17 | Offset in the approved file | Read a byte or return all ones when there is no grant or the offset is out of range |
| 18 | Unsigned result | Display the numeric result in Kiwi's Privacy view and end the process |

Calls use `int 0x80`. Other services return all ones. The signed header format and declaration names are implemented in [the package tool](../tools/kiwi_app.py), with a complete [Inspector assembly example](../sdk/examples/inspector.s).

### Build a signed offline app

Use your Ed25519 PEM keys with OpenSSL and a GNU x86-64 assembler and objcopy. Store the private key outside the checkout and give the Kiwi build only the public key.

```sh
kiwi_build_dir=$(mktemp -d)
as --64 -msyntax=intel -mnaked-reg sdk/examples/inspector.s -o "$kiwi_build_dir/inspector.o"
objcopy -O binary -j .text "$kiwi_build_dir/inspector.o" "$kiwi_build_dir/inspector.bin"
python3 -B tools/kiwi_app.py sign "$kiwi_build_dir/inspector.bin" \
  --name "Signed Inspector" --permission read-file --key "$app_key" \
  --output "$kiwi_build_dir/inspector.kapp"
python3 -B tools/kiwi_app.py verify "$kiwi_build_dir/inspector.kapp" --key "$app_public_key"
KIWI_APP_PUBLIC_KEY="$(python3 -B tools/kiwi_app.py public-hex "$app_public_key")" \
  CARGO_TARGET_DIR="$kiwi_build_dir" cargo build --manifest-path kernel/Cargo.toml \
  --locked --release --target x86_64-unknown-uefi --bin kiwi
python3 -B tools/package.py "$kiwi_build_dir/x86_64-unknown-uefi/release/kiwi.efi" \
  --app "$kiwi_build_dir/inspector.kapp" --output "$kiwi_build_dir/app-vm"
```

The VM packager and installer-media builder accept one `--app` package. It is staged on the local data volume and verified again by Kiwi before the process starts. Use `tests/private_apps.py` with the resulting x86-64 VM ZIP to exercise local files, consent, revocation, and the workbook.

### Prepare a signed recovery image

The [offline signing tool](../tools/secure_media.py) uses `sbsign` and `sbverify` with an owner-managed UEFI certificate and key. Run `sign-efi` on the known-good and candidate EFI executables. Run `seal` on the signed executable bytes with a separate Ed25519 release key, giving the candidate a higher release number. The manifest binds the image size and SHA-256 to that signed release number.

```sh
python3 -B tools/secure_media.py verify "$candidate" "$candidate_manifest" \
  --public-key "$release_public_key" --certificate "$firmware_certificate"
python3 -B tools/secure_media.py build-recovery \
  --current "$known_good" --current-manifest "$known_good_manifest" \
  --candidate "$candidate" --candidate-manifest "$candidate_manifest" \
  --public-key "$release_public_key" --certificate "$firmware_certificate" \
  --firmware-key "$firmware_key" --output "$kiwi_build_dir/kiwi-recovery.efi"
python3 -B tools/package.py "$kiwi_build_dir/kiwi-recovery.efi" \
  --output "$kiwi_build_dir/recovery-vm"
```

[The Secure Boot test](../tests/secure_boot.py) runs on every pull request. It makes a throwaway owner key and enrolls it in a copy of the OVMF variables as the platform key, the key exchange key and the only allowed signer. It then boots OVMF with Secure Boot enforced:

- The firmware starts the kernel signed with the owner key.
- The firmware refuses an unsigned kernel, a kernel signed with a key that is not enrolled, and a signed kernel changed after signing. No Kiwi code runs in these three boots.
- The signed recovery selector reports that the firmware enforces Secure Boot, boots both releases, and blocks a candidate changed after its release manifest was sealed.
- The firmware refuses a candidate that has a valid release manifest and no owner signature. The selector then boots the known-good release.

The test needs `virt-fw-vars` from the `python3-virt-firmware` package. Run it with `python3 -B tests/secure_boot.py "$kiwi_build_dir/x86_64-unknown-uefi/release/kiwi.efi"`. Enrolling keys in real firmware and physical Secure Boot hardware remain outside the lab profile.

## Section 4 USB, NVMe, and dual boot preview

The x86-64 reference build adds native PCIe NVMe storage and directly attached USB boot keyboards and mice on xHCI. The desktop uses the UEFI graphics framebuffer. Boot the raw USB installer image in a UEFI test machine and choose `P <drive number>` for read-only preflight. It reports the firmware architecture, Secure Boot state, graphics, USB and network protocols, and each visible drive's capacity, sector size and device path. Firmware protocol presence describes what the installer can see. Kiwi's runtime driver coverage is listed below.

Choose a drive number for a blank-drive install. Choose `A <drive number>` to install alongside on a disk with matching, valid primary and backup GPT copies. Kiwi shows the existing partitions and the exact sectors it will use. It requires one already-unallocated, 512-byte-sector range containing only zeroes and two free GPT entries. The confirmation is `ALONGSIDE <drive number>`. Kiwi leaves other partitions and their EFI boot files in place, updates the backup GPT before the primary, and adds its own UEFI entry at the end of the existing boot order.

Use `R <drive number>` from the same media to restore a missing Kiwi boot entry. It verifies the matching Kiwi EFI partition and asks for `REPAIR <drive number>`. If power is lost between GPT copies, the alongside installer refuses to continue until the copies agree. The hardware preview is for disposable test disks. Keep a separate backup and any encryption recovery keys before planning real hardware tests.

| Configuration | Verified coverage |
| --- | --- |
| QEMU Q35 x86-64 with OVMF and 512 MiB RAM | Boot a GPT/FAT32 USB image through xHCI, install to a spare 512-byte-sector NVMe namespace, boot the desktop through GOP, use a USB keyboard and mouse, and verify NVMe writes after a cold boot |
| Two NVMe disks in QEMU Q35 | Preflight and alongside installation on the selected drive with byte-for-byte preservation of the other drive |
| Debian Linux EFI test image plus Kiwi on one QEMU NVMe disk | Both systems boot with the USB removed. The existing EFI partition, a LUKS2 partition, a Microsoft Basic Data test partition, and the prior UEFI entries are preserved |
| QEMU Q35 with transitional VirtIO networking | The Section 1 ARP and UDP fixture runs on an isolated virtual link. The preflight does not start network traffic |
| Physical UEFI PCs, Windows, BitLocker, and Windows hibernation | No validated models or configurations yet. The Microsoft Basic Data partition in the QEMU test is an opaque fixture |

The installer does not resize partitions or modify an existing EFI partition. Native input currently covers directly attached boot-protocol devices. USB hubs, native 4 KiB NVMe sectors, unusual GPT layouts, and physical Secure Boot are outside the verified hardware profile. ARM64 offers the Section 3 blank-drive installer and QEMU boot checkpoint.

## Section 3 installer and virtual machines

Choose the installer ISO to set up a new drive, or import the raw disk from the ready-to-run ZIP and boot immediately. Both use UEFI. The x86-64 build includes the Kiwi desktop and offline CAS-TX catalog. The native ARM64 build is a boot preview for QEMU's `virt` board and reports its firmware handoff and memory on the PL011 serial console.

Boot the ISO with a new, zero-filled virtual disk of at least 80 MiB and 512-byte sectors. The installer excludes its own boot media. It shows drive size and firmware device path, checks the entire target for existing data, and lists both partitions and their sector ranges before asking you to type `INSTALL <drive number>`. Esc cancels. Use the VM's device list to map the firmware device path to a virtual disk if you attach several drives.

The blank-drive mode accepts a dedicated blank drive or a matching interrupted install. Existing partitions, unrecognized data, removable drives, and native 4 KiB-sector drives are refused. It writes a GPT, a FAT32 EFI boot partition, and a reference file volume. After installation, shut down, detach the ISO, and boot the same target disk. If power is lost, boot the same ISO again. Recovery validates the on-disk record and checks that existing writes match that install before it resumes. Recovery from a partially written sector can require a new scratch disk.

On x86-64 without a framebuffer, open the VM's serial console. Run `key-status` to check for a saved key. To enroll, type `enroll ` followed by the `ssh-ed25519` public-key line from your `.pub` file. The console saves the key to the writable Kiwi volume when explicitly requested. The saved key uses one of the eight entries on that volume. Remote SSH login and DHCP are future work.

Validation covers QEMU guests with OVMF on x86-64 and AAVMF on ARM64. Direct Vultr custom-ISO boot, Parallels, and physical hardware remain unverified. Section 5 covers owner-signed Secure Boot media in OVMF. The shared-disk QEMU checks are described in Section 4. The ARM64 preview reaches its native kernel checkpoint. Its desktop, runtime input, storage, and networking drivers are future work.

## Section 2 desktop source build

The source build opens an original Kiwi workspace with a dock, searchable app launcher, quick settings, and in-session notifications. Move windows by their title bars and resize them at the lower-right corner. Drag to an edge to snap. The desktop uses a double buffer and a short, optional launch animation.

| Action | Keyboard |
| --- | --- |
| Search apps | F2, then type a name and press Enter |
| Files, Editor, Terminal, Settings | F3, F4, F5, F6 |
| Quick settings and notifications | F7, F8 |
| Change the active window | Alt+Tab |
| Move or resize the active window | Alt+F7 or Alt+F8, then arrows and Enter |
| Snap left or right | Super+Left or Super+Right |
| Minimize, maximize or close | F10, F11, Alt+F4 |
| Save or open a text file | Ctrl+S or Ctrl+O in Editor |

**Files** lists entries on the small Kiwi data partition included in the packaged disk. **Editor** supports plain ASCII text up to 456 bytes per file. **Terminal** runs the built-in `help`, `ls`, `cat`, `echo`, `uptime`, and `clear` commands. **Settings** provides visible keyboard focus, three text sizes, high contrast, and reduced motion. These tools run inside the trusted shell. The Section 6 SDK supports isolated native programs with a restricted result view and file-access broker.

Attach the packaged image read-write to a disposable VM. Save a file, end the VM session, and attach that same disk again to reopen the file. The filesystem can store eight entries, including the preferences file. With a read-only disk, you can explore the shell and edit a draft in memory.

The wallpaper asset lives in [kernel/assets](../kernel/assets). It uses an original ImageGen study of layered dark jade basalt and still water. The UI renderer uses a raster atlas derived from [Inter](https://rsms.me/inter/) under the bundled [SIL Open Font License](../kernel/assets/OFL-Inter.txt). The atlas comes from [the pinned Inter source](https://github.com/google/fonts/tree/dbfdcd6cf817c18d0ea706577a40d9c490f2d821/ofl/inter). To regenerate the assets with Pillow, run `python3 tools/pack_desktop_assets.py WALLPAPER INTER_VARIABLE_FONT --output kernel/assets`.

<details>
<summary>Jade Rift wallpaper brief</summary>

```text
Use case: stylized-concept. Asset type: full-bleed original 4:3 operating-system wallpaper for Kiwi OS. Create a high-end matte 3D terrain study: two sculpted banks of smoothly layered dark basalt facing each other above a still, dark jade water channel, with a soft ribbon of sage light grazing the upper edges. Near-black pine, ink teal, natural green stone, muted celadon, and a quiet hint of pale yellow-green, dimensional but calm. Extremely clean composition with a dark and low-detail central area for bright readable windows and a quiet dark bottom edge for a dock. The sculptural landform should be most apparent in the outer third, in a moody evening environment, with soft vellum-like grain, no specular glitter. Landscape 4:3. This is desktop wallpaper only: no words, text, logos, UI, windows, writing, symbols, or watermark. Produce a distinctive original artwork without mimicking familiar operating system wallpapers.
```

</details>

## Section 1 reference machine

The source build targets one x86-64 CPU in QEMU Q35 with OVMF UEFI. The verified profile uses 128 or 512 MiB of RAM, a PS/2 keyboard and mouse, a standard VGA framebuffer, transitional PCI VirtIO block and Ethernet devices, and a 16550 serial port. Firmware supplies the starting graphics mode. Kiwi emits serial diagnostics when the VM supplies no framebuffer.

- **Kernel.** Kiwi owns its four-level page tables and allocates frames from UEFI conventional memory below 4 GiB. A 100 Hz timer drives the single-core scheduler. Kernel faults report through serial. User faults terminate the affected process and return control to the scheduler.
- **Processes.** Each process has a private address space, an executable code page, a guarded non-executable stack, and register-based system calls for yield, send, receive, and exit. The built-in programs verify timer preemption, private stacks, message delivery, and survival after an attempted user-mode read of a supervisor page.
- **Storage.** Kiwi validates GPT header and table checksums and partition extents before opening a typed Kiwi data volume. The reference filesystem holds eight named files of up to 456 bytes each. It flushes updates to a second sector and can recover the prior valid generation if the newest is damaged.
- **Virtual devices.** The current preview can draw at 1024×768 and the lab build exercises 800×600. The i8042 driver delivers keyboard input and pointer motion. The network lab verifies VirtIO Ethernet, ARP, and IPv4 UDP to a configured peer over a loopback-only virtual link.
- **Release scope.** Standard startup performs no disk writes or outbound traffic. The desktop writes to a mounted Kiwi data volume when you save a file or change settings. The lab build additionally exercises a formatted scratch volume and a configured network peer. The installer and serial setup perform their own explicit writes.

## Build and test

Every pull request runs the builds and tests in this section through GitHub Actions in a Debian trixie container, except the optional shared-disk and encrypted-disk checks. See `.github/workflows/ci.yml`. The same workflow requires `cargo fmt --check` and `cargo clippy -- -D warnings` to pass for the kernel and for the fuzz harness, and runs the harness as described under "Fuzz the parsers". The harness builds for the host and needs a C linker.

Use Rust 1.85.1 or later and add its x86-64 UEFI target. The boot test uses Python 3, QEMU's x86-64 system emulator, and matching OVMF code and variable images. The packager uses `sgdisk` from gdisk and `mformat`, `mmd`, and `mcopy` from mtools.

```sh
rustup target add x86_64-unknown-uefi
kiwi_build_dir=$(mktemp -d)
CARGO_TARGET_DIR="$kiwi_build_dir" cargo build \
  --manifest-path kernel/Cargo.toml --release --locked \
  --target x86_64-unknown-uefi
kiwi_image="$kiwi_build_dir/x86_64-unknown-uefi/release/kiwi.efi"
python3 -B tests/boot.py "$kiwi_image"
python3 -B tools/package.py "$kiwi_image" --output "$kiwi_build_dir"
python3 -B tests/desktop.py "$kiwi_build_dir/Kiwi-OS-0.2.0-x86_64-UEFI.zip" \
  --screenshots "$kiwi_build_dir/screens"
```

The serial test verifies firmware handoff, memory reporting, and the user-process checks with 128 MiB and 512 MiB of RAM. The graphical test boots the disk from the ZIP and checks pointer motion and keyboard navigation against the live framebuffer. Both run without networking or access to a host disk. Pass `--firmware-code` and `--firmware-vars` if OVMF is installed elsewhere.

The workspace check exercises the mouse and keyboard, launch search, window movement and snapping, accessibility, and terminal commands. It saves a file through the real editor and checks the exact data after closing and restarting the VM with the same disk.

```sh
python3 -B tests/workspace.py "$kiwi_build_dir/Kiwi-OS-0.2.0-x86_64-UEFI.zip" \
  --screenshots "$kiwi_build_dir/workspace"
```

The Section 1 lab builds a separate EFI executable. The test creates its own GPT disk, performs cold boots to check persistence and recovery, rejects damaged GPT metadata, and exchanges UDP packets with a local test peer.

```sh
CARGO_TARGET_DIR="$kiwi_build_dir/probe" cargo build \
  --manifest-path kernel/Cargo.toml --release --locked \
  --target x86_64-unknown-uefi --features section1-probe
probe="$kiwi_build_dir/probe/x86_64-unknown-uefi/release/kiwi.efi"
python3 -B tests/section1.py "$probe" --standard-image "$kiwi_image"
python3 -B tools/package.py "$probe" --output "$kiwi_build_dir/alternate"
python3 -B tests/desktop.py "$kiwi_build_dir/alternate/Kiwi-OS-0.2.0-x86_64-UEFI.zip" \
  --width 800 --height 600 --screenshots "$kiwi_build_dir/alternate/screens"
```

Build the installer ISO with Python, the same packaging dependencies, and `xorriso`. The optional second ISO is a test fixture that pauses after writing the payload so a VM stopped at that point can be recovered using the regular ISO.

```sh
python3 -B tools/install_media.py "$kiwi_image" \
  --output "$kiwi_build_dir/Kiwi-OS-x86_64-installer.iso" \
  --interrupt-fixture "$kiwi_build_dir/interruption-fixture.iso"
python3 -B tests/install.py "$kiwi_build_dir/Kiwi-OS-x86_64-installer.iso" \
  --interrupt-iso "$kiwi_build_dir/interruption-fixture.iso"
```

To add the USB image, pass `--usb-output` to the same installer build. The x86-64 hardware test uses QEMU, OVMF, and disposable images. Its optional shared-disk test uses `virt-firmware` to inspect the test guest's variable store and a Linux unified kernel image whose init program prints `Kiwi test: Debian Linux userspace reached` and powers off. The optional encrypted fixture is a 32 MiB LUKS2 image. The interruption ISO must be built in the same command as the USB image.

```sh
python3 -B tools/install_media.py "$kiwi_image" \
  --output "$kiwi_build_dir/Kiwi-OS-x86_64-install.iso" \
  --usb-output "$kiwi_build_dir/Kiwi-OS-x86_64-USB.img" \
  --interrupt-fixture "$kiwi_build_dir/shared-interruption-fixture.iso"
python3 -B tests/physical.py "$kiwi_build_dir/Kiwi-OS-x86_64-USB.img"
python3 -B tests/physical.py "$kiwi_build_dir/Kiwi-OS-x86_64-USB.img" \
  --linux-efi "$linux_test_efi" --encrypted "$luks_test_image" \
  --interrupt-iso "$kiwi_build_dir/shared-interruption-fixture.iso"
```

Use the ARM64 UEFI Rust target, QEMU's ARM system emulator, and AAVMF to build and verify the native boot preview.

```sh
rustup target add aarch64-unknown-uefi
CARGO_TARGET_DIR="$kiwi_build_dir" cargo build \
  --manifest-path kernel/Cargo.toml --release --locked \
  --target aarch64-unknown-uefi --features arm-preview --bin kiwi-arm64
arm_image="$kiwi_build_dir/aarch64-unknown-uefi/release/kiwi-arm64.efi"
python3 -B tools/package.py "$arm_image" --arch aarch64 --output "$kiwi_build_dir"
python3 -B tools/install_media.py "$arm_image" --arch aarch64 \
  --output "$kiwi_build_dir/Kiwi-OS-aarch64-installer.iso"
python3 -B tests/install.py --arm-iso "$kiwi_build_dir/Kiwi-OS-aarch64-installer.iso"
```

Run `python3 -B tools/sync_catalog.py` before building when you want to refresh the snapshot from the live CAS-TX catalog. The EFI image and bundled catalog both use the checked-in snapshot in `catalog/projects.tsv`.

## License

Copyright (C) 2026 The Kiwi OS contributors.

Kiwi OS is free software under the GNU General Public License, version 3 or, at your option, any later version. See [LICENSE](../LICENSE). You may use, study, share, and change it at no cost. Anyone who distributes Kiwi OS or a modified version must offer it under the same license and make the corresponding source available. Kiwi OS comes with no warranty.

Some bundled files keep their own terms. The Inter typeface in `kernel/assets` is under the SIL Open Font License in `kernel/assets/OFL-Inter.txt`. The Rust crates listed in `kernel/Cargo.lock` keep their own licenses. Media built with the optional Linux pilots also carries Debian binaries under their own licenses.

The license covers the code. It grants no rights to the Kiwi OS name or logo. A fork or modified build may state that it is based on Kiwi OS, but it needs a different name and logo unless the project maintainers give written permission.

Contributions are accepted under the same license. Sign off each commit with `git commit -s` to certify the [Developer Certificate of Origin](https://developercertificate.org/).
