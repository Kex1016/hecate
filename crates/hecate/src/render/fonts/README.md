# Label fonts

The bitmap faces the window label is drawn with (`../label.rs`), compiled into the binary.
Both sit on an 8x16 grid, so one line can mix them.

| File | What | From |
| --- | --- | --- |
| `cantrip8x16.bin` | Cantrip regular, 520 glyphs: ASCII, Latin-1, Latin Extended-A, Ș Ț, punctuation, arrows, shapes, box drawing and blocks | the drawings in `resources/fonts/haiiro/src/` |
| `unifont.idx`, `unifont.png` | GNU Unifont 18.0.01, 62,949 glyphs: what Cantrip lacks, Greek, Cyrillic, CJK, Hangul, kana, symbols and emoji among them | `unifont_all-18.0.01.hex` (Unifont and Unifont Upper), `unifont-combining-18.0.01.txt` |

A character is looked up in Cantrip first and in Unifont second. A title with a
character in neither is not drawn: the label then shows the app name alone.

## Licences

- **Cantrip**, Copyright 2027 The Cantrip Project Authors, is licensed under the SIL Open
  Font License 1.1
  ([text](../../../../../resources/fonts/haiiro/licenses/Cantrip-OFL-1.1.txt)).
  `cantrip8x16.bin` is its regular face as a table of bitmaps, under the same licence.
- **GNU Unifont** by Roman Czyborra, Paul Hardy and contributors,
  <https://unifoundry.com/unifont/>, is dual-licensed under the GNU GPL version 2 or later
  with the GNU Font Embedding Exception, and under the SIL Open Font License 1.1.
  `unifont.idx` and `unifont.png` are its glyphs in another container.

## Formats

- `cantrip8x16.bin`: records of 20 bytes, sorted by code point: the code point (u32, little
  endian) and 16 rows, one byte each, leftmost pixel in the high bit.
- `unifont.idx`: runs of consecutive code points of one kind, 8 bytes each, sorted: first
  code point (u32, little endian), length (u16), flags (1: wide, two cells a glyph; 2:
  combining), and for combining marks the offset from the pen they are drawn at (i8).
- `unifont.png`: a 1-bit picture, 2048 px wide: 256 cells of 8x16 to a row, in the order of
  the runs. PNG because it packs the 1.9 MB of bitmaps into 1.1 MB; it is decoded once, when
  a title first needs a glyph from it.

## What is left out of Unifont

Drawing glyph after glyph from left to right only works for scripts written that way.
Scripts that need shaping or run right to left would come out wrong, which is worse than not
at all, so `gen.py` drops them (`EXCLUDED`): Hebrew, Arabic, Syriac, Thaana, N'Ko, the Indic
scripts, Tibetan, Myanmar, Khmer, Mongolian and their kin, conjoining Hangul jamo (precomposed
Hangul is in), control characters, surrogates and private use. Above the BMP only kana
extensions, mathematical alphanumerics, the symbol and emoji blocks and the CJK extensions
are taken (`INCLUDED_ABOVE_BMP`). Glyphs Cantrip has are left out too.

## Regenerating

After a change to Cantrip's drawings, from this directory:

```sh
python3 gen.py
```

It reads `resources/fonts/haiiro/src/` through that directory's `glyphs.py`, so it needs no
built font and nothing but Python. `python3 gen.py --check` says whether the committed table
still matches the drawings.

The Unifont files leave out what Cantrip has, so rebuild them too when a character is added
to or removed from Cantrip (this needs Pillow):

```sh
# https://ftp.gnu.org/gnu/unifont/unifont-18.0.01/unifont_all-18.0.01.hex.gz (gunzip it)
# https://ftp.gnu.org/gnu/unifont/unifont-18.0.01/unifont-combining-18.0.01.txt
python3 gen.py --unifont unifont_all-18.0.01.hex \
    --combining unifont-combining-18.0.01.txt
```

`cargo test -p hecate render::fonts` checks that the index and the picture agree.
