#!/usr/bin/env python3
"""Build a Kiwi UEFI installer ISO for a specific native kernel."""
import argparse
from pathlib import Path
import os
from shutil import copyfile, copyfileobj, which
import struct
import subprocess
import tempfile
from zlib import crc32

from package import BOOT_FILE, DATA_START, DISK_BYTES, FONT_LICENSE, LAST_SECTOR, SECTOR_BYTES, START_SECTOR, boot_disk
from sync_catalog import ROOT


def build_payload(kernel, workspace, arch, app=None):
    source = workspace / "disk.img"
    boot_disk(kernel, source, arch, app)
    records = bytearray()
    with source.open("rb") as image:
        image.seek(START_SECTOR * SECTOR_BYTES)
        for lba in range(START_SECTOR, DATA_START + 1 + (app is not None)):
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


def build_media(payload, workspace, output, arch, feature, usb=None):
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
    # Reserve room for the FAT metadata and keep the El Torito sector count
    # within the 16-bit catalog field. Small images retain the original size.
    mib_sectors = (1 << 20) // SECTOR_BYTES
    payload_sectors = (exe.stat().st_size + SECTOR_BYTES - 1) // SECTOR_BYTES
    sectors = max(16_384, (2 + payload_sectors // mib_sectors) * mib_sectors)
    if sectors > 65_535:
        raise ValueError("Installer exceeds the capacity of the UEFI optical boot image")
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
    write_output(staged, output)
    if usb:
        usb_disk = workspace / "installer.img"
        build_usb(exe, usb_disk, arch)
        write_output(usb_disk, usb)


def build_usb(executable, disk, arch):
    with disk.open("xb") as stream:
        stream.truncate(DISK_BYTES)
    partition_tool = which("sgdisk") or "/usr/sbin/sgdisk"
    commands = [
        [partition_tool, "--clear", f"--new=1:{START_SECTOR}:{LAST_SECTOR}",
         "--typecode=1:ef00", "--change-name=1:Kiwi Installer", str(disk)],
    ]
    partition = f"{disk}@@{START_SECTOR * SECTOR_BYTES}"
    commands += [
        ["mformat", "-i", partition, "-F", "-v", "KIWI_SETUP", "-T", str(LAST_SECTOR - START_SECTOR + 1), "::"],
        ["mmd", "-i", partition, "::/EFI", "::/EFI/BOOT"],
        ["mcopy", "-i", partition, str(executable), f"::/EFI/BOOT/{BOOT_FILE[arch]}"],
        ["mcopy", "-i", partition, str(FONT_LICENSE), "::/FONT-LICENSE.TXT"],
    ]
    for command in commands:
        subprocess.run(command, check=True)


def write_output(staged, output):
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
    parser.add_argument("--app", type=Path, help="Stage one offline signed Kiwi app")
    parser.add_argument("--output", required=True, type=Path, help="New ISO file path")
    parser.add_argument("--usb-output", type=Path, help="Also build a raw USB installer image")
    parser.add_argument("--interrupt-fixture", type=Path,
                        help="Also build a test-only ISO that pauses mid-install")
    args = parser.parse_args()
    if args.app and args.arch != "x86_64":
        parser.error("The offline app runtime requires x86-64")
    app = args.app.read_bytes() if args.app else None
    outputs = [(args.output, "installer")]
    if args.interrupt_fixture:
        outputs.append((args.interrupt_fixture, "installer-interrupt"))
    destinations = [path for path, _ in outputs]
    if args.usb_output:
        destinations.append(args.usb_output)
    if len({path.resolve() for path in destinations}) != len(destinations):
        parser.error("Each image needs a separate output path")
    for path in destinations:
        if path.exists():
            parser.error(f"Output already exists: {path}")
    with tempfile.TemporaryDirectory(prefix="kiwi-install-media-") as directory:
        workspace = Path(directory)
        payload = build_payload(args.kernel.resolve(strict=True), workspace, args.arch, app)
        for path, feature in outputs:
            usb = args.usb_output if feature == "installer" else None
            build_media(payload, workspace / feature, path, args.arch, feature, usb)
            print(path)
            if usb:
                print(usb)


if __name__ == "__main__":
    main()
