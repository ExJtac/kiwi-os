#!/usr/bin/env python3
"""Package Kiwi's bootable x86-64 UEFI preview and offline CAS-TX catalog."""
import argparse
from html import escape
from pathlib import Path
import struct
import subprocess
from zlib import crc32
from shutil import copyfileobj, which
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile

from sync_catalog import CATALOG, ROOT, load_snapshot

PLATFORM_NAMES = {"windows": "Windows", "macos": "macOS", "linux": "Linux"}
DISK_BYTES = 80 * 1024 * 1024
SECTOR_BYTES = 512
START_SECTOR = 2048
LAST_SECTOR = DISK_BYTES // SECTOR_BYTES - 34
DATA_START = (DISK_BYTES - 4 * 1024 * 1024) // SECTOR_BYTES
DATA_GUID = "d17f426a-3289-4fd7-98ea-d16b5ab93b07"
FONT_LICENSE = ROOT / "kernel/assets/OFL-Inter.txt"
BOOT_FILE = {"x86_64": "BOOTX64.EFI", "aarch64": "BOOTAA64.EFI"}
ARCHIVE_NAME = "Kiwi-OS-0.2.0-{arch}-UEFI.zip"

START = """Kiwi OS 0.2.0 • Graphical preview

Explore the CAS-TX apps
  Open CAS-TX Apps.html in a browser on your current computer.
  The catalog works offline. The GitHub and download links need internet access
  after you choose them. Published app files are for their listed host platforms.
  Running these applications inside Kiwi is future work.

Boot Kiwi
  Attach Kiwi-OS-x86_64.img as a disk in a disposable x86-64 UEFI virtual
  machine. Start with 512 MiB RAM, a standard VGA display and a PC keyboard.
  On an ARM machine, use an emulator that can run an x86-64 UEFI PC.
  This preview is verified in QEMU. Secure Boot signed media and installation
  on physical PCs are outside this preview's verification scope.

In Kiwi
  Press F2 to search apps. F3 opens Files, F4 opens Editor, and F5 opens
  Terminal. F6 opens Settings, and F7 opens Quick settings. Alt+Tab switches
  windows. F11 maximizes a window and Alt+F4 closes it.
  Attach the disk read-write to let Ctrl+S save to its Kiwi data partition.
  Keep the same disk image when rebooting so your files stay available.

SHA256SUMS.txt contains the digest of the downloaded ZIP.
"""


ARM_START = """Kiwi OS 0.2.0 • Native ARM64 boot preview

Attach Kiwi-OS-aarch64.img to a disposable ARM64 UEFI QEMU virt machine.
Use a PL011 serial console to see the firmware handoff and memory checkpoint.
This preview contains the native ARM64 boot kernel and the offline CAS-TX
catalog. The Kiwi desktop, storage driver, input and network are still x86-64
features. This ARM64 build has not been tested in Parallels.
"""


def browser_catalog(entries):
    cards = []
    for row in entries:
        links = []
        for asset in row["downloads"]:
            platform = PLATFORM_NAMES[asset["platform"]]
            links.append(
                f'<a class="download" href="{escape(asset["url"])}" '
                f'target="_blank" rel="noopener noreferrer"><strong>{platform}</strong>'
                f'<span>{escape(asset["label"])}</span></a>'
            )
        downloads = "".join(links) or '<p class="source-only">Source and setup guide</p>'
        platforms = " ".join(sorted({asset["platform"] for asset in row["downloads"]}))
        cards.append(
            f'<article data-app data-platforms="{platforms}"><h2>{escape(row["name"])}</h2>'
            f'<p>{escape(row["description"])}</p><div class="downloads">{downloads}</div>'
            f'<footer><a href="{escape(row["guide"])}" target="_blank" rel="noopener noreferrer">Project guide</a>'
            f'<a href="{escape(row["repo"])}" target="_blank" rel="noopener noreferrer">GitHub</a></footer></article>'
        )
    page = """<!doctype html>
<html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="referrer" content="no-referrer"><title>CAS-TX Apps | Kiwi OS</title>
<style>
:root{color-scheme:dark;--bg:#0b1119;--panel:#172634;--border:#324858;--text:#f0f6f3;--muted:#b0c3ca;--kiwi:#c6f57c;font:16px system-ui,sans-serif}
*{box-sizing:border-box}body{margin:0;background:radial-gradient(ellipse at 100% 0%,#253d2e 0,transparent 52rem),var(--bg);color:var(--text)}
main{max-width:74rem;margin:auto;padding:clamp(1.2rem,5vw,4rem)}header{margin-bottom:2rem}
.brand{display:inline-flex;align-items:center;gap:.7rem;font-weight:750}.mark{display:grid;place-items:center;border-radius:.55rem;width:2.2rem;height:2.2rem;background:var(--kiwi);color:#182917}
h1{font-size:clamp(2.8rem,9vw,5.4rem);line-height:1;letter-spacing:-.07em;margin:1.5rem 0 .8rem}h2{font-size:1.35rem;letter-spacing:-.025em;margin:0}
p{color:var(--muted);line-height:1.55;margin:.65rem 0}.about{max-width:52ch}a{color:var(--kiwi);text-underline-offset:.22em}a:hover{text-decoration-thickness:2px}
a:focus-visible,select:focus-visible,input:focus-visible{outline:2px solid var(--kiwi);outline-offset:3px}
.filters{display:flex;align-items:end;gap:1rem;flex-wrap:wrap;margin:1.7rem 0 .65rem}
label{display:grid;gap:.4rem;font-size:.9rem;font-weight:700}.search{flex:1;min-width:15rem}
input,select{font:inherit;min-height:2.8rem;background:#101c25;border:1px solid var(--border);border-radius:.6rem;color:var(--text);padding:.6rem .8rem}
#count{margin-bottom:1rem}.grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,19.5rem),1fr));gap:1rem}
article{min-width:0;display:flex;flex-direction:column;background:var(--panel);border:1px solid var(--border);border-radius:1rem;padding:1.3rem}
article[hidden]{display:none}article p{margin-bottom:1rem}.downloads{display:flex;flex-wrap:wrap;gap:.5rem;margin-top:auto}
.download{display:flex;flex-direction:column;gap:.2rem;text-decoration:none;color:var(--text);background:#22372b;border:1px solid #425d43;border-radius:.55rem;padding:.6rem .75rem;min-height:3.1rem;font-size:.9rem}
.download strong{color:var(--kiwi)}.download:hover{background:#304c37}.source-only{font-size:.9rem;margin:.5rem 0;color:var(--muted)}
footer{display:flex;gap:1rem;flex-wrap:wrap;border-top:1px solid var(--border);margin-top:1rem;padding-top:.8rem;font-size:.9rem}
</style>
<main>
<header><div class="brand"><span class="mark" aria-hidden="true">K</span>Kiwi OS</div>
<h1>CAS-TX Apps</h1><p class="about">Find a project, read its guide, and download available builds for your current computer.</p>
<p><a href="CATALOG_URL" target="_blank" rel="noopener noreferrer">View the live CAS-TX catalog</a></p></header>
<div class="filters">
<label class="search">Find a project<input id="query" type="search" placeholder="Search apps"></label>
<label>Available download<select id="platform"><option value="">Any platform</option>
<option value="windows">Windows</option><option value="macos">macOS</option><option value="linux">Linux</option>
</select></label></div>
<p id="count" role="status">PROJECT_COUNT projects</p>
<section class="grid" aria-label="CAS-TX projects">CARDS</section></main>
<script>
const apps = [...document.querySelectorAll('[data-app]')];
const query = document.querySelector('#query');
const platform = document.querySelector('#platform');
const filter = () => {
  const search = query.value.trim().toLowerCase();
  let count = 0;
  for (const card of apps) {
    card.hidden = !card.textContent.toLowerCase().includes(search)
      || (platform.value !== '' && !card.dataset.platforms.split(' ').includes(platform.value));
    if (!card.hidden) count++;
  }
  document.querySelector('#count').textContent = count + (count === 1 ? ' project' : ' projects');
};
query.addEventListener('input', filter);
platform.addEventListener('change', filter);
</script></html>
"""
    return page.replace("CATALOG_URL", CATALOG).replace("PROJECT_COUNT", str(len(entries))).replace("CARDS", "".join(cards))


def boot_disk(image, disk, arch="x86_64", app=None):
    with disk.open("xb") as stream:
        stream.truncate(DISK_BYTES)

    def run(*args):
        subprocess.run(args, check=True)

    partition_tool = which("sgdisk") or "/usr/sbin/sgdisk"
    if not Path(partition_tool).is_file():
        raise SystemExit("Install gdisk, which provides sgdisk, to package Kiwi.")
    run(partition_tool, "--clear", f"--new=1:{START_SECTOR}:{DATA_START - 1}",
        "--typecode=1:ef00", "--change-name=1:Kiwi boot",
        f"--new=2:{DATA_START}:{LAST_SECTOR}", f"--typecode=2:{DATA_GUID}",
        "--change-name=2:Kiwi files", str(disk))
    partition = f"{disk}@@{START_SECTOR * SECTOR_BYTES}"
    run("mformat", "-i", partition, "-F", "-T", str(DATA_START - START_SECTOR), "::")
    run("mmd", "-i", partition, "::/EFI")
    run("mmd", "-i", partition, "::/EFI/BOOT")
    run("mcopy", "-i", partition, str(image), f"::/EFI/BOOT/{BOOT_FILE[arch]}")
    with disk.open("r+b") as stream:
        stream.seek(DATA_START * SECTOR_BYTES)
        stream.write(b"KIWIFS01")
        if app is not None:
            stream.seek((DATA_START + 1) * SECTOR_BYTES)
            stream.write(inbox_record(app))


def inbox_record(data):
    if not 1 <= len(data) <= 456:
        raise ValueError("Kiwi app packages must fit in a single volume record")
    name = b"app.kapp"
    sector = bytearray(SECTOR_BYTES)
    sector[:8] = b"KIWIFILE"
    struct.pack_into("<Q", sector, 8, 1)
    struct.pack_into("<HB", sector, 20, len(data), len(name))
    sector[24:24 + len(name)] = name
    sector[56:56 + len(data)] = data
    struct.pack_into("<I", sector, 16, crc32(sector))
    return sector


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    parser.add_argument("--output", type=Path, required=True, help="Directory for the ZIP")
    parser.add_argument("--arch", choices=BOOT_FILE, default="x86_64")
    parser.add_argument("--app", type=Path, help="Stage one offline signed Kiwi app")
    args = parser.parse_args()
    if args.app and args.arch != "x86_64":
        parser.error("The offline app runtime requires x86-64")
    app = args.app.read_bytes() if args.app else None
    entries = load_snapshot(ROOT / "catalog/projects.tsv")
    if not entries:
        parser.error("The CAS-TX catalog is empty")
    args.output.mkdir(parents=True, exist_ok=True)
    archive = args.output / ARCHIVE_NAME.format(arch=args.arch)
    if archive.exists():
        parser.error(f"Package already exists: {archive}")
    with tempfile.TemporaryDirectory(prefix="kiwi-package-") as temporary:
        disk = Path(temporary) / f"Kiwi-OS-{args.arch}.img"
        boot_disk(args.image.resolve(strict=True), disk, args.arch, app)
        staged = Path(temporary) / archive.name
        with ZipFile(staged, "x", compression=ZIP_DEFLATED, compresslevel=6) as bundle:
            bundle.write(disk, disk.name)
            bundle.writestr("CAS-TX Apps.html", browser_catalog(entries))
            bundle.writestr("Start Here.txt", START if args.arch == "x86_64" else ARM_START)
            bundle.write(FONT_LICENSE, "Font License.txt")
        with staged.open("rb") as source, archive.open("xb") as output:
            try:
                copyfileobj(source, output)
                output.flush()
            except BaseException:
                output.close()
                archive.unlink()
                raise
    print(archive)


if __name__ == "__main__":
    main()
