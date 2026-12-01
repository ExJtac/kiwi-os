# Kiwi OS

Kiwi is a new operating system project with an original, freestanding Rust kernel. The x86-64 UEFI preview draws its own desktop and uses a PC keyboard after firmware boot services end. The boot image uses Rust's built-in target support and has no external crate dependencies.

## Try the graphical preview

Download the ZIP from the [Kiwi preview release](https://github.com/ExJtac/kiwi-os/releases/tag/v0.2.0-preview.1). Open **CAS-TX Apps.html** on your current computer for a searchable copy of the public CAS-TX catalog. The included links lead to each project guide, GitHub repository, and published builds for supported host platforms. The catalog itself works offline.

Attach **Kiwi-OS-x86_64.img** to a disposable x86-64 UEFI virtual machine. The QEMU reference configuration uses a standard VGA adapter, a PC keyboard, and 512 MiB of RAM. Use **1**, **2**, or **3** to switch between Overview, CAS-TX apps, and Privacy. Use **Up** and **Down** to select a project, **Enter** on Overview to browse, and **Esc** to return home.

The preview has keyboard input and a firmware-provided framebuffer. Physical device support, mouse input, networking, and running apps inside Kiwi remain future work. App execution, permissions, and the independent integrity monitor are separate milestones.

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

The serial test verifies firmware handoff and memory reporting with 128 MiB and 512 MiB of RAM. The graphical test boots the disk from the ZIP, uses keyboard input to navigate each view, and checks that the displayed pages change. Both tests boot without networking or access to a host disk. Use `--firmware-code` and `--firmware-vars` with the serial test when OVMF is installed elsewhere.

Run `python3 -B tools/sync_catalog.py` before building when you want to refresh the snapshot from the live CAS-TX catalog. The EFI image and bundled catalog both use the checked-in snapshot in `catalog/projects.tsv`.
