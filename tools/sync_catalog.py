#!/usr/bin/env python3
"""Refresh Kiwi's catalog from the public CAS-TX catalog."""
import argparse
import csv
from html.parser import HTMLParser
import json
from pathlib import Path
import re
import unicodedata
from urllib.parse import urljoin
from urllib.request import urlopen

ROOT = Path(__file__).resolve().parents[1]
CATALOG = "https://cas-tx.com/open-source/"
PLATFORMS = ("windows", "macos", "linux")
FIELDS = ("id", "name", "description", "guide", "repo", "downloads")


def display_text(value):
    value = value.translate(str.maketrans({"—": "-", "–": "-", "·": "/", "’": "'", "↗": " "}))
    return " ".join(unicodedata.normalize("NFKD", value).encode("ascii", "ignore").decode().split())


class CatalogParser(HTMLParser):
    def __init__(self):
        super().__init__()
        self.entries = []
        self.current = None
        self.capture = None

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        classes = attrs.get("class", "").split()
        if tag == "article" and "catalog-card" in classes:
            if self.current is not None:
                raise ValueError("Nested catalog card")
            self.current = {"downloads": []}
        if self.current is None:
            return

        if tag == "h3":
            self.capture = ("h3", "name")
            self.current["name"] = ""
        elif tag == "p" and "catalog-description" in classes:
            self.capture = ("p", "description")
            self.current["description"] = ""
        elif tag == "a":
            href = attrs.get("href", "")
            if "catalog-thumbnail" in classes:
                match = re.fullmatch(r"/open-source/([a-z0-9-]+)/", href)
                if match:
                    self.current["id"] = match.group(1)
                    self.current["guide"] = urljoin(CATALOG, href)
            elif "data-download-platform" in attrs:
                platform = attrs["data-download-platform"]
                if platform not in PLATFORMS:
                    raise ValueError(f"Unsupported platform in {href}")
                label = attrs.get("aria-label", "").partition(": ")[2]
                self.current["downloads"].append({"platform": platform, "label": label, "url": href})
            elif re.fullmatch(r"https://github\.com/ExJtac/[A-Za-z0-9_.-]+", href):
                self.current["repo"] = href

    def handle_data(self, data):
        if self.capture:
            self.current[self.capture[1]] += data

    def handle_endtag(self, tag):
        if self.capture and tag == self.capture[0]:
            self.capture = None
        if tag == "article" and self.current is not None:
            row, self.current = self.current, None
            if set(row) != set(FIELDS):
                raise ValueError(f"Incomplete catalog card: {row.get('id', '(unnamed)')}")
            for key in ("name", "description"):
                row[key] = display_text(row[key])
                if not row[key]:
                    raise ValueError(f"Missing {key} for {row['id']}")
            for asset in row["downloads"]:
                if not asset["url"].startswith(row["repo"] + "/releases/download/"):
                    raise ValueError(f"Unexpected download source for {row['id']}")
                asset["label"] = display_text(asset["label"])
                if not asset["label"]:
                    raise ValueError(f"Missing package label for {row['id']}")
            self.entries.append(row)


def parse(page):
    decoder = CatalogParser()
    decoder.feed(page)
    decoder.close()
    ids = {row["id"] for row in decoder.entries}
    if decoder.current is not None or not decoder.entries or len(ids) != len(decoder.entries):
        raise ValueError("Expected complete, unique public catalog entries")
    return decoder.entries


def load_snapshot(path):
    with path.open(encoding="utf-8", newline="") as stream:
        rows = list(csv.DictReader(stream, fieldnames=FIELDS, delimiter="\t", quoting=csv.QUOTE_NONE, quotechar=None))
    for row in rows:
        row["downloads"] = json.loads(row["downloads"])
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "catalog" / "projects.tsv")
    args = parser.parse_args()
    with urlopen(CATALOG, timeout=20) as response:
        if response.geturl() != CATALOG:
            raise SystemExit(f"Unexpected catalog URL: {response.geturl()}")
        page = response.read(2_000_001)
    if len(page) > 2_000_000:
        raise SystemExit("The public catalog exceeded the download limit")
    entries = parse(page.decode("utf-8"))
    with args.output.open("w", encoding="utf-8", newline="") as stream:
        writer = csv.writer(stream, delimiter="\t", lineterminator="\n", quoting=csv.QUOTE_NONE, quotechar=None)
        for row in entries:
            writer.writerow([row[key] for key in FIELDS[:-1]] + [json.dumps(row["downloads"], separators=(",", ":"))])
    print(f"Synced {len(entries)} CAS-TX projects and {sum(len(row['downloads']) for row in entries)} download links")


if __name__ == "__main__":
    main()
