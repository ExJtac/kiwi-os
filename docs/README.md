# Kiwi OS

Kiwi is a new operating system project with an original, freestanding Rust kernel. The x86-64 UEFI preview draws its own desktop and uses a PC keyboard after firmware boot services end. The boot image uses Rust's built-in target support and has no external crate dependencies.

## Try the graphical preview

Download the ZIP from the [Kiwi preview release](https://github.com/ExJtac/kiwi-os/releases/tag/v0.2.0-preview.1). Open **CAS-TX Apps.html** on your current computer for a searchable copy of the public CAS-TX catalog. The included links lead to each project guide, GitHub repository, and published builds for supported host platforms. The catalog itself works offline.

Attach **Kiwi-OS-x86_64.img** to a disposable x86-64 UEFI virtual machine. The QEMU reference configuration uses a standard VGA adapter, a PC keyboard, and 512 MiB of RAM. Use **1**, **2**, or **3** to switch between Overview, CAS-TX apps, and Privacy. Use **Up** and **Down** to select a project, **Enter** on Overview to browse, and **Esc** to return home.

The tagged graphical preview has keyboard input and a firmware-provided framebuffer. The source tree also contains the kernel and virtual hardware work described below.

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

The installer does not resize partitions or modify an existing EFI partition. Native input currently covers directly attached boot-protocol devices. USB hubs, native 4 KiB NVMe sectors, unusual GPT layouts, and Secure Boot signed media are outside the preview profile. ARM64 offers the Section 3 blank-drive installer and QEMU boot checkpoint.

## Section 3 installer and virtual machines

Choose the installer ISO to set up a new drive, or import the raw disk from the ready-to-run ZIP and boot immediately. Both use UEFI. The x86-64 build includes the Kiwi desktop and offline CAS-TX catalog. The native ARM64 build is a boot preview for QEMU's `virt` board and reports its firmware handoff and memory on the PL011 serial console.

Boot the ISO with a new, zero-filled virtual disk of at least 80 MiB and 512-byte sectors. The installer excludes its own boot media. It shows drive size and firmware device path, checks the entire target for existing data, and lists both partitions and their sector ranges before asking you to type `INSTALL <drive number>`. Esc cancels. Use the VM's device list to map the firmware device path to a virtual disk if you attach several drives.

The blank-drive mode accepts a dedicated blank drive or a matching interrupted install. Existing partitions, unrecognized data, removable drives, and native 4 KiB-sector drives are refused. It writes a GPT, a FAT32 EFI boot partition, and a reference file volume. After installation, shut down, detach the ISO, and boot the same target disk. If power is lost, boot the same ISO again. Recovery validates the on-disk record and checks that existing writes match that install before it resumes. Recovery from a partially written sector can require a new scratch disk.

On x86-64 without a framebuffer, open the VM's serial console. Run `key-status` to check for a saved key. To enroll, type `enroll ` followed by the `ssh-ed25519` public-key line from your `.pub` file. The console saves the key to the writable Kiwi volume when explicitly requested. The saved key uses one of the eight entries on that volume. Remote SSH login and DHCP are future work.

Validation covers QEMU guests with OVMF on x86-64 and AAVMF on ARM64. Direct Vultr custom-ISO boot, Parallels, Secure Boot signing, and physical hardware remain unverified. The shared-disk QEMU checks are described in Section 4. The ARM64 preview reaches its native kernel checkpoint. Its desktop, runtime input, storage, and networking drivers are future work.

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

**Files** lists entries on the small Kiwi data partition included in the packaged disk. **Editor** supports plain ASCII text up to 456 bytes per file. **Terminal** runs the built-in `help`, `ls`, `cat`, `echo`, `uptime`, and `clear` commands. **Settings** provides visible keyboard focus, three text sizes, high contrast, and reduced motion. These tools run inside the trusted shell. Loading third-party graphical programs into isolated processes is a later milestone.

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
