#!/usr/bin/env python3
"""Exercise real Xedit, both consent decisions, and fault recovery in Kiwi."""
import argparse
from pathlib import Path
import tempfile

from boot import CPU
from desktop import OVMF
from private_apps import ASK, privacy_window, unpack, write_documents
from workspace import open_workspace, read_committed_file

RENDERED = "Xedit drew text in its Kiwi window"
READ = "Xedit read the approved document"
SAVE = "Xedit is paused for save permission"
ORIGINAL = b"kiwi files stay local"


def open_xedit(ui):
    start = len(ui.output())
    ui.key("x", marker=ASK)
    ui.key("1", marker=READ)
    ui.expect(start, RENDERED)


def click(ui, x, y):
    ui.move(x, y)
    ui.button(True)
    ui.button(False)


def edit(ui, value):
    click(ui, 458, 313)
    ui.key("ctrl", "e")
    ui.type(value)


def verify(args, work):
    disk = work / "xedit.img"
    unpack(args.package, disk)
    options = (work, disk, args.firmware_code, args.firmware_vars, work)
    with open_workspace(*options, cpu=CPU + ",+rdrand") as ui:
        write_documents(ui, second=True)
        privacy_window(ui)

        start = len(ui.output())
        ui.key("x", marker=ASK)
        ui.key("esc", marker="selected file blocked")
        assert READ not in ui.output()[start:]
        assert RENDERED not in ui.output()[start:]

        open_xedit(ui)
        ui.move(458, 313)
        view = ui.shot("xedit-before")
        edit(ui, " red")
        assert ui.shot("xedit-edited") != view
        start = len(ui.output())
        click(ui, 302, 238)
        ui.expect(start, SAVE)
        ui.shot("xedit-save-permission")
        ui.key("ret", marker="Xedit save blocked")
    assert read_committed_file(disk, b"notes.txt") == ORIGINAL
    assert read_committed_file(disk, b"other") == ORIGINAL
    print("PASS: Xedit launched only after read consent, and the mouse-triggered save was blocked", flush=True)

    with open_workspace(*options, cpu=CPU + ",+rdrand") as ui:
        privacy_window(ui)
        open_xedit(ui)
        edit(ui, " blue")
        ui.key("ctrl", "x")
        ui.key("ctrl", "s", marker=SAVE)
        ui.key("1", marker="Xedit changes committed")

        start = len(ui.output())
        ui.key("ctrl", "alt", "f12", marker="Linux process fault vector 14")
        ui.expect(start, "Kiwi stopped the app when it tried a protected operation.")
        ui.key("f5", marker="window opened Terminal")
        ui.type("uptime")
        ui.key("ret", marker="terminal command completed")
    assert read_committed_file(disk, b"notes.txt") == ORIGINAL + b" blue"
    assert read_committed_file(disk, b"other") == ORIGINAL
    print("PASS: a separately approved save persisted, and an Xedit fault left the desktop usable", flush=True)

    with open_workspace(*options, cpu=CPU + ",+rdrand") as ui:
        privacy_window(ui)
        open_xedit(ui)
        assert ui.shot("xedit-reopened") != view

        ui.key("f3", marker="window opened Files")
        ui.key("ret", marker="window opened Editor")
        ui.key("end")
        ui.type(" local")
        ui.key("ctrl", "s", marker="document safely saved")

        privacy_window(ui)
        edit(ui, " stale")
        ui.key("ctrl", "x")
        ui.key("ctrl", "s", marker=SAVE)
        ui.key("1", marker="Xedit save failed")

    assert read_committed_file(disk, b"notes.txt") == ORIGINAL + b" blue local"
    assert read_committed_file(disk, b"other") == ORIGINAL
    print("PASS: Xedit reopened after cold boot and preserved a newer Kiwi edit when its copy was stale", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path, help="VM ZIP built with linux-xedit-probe")
    parser.add_argument("--firmware-code", type=Path, default=OVMF / "OVMF_CODE_4M.fd")
    parser.add_argument("--firmware-vars", type=Path, default=OVMF / "OVMF_VARS_4M.fd")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="kiwi-xedit-test-") as directory:
        verify(args, Path(directory))


if __name__ == "__main__":
    main()
