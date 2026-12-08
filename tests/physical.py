#!/usr/bin/env python3
"""Exercise a USB installer, native devices and dual boot on disposable Q35 disks."""
import argparse
from contextlib import contextmanager
from hashlib import sha256
import json
from pathlib import Path
import re
import shutil
import socket
import struct
import subprocess
import tempfile
from zlib import crc32

from boot import CPU
from desktop import monitor_command, wait_for
from install import Guest, TEST_KEY, check_gpt, digest, disk_image, terminate

SECTOR = 512
MIB = 1024 * 1024
ESP_START = 2048
ESP_END = 133119
PROTECTED_END = 231423
SHARED_SIZE = 224
LINUX_READY = "Kiwi test: Debian Linux userspace reached"
PROMPT = "Choose target number"
GRAPHICAL = "Kiwi OS: graphical desktop ready"


def execute(*command):
    subprocess.run(command, check=True, stdout=subprocess.DEVNULL)


def original_disk(path, linux_efi, encrypted):
    disk_image(path, SHARED_SIZE)
    gpt = shutil.which("sgdisk") or "/usr/sbin/sgdisk"
    execute(gpt, "--clear",
            f"--new=1:{ESP_START}:{ESP_END}", "--typecode=1:ef00", "--change-name=1:Existing Linux ESP",
            f"--new=2:{ESP_END + 1}:198655", "--typecode=2:8309", "--change-name=2:Protected data",
            f"--new=3:198656:{PROTECTED_END}", "--typecode=3:0700", "--change-name=3:Microsoft data layout",
            str(path))
    esp = f"{path}@@{ESP_START * SECTOR}"
    execute("mformat", "-i", esp, "-F", "-T", str(ESP_END - ESP_START + 1), "::")
    execute("mmd", "-i", esp, "::/EFI", "::/EFI/BOOT")
    execute("mcopy", "-i", esp, str(linux_efi), "::/EFI/BOOT/BOOTX64.EFI")
    with path.open("r+b") as disk:
        disk.seek((ESP_END + 1) * SECTOR)
        if encrypted:
            if encrypted.stat().st_size != (198655 - ESP_END) * SECTOR:
                raise ValueError("Provide a 32 MiB encrypted fixture")
            with encrypted.open("rb") as source:
                shutil.copyfileobj(source, disk)
        else:
            disk.write(b"opaque fixture data, not a LUKS filesystem")
        disk.seek(198656 * SECTOR)
        disk.write(b"preserve this Microsoft-data test partition byte for byte")
    return path


def evidence(disk):
    with disk.open("rb") as image:
        mbr = image.read(SECTOR)
        image.seek(2 * SECTOR)
        entries = image.read(3 * 128)
        image.seek(ESP_START * SECTOR)
        protected = sha256()
        for _ in range((PROTECTED_END - ESP_START + 1) * SECTOR // MIB):
            protected.update(image.read(MIB))
        pending = (PROTECTED_END - ESP_START + 1) * SECTOR % MIB
        protected.update(image.read(pending))
    return mbr, entries, protected.digest()


@contextmanager
def guest(args, work, disk, variables, *, usb=False, decoy=None, hid=False,
          headless=False, optical=None):
    qmp = work / "qmp.sock"
    if qmp.exists():
        qmp.unlink()
    command = [
        "qemu-system-x86_64", "-machine", "q35,accel=tcg", "-cpu", CPU,
        "-m", "512", "-display", "none", "-vga", "none" if headless else "std",
        "-serial", "stdio", "-monitor", "none", "-nic", "none", "-no-reboot",
        "-qmp", f"unix:{qmp},server=on,wait=off",
        "-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={args.firmware_code}",
        "-drive", f"if=pflash,unit=1,format=raw,file={variables}",
        "-drive", f"if=none,id=target,format=raw,file={disk}",
        "-device", "nvme,addr=0x5,drive=target,serial=kiwitest" + (",bootindex=2" if usb else ""),
    ]
    if optical:
        command += ["-cdrom", str(optical), "-boot", "order=d"]
    if decoy:
        command += ["-drive", f"if=none,id=decoy,format=raw,file={decoy}", "-device",
                    "nvme,addr=0x6,drive=decoy,serial=unselected"]
    if usb or hid:
        command += ["-device", "qemu-xhci,addr=0x7,id=xhci"]
    if usb:
        command += ["-drive", f"if=none,id=stick,file={args.usb},format=raw,readonly=on",
                    "-device", "usb-storage,bus=xhci.0,drive=stick,bootindex=1"]
    if hid:
        command += ["-device", "usb-kbd,bus=xhci.0", "-device", "usb-mouse,bus=xhci.0"]
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT) as process:
        try:
            yield Guest(process), qmp
        finally:
            terminate(process)


def choose(console, command, size=SHARED_SIZE):
    console.expect(PROMPT)
    match = re.search(rb"(\d+)\. " + str(size).encode() + rb" MiB, 512-byte sectors", console.transcript)
    if not match:
        raise RuntimeError("Target drive capacity was missing from the installer list")
    index = match[1].decode()
    console.send(f"{command} {index}" if command else index)
    return index


def varstore(path):
    from virt.firmware.varstore.edk2 import Edk2VarStore

    store = Edk2VarStore(str(path))
    return store, store.get_varlist()


def boot_order(variables):
    raw = bytes(variables["BootOrder"].data)
    return list(struct.unpack(f"<{len(raw) // 2}H", raw))


def kiwi_entry(variables):
    expected = "Kiwi OS\0".encode("utf-16-le")
    options = [int(name[4:], 16) for name, var in variables.items()
               if re.fullmatch(r"Boot[0-9A-F]{4}", name) and bytes(var.data)[6:].startswith(expected)]
    return options


def select_kiwi(path, number):
    store, variables = varstore(path)
    variables.set_boot_next(number)
    store.write_varstore(str(path), variables)


def graphical_input(console, qmp):
    console.expect("Kiwi OS: USB HID keyboard ready")
    console.expect("Kiwi OS: USB HID mouse ready")
    console.expect(GRAPHICAL)
    wait_for(console.process, qmp.is_socket, "native USB monitor socket")
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(6)
        sock.connect(str(qmp))
        with sock.makefile("rwb", buffering=0) as wire:
            if "QMP" not in json.loads(wire.readline()):
                raise RuntimeError("QMP handshake failed")
            monitor_command(wire, "qmp_capabilities")
            monitor_command(wire, "send-key", {"keys": [{"type": "qcode", "data": "3"}], "hold-time": 80})
            console.expect("Kiwi OS: view privacy")
            monitor_command(wire, "input-send-event", {"events": [
                {"type": "rel", "data": {"axis": "x", "value": 63}},
                {"type": "rel", "data": {"axis": "y", "value": 40}},
            ]})
            console.expect("Kiwi OS: pointer motion displayed")


def shared_tests(args, work):
    disk = original_disk(work / "existing.img", args.linux_efi, args.encrypted)
    decoy = disk_image(work / "unselected.img", 104)
    untouched = digest(decoy)
    original = evidence(disk)
    whole = digest(disk)
    variables = work / "vars.fd"
    shutil.copyfile(args.firmware_vars, variables)

    with guest(args, work, disk, variables) as (console, _):
        console.expect(LINUX_READY)
        console.process.wait(timeout=20)
    print("PASS: the pre-existing Debian Linux EFI image boots before installation", flush=True)

    with guest(args, work, disk, variables, usb=True, decoy=decoy) as (console, _):
        console.expect("Boot media: USB")
        console.expect("USB present")
        choose(console, "P")
        console.expect("Existing Linux ESP")
        console.expect("Preflight complete. No changes were made.")
    if digest(disk) != whole or digest(decoy) != untouched:
        raise RuntimeError("Read-only preflight changed a disk")
    print("PASS: firmware preflight booted from USB on xHCI and left both NVMe disks untouched", flush=True)

    with guest(args, work, disk, variables, usb=True, decoy=decoy) as (console, _):
        number = choose(console, "A")
        console.expect(f"Type ALONGSIDE {number} to apply")
        console.send(f"INSTALL {number}")
        console.expect("Install cancelled.")
    if digest(disk) != whole or digest(decoy) != untouched:
        raise RuntimeError("Cancel changed a disk")

    with disk.open("r+b") as stream:
        stream.seek((PROTECTED_END + 1) * SECTOR)
        stream.write(b"existing only in the unallocated range")
    dirty = digest(disk)
    with guest(args, work, disk, variables, usb=True, decoy=decoy) as (console, _):
        choose(console, "A")
        console.expect("The unallocated range contains existing data.")
    if digest(disk) != dirty:
        raise RuntimeError("Rejected alongside installation changed a disk")
    with disk.open("r+b") as stream:
        stream.seek((PROTECTED_END + 1) * SECTOR)
        stream.write(bytes(SECTOR))
    if digest(disk) != whole:
        raise RuntimeError("Test harness did not restore the original free space")
    print("PASS: cancellation and data in unallocated space both prevent shared-disk writes", flush=True)

    with guest(args, work, disk, variables, usb=True, decoy=decoy) as (console, _):
        number = choose(console, "A")
        console.expect("Create Kiwi boot")
        console.expect("Create Kiwi files")
        console.expect(f"Type ALONGSIDE {number} to apply")
        _, before_vars = varstore(variables)
        earlier_order = boot_order(before_vars)
        console.send(f"ALONGSIDE {number}")
        console.expect("Install complete.")

    check_gpt(disk)
    if evidence(disk) != original or digest(decoy) != untouched:
        raise RuntimeError("Installation changed the previous partitions, MBR or unselected disk")
    _, after_vars = varstore(variables)
    entries = kiwi_entry(after_vars)
    if len(entries) != 1 or boot_order(after_vars) != earlier_order + entries:
        raise RuntimeError("The installer did not append a distinct Kiwi boot entry")
    if any(bytes(before_vars[f"Boot{i:04X}"].data) != bytes(after_vars[f"Boot{i:04X}"].data)
           for i in earlier_order if f"Boot{i:04X}" in before_vars):
        raise RuntimeError("The installer changed an existing boot entry")
    print("PASS: alongside install preserved both existing data areas, the old EFI partition, and boot entries", flush=True)

    with guest(args, work, disk, variables) as (console, _):
        console.expect(LINUX_READY)
        console.process.wait(timeout=20)
    select_kiwi(variables, entries[0])
    with guest(args, work, disk, variables, hid=True) as (console, qmp):
        console.expect("Kiwi OS: native NVMe namespace ready")
        console.expect("Kiwi data volume mounted")
        if args.skip_hid:
            console.expect(GRAPHICAL)
        else:
            graphical_input(console, qmp)
    print("PASS: Debian Linux and Kiwi boot from one NVMe disk with the installer removed", flush=True)
    if not args.skip_hid:
        print("PASS: native xHCI USB keyboard opened Privacy and USB mouse motion was displayed", flush=True)

    store, saved = varstore(variables)
    del saved[f"Boot{entries[0]:04X}"]
    saved["BootOrder"].data = b"".join(struct.pack("<H", n) for n in boot_order(saved) if n != entries[0])
    store.write_varstore(str(variables), saved)
    before = digest(disk)
    with guest(args, work, disk, variables, usb=True, decoy=decoy) as (console, _):
        number = choose(console, "R")
        console.expect(f"Type REPAIR {number} to apply")
        console.send(f"REPAIR {number}")
        console.expect("Kiwi OS is registered in the UEFI boot menu.")
    _, repaired = varstore(variables)
    entries = kiwi_entry(repaired)
    if len(entries) != 1 or boot_order(repaired)[-1] != entries[0] or digest(disk) != before:
        raise RuntimeError("Boot entry repair did not restore the firmware entry without disk changes")
    select_kiwi(variables, entries[0])
    with guest(args, work, disk, variables, headless=True) as (console, _):
        console.expect("Kiwi data volume mounted")
        console.expect("kiwi setup> ")
    print("PASS: firmware entry repair restored Kiwi boot without writing the NVMe disk", flush=True)


def interrupted_shared(args, work):
    disk = original_disk(work / "interrupted.img", args.linux_efi, args.encrypted)
    variables = work / "interrupted-vars.fd"
    shutil.copyfile(args.firmware_vars, variables)
    original = evidence(disk)
    with disk.open("rb") as stream:
        stream.seek(SECTOR)
        primary = stream.read(33 * SECTOR)
    with guest(args, work, disk, variables, optical=args.interrupt_iso) as (console, _):
        number = choose(console, "A")
        console.expect(f"Type ALONGSIDE {number} to apply")
        console.send(f"ALONGSIDE {number}")
        console.expect("Test interruption point: shared backup GPT verified, primary GPT unchanged.")
        console.process.kill()
    with disk.open("rb") as stream:
        stream.seek(SECTOR)
        after = stream.read(33 * SECTOR)
        stream.seek(-33 * SECTOR, 2)
        secondary = stream.read(32 * SECTOR)
        header = bytearray(stream.read(SECTOR))
    if after != primary or evidence(disk) != original:
        raise RuntimeError("Interrupted GPT publication changed the primary GPT or an existing partition")
    expected_crc = struct.unpack_from("<I", header, 16)[0]
    expected_table_crc = struct.unpack_from("<I", header, 88)[0]
    header[16:20] = bytes(4)
    if header[:8] != b"EFI PART" or crc32(header[:92]) != expected_crc or crc32(secondary) != expected_table_crc:
        raise RuntimeError("Interrupted installation did not leave a valid secondary GPT")
    with guest(args, work, disk, variables, usb=True) as (console, _):
        choose(console, "A")
        console.expect("No changes were made.")
    shutil.copyfile(args.firmware_vars, variables)
    with guest(args, work, disk, variables) as (console, _):
        console.expect(LINUX_READY)
        console.process.wait(timeout=20)
    if evidence(disk) != original:
        raise RuntimeError("The previous operating system's partitions changed after interruption")
    print("PASS: interrupted shared GPT publication kept the original Linux bootable and any retry read-only", flush=True)


def blank_tests(args, work):
    disk = disk_image(work / "blank-nvme.img", 96)
    variables = work / "blank-vars.fd"
    shutil.copyfile(args.firmware_vars, variables)
    with guest(args, work, disk, variables, usb=True) as (console, _):
        console.expect("Boot media: USB")
        number = choose(console, "", 96)
        console.expect(f"Type INSTALL {number} to apply")
        console.send(f"INSTALL {number}")
        console.expect("Install complete.")
    check_gpt(disk)
    shutil.copyfile(args.firmware_vars, variables)
    with guest(args, work, disk, variables, headless=True) as (console, _):
        console.expect("Kiwi OS: native NVMe namespace ready")
        console.expect("Kiwi data volume mounted")
        console.expect("kiwi setup> ")
        console.send(f"enroll ssh-ed25519 {TEST_KEY}")
        console.expect("Public key saved.")
    with guest(args, work, disk, variables, headless=True) as (console, _):
        console.expect("kiwi setup> ")
        console.send("key-status")
        console.expect("A public key is saved on this disk.")
    print("PASS: USB spare-drive installation and durable native NVMe writes across cold boots", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("usb", type=Path)
    parser.add_argument("--firmware-code", type=Path, default=Path("/usr/share/OVMF/OVMF_CODE_4M.fd"))
    parser.add_argument("--firmware-vars", type=Path, default=Path("/usr/share/OVMF/OVMF_VARS_4M.fd"))
    parser.add_argument("--linux-efi", type=Path, help="Linux EFI image that prints the expected boot marker")
    parser.add_argument("--encrypted", type=Path, help="Optional 32 MiB LUKS fixture to place in the shared disk")
    parser.add_argument("--interrupt-iso", type=Path, help="Test-only ISO built from the same payload")
    parser.add_argument("--skip-hid", action="store_true", help="Check boot and disks without driving the USB keyboard and mouse")
    parser.add_argument("--skip-blank", action="store_true", help="Only run the shared-disk checks")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="kiwi-physical-test-") as directory:
        work = Path(directory)
        if not args.skip_blank:
            blank_tests(args, work)
        if args.linux_efi:
            shared_tests(args, work)
            if args.interrupt_iso:
                interrupted_shared(args, work)


if __name__ == "__main__":
    main()
