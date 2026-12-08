#!/usr/bin/env python3
"""Build the Linux fault fixture or exercise the pinned BusyBox app in QEMU."""
import argparse
from pathlib import Path
import shutil
import subprocess
import tempfile

from boot import CPU
from desktop import OVMF
from private_apps import ASK, RESULT, privacy_window, unpack, write_documents
from workspace import open_workspace

APP = "reviewed Linux BusyBox ready for file consent"
WORDS = "BusyBox wc stdout words 4"


def fault_fixture(destination):
    """Build the test-only ELF using GNU x86-64 binutils."""
    assembly = b"""
.intel_syntax noprefix
.global _start
.text
_start:
    # No selected file was granted to this fixture.
    xor eax, eax
    xor edi, edi
    mov rsi, rsp
    mov edx, 1
    syscall
    cmp rax, -13
    jne failed

    # Ambient file and network calls have no provider.
    mov eax, 2
    xor edi, edi
    xor esi, esi
    xor edx, edx
    syscall
    cmp rax, -38
    jne failed
    mov eax, 41
    syscall
    cmp rax, -38
    jne failed

    # The Linux process must fault when it reads a supervisor page.
    mov eax, 0x100000
    mov al, [rax]
failed:
    mov eax, 60
    mov edi, 1
    syscall
"""
    with tempfile.TemporaryDirectory(prefix="kiwi-linux-fixture-") as directory:
        work = Path(directory)
        obj, elf = work / "fixture.o", work / "fixture.elf"
        subprocess.run(["as", "--64", "-o", obj, "-"], input=assembly, check=True)
        subprocess.run(["ld", "-m", "elf_x86_64", "-static", "-nostdlib", "--build-id=none",
                        "-o", elf, obj], check=True)
        with elf.open("rb") as source, destination.open("xb") as output:
            shutil.copyfileobj(source, output)


def verify(args, work):
    disk = work / "busybox.img"
    unpack(args.package, disk)
    with open_workspace(work, disk, args.firmware_code, args.firmware_vars, work, cpu=CPU + ",+rdrand") as ui:
        write_documents(ui)
        privacy_window(ui)

        marker = len(ui.output())
        ui.key("l", marker=ASK)
        ui.expect(marker, APP)
        ui.shot("linux-file-prompt")
        ui.key("3", marker="selected file blocked")
        assert WORDS not in ui.output()[marker:]
        assert RESULT not in ui.output()[marker:]
        ui.key("v", marker="saved file permissions revoked")
        print("PASS: BusyBox remained paused and received no data after Block", flush=True)

        start = len(ui.output())
        ui.key("l", marker=ASK)
        ui.key("1", marker=RESULT)
        ui.expect(start, WORDS)
        ui.shot("linux-word-count")
        ui.key("l", marker=ASK)
        ui.key("esc", marker="selected file blocked")
        print("PASS: the unmodified Debian BusyBox counted four approved words and Allow once expired", flush=True)

        start = len(ui.output())
        ui.key("k", marker="Linux process fault vector 14")
        ui.expect(start, "Linux stdin denied without a file grant")
        ui.expect(start, "unavailable Linux service 2\n")
        ui.expect(start, "unavailable Linux service 41\n")
        ui.expect(start, "Kiwi stopped the app when it tried a protected operation.")
        ui.key("f4", marker="window focused Editor")
        ui.key("end")
        ui.type(" two more")
        ui.key("ctrl", "s", marker="document safely saved")
        privacy_window(ui)
        ui.key("l", marker=ASK)
        start = len(ui.output())
        ui.key("1", marker=RESULT)
        ui.expect(start, "BusyBox wc stdout words 6")
        print("PASS: ambient file and network calls were unavailable, and wc counted the edited file after a process fault", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--package", type=Path, help="VM ZIP built with linux-pilot-probe")
    group.add_argument("--write-fault-fixture", type=Path)
    parser.add_argument("--firmware-code", type=Path, default=OVMF / "OVMF_CODE_4M.fd")
    parser.add_argument("--firmware-vars", type=Path, default=OVMF / "OVMF_VARS_4M.fd")
    args = parser.parse_args()
    if args.write_fault_fixture:
        fault_fixture(args.write_fault_fixture)
    else:
        with tempfile.TemporaryDirectory(prefix="kiwi-linux-test-") as directory:
            verify(args, Path(directory))


if __name__ == "__main__":
    main()
