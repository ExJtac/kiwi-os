#!/usr/bin/env python3
"""Boot Kiwi in an x86-64 QEMU machine without networking or a host disk."""
import argparse
import os
from pathlib import Path
import re
import select
import shutil
import subprocess
import tempfile
import time


# Every suite boots with the supervisor protections and the random number
# generator a current PC provides.
PLAIN_CPU = "qemu64"
# OVMF starts its network stack only when the CPU offers random numbers. Its
# IPv6 address check then sends frames before Kiwi runs. A test that reads
# every frame on the link uses this CPU: the firmware stays silent.
SILENT_CPU = PLAIN_CPU + ",+smep,+smap,+umip"
CPU = SILENT_CPU + ",+rdrand"
SEED_CPU = CPU + ",+rdseed"


def entropy_source(cpu):
    """The source the kernel must name for its random address on this CPU."""
    if "+rdseed" in cpu:
        return "RDSEED"
    return "RDRAND" if "+rdrand" in cpu else "time stamp counter only, weak"


def qemu_command(firmware_code, guest_vars, memory_mib, disk, serial="stdio", *, writable=False, cpu=CPU):
    return [
        "qemu-system-x86_64", "-machine", "q35,accel=tcg",
        "-cpu", cpu, "-smp", "1", "-m", str(memory_mib), "-display", "none", "-serial", serial,
        "-monitor", "none", "-nic", "none", "-no-reboot",
        "-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={firmware_code}",
        "-drive", f"if=pflash,unit=1,format=raw,file={guest_vars}",
        "-drive", f"if=none,id=efi-disk,format=raw,readonly={'off' if writable else 'on'},file={disk}",
        "-device", "virtio-blk-pci,drive=efi-disk,disable-modern=on",
    ]


def terminate(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def boot(image, firmware_code, firmware_vars, memory_mib, cpu=CPU):
    with tempfile.TemporaryDirectory(prefix="kiwi-boot-") as temporary:
        work = Path(temporary)
        esp = work / "esp"
        boot_dir = esp / "EFI" / "BOOT"
        boot_dir.mkdir(parents=True)
        shutil.copyfile(image, boot_dir / "BOOTX64.EFI")
        guest_vars = work / "vars.fd"
        shutil.copyfile(firmware_vars, guest_vars)
        command = qemu_command(firmware_code, guest_vars, memory_mib, f"fat:ro:{esp}", cpu=cpu)
        transcript = bytearray()
        with subprocess.Popen(
            command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
        ) as process:
            try:
                deadline = time.monotonic() + 25
                while time.monotonic() < deadline:
                    ready, _, _ = select.select(
                        [process.stdout], [], [], max(0, deadline - time.monotonic())
                    )
                    if not ready:
                        break
                    chunk = os.read(process.stdout.fileno(), 65536)
                    if not chunk:
                        break
                    transcript.extend(chunk)
                    if b"Kiwi OS: kernel checkpoint reached" in transcript:
                        break
                    if len(transcript) > 1_000_000:
                        raise RuntimeError("Kiwi boot exceeded the serial output limit")
            finally:
                terminate(process)

    markers = (
        b"Kiwi OS: loader started",
        f"Kiwi OS: kernel address randomized ({entropy_source(cpu)})\r\n".encode(),
        b"Kiwi OS: firmware boot services exited",
        b"Kiwi OS: kernel page tables active",
        b"Kiwi OS: isolated processes passed timer preemption, IPC and fault recovery",
        b"Kiwi OS: kernel W^X active: ",
        b"Kiwi OS: kernel stack guard pages verified",
        b"Kiwi OS: CPU protections active: SMEP SMAP UMIP\r\n" if "+smep" in cpu
        else b"Kiwi OS: CPU protections missing: SMEP SMAP UMIP\r\n",
        b"Kiwi OS: kernel memory protections verified",
        b"Kiwi OS: kernel checkpoint reached",
    )
    positions = [transcript.find(marker) for marker in markers]
    pages = re.search(rb"Kiwi OS: conventional 4 KiB pages: (\d+)\r?\n", transcript)
    if -1 in positions or positions != sorted(positions) or not pages:
        tail = transcript[-4000:].decode(errors="replace")
        raise RuntimeError(f"Kiwi failed to reach the kernel checkpoint with {memory_mib} MiB\n{tail}")
    usable_pages = int(pages.group(1))
    if not 0 < usable_pages < memory_mib * 256:
        raise RuntimeError(f"Invalid conventional memory count: {usable_pages}")
    if b"qemu-system-x86_64: warning" in transcript:
        raise RuntimeError(f"QEMU cannot emulate {cpu}\n{transcript[:2000].decode(errors='replace')}")
    print(f"PASS: {memory_mib} MiB VM on {cpu}, random kernel address, firmware handoff, "
          f"isolated processes, memory protections and stack guards verified, "
          f"{usable_pages} conventional pages")
    return usable_pages


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path, help="the x86-64 Kiwi EFI executable")
    parser.add_argument("--firmware-code", type=Path, default=Path("/usr/share/OVMF/OVMF_CODE_4M.fd"))
    parser.add_argument("--firmware-vars", type=Path, default=Path("/usr/share/OVMF/OVMF_VARS_4M.fd"))
    args = parser.parse_args()
    for path in (args.image, args.firmware_code, args.firmware_vars):
        if not path.is_file():
            parser.error(f"Required file is missing: {path}")
    smaller = boot(args.image, args.firmware_code, args.firmware_vars, 128)
    larger = boot(args.image, args.firmware_code, args.firmware_vars, 512, SEED_CPU)
    if larger <= smaller:
        raise RuntimeError("The kernel did not detect the larger memory configuration")
    # An older CPU has no SMEP, SMAP, UMIP or random number generator. W^X and
    # the stack guards must hold there too, and the address still moves.
    boot(args.image, args.firmware_code, args.firmware_vars, 128, PLAIN_CPU)


if __name__ == "__main__":
    main()
