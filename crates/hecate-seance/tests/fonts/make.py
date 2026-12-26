#!/usr/bin/env python3
"""Makes the two fonts of the letter tests (needs fonttools): plain blocks where the tests want them."""

from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen


def block(left, bottom, right, top):
    pen = TTGlyphPen(None)
    pen.moveTo((left, bottom))
    for point in ((left, top), (right, top), (right, bottom)):
        pen.lineTo(point)
    pen.closePath()
    return pen.glyph()


def make(name, letters):
    # taller than its em, as fonts for some scripts are
    ascent, descent = 1500, 500
    glyphs = {".notdef": block(0, 0, 500, 700)}
    glyphs |= {f"u{c:X}": block(*box) for c, box in letters.items()}
    font = FontBuilder(1000)
    font.setupGlyphOrder(list(glyphs))
    font.setupCharacterMap({c: f"u{c:X}" for c in letters})
    font.setupGlyf(glyphs)
    font.setupHorizontalMetrics({g: (1000, 0) for g in glyphs})
    font.setupHorizontalHeader(ascent=ascent, descent=-descent)
    font.setupNameTable({"familyName": name, "styleName": "Regular", "psName": name})
    font.setupOS2(sTypoAscender=ascent, sTypoDescender=-descent, usWinAscent=ascent, usWinDescent=descent)
    font.setupPost()
    font.font["head"].created = font.font["head"].modified = 0
    font.font.recalcTimestamp = False
    font.save(Path(__file__).parent / f"{name}.ttf")


make("first", {0xF013: (0, 0, 1000, 1000)})
make(
    "second",
    {
        ord("A"): (0, 0, 1000, 1000),
        0xE0B4: (0, 200, 300, 900),
        0xF013: (100, 700, 2100, 1700),
        0xF111: (0, 0, 500, 1000),
        0x17000: (0, -500, 1000, 1500),
    },
)
