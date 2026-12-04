#!/usr/bin/env python3
"""Build a Kiwi UEFI installer ISO for a specific native kernel."""
import argparse
from pathlib import Path
import os
from shutil import copyfile, copyfileobj
import struct
import subprocess
import tempfile
from zlib import crc32

from package import BOOT_FILE, DATA_START, FONT_LICENSE, LAST_SECTOR, SECTOR_BYTES, START_SECTOR, boot_disk
from sync_catalog import ROOT


def build_payload(kernel, workspace, arch):
    source = workspace / "disk.img"
    boot_disk(kernel, source, arch)
    records = bytearray()
    with source.open("rb") as image:
        image.seek(START_SECTOR * SECTOR_BYTES)
        for lba in range(START_SECTOR, DATA_START + 1):
            sector = image.read(SECTOR_BYTES)
            if len(sector) != SECTOR_BYTES:
                raise ValueError("Incomplete install payload")
            if any(sector):
                records.extend(struct.pack("<Q", lba))
                records.extend(sector)
    path = workspace / "payload"
    with path.open("xb") as output:
        output.write(struct.pack("<8sQQQQII", b"KIWIIMG3", START_SECTOR, DATA_START - 1,
                                 DATA_START, LAST_SECTOR, len(records) // (8 + SECTOR_BYTES),
                                 crc32(records)))
        output.write(records)
    return path


def build_iso(payload, workspace, output, arch, feature):
    workspace.mkdir()
    target = f"{arch}-unknown-uefi"
    build = workspace / "build"
    env = dict(os.environ, KIWI_INSTALL_PAYLOAD=str(payload), CARGO_TARGET_DIR=str(build))
    subprocess.run(["cargo", "build", "--locked", "--release", "--target", target,
                    "--features", feature, "--bin", "kiwi-installer"],
                   cwd=ROOT / "kernel", env=env, check=True)
    exe = build / target / "release/kiwi-installer.efi"
    staging = workspace / "iso"
    staging.mkdir()
    copyfile(FONT_LICENSE, staging / "FONT-LICENSE.TXT")
    fallback = staging / "EFI" / "BOOT"
    fallback.mkdir(parents=True)
    copyfile(exe, fallback / BOOT_FILE[arch])
    image = staging / "BOOT.IMG"
    sectors = 16_384
    with image.open("xb") as stream:
        stream.truncate(sectors * SECTOR_BYTES)
    for command in [
        ["mformat", "-i", str(image), "-h", "16", "-s", "32", "-T", str(sectors), "::"],
        ["mmd", "-i", str(image), "::/EFI", "::/EFI/BOOT"],
        ["mcopy", "-i", str(image), str(exe), f"::/EFI/BOOT/{BOOT_FILE[arch]}"],
    ]:
        subprocess.run(command, check=True)
    staged = workspace / "installer.iso"
    subprocess.run(["xorriso", "-as", "mkisofs", "-V", "KIWI_INSTALL", "-e", image.name,
                    "-no-emul-boot", "-o", str(staged), str(staging)], check=True)
    with staged.open("rb") as source, output.open("xb") as destination:
        try:
            copyfileobj(source, destination)
            destination.flush()
        except BaseException:
            destination.close()
            output.unlink()
            raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kernel", type=Path, help="Native Kiwi EFI executable")
    parser.add_argument("--arch", choices=BOOT_FILE, default="x86_64")
    parser.add_argument("--output", required=True, type=Path, help="New ISO file path")
    parser.add_argument("--interrupt-fixture", type=Path,
                        help="Also build a test-only ISO that pauses mid-install")
    args = parser.parse_args()
    outputs = [(args.output, "installer")]
    if args.interrupt_fixture:
        outputs.append((args.interrupt_fixture, "installer-interrupt"))
    if len({path.resolve() for path, _ in outputs}) != len(outputs):
        parser.error("Each ISO needs a separate output path")
    for path, _ in outputs:
        if path.exists():
            parser.error(f"ISO already exists: {path}")
    with tempfile.TemporaryDirectory(prefix="kiwi-install-media-") as directory:
        workspace = Path(directory)
        payload = build_payload(args.kernel.resolve(strict=True), workspace, args.arch)
        for path, feature in outputs:
            build_iso(payload, workspace / feature, path, args.arch, feature)
            print(path)


if __name__ == "__main__":
    main()
