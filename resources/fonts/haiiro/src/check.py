#!/usr/bin/env python3
"""Check that the committed Cantrip files are what the drawings build.

    check.py [--copies <file> ...]

Rebuilds into a temporary directory and compares every table of every file, leaving out the
timestamps and the checksum made from them. Then fills each outline of the committed TTF files
pixel by pixel and compares that with the drawing. Last it looks at the drawings themselves: no
two characters share one unless they are listed here, a mark is never cut by the slant, letters
that differ only in their mark differ by two pixels or more, and the files allow embedding.
Each file after --copies is a stylesheet that carries the fonts inline (the Cider theme): the
four it carries have to be the committed WOFF2 files.
Exits 1 on a difference.

Needs fontTools and brotli.
"""

import base64
import re
import sys
import tempfile
import unicodedata
from pathlib import Path

from fontTools.ttLib import TTFont

from build import FAMILY, PX, STYLES, build_all
from glyphs import faces, mark_rows, FIXED, UPRIGHT, W, H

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


# Characters that may share a drawing: the comma and the low quote, the two D with a stroke, the
# two spaces, and the cross, which is the letter x in the regular face.
MAY_SHARE = [set(",‚"), set("ÐĐ"), set(" \u00a0"), set("x✗")]


def drawings(drawn):
    """Faults in the drawings themselves, as lines of text."""
    bad = []
    for face, glyphs in drawn.items():
        shared = {}
        for char, bits in glyphs.items():
            if not 0x2500 <= ord(char) <= 0x259F:
                shared.setdefault(str(bits), set()).add(char)
        for chars in shared.values():
            if len(chars) > 1 and not any(chars <= ok for ok in MAY_SHARE):
                bad.append(f"{face}: {' '.join(sorted(chars))} share one drawing")
        by_base = {}
        for char in glyphs:
            parts = unicodedata.normalize("NFD", char)
            if len(parts) > 1:
                by_base.setdefault(parts[0], []).append(char)
        for chars in by_base.values():
            for i, a in enumerate(chars):
                for b in chars[i + 1:]:
                    apart = sum(x != y for ra, rb in zip(glyphs[a], glyphs[b]) for x, y in zip(ra, rb))
                    if apart < 2:
                        bad.append(f"{face}: {a} and {b} differ by {apart} pixel")
    for slanted, upright in (("Italic", "Regular"), ("BoldItalic", "Bold")):
        for char, bits in drawn[upright].items():
            rows = mark_rows(bits)
            if not rows or char in FIXED or char in UPRIGHT:
                continue
            lean = drawn[slanted][char]
            moves = set()
            for y in rows:
                was = [x for x in range(W) if bits[y][x]]
                now = [x for x in range(W) if lean[y][x]]
                moves.add(now[0] - was[0] if len(now) == len(was) and now else None)
                if len(now) != len(was) or any(n - w != now[0] - was[0] for n, w in zip(now, was)):
                    moves.add(None)
            if None in moves or len(moves) != 1:
                bad.append(f"{slanted}: the mark of {char} is cut or bent by the slant")
    for face in drawn:
        for path in (COMMITTED / f"{FAMILY}-{face}.ttf", COMMITTED / "web" / f"{FAMILY}-{face}.woff2"):
            if TTFont(path)["OS/2"].fsType != 0:
                bad.append(f"{path.name}: fsType is not 0, so the file forbids embedding")
    return bad


def copies(sheet):
    """The four faces a stylesheet carries inline have to be the committed WOFF2 files."""
    text = Path(sheet).read_text(encoding="utf-8")
    carried = {base64.b64decode(data) for data in re.findall(
        r'font-family: ' + FAMILY + r'; src: url\("data:font/woff2;base64,([A-Za-z0-9+/=]+)"', text)}
    web = [COMMITTED / "web" / f"{FAMILY}-{face}.woff2" for face, *_ in STYLES]
    bad = [f"{sheet}: does not carry the committed {file.name}"
           for file in web if file.read_bytes() not in carried]
    if len(carried) != len(web):
        bad.append(f"{sheet}: carries {len(carried)} {FAMILY} files, not {len(web)}")
    return bad


def main():
    bad = []
    if sys.argv[1:2] == ["--copies"]:
        for sheet in sys.argv[2:]:
            bad += copies(sheet)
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
    bad += drawings(drawn)
    for line in bad:
        print(line, file=sys.stderr)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
