# Kiwi OS

Kiwi is a new operating system project with an original, freestanding Rust kernel. Its first target is an x86-64 UEFI PC in QEMU. UEFI loads the image, Kiwi ends firmware boot services, and the kernel reports the memory it received over a PC serial port. The boot image contains no Linux, Windows, or macOS kernel and uses no external Rust crates.

## Build and test

Use Rust 1.85.1 or later and add its x86-64 UEFI target. The boot test also uses Python 3, QEMU with the x86-64 system emulator, and an OVMF code and variable image.

```sh
rustup target add x86_64-unknown-uefi
kiwi_build_dir=$(mktemp -d)
CARGO_TARGET_DIR="$kiwi_build_dir" cargo build \
  --manifest-path kernel/Cargo.toml --release --locked \
  --target x86_64-unknown-uefi
python3 tests/boot.py "$kiwi_build_dir/x86_64-unknown-uefi/release/kiwi.efi"
```

The test boots with 128 MiB and 512 MiB of memory, waits for a checkpoint after firmware handoff, and checks that Kiwi detects the larger memory configuration. QEMU uses a temporary firmware variable store and a read-only virtual boot volume. Networking is disabled for both boots. Use `--firmware-code` and `--firmware-vars` when OVMF is installed in a different location.

The current image is a boot milestone. Physical PC support will require testing the firmware and devices of each supported class of machine. Arm64 and other architectures need their own boot and hardware support. Compatibility with applications from other operating systems will require separate runtimes or guests.

Kiwi’s privacy goals are explicit, narrowly scoped permissions, blocked access by default, local diagnostics, and plain-English explanations of what each app requests. App isolation, device and network permissions, the independent integrity monitor, and the on-device AI are future work.
