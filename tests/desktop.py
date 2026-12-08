#!/usr/bin/env python3
"""Boot the packaged image and verify graphical navigation with a virtual keyboard."""
import argparse
import hashlib
from html import unescape
import json
from pathlib import Path
import re
import shutil
import socket
import subprocess
import tempfile
import time
from zipfile import ZipFile

from boot import qemu_command, terminate

OVMF = Path("/usr/share/OVMF")


def wait_for(process, predicate, explanation):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError(f"QEMU exited while waiting for {explanation}")
        if predicate():
            return
        time.sleep(0.05)
    raise RuntimeError(f"Timed out waiting for {explanation}")


def monitor_command(wire, name, arguments=None):
    request = {"execute": name}
    if arguments is not None:
        request["arguments"] = arguments
    wire.write(json.dumps(request).encode() + b"\n")
    while line := wire.readline():
        response = json.loads(line)
        if "return" in response:
            return response["return"]
        if "error" in response:
            raise RuntimeError(f"QEMU {name} failed: {response['error']}")
    raise RuntimeError(f"QEMU monitor closed during {name}")


def verify(package, screenshots, firmware_code, firmware_vars, width, height):
    with tempfile.TemporaryDirectory(prefix="kiwi-desktop-") as temporary:
        work = Path(temporary)
        disk = work / "disk.img"
        with ZipFile(package) as archive:
            html = archive.read("CAS-TX Apps.html").decode()
            projects = re.findall(r"<article data-app[^>]*><h2>(.*?)</h2>", html)
            if len(projects) < 2 or f'role="status">{len(projects)} projects' not in html:
                raise RuntimeError("The package's CAS-TX catalog is incomplete")
            with archive.open("Kiwi-OS-x86_64.img") as source, disk.open("wb") as target:
                shutil.copyfileobj(source, target)
        vars_path = work / "vars.fd"
        shutil.copyfile(firmware_vars, vars_path)
        serial_path = work / "serial.log"
        monitor_path = work / "qmp.sock"
        command = qemu_command(firmware_code, vars_path, 512, disk, f"file:{serial_path}")
        command.extend(["-vga", "std", "-qmp", f"unix:{monitor_path},server=on,wait=off"])

        def serial():
            return serial_path.read_text(errors="replace") if serial_path.is_file() else ""

        with (work / "qemu.log").open("wb") as output, subprocess.Popen(
            command, stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT
        ) as process:
            try:
                wait_for(process, monitor_path.is_socket, "the monitor socket")
                wait_for(process, lambda: "graphical desktop ready" in serial(), "the Kiwi desktop")
                with socket.socket(socket.AF_UNIX) as sock:
                    sock.settimeout(5)
                    sock.connect(str(monitor_path))
                    with sock.makefile("rwb", buffering=0) as wire:
                        greeting = json.loads(wire.readline())
                        if "QMP" not in greeting:
                            raise RuntimeError("QEMU monitor handshake failed")
                        monitor_command(wire, "qmp_capabilities")

                        def key(code, marker):
                            start = len(serial())
                            monitor_command(wire, "send-key", {
                                "keys": [{"type": "qcode", "data": code}],
                                "hold-time": 80,
                            })
                            wait_for(process, lambda: marker in serial()[start:], marker)

                        def capture(name, after=None):
                            destination = screenshots / (name + ".ppm")

                            def dump():
                                monitor_command(wire, "screendump", {"filename": str(destination)})
                                pixels = destination.read_bytes()
                                if not pixels.startswith(f"P6\n{width} {height}\n".encode()):
                                    raise RuntimeError(f"Unexpected screen format in {destination}")
                                return hashlib.sha256(pixels).digest()

                            if after is None:
                                return dump()
                            # Kiwi logs a view change before it draws the frame, and a new
                            # window animates open. Wait for a steady frame that replaced `after`.
                            frames = [dump()]

                            def settled():
                                frames.append(dump())
                                return frames[-1] != after and frames[-1] == frames[-2]

                            wait_for(process, settled, f"a new steady frame for {name}")
                            return frames[-1]

                        home = capture("kiwi-home")
                        assert "PS/2 mouse ready" in serial(), "Kiwi did not initialize the mouse"
                        monitor_command(wire, "input-send-event", {"events": [
                            {"type": "rel", "data": {"axis": "x", "value": 59}},
                            {"type": "rel", "data": {"axis": "y", "value": 24}},
                        ]})
                        wait_for(process, lambda: "pointer motion displayed" in serial(), "mouse pointer movement")
                        pointer = capture("kiwi-pointer")
                        if home == pointer:
                            raise RuntimeError("Mouse motion did not change the framebuffer")
                        key("ret", "selected " + unescape(projects[0]))
                        key("down", "selected " + unescape(projects[1]))
                        apps = capture("kiwi-apps", after=pointer)
                        key("3", "view privacy")
                        privacy = capture("kiwi-privacy", after=apps)
                        key("esc", "view home")
                        if len({home, apps, privacy}) != 3:
                            raise RuntimeError("Navigation did not change the graphical output")
            except (RuntimeError, OSError) as error:
                raise RuntimeError(f"{error}\n{serial()}\n{(work / 'qemu.log').read_text()}") from error
            finally:
                terminate(process)
    print(f"PASS: packaged disk boot, {width}x{height} GUI, mouse motion, keyboard navigation and catalog selection")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("--screenshots", type=Path, required=True)
    parser.add_argument("--firmware-code", type=Path, default=OVMF / "OVMF_CODE_4M.fd")
    parser.add_argument("--firmware-vars", type=Path, default=OVMF / "OVMF_VARS_4M.fd")
    parser.add_argument("--width", type=int, default=1024)
    parser.add_argument("--height", type=int, default=768)
    args = parser.parse_args()
    args.screenshots.mkdir(parents=True, exist_ok=True)
    verify(args.package, args.screenshots.resolve(),
           args.firmware_code, args.firmware_vars, args.width, args.height)


if __name__ == "__main__":
    main()
