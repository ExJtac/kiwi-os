#!/usr/bin/env python3
"""Sign, verify and stage offline Kiwi system images with a recovery boot menu."""
import argparse
from hashlib import file_digest
import os
from pathlib import Path
from shutil import copyfileobj
import struct
import subprocess
import tempfile

from kiwi_app import SIGNATURE_SIZE, check_signature, public_hex, sign
from sync_catalog import ROOT

MANIFEST = struct.Struct("<8sIQ32s")
MAGIC = b"KIWISYS1"


def copy_new(source, target):
    with source.open("rb") as stream, target.open("xb") as output:
        try:
            copyfileobj(stream, output)
            output.flush()
            os.fsync(output.fileno())
        except BaseException:
            output.close()
            target.unlink()
            raise


def fingerprint(path):
    with path.open("rb") as source:
        length = os.fstat(source.fileno()).st_size
        if length == 0:
            raise ValueError("The system image is empty")
        return length, file_digest(source, "sha256").digest()


def sign_image(image, certificate, key, output):
    with tempfile.TemporaryDirectory(prefix="kiwi-firmware-sign-") as directory:
        signed = Path(directory) / "system.efi"
        subprocess.run(["sbsign", "--key", key, "--cert", certificate, "--output", signed, image], check=True)
        check_firmware(signed, certificate)
        copy_new(signed, output)


def check_firmware(image, certificate):
    subprocess.run(["sbverify", "--cert", certificate, image], check=True, stdout=subprocess.DEVNULL)


def seal(args):
    public_hex(args.key, private=True)
    if not 0 < args.release <= 0xffff_ffff:
        raise ValueError("Release number must fit a nonzero unsigned 32-bit value")
    length, digest = fingerprint(args.image)
    body = MANIFEST.pack(MAGIC, args.release, length, digest)
    signed = body + sign(body, args.key)
    with args.output.open("xb") as output:
        output.write(signed)


def verify(image, manifest, public, certificate):
    with manifest.open("rb") as source:
        data = source.read(MANIFEST.size + SIGNATURE_SIZE + 1)
    if len(data) != MANIFEST.size + SIGNATURE_SIZE:
        raise ValueError("Unrecognized Kiwi system manifest size")
    body, signature = data[:MANIFEST.size], data[MANIFEST.size:]
    magic, release, length, digest = MANIFEST.unpack(body)
    if magic != MAGIC or release == 0:
        raise ValueError("Unrecognized Kiwi system manifest")
    check_signature(body, signature, public)
    if fingerprint(image) != (length, digest):
        raise ValueError("Kiwi system image does not match its signed manifest")
    if certificate:
        check_firmware(image, certificate)
    return release


def recovery(args):
    if bool(args.firmware_key) != bool(args.certificate):
        raise ValueError("Provide both the firmware key and its certificate to sign recovery media")
    # Copy the verified inputs into one private scratch directory. The bytes
    # compiled into the selector are the same bytes the staging tool verifies.
    with tempfile.TemporaryDirectory(prefix="kiwi-recovery-") as directory:
        work = Path(directory)
        inputs = {}
        for slot, image, manifest in (
            ("CURRENT", args.current, args.current_manifest),
            ("CANDIDATE", args.candidate, args.candidate_manifest),
        ):
            inputs[slot] = target = (work / f"{slot}.efi", work / f"{slot}.manifest")
            copy_new(image, target[0])
            copy_new(manifest, target[1])
        public = work / "release.raw"
        public.write_bytes(bytes.fromhex(public_hex(args.public_key)))
        current = verify(*inputs["CURRENT"], args.public_key, args.certificate)
        candidate = verify(*inputs["CANDIDATE"], args.public_key, args.certificate)
        if current >= candidate:
            raise ValueError("The candidate must have a newer signed release number")
        target = work / "build"
        env = dict(os.environ, CARGO_TARGET_DIR=str(target), KIWI_RELEASE_KEY_FILE=str(public))
        for slot, (image, manifest) in inputs.items():
            env[f"KIWI_{slot}_IMAGE"] = str(image)
            env[f"KIWI_{slot}_MANIFEST"] = str(manifest)
        subprocess.run(["cargo", "build", "--locked", "--release", "--features", "recovery",
                        "--bin", "kiwi-recovery", "--target", "x86_64-unknown-uefi"],
                       cwd=ROOT / "kernel", env=env, check=True)
        executable = target / "x86_64-unknown-uefi/release/kiwi-recovery.efi"
        if args.certificate:
            sign_image(executable, args.certificate, args.firmware_key, args.output)
        else:
            copy_new(executable, args.output)
    print(f"Staged known-good release {current} and candidate release {candidate}.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)

    signing = commands.add_parser("sign-efi")
    signing.add_argument("image", type=Path)
    signing.add_argument("--certificate", required=True, type=Path)
    signing.add_argument("--key", required=True, type=Path)
    signing.add_argument("--output", required=True, type=Path)

    sealing = commands.add_parser("seal")
    sealing.add_argument("image", type=Path)
    sealing.add_argument("--release", type=int, required=True)
    sealing.add_argument("--key", required=True, type=Path, help="Ed25519 release signing key")
    sealing.add_argument("--output", required=True, type=Path)

    verifying = commands.add_parser("verify")
    verifying.add_argument("image", type=Path)
    verifying.add_argument("manifest", type=Path)
    verifying.add_argument("--public-key", required=True, type=Path)
    verifying.add_argument("--certificate", type=Path)

    staging = commands.add_parser("build-recovery")
    staging.add_argument("--current", required=True, type=Path)
    staging.add_argument("--current-manifest", required=True, type=Path)
    staging.add_argument("--candidate", required=True, type=Path)
    staging.add_argument("--candidate-manifest", required=True, type=Path)
    staging.add_argument("--public-key", required=True, type=Path)
    staging.add_argument("--certificate", type=Path)
    staging.add_argument("--firmware-key", type=Path)
    staging.add_argument("--output", required=True, type=Path)

    args = parser.parse_args()
    try:
        if args.command == "sign-efi":
            sign_image(args.image, args.certificate, args.key, args.output)
        elif args.command == "seal":
            seal(args)
        elif args.command == "verify":
            release = verify(args.image, args.manifest, args.public_key, args.certificate)
            print(f"Kiwi system release {release} verified.")
        else:
            recovery(args)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
