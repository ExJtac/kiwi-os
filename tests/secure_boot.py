#!/usr/bin/env python3
"""Enroll a fresh owner key in OVMF and prove Secure Boot starts only what that key signed."""
import argparse
from pathlib import Path
import subprocess
import sys
import tempfile
import uuid

from desktop import OVMF
from system_integrity import CHECKPOINT, PROMPT, Firmware, boot, damaged, rejected, releases

TOOL = Path(__file__).resolve().parents[1] / "tools" / "secure_media.py"


def run(*command):
    result = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    if result.returncode:
        raise RuntimeError(f"{command[0]} failed\n{result.stdout.decode(errors='replace')}")


def tool(*arguments):
    run(sys.executable, "-B", TOOL, *arguments)


def identity(work, name):
    """A throwaway firmware signing key and its self-signed certificate."""
    key, certificate = work / f"{name}.key", work / f"{name}.pem"
    run("openssl", "req", "-x509", "-newkey", "rsa:2048", "-sha256", "-nodes", "-days", "30",
        "-subj", f"/CN=Kiwi OS test {name}/", "-keyout", key, "-out", certificate)
    return key, certificate


def enroll(blank, certificate, output):
    """Make the certificate the platform key, the only key exchange key and the only allowed signer."""
    owner = str(uuid.uuid4())
    run("virt-fw-vars", "--input", blank, "--output", output, "--secure-boot",
        "--set-pk", owner, certificate, "--add-kek", owner, certificate, "--add-db", owner, certificate)


def sign(image, signer, output):
    key, certificate = signer
    tool("sign-efi", image, "--certificate", certificate, "--key", key, "--output", output)
    return output


def later_build(image, output):
    """Stand in for a newer build: the same kernel with a different link time in its header."""
    data = bytearray(image.read_bytes())
    stamp = int.from_bytes(data[0x3c:0x40], "little") + 8
    link_time = int.from_bytes(data[stamp:stamp + 4], "little")
    data[stamp:stamp + 4] = ((link_time + 1) & 0xffff_ffff).to_bytes(4, "little")
    output.write_bytes(data)
    return output


def flip(image, offset, output):
    data = bytearray(image.read_bytes())
    data[offset] ^= 1
    output.write_bytes(data)
    return output


class Releases:
    def __init__(self, work):
        self.work = work
        self.key, self.public = work / "release.key", work / "release.pem"
        run("openssl", "genpkey", "-algorithm", "ed25519", "-out", self.key)
        run("openssl", "pkey", "-in", self.key, "-pubout", "-out", self.public)

    def selector(self, name, known_good, candidate, signer=None):
        """Seal both images and build the recovery selector. It stays unsigned without a signer."""
        folder = self.work / name
        folder.mkdir()
        arguments = ["--public-key", self.public, "--output", folder / "kiwi-recovery.efi"]
        for slot, release, image in (("current", 1, known_good), ("candidate", 2, candidate)):
            manifest = folder / f"{release}.manifest"
            tool("seal", image, "--release", str(release), "--key", self.key, "--output", manifest)
            arguments += [f"--{slot}", image, f"--{slot}-manifest", manifest]
        if signer:
            arguments += ["--firmware-key", signer[0], "--certificate", signer[1]]
        tool("build-recovery", *arguments)
        return folder / "kiwi-recovery.efi"


def firmware_refusal(image, firmware, work):
    """The release key vouches for the candidate, yet the firmware must still refuse to start it."""
    with boot(image, firmware, work) as console:
        console.expect("Candidate system verified, release 2.")
        console.expect(PROMPT)
        console.send("2")
        console.expect("Booting candidate release 2.")
        console.expect("Firmware refused the candidate signature.")
        console.expect("Booting known-good release 1.")
        console.expect(CHECKPOINT)
    print("PASS: enrolled OVMF refused a release-signed candidate that lacks the owner signature; "
          "the known-good release booted", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kernel", type=Path, help="Kiwi EFI image without a firmware signature")
    parser.add_argument("--firmware-code", type=Path, default=OVMF / "OVMF_CODE_4M.secboot.fd")
    parser.add_argument("--firmware-vars", type=Path, default=OVMF / "OVMF_VARS_4M.fd",
                        help="Blank variable store with no enrolled keys")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="kiwi-secure-boot-") as directory:
        work = Path(directory)
        owner, stranger = identity(work, "owner"), identity(work, "stranger")
        enrolled = work / "enrolled.fd"
        enroll(args.firmware_vars, owner[1], enrolled)
        firmware = Firmware(args.firmware_code, enrolled, True)
        print("Enrolled a fresh owner key as PK, KEK and db in a copy of the OVMF variables.", flush=True)

        # The same firmware build starts the unsigned kernel until an owner key is enrolled.
        with boot(args.kernel, Firmware(args.firmware_code, args.firmware_vars, True), work / "setup") as console:
            console.expect(CHECKPOINT)
        print("PASS: OVMF in setup mode started the unsigned kernel", flush=True)

        known_good = sign(args.kernel, owner, work / "known-good.efi")
        with boot(known_good, firmware, work / "signed") as console:
            console.expect(CHECKPOINT)
        print("PASS: enrolled OVMF started the kernel signed with the owner key", flush=True)

        rejected(args.kernel, firmware, work / "unsigned", "unsigned kernel")
        rejected(sign(args.kernel, stranger, work / "stranger.efi"), firmware, work / "foreign",
                 "kernel signed with a key that is not enrolled")
        rejected(flip(known_good, known_good.stat().st_size // 2, work / "modified.efi"), firmware,
                 work / "modified", "owner-signed kernel changed after signing")

        newer = later_build(args.kernel, work / "newer.efi")
        candidate = sign(newer, owner, work / "candidate.efi")
        media = Releases(work)
        releases(media.selector("signed-media", known_good, candidate, owner), firmware, work / "releases", True)

        # Change one byte of the embedded candidate, then give the selector a valid owner signature.
        plain = media.selector("plain-media", known_good, candidate)
        embedded = candidate.read_bytes()
        position = plain.read_bytes().find(embedded)
        if position < 0 or plain.read_bytes().count(embedded) != 1:
            raise RuntimeError("The candidate image must appear once in the recovery selector")
        changed = flip(plain, position + len(embedded) // 2, work / "changed-candidate.efi")
        damaged(sign(changed, owner, work / "damaged.efi"), firmware, work)

        release_only = media.selector("release-only-media", known_good, newer)
        firmware_refusal(sign(release_only, owner, work / "release-only.efi"), firmware, work / "refusal")


if __name__ == "__main__":
    main()
