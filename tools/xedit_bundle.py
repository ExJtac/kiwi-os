#!/usr/bin/env python3
"""Stage the reviewed Debian Xedit executable, libraries, and resources for Kiwi."""
import argparse
from hashlib import sha256
from pathlib import Path
import struct

XEDIT = "06fb8bb5d2f3e4b874a3f22db87a01b7e97e8257e64e16cb6cec476d7545e68a"
LIBRARIES = (
    "libXaw.so.7", "libXmu.so.6", "libXt.so.6", "libX11.so.6",
    "libm.so.6", "libc.so.6", "libXext.so.6", "libXpm.so.4", "libSM.so.6",
    "libICE.so.6", "libxcb.so.1", "libuuid.so.1", "libXau.so.6", "libXdmcp.so.6",
)
LIB = Path("usr/lib/x86_64-linux-gnu")
LISP = Path("usr/lib/X11/xedit/lisp")


def bundle(package, system):
    executable = (package / "usr/bin/xedit").read_bytes()
    if sha256(executable).hexdigest() != XEDIT:
        raise ValueError("Expected Debian trixie amd64 x11-apps 7.7+11+b1")
    linker = system / LIB / "ld-linux-x86-64.so.2"
    files = [("/usr/bin/xedit", executable, True), ("/lib64/ld-linux-x86-64.so.2", linker.read_bytes(), True)]
    for name in LIBRARIES:
        files.append((f"/lib/x86_64-linux-gnu/{name}", (system / LIB / name).read_bytes(), True))
    for path in sorted((package / LISP).rglob("*.lsp")):
        files.append(("/" + path.relative_to(package).as_posix(), path.read_bytes(), False))
    settings = Path("etc/X11/app-defaults/Xedit")
    resources = (package / settings).read_bytes()
    files.append(("/" + settings.as_posix(), resources, False))
    state = bytearray(struct.pack("<8sH", b"KIWIXED1", len(files)))
    for name, data, code in sorted(files):
        path = name.encode("ascii")
        if not 1 <= len(path) <= 120 or not data:
            raise ValueError(f"Invalid bundle entry {name}")
        state.extend(struct.pack("<BBI", len(path), int(code), len(data)))
        state.extend(path)
        state.extend(data)
    if len(state) > 14 * 1024 * 1024:
        raise ValueError("Xedit bundle exceeds the 14 MiB build budget")
    return state


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path, help="Extracted x11-apps amd64 package")
    parser.add_argument("--system-root", type=Path, required=True, help="Staged Debian amd64 library root")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        data = bundle(args.package, args.system_root)
        with args.output.open("xb") as output:
            output.write(data)
    except (ValueError, OSError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
