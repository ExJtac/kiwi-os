#!/usr/bin/env python3
"""Exercise the Kiwi installer and installed disk in disposable UEFI guests."""
import argparse
import base64
from contextlib import contextmanager
from hashlib import file_digest
import os
from pathlib import Path
import re
import select
import shutil
import subprocess
import tempfile
import time

from boot import qemu_command, terminate

PROMPT = "Choose target number"
CONFIRM = "Type INSTALL 1 to apply"
COMPLETE = "Install complete."
CHECKPOINT = "Kiwi OS: kernel checkpoint reached"
HEADLESS = "Kiwi OS: no framebuffer; serial diagnostics active"
ARM_CHECKPOINT = "Kiwi OS ARM64: conventional 4 KiB pages = "
SECTOR_BYTES = 512
JOURNAL_LBA = 128
# Public Ed25519 key from RFC 8032's first test vector.
TEST_KEY = base64.b64encode(
    b"\x00\x00\x00\x0bssh-ed25519\x00\x00\x00\x20"
    + bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
).decode()


class Guest:
    def __init__(self, process):
        self.process = process
        self.transcript = bytearray()
        self.cursor = 0

    def expect(self, marker, seconds=60):
        expected = marker.encode()
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            position = self.transcript.find(expected, self.cursor)
            if position >= 0:
                self.cursor = position + len(expected)
                return
            ready, _, _ = select.select([self.process.stdout], [], [], max(0, deadline - time.monotonic()))
            if not ready:
                break
            chunk = os.read(self.process.stdout.fileno(), 65_536)
            if not chunk:
                break
            self.transcript.extend(chunk)
            if len(self.transcript) > 1_000_000:
                break
        raise RuntimeError(f"Expected {marker!r}\n{self.transcript[-8000:].decode(errors='replace')}")

    def send(self, line):
        self.process.stdin.write(line.encode() + b"\r")
        self.process.stdin.flush()


@contextmanager
def run(command):
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT) as process:
        try:
            yield Guest(process)
        finally:
            terminate(process)


def disk_image(path, mebibytes):
    with path.open("xb") as stream:
        stream.truncate(mebibytes * 1024 * 1024)
    return path


def digest(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").digest()


def journal(path):
    with path.open("rb") as stream:
        stream.seek(JOURNAL_LBA * SECTOR_BYTES)
        return stream.read(SECTOR_BYTES)


def x86_guest(args, work, disk, iso=None, *, headless=False):
    variables = work / "vars.fd"
    shutil.copyfile(args.firmware_vars, variables)
    command = qemu_command(args.firmware_code, variables, 512, disk, writable=True)
    if iso:
        command += ["-cdrom", str(iso), "-boot", "order=d"]
    if headless:
        command += ["-vga", "none"]
    return run(command)


def arm_guest(args, work, disk, iso=None):
    variables = work / "arm-vars.fd"
    shutil.copyfile(args.arm_firmware_vars, variables)
    command = [
        "qemu-system-aarch64", "-machine", "virt,accel=tcg", "-cpu", "cortex-a57", "-m", "512",
        "-display", "none", "-serial", "stdio", "-monitor", "none", "-nic", "none", "-no-reboot",
        "-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={args.arm_firmware_code}",
        "-drive", f"if=pflash,unit=1,format=raw,file={variables}",
        "-drive", f"if=none,id=target,format=raw,file={disk}",
        "-device", "virtio-blk-pci,drive=target,bootindex=2",
    ]
    if iso:
        command += ["-device", "virtio-scsi-pci,id=scsi",
                    "-drive", f"if=none,id=installer,format=raw,readonly=on,file={iso}",
                    "-device", "scsi-cd,bus=scsi.0,drive=installer,bootindex=0"]
    return run(command)


def select_drive(guest):
    guest.expect(PROMPT)
    guest.send("1")


def confirm(guest):
    guest.expect("Kiwi boot (EFI/FAT32)")
    guest.expect("Kiwi files")
    guest.expect(CONFIRM)
    guest.send("INSTALL 1")


def check_gpt(path):
    tool = shutil.which("sgdisk") or "/usr/sbin/sgdisk"
    result = subprocess.run([tool, "--verify", str(path)], check=True, capture_output=True, text=True)
    if "No problems found" not in result.stdout:
        raise RuntimeError(result.stdout + result.stderr)
    if journal(path) != bytes(SECTOR_BYTES):
        raise RuntimeError("Completed installation left a recovery marker")


def x86_tests(args, work):
    scratch = disk_image(work / "untouched.img", 80)
    initial = digest(scratch)
    with x86_guest(args, work, scratch, args.iso) as guest:
        select_drive(guest)
        guest.expect(CONFIRM)
        guest.send("INSTALL 2")
        guest.expect("Install cancelled. No changes were made.")
    if digest(scratch) != initial:
        raise RuntimeError("Cancellation changed the disk")
    print("PASS: wrong confirmation leaves a blank drive byte-for-byte unchanged", flush=True)

    with scratch.open("r+b") as stream:
        stream.seek(70 * 1024 * 1024)
        stream.write(b"keep this")
    original = digest(scratch)
    with x86_guest(args, work, scratch, args.iso) as guest:
        select_drive(guest)
        guest.expect("This drive contains existing or unrecognized data. No changes were made.")
    if digest(scratch) != original:
        raise RuntimeError("Refusal changed the nonblank disk")
    print("PASS: data outside the partition map is detected without writing to the disk", flush=True)

    clean = disk_image(work / "clean.img", 96)
    with x86_guest(args, work, clean, args.iso) as guest:
        select_drive(guest)
        confirm(guest)
        guest.expect(COMPLETE)
    check_gpt(clean)
    with x86_guest(args, work, clean) as guest:
        guest.expect(CHECKPOINT)
        guest.expect("Kiwi OS: framebuffer")
    print("PASS: clean x86-64 install, valid GPT and graphical boot with the ISO removed", flush=True)

    if args.interrupt_iso:
        interrupted = disk_image(work / "interrupted.img", 96)
        with x86_guest(args, work, interrupted, args.interrupt_iso) as guest:
            select_drive(guest)
            confirm(guest)
            guest.expect("Test interruption point: file writes verified, partition table pending.")
            guest.process.kill()
        if not journal(interrupted).startswith(b"KIWIINS3"):
            raise RuntimeError("No recovery record survived the forced stop")
        foreign = work / "interrupted-with-foreign-data.img"
        shutil.copyfile(interrupted, foreign)
        with foreign.open("r+b") as stream:
            stream.seek(85 * 1024 * 1024)
            stream.write(b"foreign data")
        before = digest(foreign)
        with x86_guest(args, work, foreign, args.iso) as guest:
            select_drive(guest)
            guest.expect("This drive contains existing or unrecognized data. No changes were made.")
        if digest(foreign) != before:
            raise RuntimeError("Recovery changed a disk containing unrelated data")
        print("PASS: recovery refuses unrelated data even with a valid recovery marker", flush=True)
        with x86_guest(args, work, interrupted, args.iso) as guest:
            select_drive(guest)
            guest.expect("Found an interrupted installation")
            confirm(guest)
            guest.expect(COMPLETE)
        check_gpt(interrupted)
        with x86_guest(args, work, interrupted, headless=True) as guest:
            guest.expect(HEADLESS)
            guest.expect("kiwi setup> ")
            guest.send("key-status")
            guest.expect("No public key is saved on this disk.")
            guest.send("enroll ssh-ed25519 invalid")
            guest.expect("No key was saved.")
            guest.send(f"enroll ssh-ed25519 {TEST_KEY}")
            guest.expect("Public key saved. SSH service is offline.")
        print("PASS: interrupted install resumes and boots headless with the ISO removed", flush=True)
        with x86_guest(args, work, interrupted, headless=True) as guest:
            guest.expect("kiwi setup> ")
            guest.send("key-status")
            guest.expect("A public key is saved on this disk. SSH service is offline.")
            guest.send(f"enroll ssh-ed25519 {TEST_KEY}")
            guest.expect("A public key file already exists. No key was changed.")
        print("PASS: serial setup rejects malformed public keys and saves an Ed25519 key across reboot", flush=True)


def arm_tests(args, work):
    disk = disk_image(work / "arm64.img", 96)
    with arm_guest(args, work, disk, args.arm_iso) as guest:
        select_drive(guest)
        confirm(guest)
        guest.expect(COMPLETE)
    check_gpt(disk)
    with arm_guest(args, work, disk) as guest:
        guest.expect("Kiwi OS ARM64: native UEFI entry")
        guest.expect("Kiwi OS ARM64: kernel running after ExitBootServices")
        guest.expect(ARM_CHECKPOINT)
        page_count = re.search(rb"conventional 4 KiB pages = ([1-9][0-9]*)", guest.transcript)
        if not page_count:
            guest.expect("\r\n")
            page_count = re.search(rb"conventional 4 KiB pages = ([1-9][0-9]*)", guest.transcript)
        if not page_count or not 0 < int(page_count[1]) < 512 * 256:
            raise RuntimeError("ARM64 reported an invalid conventional page count")
    print("PASS: native ARM64 ISO installed and booted through the UEFI handoff in QEMU virt", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("iso", nargs="?", type=Path)
    parser.add_argument("--interrupt-iso", type=Path)
    parser.add_argument("--firmware-code", type=Path, default=Path("/usr/share/OVMF/OVMF_CODE_4M.fd"))
    parser.add_argument("--firmware-vars", type=Path, default=Path("/usr/share/OVMF/OVMF_VARS_4M.fd"))
    parser.add_argument("--arm-iso", type=Path)
    parser.add_argument("--arm-firmware-code", type=Path, default=Path("/usr/share/AAVMF/AAVMF_CODE.fd"))
    parser.add_argument("--arm-firmware-vars", type=Path, default=Path("/usr/share/AAVMF/AAVMF_VARS.fd"))
    args = parser.parse_args()
    if not (args.iso or args.arm_iso):
        parser.error("Provide at least one installer ISO.")
    with tempfile.TemporaryDirectory(prefix="kiwi-install-test-") as temporary:
        work = Path(temporary)
        if args.iso:
            x86_tests(args, work)
        if args.arm_iso:
            arm_tests(args, work)


if __name__ == "__main__":
    main()
