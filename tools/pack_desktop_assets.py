#!/usr/bin/env python3
"""Pack a wallpaper and OFL typeface for Kiwi's freestanding renderer."""
import argparse
from pathlib import Path
from struct import pack

from PIL import Image, ImageDraw, ImageFont, ImageOps

SIZES = (14, 16, 19, 23, 30, 39)
WEIGHTS = (400, 650)


def pack_font(source):
    metadata = bytearray()
    pixels = bytearray()
    for weight in WEIGHTS:
        for size in SIZES:
            font = ImageFont.truetype(str(source), size)
            font.set_variation_by_axes([14, weight])
            for code in range(32, 127):
                glyph = chr(code)
                left, top, right, bottom = font.getbbox(glyph, anchor="ls")
                width, height = right - left, bottom - top
                metadata.extend(pack("<IbbBBB", len(pixels), left, top, width, height, round(font.getlength(glyph))))
                if width and height:
                    mask = Image.new("L", (width, height))
                    ImageDraw.Draw(mask).text((-left, -top), glyph, 255, font=font, anchor="ls")
                    pixels.extend(mask.tobytes())
    return metadata + pixels


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("wallpaper", type=Path)
    parser.add_argument("font", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    target = args.output
    target.mkdir(parents=True, exist_ok=True)
    with Image.open(args.wallpaper) as source:
        wallpaper = ImageOps.fit(source.convert("RGB"), (480, 360), Image.Resampling.LANCZOS)
        (target / "jade-rift.rgb").write_bytes(wallpaper.tobytes())
    (target / "desktop-type.atlas").write_bytes(pack_font(args.font))


if __name__ == "__main__":
    main()
