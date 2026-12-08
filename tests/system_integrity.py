#!/usr/bin/env python3
"""Boot the signed recovery selector and verify candidate rollback in QEMU."""
import argparse
from pathlib import Path
import shutil
import sys
import tempfile

from boot import qemu_command
from desktop import OVMF
from install import run

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
from package import boot_disk

CHECKPOINT = "Kiwi OS: kernel checkpoint reached"
PROMPT = "Press Enter for the known-good system"


def boot(image, args, work):
    work.mkdir()
    disk = work / "boot.img"
    boot_disk(image, disk)
    variables = work / "vars.fd"
    shutil.copyfile(args.firmware_vars, variables)
    command = qemu_command(args.firmware_code, variables, 512, disk, writable=True)
    command += ["-vga", "none"]
    if args.secure_boot:
        command[2] += ",smm=on"
        command += ["-global", "driver=cfi.pflash01,property=secure,value=on"]
    return run(command)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("recovery", type=Path)
    parser.add_argument("--damaged", type=Path, help="Recovery image containing a damaged candidate")
    parser.add_argument("--unsigned", type=Path, help="Non-signed EFI image for the firmware negative control")
    parser.add_argument("--firmware-code", type=Path, default=OVMF / "OVMF_CODE_4M.fd")
    parser.add_argument("--firmware-vars", type=Path, default=OVMF / "OVMF_VARS_4M.fd")
    parser.add_argument("--secure-boot", action="store_true", help="Use an enrolled Secure Boot firmware profile")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="kiwi-system-tests-") as directory:
        work = Path(directory)
        with boot(args.recovery, args, work / "current") as console:
            console.expect("Known-good system verified, release 1.")
            console.expect("Candidate system verified, release 2.")
            console.expect(PROMPT)
            console.send("")
            console.expect("Booting known-good release 1.")
            console.expect(CHECKPOINT)
        with boot(args.recovery, args, work / "candidate") as console:
            console.expect(PROMPT)
            console.send("2")
            console.expect("Booting candidate release 2.")
            console.expect(CHECKPOINT)
        print("PASS: signed release manifests verified; candidate and known-good booted separately", flush=True)
        if args.damaged:
            with boot(args.damaged, args, work / "damaged") as console:
                console.expect("Candidate system failed verification.")
                console.expect(PROMPT)
                console.send("2")
                console.expect("Candidate launch blocked.")
                console.expect("Booting known-good release 1.")
                console.expect(CHECKPOINT)
            print("PASS: modified candidate was rejected before launch and the known-good release booted", flush=True)
        if args.unsigned:
            if not args.secure_boot:
                parser.error("The unsigned negative control requires Secure Boot")
            with boot(args.unsigned, args, work / "unsigned") as console:
                console.expect("failed to load Boot")
                console.expect("No bootable option")
                log = console.transcript
                if b"Kiwi OS: loader started" in log or not any(
                    marker in log for marker in (b"Access Denied", b"Security Violation")
                ):
                    raise RuntimeError("Firmware did not report a security denial for the unsigned system")
            print("PASS: enrolled OVMF rejected the unsigned system image", flush=True)


if __name__ == "__main__":
    main()
