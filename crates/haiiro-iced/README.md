# haiiro-iced

haiiro, CakeOS's design system, as an [iced](https://iced.rs) 0.14 component kit for the native
hecate shell. It is the iced counterpart of `haiiro-gpui` (cakeos `appliance/crates/haiiro-gpui`)
with the same parts, plus the shell's own: the bar, the OSD, toasts, the pixel shapes, free
widgets and the staggered pixelate.

```rust
use haiiro_iced::*;

fn main() -> iced::Result {
    app(iced::application(State::default, State::update, State::view)
        .theme(|_: &State| theme()))
    .run()
}
```

`app()` loads the fonts and sets Cantrip 16px as the default face. Bold
and italic are cuts of their own in the same 8x16 cell (`Line::bold`, `Line::italic`,
`fonts::MONO_ITALIC`, `fonts::MONO_BOLD_ITALIC`); nothing is synthesised, and bold keeps its ink. Fonts are found in
`$HAIIRO_FONTS_DIR`, the same variable at build time, `$XDG_DATA_DIRS/fonts`, and last the
repository's `resources/fonts/haiiro` (for development; Nix should set
`HAIIRO_FONTS_DIR` from `haiiro-fonts`).

What Cantrip lacks (Greek, Cyrillic, Japanese, ≤ and so on) is drawn from Unifont in every cut, upright and
regular, one or two cells a letter, so `text::cells` counts right whatever fonts the system has. `fonts::load`
sets that up for the whole program, for iced's own widgets too. Scripts whose letters join
(Arabic, Hindi and so on) come from their Noto fonts, off the grid. Newer emoji (😀) take the system's colour
font; signs Unifont has itself (✅, ⭐, ❤) are drawn in the text's colour.

## Parts

| Module | Parts |
| --- | --- |
| `tokens` | palette, `Ink`, `Role`, every size and timing token |
| `text` | `text`/`body`/`label`/`caption`/`display`/`free`, `Line` (ink, bold, italic, wrap, truncate, shadows), `rich`, `Seg` |
| `frame` | `Frame` (the double-frame window: label, tone, foot hints), `hint` |
| `button`, `chip` | `InkButton`, `button_row`, `ink_block`; `chip`, `Toggle`, `badge`, `status_badge`, `keycap` |
| `choice` | `segmented`, `spin`, `tab_bar`, `Select` (overlay list) |
| `input` | `TextInput` (prompt field, box field, number, secret, the 32px `big` field), `TextArea`, `field_with_note`, `area_with_meta` |
| `slider`, `table` | `Slider`, `slider_row`, `level`, `progress` with `Job` states; `DataTable`, `pager` |
| `list` | `ListRow`, `hr`, `stage_list`, `scroll` |
| `overlay` | `modal`, `modal_frame`, `Toast` (the notification card), `toast_stack`, `permission_toast`, `done_toast`, `tip`, `with_tip` |
| `shell` | `bar` and its segments (`workspaces`, `bar_title`, `bar_clock`, `bar_value`, `bar_playing`, `tray`), `osd`, `transport`, `calendar`, `SettingRow`, `kv_sheet`, `stat_tile`, `heading`, `narration`, `loading`, `code_block`, `preview_card`, `session_card`, `display_title`, `cmd`, `ruled` |
| `pixel` | `pixel_art`/`Glyph`, `cells`, `ring`, `battery`, `moon`, `sun_path`, `day_ruler`, `rain`, `spark`, `mirror`, `hourly`, `playline`, `text_bar`, `block_cursor`, `pixel_check`, `todo` |
| `free`, `blobs` | `FreeWidget` with the clearing, `free_art`; `blobs()` background |
| `dither` | `checker`, `veil`, `dith` placeholders |
| `pixelate` | `Pixelate`: in and out in 16/8/4/2px cells, 125ms a step, 60ms stagger per index; a field in it takes focus and keys from its first frame, a button waits until it is sharp |
| `pad` | gamepad mode: `Pad` (raw pad input to commands: repeat 350/90 ms, dead zone 0.35, triggers, right-stick scroll, held A), `Item` and `perform` (directional focus by screen position, scroll into view, the rose frame with `»`), `hints` from `Actions`, controller `glyph`s for One and 360, 24/48/72px pad `icon`s, `hold_ring`; `pad::keyboard`, the on-screen keyboard for pad text entry (CakeTV's dual-stick keyboard: `Keyboard` takes the raw pad input while open and gives `Key`s, `apply` edits a field's value and caret, `caret_task` moves the drawn caret, `view` draws it; `Keyboard::for_terminal` adds a `ctl` layer with esc, tab, ctrl and a letter and the arrows, and Enter leaves it open) |
| `focus`, `press`, `deco`, `draw` | Tab walking (`walk` around the view), `inert`, `on_keys`; the pressable and painted boxes everything is built from |

## Gallery and screenshots

```sh
nix-shell crates/haiiro-iced/harness/shell.nix --arg pkgs 'import <nixpkgs> {}' --run \
  'cargo build -p haiiro-iced --bin haiiro-gallery &&
   SHOT_IDLE_S=3 crates/haiiro-iced/harness/shot.sh target/debug/haiiro-gallery /tmp/shots 1 2'
```

`haiiro-gallery --page <name>` opens one page (`--list-pages`); F1..F12 switch pages (the `padfocus` page takes the keyboard as a pad: arrows, Enter, Escape, x, y, q/e, z/c, m; `padkeyboard` sends the same keys to the on-screen keyboard, with v for View, w/a/s/d the left stick and i/l the right stick, and `padterminal`, which has no F key, to a terminal's), Tab walks the
focus, `p` replays the pixelate. `shot.sh` runs each page in headless cage (pixman, lavapipe),
grabs it with grim and counts frames drawn while idle (must be 0).

## Where it differs from the design system

- Focus rings and hover follow keyboard focus set by Tab; iced has no `:focus-visible`, so a
  click clears the outline as the gpui kit does.
- Disabled parts dim their inks to 55%; iced has no group opacity, so content with its own fixed
  ink inside a disabled box is dimmed by its own part.
- Inside one iced layer images draw after quads. Anything that paints an image under shapes
  (the free-widget clearing) uses `Deco::layered`.
- The tab bar's -1ch outer margin is not reproduced. Tooltips show on hover only (iced's
  tooltip has no focus trigger).
- The pixelate captures its content once per transition with an offscreen tiny-skia renderer at
  scale 1, so at 2x a cell is 2 device pixels per logical one (same look, softer source).
- Caret never blinks (as haiiro asks); the IME preedit is drawn in the field.
