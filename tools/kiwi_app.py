#!/usr/bin/env python3
"""Sign or inspect bounded, position-independent x86-64 Kiwi applications."""
import argparse
from pathlib import Path
import re
import struct
import subprocess
import tempfile

MAGIC = b"KIWIAPP1"
HEADER = struct.Struct("<8sBBBBHH")
SIGNATURE_SIZE = 64
MAX_PACKAGE = 456
SPKI = bytes.fromhex("302a300506032b6570032100")
PERMISSIONS = {
    name: 1 << index for index, name in enumerate((
        "read-file", "camera", "microphone", "speaker-audio", "screen",
        "location", "clipboard", "network", "write-file",
    ))
}
NAME = re.compile(rb"[A-Za-z0-9][A-Za-z0-9 ._-]{0,31}")


def command(*arguments):
    result = subprocess.run(["openssl", *map(str, arguments)], capture_output=True)
    if result.returncode:
        raise ValueError(result.stderr.decode(errors="replace").strip() or "OpenSSL operation failed")
    return result.stdout


def public_hex(path, private=False):
    flags = [] if private else ["-pubin"]
    der = command("pkey", *flags, "-in", path, "-pubout", "-outform", "DER")
    if len(der) != len(SPKI) + 32 or not der.startswith(SPKI):
        raise ValueError("Use an Ed25519 signing key")
    return der[len(SPKI):].hex()


def sign(body, key):
    with tempfile.TemporaryDirectory(prefix="kiwi-sign-") as directory:
        data = Path(directory) / "body"
        data.write_bytes(body)
        signature = command("pkeyutl", "-sign", "-rawin", "-in", data, "-inkey", key)
    if len(signature) != SIGNATURE_SIZE:
        raise ValueError("Expected a 64-byte Ed25519 signature")
    return signature


def check_signature(body, signature, key):
    public_hex(key)
    with tempfile.TemporaryDirectory(prefix="kiwi-verify-") as directory:
        data = Path(directory) / "body"
        sig = Path(directory) / "signature"
        data.write_bytes(body)
        sig.write_bytes(signature)
        command("pkeyutl", "-verify", "-rawin", "-pubin", "-in", data,
                "-inkey", key, "-sigfile", sig)


def unpack(package):
    if len(package) < HEADER.size + SIGNATURE_SIZE or len(package) > MAX_PACKAGE:
        raise ValueError("Unsupported package length")
    magic, abi, architecture, name_size, reserved, claims, code_size = HEADER.unpack_from(package)
    end = HEADER.size + name_size + code_size
    name = package[HEADER.size:HEADER.size + name_size]
    if (magic != MAGIC or abi != 1 or architecture != 1 or reserved != 0 or code_size == 0
            or claims & ~sum(PERMISSIONS.values()) or not NAME.fullmatch(name)
            or end + SIGNATURE_SIZE != len(package)):
        raise ValueError("Unrecognized Kiwi package header")
    return name.decode(), claims, package[:end], package[end:]


def make_package(args):
    public_hex(args.key, private=True)
    name = args.name.encode()
    if not NAME.fullmatch(name):
        raise ValueError("Use an ASCII app name of 1 to 32 characters")
    image = args.image.read_bytes()
    if not image or HEADER.size + len(name) + len(image) + SIGNATURE_SIZE > MAX_PACKAGE:
        raise ValueError("The app does not fit the 456-byte reference package")
    claims = sum(PERMISSIONS[name] for name in set(args.permission))
    body = HEADER.pack(MAGIC, 1, 1, len(name), 0, claims, len(image)) + name + image
    bundle = body + sign(body, args.key)
    with args.output.open("xb") as destination:
        destination.write(bundle)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    signing = commands.add_parser("sign")
    signing.add_argument("image", type=Path, help="Raw x86-64 instructions")
    signing.add_argument("--key", required=True, type=Path)
    signing.add_argument("--name", required=True)
    signing.add_argument("--permission", action="append", choices=PERMISSIONS, default=[])
    signing.add_argument("--output", required=True, type=Path)
    verifying = commands.add_parser("verify")
    verifying.add_argument("package", type=Path)
    verifying.add_argument("--key", required=True, type=Path, help="Ed25519 public key PEM")
    public = commands.add_parser("public-hex")
    public.add_argument("key", type=Path, help="Ed25519 public key PEM")
    args = parser.parse_args()
    try:
        if args.command == "sign":
            make_package(args)
        elif args.command == "public-hex":
            print(public_hex(args.key))
        else:
            name, claims, body, signature = unpack(args.package.read_bytes())
            check_signature(body, signature, args.key)
            declarations = ", ".join(key for key, bit in PERMISSIONS.items() if claims & bit) or "none"
            print(f"{name} | x86-64 ABI 1 | requested capabilities: {declarations}")
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
