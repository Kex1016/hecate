#!/usr/bin/env python3
"""Check that the committed Cantrip files are what the drawings build.

    check.py

Rebuilds into a temporary directory and compares every table of every file, leaving out the
timestamps and the checksum made from them. Then fills each outline of the committed TTF files
pixel by pixel and compares that with the drawing. Exits 1 on a difference.

Needs fontTools and brotli.
"""

import sys
import tempfile
from pathlib import Path

from fontTools.ttLib import TTFont

from build import FAMILY, PX, STYLES, build_all
from glyphs import faces, W, H

COMMITTED = Path(__file__).resolve().parent.parent


def tables(path):
    font = TTFont(path)
    out = {tag: font.reader[tag] for tag in font.reader.keys()}
    head = bytearray(out["head"])
    head[8:12] = bytes(4)      # checkSumAdjustment
    head[20:36] = bytes(16)    # created, modified
    out["head"] = bytes(head)
    return out


def raster(glyph, glyf):
    """The 8x16 cell as the outline fills it: non-zero winding at each pixel's centre."""
    edges = []
    if glyph.numberOfContours:
        points, ends, _ = glyph.getCoordinates(glyf)
        start = 0
        for end in ends:
            ring = list(points[start:end + 1])
            edges += zip(ring, ring[1:] + ring[:1])
            start = end + 1
    cell = [[0] * W for _ in range(H)]
    for row in range(H):
        y = (12 - row) * PX - PX / 2
        for col in range(W):
            x = col * PX + PX / 2
            winding = 0
            for (x0, y0), (x1, y1) in edges:
                if x0 == x1 and x0 > x and min(y0, y1) < y < max(y0, y1):
                    winding += 1 if y1 > y0 else -1
            cell[row][col] = int(winding != 0)
    return cell


def main():
    bad = []
    with tempfile.TemporaryDirectory() as tmp:
        for name in build_all(Path(tmp)):
            committed = COMMITTED / name
            if not committed.exists():
                bad.append(f"{name}: missing")
                continue
            new, old = tables(Path(tmp) / name), tables(committed)
            differ = sorted(t for t in new.keys() | old.keys() if new.get(t) != old.get(t))
            if differ:
                bad.append(f"{name}: differs from a rebuild in {', '.join(differ)}")
    drawn = faces()
    for face, *_ in STYLES:
        font = TTFont(COMMITTED / f"{FAMILY}-{face}.ttf")
        cmap, glyf, metrics = font.getBestCmap(), font["glyf"], font["hmtx"]
        if set(cmap) != {ord(c) for c in drawn[face]}:
            bad.append(f"{face}: the characters are not the drawn ones")
        for char, bits in drawn[face].items():
            name = cmap.get(ord(char))
            if name is None:
                continue
            glyph = glyf[name]
            advance, bearing = metrics[name]
            left = glyph.xMin if glyph.numberOfContours else 0
            if raster(glyph, glyf) != bits or advance != W * PX or bearing != left:
                bad.append(f"{face}: U+{ord(char):04X} does not match its drawing")
        print(f"{face}: {len(cmap)} characters")
    for line in bad:
        print(line, file=sys.stderr)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
