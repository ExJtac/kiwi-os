# Kiwi OS

Kiwi is a new operating system project with an original, freestanding Rust kernel. The x86-64 UEFI preview draws its own desktop and uses a PC keyboard after firmware boot services end. The boot image uses Rust's built-in target support and has no external crate dependencies.

## Try the graphical preview

Download the ZIP from the [Kiwi preview release](https://github.com/ExJtac/kiwi-os/releases/tag/v0.2.0-preview.1). Open **CAS-TX Apps.html** on your current computer for a searchable copy of the public CAS-TX catalog. The included links lead to each project guide, GitHub repository, and published builds for supported host platforms. The catalog itself works offline.

Attach **Kiwi-OS-x86_64.img** to a disposable x86-64 UEFI virtual machine. The QEMU reference configuration uses a standard VGA adapter, a PC keyboard, and 512 MiB of RAM. Use **1**, **2**, or **3** to switch between Overview, CAS-TX apps, and Privacy. Use **Up** and **Down** to select a project, **Enter** on Overview to browse, and **Esc** to return home.

The tagged graphical preview has keyboard input and a firmware-provided framebuffer. The source tree also contains the kernel and virtual hardware work described below.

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
- **Release scope.** Standard startup performs no disk writes or outbound traffic. The desktop writes to a mounted Kiwi data volume when you save a file or change settings. The lab build additionally exercises a formatted scratch volume and a configured network peer. Real hardware drivers and a user-facing installer are later milestones.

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

Run `python3 -B tools/sync_catalog.py` before building when you want to refresh the snapshot from the live CAS-TX catalog. The EFI image and bundled catalog both use the checked-in snapshot in `catalog/projects.tsv`.
