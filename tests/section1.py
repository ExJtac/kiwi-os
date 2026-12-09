#!/usr/bin/env python3
"""Verify hardware, disk recovery and an isolated UDP peer in x86-64 QEMU."""
import argparse
from contextlib import contextmanager
from pathlib import Path
import re
import shutil
import socket
import struct
import subprocess
import tempfile

from boot import CPU, SILENT_CPU, qemu_command, terminate
from desktop import OVMF, wait_for

SECTOR = 512
FIRST_LBA = 2048
TYPE = "d17f426a-3289-4fd7-98ea-d16b5ab93b07"
GUEST_IP = bytes((192, 0, 2, 2))
HOST_IP = bytes((192, 0, 2, 1))
GUEST_MAC = bytes.fromhex("5254007a0202")
HOST_MAC = bytes.fromhex("0254007a0201")
HEADLESS = "no framebuffer; serial diagnostics active"


def disk_with_store(disk):
    with disk.open("xb") as stream:
        stream.truncate(8 * 1024 * 1024)
    subprocess.run([
        shutil.which("sgdisk") or "/usr/sbin/sgdisk", "--clear",
        f"--new=1:{FIRST_LBA}:4095", f"--typecode=1:{TYPE}",
        str(disk),
    ], stdout=subprocess.DEVNULL, check=True)
    with disk.open("r+b") as stream:
        stream.seek(FIRST_LBA * SECTOR)
        stream.write(b"KIWIFS01")


def flip(disk, offset):
    with disk.open("r+b") as stream:
        stream.seek(offset)
        byte = stream.read(1)
        assert len(byte) == 1
        stream.seek(offset)
        stream.write(bytes((byte[0] ^ 1,)))


@contextmanager
def guest(work, image, firmware_code, firmware_vars, extra, cpu=CPU):
    with tempfile.TemporaryDirectory(prefix="boot-", dir=work) as boot:
        run = Path(boot)
        esp = run / "esp"
        boot_dir = esp / "EFI" / "BOOT"
        boot_dir.mkdir(parents=True)
        shutil.copyfile(image, boot_dir / "BOOTX64.EFI")
        vars_path = run / "vars.fd"
        shutil.copyfile(firmware_vars, vars_path)
        trace = run / "serial.log"
        errors = run / "qemu.log"
        command = qemu_command(firmware_code, vars_path, 128, f"fat:ro:{esp}", f"file:{trace}", cpu=cpu)
        command.extend(["-vga", "none", *extra])

        def output():
            return trace.read_text(errors="replace") if trace.exists() else ""

        with errors.open("wb") as log, subprocess.Popen(command, stdout=log, stderr=log) as process:
            try:
                yield process, output
            except (AssertionError, OSError, RuntimeError) as error:
                raise RuntimeError(f"{error}\n{output()}\n{errors.read_text(errors='replace')}") from error
            finally:
                terminate(process)


def verify_address(work, image, firmware_code, firmware_vars, standard_image):
    """The lab build prints the kernel's base. It must move between boots."""
    randomized = "kernel address randomized (RDRAND)"

    def boot(efi):
        with guest(work, efi, firmware_code, firmware_vars, []) as (process, output):
            wait_for(process, lambda: HEADLESS in output(), "serial-only Kiwi boot")
            text = output()
            assert randomized in text, f"Missing {randomized}"
            return re.findall(r"Kiwi OS: kernel base (\d+)\r?\n", text)

    bases = []
    for _ in range(4):
        printed = boot(image)
        assert len(printed) == 1, "The lab build did not print one kernel base"
        base = int(printed[0])
        assert base % 4096 == 0 and 0x10_0000 <= base < 1 << 32, f"Invalid kernel base {base:#x}"
        bases.append(base)
    # Two of four boots share an address about once in 5,000 runs. Two such
    # pairs in one run mean the address is not random.
    assert len(set(bases)) >= 3, f"The kernel base repeated: {[hex(base) for base in bases]}"
    if standard_image:
        assert not boot(standard_image), "The standard build disclosed the kernel base"
    print(f"PASS: kernel ran at {len(set(bases))} different random addresses in 4 boots, "
          "and only the lab build disclosed them")


def verify_storage(work, image, firmware_code, firmware_vars, standard_image):
    disk = work / "kiwi-data.img"
    disk_with_store(disk)
    drive = [
        "-drive", f"if=none,id=kiwi-data,format=raw,file={disk}",
        "-device", "virtio-blk-pci,drive=kiwi-data,disable-modern=on",
    ]

    def boot_for(expected, excluded=(), efi=image):
        with guest(work, efi, firmware_code, firmware_vars, drive) as (process, output):
            wait_for(process, lambda: HEADLESS in output(), "serial-only Kiwi boot")
            text = output()
            for item in (*expected, HEADLESS):
                assert item in text, f"Missing {item}"
            for item in excluded:
                assert item not in text, f"Unexpected {item}"

    if standard_image:
        before = disk.read_bytes()
        boot_for(("Kiwi data volume mounted",), ("committed boot.txt",), standard_image)
        assert disk.read_bytes() == before, "The standard build wrote to a data volume"
    boot_for(("committed boot.txt generation 1",))
    boot_for(("recovered boot.txt generation 1", "committed boot.txt generation 2"))
    boot_for(("recovered boot.txt generation 2",), ("committed boot.txt",))
    flip(disk, (FIRST_LBA + 2) * SECTOR + 56)
    boot_for(("recovered boot.txt generation 1", "committed boot.txt generation 2"))
    capacity = disk.stat().st_size // SECTOR
    header_crc_offsets = (SECTOR + 16, (capacity - 1) * SECTOR + 16)
    # OVMF repairs a primary GPT when the backup is valid. Damage both
    # copies so the bad metadata reaches the Kiwi parser.
    for offset in header_crc_offsets:
        flip(disk, offset)
    before = disk.read_bytes()
    boot_for(("GPT header checksum failed",), ("Kiwi data volume mounted", "committed boot.txt"))
    assert disk.read_bytes() == before, "A rejected GPT header was followed by a disk write"
    for offset in header_crc_offsets:
        flip(disk, offset)
    for offset in (2 * SECTOR + 56, (capacity - 33) * SECTOR + 56):
        flip(disk, offset)
    before = disk.read_bytes()
    boot_for(("GPT partition table checksum failed",), ("Kiwi data volume mounted", "committed boot.txt"))
    assert disk.read_bytes() == before, "A rejected GPT table was followed by a disk write"
    print("PASS: headless serial boot, VirtIO disk I/O, file commit across reboots, damaged-copy recovery, and rejected GPT CRCs without writes")


def checksum(data):
    if len(data) % 2:
        data += b"\0"
    total = sum(struct.unpack(f"!{len(data) // 2}H", data))
    while total > 0xFFFF:
        total = (total >> 16) + (total & 0xFFFF)
    return total ^ 0xFFFF


def udp_reply(payload, corrupt=False):
    udp_length = 8 + len(payload)
    udp = struct.pack("!4H", 37002, 37001, udp_length, 0) + payload
    pseudo = HOST_IP + GUEST_IP + struct.pack("!BBH", 0, 17, udp_length)
    udp_sum = checksum(pseudo + udp) or 0xFFFF
    if corrupt:
        udp_sum ^= 1
    udp = udp[:6] + struct.pack("!H", udp_sum) + udp[8:]
    ip = struct.pack("!BBHHHBBH4s4s", 0x45, 0, 20 + udp_length, 1, 0x4000, 64, 17, 0, HOST_IP, GUEST_IP)
    ip = ip[:10] + struct.pack("!H", checksum(ip)) + ip[12:]
    return GUEST_MAC + HOST_MAC + b"\x08\x00" + ip + udp


def verify_network(work, image, firmware_code, firmware_vars, standard_image):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as peer:
        peer.bind(("127.0.0.1", 0))
        peer.settimeout(18)
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as reserve:
            reserve.bind(("127.0.0.1", 0))
            guest_port = reserve.getsockname()[1]
        port = peer.getsockname()[1]
        vm_address = ("127.0.0.1", guest_port)
        device = [
            "-netdev", f"socket,id=kiwi-lab,udp=127.0.0.1:{port},localaddr=127.0.0.1:{guest_port}",
            "-device", "virtio-net-pci,netdev=kiwi-lab,mac=52:54:00:7a:02:02,disable-modern=on,rombar=0",
        ]
        with guest(work, image, firmware_code, firmware_vars, device, SILENT_CPU) as (process, output):
            request, sender = peer.recvfrom(2048)
            assert sender == vm_address, f"Datagram from {sender}, not the guest at {vm_address}"
            assert request[:14] == bytes([0xFF] * 6) + GUEST_MAC + b"\x08\x06", f"Not an ARP request: {request.hex()}"
            assert request[20:22] == b"\x00\x01" and request[22:32] == GUEST_MAC + GUEST_IP
            assert request[38:42] == HOST_IP
            answer = (GUEST_MAC + HOST_MAC + b"\x08\x06\x00\x01\x08\x00\x06\x04\x00\x02"
                      + HOST_MAC + HOST_IP + GUEST_MAC + GUEST_IP)
            peer.sendto(answer, vm_address)

            packet, sender = peer.recvfrom(2048)
            assert sender == vm_address and packet[:14] == HOST_MAC + GUEST_MAC + b"\x08\x00"
            ip, udp = packet[14:34], packet[34:]
            assert ip[9] == 17 and ip[12:20] == GUEST_IP + HOST_IP and checksum(ip) == 0
            source, dest, length, _ = struct.unpack("!4H", udp[:8])
            assert (source, dest) == (37001, 37002) and udp[8:length] == b"kiwi-udp"
            assert checksum(GUEST_IP + HOST_IP + struct.pack("!BBH", 0, 17, length) + udp[:length]) == 0
            peer.sendto(udp_reply(b"bad checksum", corrupt=True), vm_address)
            peer.sendto(udp_reply(b"peer-ack"), vm_address)
            wait_for(process, lambda: HEADLESS in output(), "headless network test")
            assert "ARP and IPv4 UDP round trip passed" in output()
        if standard_image:
            with guest(work, standard_image, firmware_code, firmware_vars, device, SILENT_CPU) as (process, output):
                wait_for(process, lambda: HEADLESS in output(), "standard guest boot with Ethernet")
                assert "VirtIO Ethernet ready" in output()
                peer.settimeout(0.5)
                try:
                    peer.recvfrom(2048)
                except TimeoutError:
                    pass
                else:
                    raise AssertionError("The standard build transmitted unsolicited Ethernet traffic")
    print("PASS: VirtIO Ethernet, ARP and both directions of validated IPv4 UDP on a loopback-only virtual link")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path, help="EFI built with --features section1-probe")
    parser.add_argument("--standard-image", type=Path, help="also prove standard boots make no writes or sends")
    parser.add_argument("--firmware-code", type=Path, default=OVMF / "OVMF_CODE_4M.fd")
    parser.add_argument("--firmware-vars", type=Path, default=OVMF / "OVMF_VARS_4M.fd")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="kiwi-section1-") as path:
        work = Path(path)
        verify_address(work, args.image, args.firmware_code, args.firmware_vars, args.standard_image)
        verify_storage(work, args.image, args.firmware_code, args.firmware_vars, args.standard_image)
        verify_network(work, args.image, args.firmware_code, args.firmware_vars, args.standard_image)


if __name__ == "__main__":
    main()
