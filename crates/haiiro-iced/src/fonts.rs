//! The fonts haiiro is set in, and where the kit finds them.
//!
//! The files are hecate's `haiiro-fonts` package: Cantrip in regular, bold, italic and bold
//! italic, Jacquard 24, GNU Unifont and Unifont Upper. [`load`] takes them from the first of these that
//! has them:
//!
//! 1. `$HAIIRO_FONTS_DIR` at run time,
//! 2. `HAIIRO_FONTS_DIR` as it was when the crate was built (a Nix build sets it to the
//!    `haiiro-fonts` store path, so the binary finds its fonts by itself),
//! 3. `fonts/` under each of `$XDG_DATA_DIRS` (a system with `haiiro-fonts` installed),
//! 4. the copies in this repository (`resources/fonts/haiiro`), for `cargo run`.
//!
//! Call [`load`] before the first frame; [`crate::app`] does. The files are mapped, never read
//! into memory: Unifont's two are 11 MB, `.font(..)` would keep them twice in every program, and a
//! mapped file is held once for all of them and can be dropped when memory is short.
//!
//! A letter Cantrip lacks comes from Unifont, which is drawn on the same 8x16 grid, so a Greek
//! letter or a kanji keeps the cell. The text engine doesn't do that by itself: it tries Noto Sans,
//! DejaVu Sans and others first, and only fonts of the style and weight asked for, where Unifont
//! has one upright, regular face. So [`load`] gives it our order (`OnTheGrid`) and lists Unifont
//! under bold and italic as well. The letters stay upright and regular there; nothing is slanted
//! or thickened. Scripts whose letters join, such as Arabic and Hindi, come from Noto's fonts for
//! them, as Unifont can't join letters. This holds for every text iced lays out, with or without
//! the kit's own widgets.

use std::{
    fs, mem,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use iced::Font;
use iced::advanced::graphics::text::cosmic_text::{
    Fallback, FontSystem, PlatformFallback,
    fontdb::{Database, Style as FaceStyle, Weight as FaceWeight},
};
use iced::advanced::graphics::text::font_system;
use iced::font::{Family, Style, Weight};
use unicode_script::Script;

/// The mono face's family name: everything is set in it.
pub const MONO_FAMILY: &str = "Cantrip";
/// The display face's family name: one-word titles, never below 28px.
pub const DISPLAY_FAMILY: &str = "Jacquard 24";
/// The faces for what Cantrip lacks, in order.
pub const FALLBACK: [&str; 2] = ["Unifont", "Unifont Upper"];
/// The colour font for emoji, where the system has it.
const EMOJI: &str = "Noto Color Emoji";

/// Cantrip.
pub const MONO: Font = Font {
    family: Family::Name(MONO_FAMILY),
    ..Font::DEFAULT
};

/// Cantrip bold, in the same cell as the regular face.
pub const MONO_BOLD: Font = Font {
    weight: Weight::Bold,
    ..MONO
};

/// Cantrip italic. Bold and italic are always cuts of their own, never made from another face.
pub const MONO_ITALIC: Font = Font {
    style: Style::Italic,
    ..MONO
};

/// Cantrip bold italic.
pub const MONO_BOLD_ITALIC: Font = Font {
    weight: Weight::Bold,
    style: Style::Italic,
    ..MONO
};

/// Jacquard 24.
pub const DISPLAY: Font = Font {
    family: Family::Name(DISPLAY_FAMILY),
    ..Font::DEFAULT
};

/// The files the kit needs, by name inside the font directory (searched up to four levels deep).
pub const NEEDED: [&str; 7] = [
    "Cantrip-Regular.ttf",
    "Cantrip-Bold.ttf",
    "Cantrip-Italic.ttf",
    "Cantrip-BoldItalic.ttf",
    "Jacquard24-Regular.ttf",
    "Unifont.otf",
    "UnifontUpper.otf",
];

/// The fonts found, and the files that were not.
#[derive(Clone, Debug, Default)]
pub struct Found {
    /// Where they came from.
    pub dir: Option<PathBuf>,
    /// The font files, in the order of [`NEEDED`].
    pub files: Vec<PathBuf>,
    /// Files from [`NEEDED`] that were not found.
    pub missing: Vec<&'static str>,
}

/// The directories searched, in order.
pub fn dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = std::env::var_os("HAIIRO_FONTS_DIR").filter(|v| !v.is_empty()) {
        out.push(PathBuf::from(dir));
    }
    if let Some(dir) = option_env!("HAIIRO_FONTS_DIR").filter(|v| !v.is_empty()) {
        out.push(PathBuf::from(dir));
    }
    let data = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/run/current-system/sw/share:/usr/local/share:/usr/share".into());
    out.extend(
        data.split(':')
            .filter(|d| !d.is_empty())
            .map(|d| Path::new(d).join("fonts")),
    );
    out.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/fonts/haiiro"));
    out
}

fn find(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    if depth == 0 {
        return None;
    }
    let mut subdirs: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    subdirs.sort();
    subdirs.into_iter().find_map(|d| find(&d, name, depth - 1))
}

/// Finds the font files in the first directory in [`dirs`] that has the regular mono face.
pub fn files() -> Found {
    for dir in dirs() {
        if find(&dir, NEEDED[0], 4).is_none() {
            continue;
        }
        let mut found = Found {
            dir: Some(dir.clone()),
            ..Found::default()
        };
        for name in NEEDED {
            match find(&dir, name, 4) {
                Some(path) => found.files.push(path),
                None => found.missing.push(name),
            }
        }
        for name in &found.missing {
            log::warn!("haiiro-iced: {} has no {name}", dir.display());
        }
        return found;
    }
    log::warn!("haiiro-iced: no haiiro fonts found; set HAIIRO_FONTS_DIR to haiiro-fonts");
    Found {
        missing: NEEDED.to_vec(),
        ..Found::default()
    }
}

/// The scripts whose letters join, move or stack. Unifont has the letters, but not the rules for
/// that, so they come from the engine's own list (Noto Sans Arabic and so on), off the grid, and
/// from Unifont only where the system has none of those.
const JOINED: [Script; 21] = [
    Script::Arabic,
    Script::Syriac,
    Script::Mongolian,
    Script::Adlam,
    Script::Devanagari,
    Script::Bengali,
    Script::Gurmukhi,
    Script::Gujarati,
    Script::Oriya,
    Script::Tamil,
    Script::Telugu,
    Script::Kannada,
    Script::Malayalam,
    Script::Sinhala,
    Script::Grantha,
    Script::Chakma,
    Script::Tibetan,
    Script::Khmer,
    Script::Myanmar,
    Script::Javanese,
    Script::Tai_Tham,
];

/// Where the text engine looks for a letter the asked font lacks: Unifont before any other font.
/// Emoji above the first plane keep their colours where a colour font is installed, so Unifont
/// Upper comes after it. Then the engine's own list, then every other font.
struct OnTheGrid(Vec<&'static str>);

impl OnTheGrid {
    fn new() -> Self {
        let mut order = vec![FALLBACK[0], EMOJI, FALLBACK[1]];
        order.extend(PlatformFallback.common_fallback());
        OnTheGrid(order)
    }
}

impl Fallback for OnTheGrid {
    fn common_fallback(&self) -> &[&'static str] {
        &self.0
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        PlatformFallback.forbidden_fallback()
    }

    /// These come before the common ones, so only the scripts Unifont can't write have any.
    fn script_fallback(&self, script: Script, locale: &str) -> &[&'static str] {
        if JOINED.contains(&script) {
            PlatformFallback.script_fallback(script, locale)
        } else {
            &[]
        }
    }
}

/// Lists the faces of Unifont, of the emoji font and of the fonts for [`JOINED`] under each other style and weight the kit
/// writes in, as the engine only
/// takes a letter from a font of the style and weight asked for.
fn under_every_cut(db: &mut Database) {
    let mut names = vec![EMOJI, FALLBACK[0], FALLBACK[1]];
    for script in JOINED {
        names.extend(PlatformFallback.script_fallback(script, ""));
    }
    let faces: Vec<_> = db
        .faces()
        .filter(|f| f.families.iter().any(|(name, _)| names.contains(&name.as_str())))
        .filter(|f| f.weight == FaceWeight::NORMAL && f.style == FaceStyle::Normal)
        .cloned()
        .collect();
    for (weight, style) in [
        (FaceWeight::BOLD, FaceStyle::Normal),
        (FaceWeight::NORMAL, FaceStyle::Italic),
        (FaceWeight::BOLD, FaceStyle::Italic),
    ] {
        for face in &faces {
            let mut face = face.clone();
            face.weight = weight;
            face.style = style;
            db.push_face_info(face);
        }
    }
}

/// Gives iced the haiiro fonts and the order to look for letters in, once for the whole program.
/// A file that can't be read or parsed counts as missing.
pub fn load() -> Found {
    static FOUND: OnceLock<Found> = OnceLock::new();
    FOUND.get_or_init(load_once).clone()
}

fn load_once() -> Found {
    let mut found = files();
    let Ok(mut system) = font_system().write() else {
        return found;
    };
    let db = system.raw().db_mut();
    found.files.retain(|path| {
        let before = db.len();
        // The database maps the file to read its names, and the text engine maps it again when a
        // glyph of it is drawn, as with every font of the system.
        let loaded = db.load_font_file(path).map(|()| db.len() > before);
        if !matches!(loaded, Ok(true)) {
            log::warn!("haiiro-iced: can't use {}: {loaded:?}", path.display());
            found
                .missing
                .extend(NEEDED.iter().find(|n| path.ends_with(n)).copied());
        }
        matches!(loaded, Ok(true))
    });
    under_every_cut(db);
    // The order can only be given to a new engine. It takes over the database, so a font keeps
    // the id it had.
    let engine = system.raw();
    let empty = FontSystem::new_with_locale_and_db(String::new(), Database::new());
    let (locale, db) = mem::replace(engine, empty).into_locale_and_db();
    *engine = FontSystem::new_with_locale_and_db_and_fallback(locale, db, OnTheGrid::new());
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{glyphs, with_wider_fonts};

    #[test]
    fn a_found_directory_has_every_face() {
        // In a checkout the repository copy is always found; in Nix's sandbox (where only
        // `crates/` is in the source) nothing is, and every face is reported missing.
        let found = files();
        assert_eq!(found.files.len() + found.missing.len(), NEEDED.len());
        if found.dir.is_some() {
            assert!(found.missing.is_empty(), "{:?}", found.missing);
        }
    }

    /// Each of the four mono fonts resolves to its own file, so nothing is left to be faked.
    #[test]
    fn every_mono_style_has_its_own_cut() {
        use iced::advanced::graphics::text::cosmic_text::fontdb::{
            Family as Db, Query, Source, Style as DbStyle, Weight as DbWeight,
        };
        if load().dir.is_none() {
            return;
        }
        let mut system = font_system().write().unwrap();
        let db = system.raw().db();
        for (font, file) in [
            (MONO, NEEDED[0]),
            (MONO_BOLD, NEEDED[1]),
            (MONO_ITALIC, NEEDED[2]),
            (MONO_BOLD_ITALIC, NEEDED[3]),
        ] {
            let id = db.query(&Query {
                families: &[Db::Name(MONO_FAMILY)],
                weight: match font.weight {
                    Weight::Bold => DbWeight::BOLD,
                    _ => DbWeight::NORMAL,
                },
                style: match font.style {
                    Style::Italic => DbStyle::Italic,
                    _ => DbStyle::Normal,
                },
                ..Query::default()
            });
            let face = id.and_then(|id| db.face(id)).expect(file);
            assert!(
                matches!(&face.source, Source::File(p) | Source::SharedFile(p, _) if p.ends_with(file)),
                "{file}: {:?}",
                face.source
            );
        }
    }

    /// The faces iced looks up by name, and none of them held in memory.
    #[test]
    fn loaded_faces_are_mapped_files() {
        use iced::advanced::graphics::text::cosmic_text::fontdb::Source;
        let found = load();
        if found.dir.is_none() {
            return;
        }
        assert!(found.missing.is_empty(), "{:?}", found.missing);
        let mut system = font_system().write().unwrap();
        let db = system.raw().db();
        for path in &found.files {
            let ours = |s: &Source| matches!(s, Source::File(p) | Source::SharedFile(p, _) if p == path);
            assert!(db.faces().any(|f| ours(&f.source)), "{}", path.display());
        }
        for family in [MONO_FAMILY, DISPLAY_FAMILY, FALLBACK[0], FALLBACK[1]] {
            assert!(
                db.faces()
                    .any(|f| f.families.iter().any(|(name, _)| name == family)),
                "{family}"
            );
        }
    }

    /// Letters Cantrip doesn't have, with the cells each takes.
    const ELSEWHERE: [(&str, usize); 15] = [
        ("Ж", 1),
        ("я", 1),
        ("λ", 1),
        ("ά", 1),
        ("ẞ", 1),
        ("≤", 1),
        ("≈", 1),
        ("√", 1),
        ("∞", 1),
        ("№", 1),
        ("א", 1),
        ("⠿", 1),
        ("日", 2),
        ("か", 2),
        ("한", 2),
    ];

    const CUTS: [Font; 4] = [MONO, MONO_BOLD, MONO_ITALIC, MONO_BOLD_ITALIC];

    /// What Cantrip lacks comes from Unifont, whatever else is installed and whichever cut the
    /// text is in, and takes the cells everything in the kit counts for it.
    #[test]
    fn letters_cantrip_lacks_come_from_unifont_on_the_grid() {
        use crate::tokens::Role;
        if !with_wider_fonts() {
            return;
        }
        let roles = [
            Role::Body,
            Role::Nav,
            Role::Ask,
            Role::ValueLg,
            Role::HeadingSm,
            Role::Code,
            Role::Small,
            Role::Label,
            Role::Caption,
            Role::Badge,
        ];
        let mut wrong = Vec::new();
        for font in CUTS {
            // 24 is what small text grows to under larger text
            for size in roles.iter().map(|r| r.normal_size()).chain([24.]) {
                for (letter, cells) in ELSEWHERE {
                    assert_eq!(crate::text::cells(letter), cells, "{letter}");
                    let got = glyphs(letter, font, size);
                    let wide: f32 = got.iter().map(|g| g.width).sum();
                    let want = cells as f32 * size / 2.;
                    if got.iter().any(|g| g.family != FALLBACK[0]) || (wide - want).abs() > 0.01 {
                        wrong.push(format!(
                            "{letter} {size} {:?} {:?}: {got:?}, not {want} wide",
                            font.weight, font.style
                        ));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
    }

    /// Among Cantrip's own letters too: each glyph stands where the cells before it end, which is
    /// where the kit puts the caret, and Cantrip's letters stay Cantrip's.
    #[test]
    fn mixed_text_keeps_every_letter_in_its_cell() {
        if !with_wider_fonts() {
            return;
        }
        let text = "őŻ: Жλ≤ 日本語 x ≈ y № ⠿ end";
        for font in CUTS {
            let got = glyphs(text, font, 16.);
            assert_eq!(got.len(), text.chars().count());
            let mut cell = 0;
            for (letter, glyph) in text.chars().zip(got) {
                let letter = letter.to_string();
                assert_eq!(glyph.x, cell as f32 * 8., "{letter} in {font:?}");
                let own = !ELSEWHERE.iter().any(|(l, _)| *l == letter) && !"本語".contains(&letter);
                assert_eq!(
                    glyph.family,
                    if own { MONO_FAMILY } else { FALLBACK[0] },
                    "{letter} in {font:?}"
                );
                cell += crate::text::cells(&letter);
            }
        }
    }

    /// Unifont has the letters of Arabic and Hindi, but not how they join.
    #[test]
    fn scripts_that_join_come_from_their_own_fonts() {
        if !with_wider_fonts() {
            return;
        }
        for font in CUTS {
            for (text, family) in [
                ("السلام عليكم", "Noto Sans Arabic"),
                ("नमस्ते दुनिया", "Noto Sans Devanagari"),
            ] {
                for glyph in glyphs(text, font, 16.) {
                    // the space is Cantrip's
                    assert!(
                        [family, MONO_FAMILY].contains(&glyph.family.as_str()),
                        "{text} in {font:?}: {glyph:?}"
                    );
                }
            }
        }
    }

    /// Fonts such as Noto Sans Arabic are one file without bold or italic faces of their own.
    #[test]
    fn fonts_for_other_scripts_are_listed_under_every_cut() {
        use iced::advanced::graphics::text::cosmic_text::fontdb::{Language, Source};
        let found = files();
        let Some(file) = found.files.iter().find(|f| f.ends_with("Unifont.otf")) else {
            return;
        };
        let mut db = Database::new();
        let id = db.load_font_source(Source::File(file.clone()))[0];
        let mut face = db.face(id).unwrap().clone();
        face.families = vec![("Noto Sans Arabic".into(), Language::English_UnitedStates)];
        db.remove_face(id);
        db.push_face_info(face);
        under_every_cut(&mut db);
        for weight in [FaceWeight::NORMAL, FaceWeight::BOLD] {
            for style in [FaceStyle::Normal, FaceStyle::Italic] {
                assert!(
                    db.faces().any(|f| f.weight == weight && f.style == style),
                    "{weight:?} {style:?}"
                );
            }
        }
    }

    /// An emoji is never a box: in colour where there is a colour font, in every cut.
    #[test]
    fn emoji_are_drawn_in_every_cut() {
        if load().dir.is_none() {
            return;
        }
        let coloured = font_system()
            .write()
            .unwrap()
            .raw()
            .db()
            .faces()
            .any(|f| f.families.iter().any(|(name, _)| name == EMOJI));
        for font in CUTS {
            for glyph in glyphs("😀🌿", font, 16.) {
                let from = if coloured { EMOJI } else { FALLBACK[1] };
                assert_eq!(glyph.family, from, "{font:?}");
            }
        }
    }
}
