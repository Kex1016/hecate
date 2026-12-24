//! The fonts haiiro is set in, and where the kit finds them.
//!
//! The files are hecate's `haiiro-fonts` package: IBM VGA 8x16 with its 2x face as bold,
//! Jacquard 24, GNU Unifont and Unifont Upper. [`load`] takes them from the first of these that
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
//! mapped file is held once for all of them and can be dropped when memory is short. A glyph the VGA face lacks comes from Unifont, which is
//! drawn on the same 8x16 grid, so a missing ő or kanji still looks like the VGA font.

use std::{
    fs,
    path::{Path, PathBuf},
};

use iced::Font;
use iced::advanced::graphics::text::font_system;
use iced::font::{Family, Weight};

/// The mono face's family name: everything is set in it.
pub const MONO_FAMILY: &str = "IBM VGA 8x16";
/// The display face's family name: one-word titles, never below 28px.
pub const DISPLAY_FAMILY: &str = "Jacquard 24";
/// The fallback faces, in order.
pub const FALLBACK: [&str; 2] = ["Unifont", "Unifont Upper"];

/// IBM VGA 8x16.
pub const MONO: Font = Font {
    family: Family::Name(MONO_FAMILY),
    ..Font::DEFAULT
};

/// The 2x VGA face, registered as weight 700 of the same family. It is twice as wide.
pub const MONO_BOLD: Font = Font {
    weight: Weight::Bold,
    ..MONO
};

/// Jacquard 24.
pub const DISPLAY: Font = Font {
    family: Family::Name(DISPLAY_FAMILY),
    ..Font::DEFAULT
};

/// The files the kit needs, by name inside the font directory (searched up to four levels deep).
pub const NEEDED: [&str; 5] = [
    "IBMVGA8x16-Regular.ttf",
    "IBMVGA8x16-Bold.ttf",
    "Jacquard24-Regular.ttf",
    "Unifont.otf",
    "UnifontUpper.otf",
];

/// The fonts found, and the files that were not.
#[derive(Debug, Default)]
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

/// Finds the font files in the first directory in [`dirs`] that has the VGA face.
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

/// Gives iced the haiiro fonts, once for the whole program. A file that can't be read or parsed
/// counts as missing.
pub fn load() -> Found {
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
    found
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
