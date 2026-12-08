#!/usr/bin/env python3
"""Exercise native app consent, signed packages, and local documents in QEMU."""
import argparse
from pathlib import Path
import shutil
import tempfile
from zipfile import ZipFile

from desktop import OVMF
from workspace import open_workspace, read_committed_file

ASK = "app is paused for file permission"
RESULT = "isolated app returned a result"
REVOKED = "saved file permissions revoked"


def unpack(package, target):
    with ZipFile(package) as bundle, bundle.open("Kiwi-OS-x86_64.img") as source, target.open("xb") as disk:
        shutil.copyfileobj(source, disk)


def write_documents(ui, *, second=False):
    ui.key("f4", marker="window opened Editor")
    ui.type("kiwi files stay local")
    ui.key("ctrl", "s", marker="document safely saved")
    if second:
        ui.key("tab")
        ui.key("ctrl", "a")
        ui.type("other")
        ui.key("ctrl", "s", marker="document safely saved")


def privacy_window(ui):
    ui.key("f1")
    ui.key("3", marker="view privacy")


def consent(args, work):
    disk = work / "privacy.img"
    unpack(args.package, disk)
    with open_workspace(work, disk, args.firmware_code, args.firmware_vars, work) as ui:
        if args.short_scan:
            ui.expect(len(ui.output()), "integrity check:")
        write_documents(ui, second=True)
        privacy_window(ui)
        before = ui.shot("privacy-controls")
        ui.key("r", marker=ASK)
        assert ui.shot("permission-prompt") != before
        ui.key("ret", marker="selected file blocked")  # Focus starts on Block.
        assert RESULT not in ui.output()
        ui.key("r", marker="selected file blocked")  # Explicit block was remembered.
        ui.key("v", marker=REVOKED)
        ui.key("r", marker=ASK)
        ui.key("1", marker=RESULT)
        ui.key("r", marker=ASK)
        ui.key("2", marker="selected file allowed and remembered")
        ui.expect(0, RESULT)
    assert read_committed_file(disk, b"notes.txt") == b"kiwi files stay local"
    assert read_committed_file(disk, b"other") == b"kiwi files stay local"
    print("PASS: process paused for consent, default Block disclosed no data, and Allow once did not persist", flush=True)

    with open_workspace(work, disk, args.firmware_code, args.firmware_vars, work) as ui:
        privacy_window(ui)
        ui.key("r", marker="matching saved file permission applied")
        ui.expect(0, RESULT)
        ui.key("down")
        ui.key("r", marker=ASK)
        ui.key("esc", marker="selected file blocked")
        ui.key("v", marker=REVOKED)
        ui.key("up")
        ui.key("r", marker=ASK)
        ui.key("esc", marker="selected file blocked")
    print("PASS: saved permission survived cold boot and was scoped to the exact app and selected file", flush=True)

    with open_workspace(work, disk, args.firmware_code, args.firmware_vars, work) as ui:
        privacy_window(ui)
        ui.key("r", marker=ASK)
        ui.key("esc", marker="selected file blocked")
        ui.key("f9", marker="window opened Kiwi Sheets")
        ui.key("2")
        ui.key("ret", marker="spreadsheet cell committed")
        ui.key("right")
        ui.key("3")
        ui.key("ret", marker="spreadsheet cell committed")
        ui.key("right")
        ui.key("equal")
        ui.key("a")
        ui.key("1")
        ui.key("shift", "equal")
        ui.key("b")
        ui.key("1")
        ui.key("ret", marker="spreadsheet cell committed")
        ui.key("ctrl", "s", marker="spreadsheet saved")
        ui.key("ctrl", "e", marker="spreadsheet exported as CSV")
        ui.key("f6", marker="window opened Settings")
        for _ in range(3):
            ui.key("tab")
        ui.key("ret", marker="local performance tuning on")
    assert read_committed_file(disk, b"kiwi-prefs.cfg") == bytes((0, 0, 0, 1))
    assert read_committed_file(disk, b"workbook.ksheet").splitlines()[0] == b"2,3,=a1+b1,"
    assert read_committed_file(disk, b"workbook.csv").splitlines()[0] == b"2,3,5,"
    with open_workspace(work, disk, args.firmware_code, args.firmware_vars, work) as ui:
        ui.key("f9", marker="spreadsheet opened from disk")
        ui.key("ctrl", "e", marker="spreadsheet exported as CSV")
    assert read_committed_file(disk, b"workbook.csv").splitlines()[0] == b"2,3,5,"
    print("PASS: persistent permission revocation, writer save, spreadsheet formulas and CSV across cold boots", flush=True)


def package_checks(args, work, descriptor, bundle, expected):
    disk = work / f"{descriptor}.img"
    unpack(bundle, disk)
    with open_workspace(work, disk, args.firmware_code, args.firmware_vars, work) as ui:
        if expected != "denied app capability: Record video from your camera":
            write_documents(ui)
        privacy_window(ui)
        ui.key("r", marker=expected)
        if expected == ASK:
            ui.key("1", marker=RESULT)
            assert "offline app signature verified" in ui.output()
        else:
            assert ASK not in ui.output() and RESULT not in ui.output()
    print(f"PASS: {descriptor}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("--signed", type=Path, help="VM ZIP with a trusted read-file app")
    parser.add_argument("--tampered", type=Path, help="VM ZIP with a broken app signature")
    parser.add_argument("--undeclared", type=Path, help="VM ZIP with a signed app that never declared file access")
    parser.add_argument("--camera", type=Path, help="VM ZIP with a signed app that requests camera access")
    parser.add_argument("--firmware-code", type=Path, default=OVMF / "OVMF_CODE_4M.fd")
    parser.add_argument("--firmware-vars", type=Path, default=OVMF / "OVMF_VARS_4M.fd")
    parser.add_argument("--short-scan", action="store_true", help="Verify the time-scaled daily scan fixture")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="kiwi-private-tests-") as directory:
        work = Path(directory)
        consent(args, work)
        cases = [
            ("trusted offline package ran only after consent", args.signed, ASK),
            ("tampered offline package never executed", args.tampered, "package signature did not verify"),
            ("undeclared read-file request was blocked", args.undeclared, "denied app capability: Read the selected file"),
            ("camera access was blocked", args.camera, "denied app capability: Record video from your camera"),
        ]
        for index, (description, bundle, expected) in enumerate(cases):
            if bundle:
                case = work / str(index)
                case.mkdir()
                package_checks(args, case, description, bundle, expected)


if __name__ == "__main__":
    main()
