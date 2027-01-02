#!/usr/bin/env python3
"""Build Cantrip from its drawings: four TrueType faces with pixel outlines, and WOFF2 copies.

    build.py [<output dir>]

The TTF files go to the output dir and the WOFF2 files to its web/. The default is the directory
above this one, where the committed files are. The same drawings and fontTools version give the
same bytes.

Needs fontTools and brotli.
"""

import os
import sys
from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont, newTable

from glyphs import faces, W, H

FAMILY = "Cantrip"
VERSION = "Version 0.1"
COPYRIGHT = "Copyright 2027 The Cantrip Project Authors (https://github.com/Kex1016/hecate)"
# The creation and modification time written into the fonts: 2027-01-02.
EPOCH = "1798848000"
PX = 100                 # units per pixel
UPM = 16 * PX
ASC = 12 * PX            # the baseline is under row 11
DESC = 4 * PX
# (file suffix, style name, bold, italic)
STYLES = (
    ("Regular", "Regular", False, False),
    ("Bold", "Bold", True, False),
    ("Italic", "Italic", False, True),
    ("BoldItalic", "Bold Italic", True, True),
)


def contours(g):
    """Trace the pixel region into closed outlines (clockwise outer), no overlaps."""
    edges = {}

    def add(a, b):
        edges.setdefault(a, []).append(b)

    for y in range(H):
        for x in range(W):
            if not g[y][x]:
                continue
            # Font coordinates have y up: pixel (x, y) covers [x, x+1] x [H-1-y, H-y].
            t, b = H - y, H - 1 - y
            if y == 0 or not g[y - 1][x]:
                add((x, t), (x + 1, t))          # top edge, left to right
            if y == H - 1 or not g[y + 1][x]:
                add((x + 1, b), (x, b))          # bottom, right to left
            if x == 0 or not g[y][x - 1]:
                add((x, b), (x, t))              # left, upward
            if x == W - 1 or not g[y][x + 1]:
                add((x + 1, t), (x + 1, b))      # right, downward
    out = []
    while edges:
        start = next(iter(edges))
        pt, path, prev = start, [start], None
        while True:
            nexts = edges[pt]
            if len(nexts) > 1 and prev is not None:
                # At a pinch point turn right first, which keeps diagonal pixels separate.
                dx, dy = pt[0] - prev[0], pt[1] - prev[1]
                pref = [(pt[0] + dy, pt[1] - dx), (pt[0] + dx, pt[1] + dy), (pt[0] - dy, pt[1] + dx)]
                nxt = next(p for p in pref if p in nexts)
            else:
                nxt = nexts[0]
            nexts.remove(nxt)
            if not nexts:
                del edges[pt]
            prev, pt = pt, nxt
            if pt == start:
                break
            path.append(pt)
        # Drop collinear points.
        clean = []
        n = len(path)
        for i, p in enumerate(path):
            a, c = path[i - 1], path[(i + 1) % n]
            if (p[0] - a[0]) * (c[1] - p[1]) != (p[1] - a[1]) * (c[0] - p[0]):
                clean.append(p)
        out.append(clean)
    return out


def build(face, glyphs, style, bold, italic, out):
    chars = sorted(glyphs)
    names = [".notdef"] + [f"u{ord(c):04X}" for c in chars]
    fb = FontBuilder(UPM, isTTF=True)
    fb.setupGlyphOrder(names)
    fb.setupCharacterMap({ord(c): f"u{ord(c):04X}" for c in chars})
    outlines = {}
    for name, bits in [(".notdef", glyphs["□"])] + [(f"u{ord(c):04X}", glyphs[c]) for c in chars]:
        pen = TTGlyphPen(None)
        for c in contours(bits):
            pen.moveTo((c[0][0] * PX, (c[0][1] - 4) * PX))
            for p in c[1:]:
                pen.lineTo((p[0] * PX, (p[1] - 4) * PX))
            pen.closePath()
        outlines[name] = pen.glyph()
    fb.setupGlyf(outlines)
    glyf = fb.font["glyf"]
    # The left side bearing has to be the glyph's xMin, or the glyph shifts in its cell.
    fb.setupHorizontalMetrics(
        {n: (W * PX, glyf[n].xMin if glyf[n].numberOfContours else 0) for n in names}
    )
    fb.setupHorizontalHeader(ascent=ASC, descent=-DESC, lineGap=0)
    fb.setupNameTable({
        "copyright": COPYRIGHT,
        "familyName": FAMILY,
        "styleName": style,
        "uniqueFontIdentifier": f"{FAMILY}-{face}",
        "fullName": f"{FAMILY} {style}",
        "psName": f"{FAMILY}-{face}",
        "version": VERSION,
        "licenseDescription": "SIL Open Font License 1.1",
        "licenseInfoURL": "https://openfontlicense.org",
    })
    selection = (0x20 if bold else 0) | (0x01 if italic else 0) or 0x40
    fb.setupOS2(
        sTypoAscender=ASC, sTypoDescender=-DESC, sTypoLineGap=0, usWinAscent=ASC, usWinDescent=DESC,
        usWeightClass=700 if bold else 400, fsSelection=selection, fsType=0,
        yStrikeoutSize=PX, yStrikeoutPosition=6 * PX, xAvgCharWidth=W * PX,
        sxHeight=7 * PX, sCapHeight=9 * PX,
        panose=dict(bFamilyType=2, bSerifStyle=11, bWeight=8 if bold else 5, bProportion=9,
                    bContrast=0, bStrokeVariation=0, bArmStyle=0, bLetterForm=0, bMidline=0,
                    bXHeight=0),
    )
    fb.setupPost(isFixedPitch=1, italicAngle=-11 if italic else 0, underlinePosition=-2 * PX,
                 underlineThickness=PX)
    fb.font["head"].macStyle = (1 if bold else 0) | (2 if italic else 0)
    gasp = newTable("gasp")
    gasp.gaspRange = {0xFFFF: 0}
    fb.font["gasp"] = gasp
    path = out / f"{FAMILY}-{face}.ttf"
    fb.save(path)
    woff2 = TTFont(path)
    woff2.flavor = "woff2"
    woff2.save(out / "web" / f"{FAMILY}-{face}.woff2")


def build_all(out):
    """Writes all eight files and returns their paths relative to `out`."""
    os.environ["SOURCE_DATE_EPOCH"] = EPOCH
    (out / "web").mkdir(parents=True, exist_ok=True)
    drawn = faces()
    written = []
    for face, style, bold, italic in STYLES:
        build(face, drawn[face], style, bold, italic, out)
        written += [f"{FAMILY}-{face}.ttf", f"web/{FAMILY}-{face}.woff2"]
    return written


def main():
    if len(sys.argv) > 2:
        sys.exit(__doc__)
    out = Path(sys.argv[1]) if len(sys.argv) == 2 else Path(__file__).resolve().parent.parent
    for name in build_all(out):
        print(out / name)


if __name__ == "__main__":
    main()
