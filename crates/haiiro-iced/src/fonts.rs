//! The fonts haiiro is set in, and where the kit finds them.
//!
//! The files are hecate's `haiiro-fonts` package: IBM VGA 8x16 with its 2x face as bold,
//! Jacquard 24, GNU Unifont and Unifont Upper. [`files`] reads them from the first of these that
//! has them:
//!
//! 1. `$HAIIRO_FONTS_DIR` at run time,
//! 2. `HAIIRO_FONTS_DIR` as it was when the crate was built (a Nix build sets it to the
//!    `haiiro-fonts` store path, so the binary finds its fonts by itself),
//! 3. `fonts/` under each of `$XDG_DATA_DIRS` (a system with `haiiro-fonts` installed),
//! 4. the copies in this repository (`shell/end4-pC/assets/fonts/haiiro`), for `cargo run`.
//!
//! Hand them to iced before the first frame: [`crate::app`] does, or add them yourself with
//! `.font(..)` for each of [`files`]. A glyph the VGA face lacks comes from Unifont, which is
//! drawn on the same 8x16 grid, so a missing ő or kanji still looks like the VGA font.

use std::{
    borrow::Cow,
    fs,
    path::{Path, PathBuf},
};

use iced::Font;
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
    /// The font files' bytes, for `iced::Application::font`.
    pub fonts: Vec<Cow<'static, [u8]>>,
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
    out.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shell/end4-pC/assets/fonts/haiiro"));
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

/// Reads the font files from the first directory in [`dirs`] that has the VGA face.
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
            match find(&dir, name, 4).and_then(|p| fs::read(p).ok()) {
                Some(bytes) => found.fonts.push(Cow::Owned(bytes)),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_found_directory_has_every_face() {
        // In a checkout the repository copy is always found; in Nix's sandbox (where only
        // `crates/` is in the source) nothing is, and every face is reported missing.
        let found = files();
        assert_eq!(found.fonts.len() + found.missing.len(), NEEDED.len());
        if found.dir.is_some() {
            assert!(found.missing.is_empty(), "{:?}", found.missing);
        }
    }
}
