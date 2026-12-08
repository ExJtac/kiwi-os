#!/usr/bin/env python3
"""Exercise the native Kiwi desktop and cold-boot file persistence in QEMU."""
import argparse
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
import shutil
import socket
from struct import unpack_from
import subprocess
import tempfile
import time
from zipfile import ZipFile
from zlib import crc32

from boot import CPU, qemu_command, terminate
from desktop import OVMF, monitor_command, wait_for


@contextmanager
def open_workspace(work, disk, firmware_code, firmware_vars, screenshots, *, cpu=CPU):
    with tempfile.TemporaryDirectory(prefix="vm-", dir=work) as boot_directory:
        boot = Path(boot_directory)
        variables = boot / "vars.fd"
        shutil.copyfile(firmware_vars, variables)
        serial_path = boot / "serial.log"
        monitor = boot / "qmp.sock"
        command = qemu_command(firmware_code, variables, 512, disk, f"file:{serial_path}", writable=True, cpu=cpu)
        command.extend(["-vga", "std", "-qmp", f"unix:{monitor},server=on,wait=off"])

        def output():
            return serial_path.read_text(errors="replace") if serial_path.exists() else ""

        with (boot / "qemu.log").open("wb") as log, subprocess.Popen(
            command, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT
        ) as process:
            try:
                wait_for(process, monitor.is_socket, "QMP")
                wait_for(process, lambda: "graphical desktop ready" in output(), "Kiwi workspace")
                assert "Kiwi data volume mounted" in output()
                with socket.socket(socket.AF_UNIX) as conn:
                    conn.settimeout(5)
                    conn.connect(str(monitor))
                    with conn.makefile("rwb", buffering=0) as wire:
                        if "QMP" not in json.loads(wire.readline()):
                            raise RuntimeError("QMP handshake failed")
                        monitor_command(wire, "qmp_capabilities")
                        yield Workspace(wire, process, output, screenshots)
            except (AssertionError, OSError, RuntimeError) as error:
                qemu = (boot / "qemu.log").read_text(errors="replace")
                raise RuntimeError(f"{error}\n{output()}\n{qemu}") from error
            finally:
                terminate(process)


class Workspace:
    def __init__(self, wire, process, output, screenshots):
        self.wire = wire
        self.process = process
        self.output = output
        self.screenshots = screenshots
        self.pointer_x, self.pointer_y = 480, 320

    def key(self, *codes, marker=None):
        start = len(self.output())
        monitor_command(self.wire, "send-key", {
            "keys": [{"type": "qcode", "data": code} for code in codes],
            "hold-time": 55,
        })
        if marker:
            self.expect(start, marker)
        time.sleep(0.08)

    def type(self, text):
        for character in text:
            self.key("spc" if character == " " else character)

    def expect(self, start, marker):
        wait_for(self.process, lambda: marker in self.output()[start:], marker)

    def move(self, x, y):
        while (self.pointer_x, self.pointer_y) != (x, y):
            dx = max(-80, min(80, x - self.pointer_x))
            dy = max(-80, min(80, y - self.pointer_y))
            monitor_command(self.wire, "input-send-event", {"events": [
                {"type": "rel", "data": {"axis": "x", "value": dx}},
                {"type": "rel", "data": {"axis": "y", "value": dy}},
            ]})
            self.pointer_x += dx
            self.pointer_y += dy
            time.sleep(0.08)

    def button(self, down):
        monitor_command(self.wire, "input-send-event", {"events": [
            {"type": "btn", "data": {"button": "left", "down": down}},
        ]})
        time.sleep(0.10)

    def shot(self, name):
        time.sleep(0.19)
        destination = self.screenshots / (name + ".ppm")
        monitor_command(self.wire, "screendump", {"filename": str(destination)})
        data = destination.read_bytes()
        assert data.startswith(b"P6\n1024 768\n"), destination
        return hashlib.sha256(data).digest()


def read_committed_file(disk, name):
    with disk.open("rb") as stream:
        stream.seek(2 * 512 + 128 + 32)
        first_lba = unpack_from("<Q", stream.read(8))[0]
        stream.seek(first_lba * 512)
        assert stream.read(8) == b"KIWIFS01"
        records = []
        stream.seek((first_lba + 1) * 512)
        for _ in range(16):
            sector = bytearray(stream.read(512))
            if sector[:8] != b"KIWIFILE" or sector[24:24 + sector[22]] != name:
                continue
            generation, expected, size = unpack_from("<QIH", sector, 8)
            sector[16:20] = bytes(4)
            if crc32(sector) == expected:
                records.append((generation, sector[56:56 + size]))
    assert records, f"No valid {name!r} was committed to the virtual data partition"
    return bytes(max(records)[1])


def verify(package, firmware_code, firmware_vars, screenshots):
    with tempfile.TemporaryDirectory(prefix="kiwi-workspace-") as scratch:
        work = Path(scratch)
        disk = work / "workspace.img"
        with ZipFile(package) as zip_file:
            assert "Font License.txt" in zip_file.namelist()
            with zip_file.open("Kiwi-OS-x86_64.img") as source, disk.open("xb") as target:
                shutil.copyfileobj(source, target)

        with open_workspace(work, disk, firmware_code, firmware_vars, screenshots) as ui:
            home = ui.shot("workspace")
            ui.key("f2", marker="app search opened")
            ui.type("editor")
            search = ui.shot("search")
            ui.key("ret", marker="window opened Editor")
            ui.type("hello kiwi")
            ui.key("ctrl", "s", marker="document safely saved")
            ui.key("f8", marker="notifications opened")
            notices = ui.shot("notifications")
            ui.key("esc")
            ui.key("f5", marker="window opened Terminal")
            ui.type("uptime")
            ui.key("ret", marker="terminal command completed")
            opened = ui.shot("terminal")

            ui.move(400, 166)
            ui.button(True)
            start = len(ui.output())
            ui.move(365, 119)
            ui.button(False)
            ui.expect(start, "window moved")
            moved = ui.shot("window-moved")

            ui.move(783, 453)
            ui.button(True)
            start = len(ui.output())
            ui.move(851, 490)
            ui.button(False)
            ui.expect(start, "window resized")
            ui.key("alt", "f7", marker="notification posted")
            ui.key("right")
            ui.key("ret", marker="window moved with keyboard")
            ui.key("alt", "f8", marker="notification posted")
            ui.key("down")
            ui.key("ret", marker="window resized with keyboard")
            ui.key("meta_l", "left", marker="window snapped left")
            ui.key("f11", marker="window maximized")
            ui.key("f11", marker="window restored")
            ui.key("alt", "tab", marker="window focused")
            ui.key("f5", marker="window focused Terminal")
            ui.key("f10", marker="window minimized Terminal")
            ui.key("f5", marker="window opened Terminal")
            ui.key("alt", "f4", marker="window closed Terminal")

            ui.key("f6", marker="window opened Settings")
            base = ui.shot("settings")
            ui.key("ret", marker="text size 125%")
            large = ui.shot("larger-text")
            ui.key("tab")
            ui.key("ret", marker="high contrast on")
            contrast = ui.shot("high-contrast")
            ui.key("tab")
            ui.key("ret", marker="reduced motion on")
            ui.key("f7", marker="quick settings opened")
            ui.shot("quick-settings")
            ui.key("esc")
            ui.key("up")
            ui.key("ret", marker="high contrast off")
            assert len({home, search, notices, opened, moved, base, large, contrast}) == 8

        assert read_committed_file(disk, b"notes.txt") == b"hello kiwi"
        assert read_committed_file(disk, b"kiwi-prefs.cfg") == bytes((1, 0, 1))
        with open_workspace(work, disk, firmware_code, firmware_vars, screenshots) as ui:
            ui.key("f3", marker="window opened Files")
            ui.key("ret", marker="document opened from disk")
            ui.shot("reopened-document")
            ui.key("end")
            ui.type(" again")
            ui.key("ctrl", "s", marker="document safely saved")
        assert read_committed_file(disk, b"notes.txt") == b"hello kiwi again"

        with open_workspace(work, disk, firmware_code, firmware_vars, screenshots) as ui:
            ui.key("f3", marker="window opened Files")
            ui.key("ret", marker="document opened from disk")
            ui.shot("reopened-revision")
        print("PASS: Kiwi workspace launch, keyboard and pointer-driven windows, accessibility controls, Terminal, notifications, and save/reopen after cold boots")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("--screenshots", type=Path, required=True)
    parser.add_argument("--firmware-code", type=Path, default=OVMF / "OVMF_CODE_4M.fd")
    parser.add_argument("--firmware-vars", type=Path, default=OVMF / "OVMF_VARS_4M.fd")
    args = parser.parse_args()
    args.screenshots.mkdir(parents=True, exist_ok=True)
    verify(args.package, args.firmware_code, args.firmware_vars, args.screenshots.resolve())


if __name__ == "__main__":
    main()
