# haiiro fonts

The faces the shell is set in. The shell's kit loads them from here, `nix/fonts.nix` installs
them system-wide, and `web/` holds `.woff2` copies for web pages.

Cantrip is the mono face. It replaces IBM VGA 8x16, whose files stay here until nothing reads
them any more.

| file | family | role | upstream | licence |
| --- | --- | --- | --- | --- |
| `Cantrip-Regular.ttf` | Cantrip | mono, the face everything is set in | drawn here, `src/` | OFL 1.1 |
| `Cantrip-Bold.ttf` | Cantrip (weight 700) | bold, as wide as the regular face | drawn here, `src/` | OFL 1.1 |
| `Cantrip-Italic.ttf` | Cantrip (italic) | italic | drawn here, `src/` | OFL 1.1 |
| `Cantrip-BoldItalic.ttf` | Cantrip (weight 700, italic) | bold italic | drawn here, `src/` | OFL 1.1 |
| `IBMVGA8x16-Regular.ttf` | IBM VGA 8x16 | the face Cantrip replaces | PxPlus IBM VGA 8x16, The Ultimate Oldschool PC Font Pack v2.2 | CC BY-SA 4.0 |
| `IBMVGA8x16-Bold.ttf` | IBM VGA 8x16 (weight 700) | bold: the double-width 2x face | PxPlus IBM VGA 8x16-2x, same pack | CC BY-SA 4.0 |
| `Jacquard24-Regular.ttf` | Jacquard 24 | display titles and the desktop clock | Jacquard 24 v1.002, Google Fonts | OFL 1.1 |
| `Unifont.otf` | Unifont | fallback for glyphs the others lack | GNU Unifont 18.0.01 | OFL 1.1, or GPL 2+ with the font embedding exception |
| `UnifontUpper.otf` | Unifont Upper | fallback beyond the Basic Multilingual Plane | GNU Unifont 18.0.01 | OFL 1.1, or GPL 2+ with the font embedding exception |

The licence texts are in `licenses/`.

## Stacks

- mono: Cantrip, Unifont, Unifont Upper
- display: Jacquard 24, Cantrip, Unifont

Unifont is drawn on the same 8x16 grid as the mono faces, so a fallback glyph keeps the cell.

Most programs name one family per font, and `45-haiiro.conf` tells fontconfig where missing
glyphs come from (for IBM VGA 8x16 too). The file has to be installed
for that (`nix/fonts.nix` puts it in `etc/fonts/conf.d`); without it a missing glyph comes from
whatever font the system prefers.

Neither bold nor italic is synthesised. All four Cantrip faces fill the same 8x16 cell, so a
terminal keeps its columns in any of them. IBM VGA's bold is its 2x face, twice as wide.

## Cantrip

An 8x16 pixel face of 520 characters: ASCII, Latin-1, Latin Extended-A, Ș and Ț, punctuation,
arrows, shapes, box drawing and blocks (U+2500 to U+259F). It has no Greek and no Cyrillic; those
come from Unifont. A pixel is 100 units, with 1200 above the baseline and 400 below it.

The sources are in `src/`:

| file | what it holds |
| --- | --- |
| `regular.txt` | the master drawings, and the marks accented letters are composed with |
| `bold.txt`, `italic.txt`, `bolditalic.txt` | the glyphs drawn differently in those faces |
| `box.txt` | the line, dash and shade characters drawn by hand, the same pixels Seance draws; they replace the generated ones in all four faces |
| `glyphs.py` | reads the drawings, composes the accents, makes bold and italic where none is drawn, draws the box characters |
| `build.py` | writes the four TTF files and their WOFF2 copies |
| `check.py` | rebuilds and compares with the committed files, and each outline with its drawing |

After a change to `src/`, from this directory:

```sh
pip install fonttools brotli
python3 src/build.py
python3 src/check.py
```

## Sources of the other faces

Fetched on 2026-11-19. `build-fonts.py` checks these sums before it builds.

| download | sha256 |
| --- | --- |
| <https://int10h.org/oldschool-pc-fonts/download/oldschool_pc_font_pack_v2.2_FULL.zip> | `21b3c0a3770ef0afc46564760613d7b078f4fcc9ed93db4b829a440b68822e08` |
| <https://raw.githubusercontent.com/google/fonts/main/ofl/jacquard24/Jacquard24-Regular.ttf> | `8e5b1bdb8b6087d6175f1d9edd2634e38b10fb109c0955c24ad55272a866ed49` |
| <https://unifoundry.com/pub/unifont/unifont-18.0.01/font-builds/unifont-18.0.01.otf> | `88d0a14d4aa9a96419720b39ba5da921a59560d76d4ec7d523acc06ed85cd3c2` |
| <https://unifoundry.com/pub/unifont/unifont-18.0.01/font-builds/unifont_upper-18.0.01.otf> | `472201e45a050bff4c7658208b8c73e34ebce3764b287a5a46c7774038ef9391` |

From the font pack: `ttf - Px (pixel outline)/PxPlus_IBM_VGA_8x16.ttf` and
`PxPlus_IBM_VGA_8x16-2x.ttf`. PxPlus is the pack's extended set (Latin, Greek, Cyrillic, box
drawing and more on top of code page 437), with the same glyphs and metrics as its Web437 files.

## What was changed

- **IBM VGA 8x16**: the two PxPlus files are registered as one family, "IBM VGA 8x16", with the
  2x face as its bold. Only the `name`, `OS/2` and `head` tables changed (family, style and full
  names, weight class, the bold bits), and FontForge's `FFTM` timestamp table was dropped. The
  glyphs, metrics and character map are untouched. These two files are adaptations of
  The Ultimate Oldschool PC Font Pack by VileR (<https://int10h.org/oldschool-pc-fonts/>), and are
  shared under the same licence, CC BY-SA 4.0.
- **Jacquard 24, Unifont, Unifont Upper**: byte-for-byte copies of the downloads, renamed.
- **`web/*.woff2`**: the same five files in WOFF2, nothing else changed.

To rebuild these files from the downloads:

```sh
pip install fonttools brotli
python3 build-fonts.py <directory with the four downloads>
```

## On a web page

```css
@font-face { font-family: "Cantrip"; font-weight: 400; src: url("Cantrip-Regular.woff2") format("woff2"); }
@font-face { font-family: "Cantrip"; font-weight: 700; src: url("Cantrip-Bold.woff2") format("woff2"); }
@font-face { font-family: "Cantrip"; font-style: italic; font-weight: 400; src: url("Cantrip-Italic.woff2") format("woff2"); }
@font-face { font-family: "Cantrip"; font-style: italic; font-weight: 700; src: url("Cantrip-BoldItalic.woff2") format("woff2"); }
@font-face { font-family: "Jacquard 24"; src: url("Jacquard24-Regular.woff2") format("woff2"); }
@font-face { font-family: "Unifont"; src: url("Unifont.woff2") format("woff2"); }
@font-face { font-family: "Unifont Upper"; src: url("UnifontUpper.woff2") format("woff2"); }

:root {
  --font-mono: "Cantrip", "Unifont", "Unifont Upper", monospace;
  --font-display: "Jacquard 24", "Cantrip", "Unifont", serif;
}
```

The two Unifont files are large (0.9 MB and 0.6 MB as WOFF2). A browser only fetches a face
when a page needs a glyph from it.

## Credits

- Cantrip, Copyright 2027 The Cantrip Project Authors, OFL 1.1 (`licenses/Cantrip-OFL-1.1.txt`).
- The Ultimate Oldschool PC Font Pack v2.2, (c) 2016-2020 VileR, <https://int10h.org/oldschool-pc-fonts/>.
- Jacquard 24, (c) 2023 The Soft Type Project Authors, <https://github.com/scfried/soft-type-jacquard>.
- GNU Unifont, by Roman Czyborra, Paul Hardy and contributors, <https://unifoundry.com/unifont/>.
