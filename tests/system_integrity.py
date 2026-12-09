#!/usr/bin/env python3
"""Boot the signed recovery selector and verify candidate rollback in QEMU."""
import argparse
from pathlib import Path
import shutil
import sys
import tempfile

from typing import NamedTuple

from boot import qemu_command
from desktop import OVMF
from install import run

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
from package import boot_disk

CHECKPOINT = "Kiwi OS: kernel checkpoint reached"
PROMPT = "Press Enter for the known-good system"
ENFORCED = "Firmware Secure Boot is enforced."
DENIALS = (b"Access Denied", b"Security Violation")


class Firmware(NamedTuple):
    code: Path
    variables: Path
    # The Secure Boot build of OVMF keeps its variables behind system management mode.
    secure: bool


def boot(image, firmware, work):
    work.mkdir(parents=True)
    disk = work / "boot.img"
    boot_disk(image, disk)
    variables = work / "vars.fd"
    shutil.copyfile(firmware.variables, variables)
    command = qemu_command(firmware.code, variables, 512, disk, writable=True)
    command += ["-vga", "none"]
    if firmware.secure:
        command[2] += ",smm=on"
        command += ["-global", "driver=cfi.pflash01,property=secure,value=on"]
    return run(command)


def releases(image, firmware, work, enforced):
    """Both releases verify and each one boots. The selector must name the firmware state."""
    with boot(image, firmware, work / "current") as console:
        if enforced:
            console.expect(ENFORCED)
        console.expect("Known-good system verified, release 1.")
        # Firmware with no keys enrolled reports the state as off or not at all.
        if not enforced and ENFORCED.encode() in console.transcript:
            raise RuntimeError("The selector reported Secure Boot on firmware that does not enforce it")
        console.expect("Candidate system verified, release 2.")
        console.expect(PROMPT)
        console.send("")
        console.expect("Booting known-good release 1.")
        console.expect(CHECKPOINT)
    with boot(image, firmware, work / "candidate") as console:
        console.expect(PROMPT)
        console.send("2")
        console.expect("Booting candidate release 2.")
        console.expect(CHECKPOINT)
    print("PASS: signed release manifests verified; candidate and known-good booted separately", flush=True)


def damaged(image, firmware, work):
    with boot(image, firmware, work / "damaged") as console:
        console.expect("Candidate system failed verification.")
        console.expect(PROMPT)
        console.send("2")
        console.expect("Candidate launch blocked.")
        console.expect("Booting known-good release 1.")
        console.expect(CHECKPOINT)
    print("PASS: modified candidate was rejected before launch and the known-good release booted", flush=True)


def rejected(image, firmware, work, label):
    """The firmware must refuse the image and no Kiwi code may run."""
    with boot(image, firmware, work) as console:
        console.expect("failed to load Boot")
        console.expect("No bootable option")
        log = console.transcript
        if b"Kiwi" in log or not any(marker in log for marker in DENIALS):
            raise RuntimeError(f"Firmware did not report a security denial for the {label}")
    print(f"PASS: enrolled OVMF rejected the {label}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("recovery", type=Path)
    parser.add_argument("--damaged", type=Path, help="Recovery image containing a damaged candidate")
    parser.add_argument("--unsigned", type=Path, help="Non-signed EFI image for the firmware negative control")
    parser.add_argument("--firmware-code", type=Path, default=OVMF / "OVMF_CODE_4M.fd")
    parser.add_argument("--firmware-vars", type=Path, default=OVMF / "OVMF_VARS_4M.fd")
    parser.add_argument("--secure-boot", action="store_true", help="Use an enrolled Secure Boot firmware profile")
    args = parser.parse_args()
    if args.unsigned and not args.secure_boot:
        parser.error("The unsigned negative control requires Secure Boot")
    firmware = Firmware(args.firmware_code, args.firmware_vars, args.secure_boot)
    with tempfile.TemporaryDirectory(prefix="kiwi-system-tests-") as directory:
        work = Path(directory)
        releases(args.recovery, firmware, work, args.secure_boot)
        if args.damaged:
            damaged(args.damaged, firmware, work)
        if args.unsigned:
            rejected(args.unsigned, firmware, work / "unsigned", "unsigned system image")


if __name__ == "__main__":
    main()
