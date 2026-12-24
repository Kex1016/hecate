//! The window list's icons, 16 px like the bar's text: hecate's own apps have theirs drawn here,
//! every other app's comes from the icon theme, in the shell's colours unless
//! `tray.monochromeIcons` is off. An app without one gets the picture of its kind.

use std::path::{Path, PathBuf};

use haiiro_iced::Ink;
use hecate_preview::decode::{Options, decode};
use image::imageops::{FilterType, resize};
use image::{Rgba, RgbaImage};

use crate::panels::launcher::apps::App;

pub const SIDE: u32 = 16;
/// What an icon in its own colours keeps, for larger text and denser screens.
const OWN: u32 = 48;

/// One row a line, a letter an ink ([`ink`]).
type Art = [&'static str; SIDE as usize];

/// An icon's pixels, not premultiplied.
#[derive(Debug, Clone, PartialEq)]
pub struct Pixels {
    pub side: u32,
    pub rgba: Vec<u8>,
}

/// The icon of `app`, whose windows call themselves `app_id`. Reads files: not on the UI's thread.
pub fn load(app: Option<&App>, app_id: &str, dirs: &[PathBuf], own_colours: bool) -> Option<Pixels> {
    let id = app.map_or(app_id, |a| a.id.trim_end_matches(".desktop"));
    if let Some(art) = of_hecate(id) {
        return Some(draw(art));
    }
    // an installed entry may name a file; an app id is whatever a window says it is
    let file = app
        .map(|a| PathBuf::from(&a.icon))
        .filter(|f| f.is_absolute() && f.is_file());
    let name = app.map_or(app_id, |a| a.icon.as_str());
    let steam = app_id
        .strip_prefix("steam_app_")
        .map(|n| format!("steam_icon_{n}"));
    let themed = [Some(name.to_owned()), steam]
        .into_iter()
        .flatten()
        .filter_map(|name| find(&name, dirs));
    file.into_iter()
        .chain(themed)
        .find_map(|file| read(&file))
        .map(|img| if own_colours { own(&img) } else { pressed(&img) })
        .or_else(|| of_kind(app?).map(draw))
}

fn of_hecate(id: &str) -> Option<&'static Art> {
    match id {
        "hecate-satchel" => Some(&SATCHEL),
        "moe.haiiro.scribe" => Some(&SCRIBE),
        "hecate-scry" => Some(&SCRY),
        "hecate-seance" => Some(&SEANCE),
        "hecate-lectern" => Some(&LECTERN),
        _ => None,
    }
}

/// A picture for what the app says it is.
fn of_kind(app: &App) -> Option<&'static Art> {
    const KINDS: [(&str, &Art); 9] = [
        ("TerminalEmulator", &TERMINAL),
        ("WebBrowser", &WEB),
        ("InstantMessaging", &CHAT),
        ("Chat", &CHAT),
        ("Email", &CHAT),
        ("Game", &GAME),
        ("FileManager", &SATCHEL),
        ("TextEditor", &SCRIBE),
        ("Audio", &MUSIC),
    ];
    let is = |kind: &str| app.categories.iter().any(|c| c == kind);
    let kind = KINDS.iter().find(|(kind, _)| is(kind)).map(|(_, art)| *art);
    kind.or(app.terminal.then_some(&TERMINAL))
}

fn ink(letter: u8) -> Option<Ink> {
    Some(match letter {
        b't' => Ink::Text,
        b'm' => Ink::Muted,
        b'g' => Ink::Gold,
        b'i' => Ink::Iris,
        b'f' => Ink::Foam,
        b'p' => Ink::Pine,
        b'l' => Ink::Love,
        b'r' => Ink::Rose,
        _ => return None,
    })
}

fn draw(art: &Art) -> Pixels {
    let pixel = |letter| ink(letter).map_or([0; 4], |i| i.color().into_rgba8());
    Pixels {
        side: SIDE,
        rgba: art.iter().flat_map(|row| row.bytes()).flat_map(pixel).collect(),
    }
}

/// The file of the icon with this name: the best size `hicolor` has, else `pixmaps`. Never a
/// path: the name may be a window's own word.
fn find(icon: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    if icon.is_empty() || icon.contains('/') {
        return None;
    }
    // large ones scale down clean; the small ones are the last to ask
    const SIZES: [&str; 9] = [
        "scalable", "64x64", "128x128", "96x96", "48x48", "256x256", "512x512", "32x32", "16x16",
    ];
    let themed = SIZES.iter().flat_map(|size| {
        dirs.iter().map(move |dir| {
            let ext = if *size == "scalable" { "svg" } else { "png" };
            dir.join(format!("icons/hicolor/{size}/apps/{icon}.{ext}"))
        })
    });
    let loose = dirs
        .iter()
        .flat_map(|dir| ["png", "svg"].map(|ext| dir.join(format!("pixmaps/{icon}.{ext}"))));
    themed.chain(loose).find(|file| file.is_file())
}

/// The picture, at most 64 px across and square.
fn read(file: &Path) -> Option<RgbaImage> {
    const BOX: u32 = 64;
    let options = Options {
        fit: Some((BOX, BOX)),
        max_bytes: 64 << 20,
    };
    let still = decode(file, &options).ok()?;
    let img = RgbaImage::from_raw(still.width, still.height, still.rgba)?;
    let side = img.width().max(img.height()).max(1);
    let mut square = RgbaImage::new(side, side);
    let at = |len: u32| i64::from((side - len) / 2);
    let (x, y) = (at(img.width()), at(img.height()));
    image::imageops::replace(&mut square, &img, x, y);
    Some(square)
}

/// Scaled without the colour of see-through pixels leaking in.
fn scaled(img: &RgbaImage, side: u32) -> RgbaImage {
    let mut img = img.clone();
    for Rgba([r, g, b, a]) in img.pixels_mut() {
        for c in [r, g, b] {
            *c = (u16::from(*c) * u16::from(*a) / 255) as u8;
        }
    }
    let mut out = resize(&img, side, side, FilterType::Triangle);
    for Rgba([r, g, b, a]) in out.pixels_mut() {
        if *a > 0 {
            for c in [r, g, b] {
                *c = (u16::from(*c) * 255 / u16::from(*a)).min(255) as u8;
            }
        }
    }
    out
}

fn own(img: &RgbaImage) -> Pixels {
    Pixels {
        side: OWN,
        rgba: scaled(img, OWN).into_raw(),
    }
}

/// Pressed into the shell's inks, each pixel the nearest one.
fn pressed(img: &RgbaImage) -> Pixels {
    const INKS: [Ink; 10] = [
        Ink::Text,
        Ink::Subtle,
        Ink::Muted,
        Ink::HighlightHigh,
        Ink::Love,
        Ink::Gold,
        Ink::Rose,
        Ink::Pine,
        Ink::Foam,
        Ink::Iris,
    ];
    let inks = INKS.map(|i| i.color().into_rgba8());
    let mut out = scaled(img, SIDE);
    for px in out.pixels_mut() {
        let far = |ink: &[u8; 4]| -> i32 {
            let d = |i: usize| i32::from(ink[i]) - i32::from(px.0[i]);
            // the eye's weights, near enough
            2 * d(0) * d(0) + 4 * d(1) * d(1) + 3 * d(2) * d(2)
        };
        px.0 = if px.0[3] < 112 {
            [0; 4]
        } else {
            inks.into_iter().min_by_key(far).unwrap_or_default()
        };
    }
    Pixels {
        side: SIDE,
        rgba: out.into_raw(),
    }
}

#[rustfmt::skip]
mod art {
    use super::Art;

    pub const SATCHEL: Art = [
        "................",
        ".....tttttt.....",
        ".....t....t.....",
        ".tttttttttttttt.",
        ".t............t.",
        ".t.g.g.g.g.g..t.",
        ".tt...g.g.g..tt.",
        ".t.tt..g...tt.t.",
        ".t...ttggtt...t.",
        ".t.....gg.....t.",
        ".t............t.",
        ".t............t.",
        ".tmmmmmmmmmmmmt.",
        ".t............t.",
        ".tttttttttttttt.",
        "................",
    ];
    pub const SCRIBE: Art = [
        ".............tt.",
        "...........ttit.",
        "..........tiit..",
        ".ttttttt.tiit...",
        ".t.....ttiit....",
        ".t.mmmtiitt.....",
        ".t...titt.t.....",
        ".t.m.tt...t.....",
        ".t..tt....t.....",
        ".t..t.....t.....",
        ".t.t......t.....",
        ".tii......t.....",
        ".t........t.....",
        ".t........t.....",
        ".tttttttttt.....",
        "................",
    ];
    pub const SCRY: Art = [
        "................",
        ".....tttttt.....",
        "...tt......tt...",
        "..t..f.f..ff..t.",
        "..t.f.f.f.f.f.t.",
        ".t.f.f.f.ff..f.t",
        ".t..fpf.f.f.f..t",
        ".t.fpppf.ppf.f.t",
        ".t.pppppppppp..t",
        "..tppppppppppppt",
        "..ttpppppppppptt",
        "....tttttttttt..",
        "...t..........t.",
        "..tttttttttttt..",
        "..t..........t..",
        "..tttttttttttt..",
    ];
    pub const SEANCE: Art = [
        "................",
        "....ttttttt.....",
        "...t.......t....",
        "..t....i....t...",
        "..t..t...t..t...",
        "..t..t.i.t..t...",
        "..t.i.i.i.i.t...",
        "..t..i.i.i..t...",
        "..t.i.i.i.i.t...",
        "..t..i.i.i..t...",
        "..t...i...i.t...",
        "..t.t...t...t...",
        "..tt.t.t.t.tt...",
        "..t...t...t.....",
        "............ggg.",
        "................",
    ];
    pub const LECTERN: Art = [
        "................",
        "..tttttttttttt..",
        "..t.....t....t..",
        "..tmmmm.tmmmmt..",
        "..t.....t....t..",
        "..tmmmm.tmmmmt..",
        "..t.....t....t..",
        ".tttttttttttttt.",
        ".trrrrrrrrrrrrt.",
        ".tttttttttttttt.",
        ".......tt.......",
        ".......tt.......",
        ".......tt.......",
        ".....tttttt.....",
        "...tttttttttt...",
        "................",
    ];
        "................",
    ];
    pub const TERMINAL: Art = [
        "................",
        "................",
        ".tttttttttttttt.",
        ".tllllllllllllt.",
        ".tttttttttttttt.",
        ".t............t.",
        ".t.t..........t.",
        ".t..t.........t.",
        ".t...t........t.",
        ".t..t.........t.",
        ".t.t...tttt...t.",
        ".t............t.",
        ".tttttttttttttt.",
        "................",
        "................",
        "................",
    ];
    pub const CHAT: Art = [
        "................",
        "................",
        "..iiiiiiiiiiii..",
        ".i............i.",
        ".i............i.",
        ".i............i.",
        ".i..ii.ii.ii..i.",
        ".i..ii.ii.ii..i.",
        ".i............i.",
        ".i............i.",
        ".i............i.",
        "..iii...iiiiii..",
        "....i.ii........",
        "....ii..........",
        "....i...........",
        "................",
    ];
    pub const WEB: Art = [
        "................",
        ".....ffffff.....",
        "...ff..ff..ff...",
        "..f....ff....f..",
        "..f..f.ff.f..f..",
        ".f...f.ff.f...f.",
        ".f...f.ff.f...f.",
        ".ffffffffffffff.",
        ".f...f.ff.f...f.",
        ".f...f.ff.f...f.",
        ".f...f.ff.f...f.",
        "..f..f.ff.f..f..",
        "..f....ff....f..",
        "...ff..ff..ff...",
        ".....ffffff.....",
        "................",
    ];
    pub const MUSIC: Art = [
        "................",
        "................",
        "......gggggggg..",
        "......gggggggg..",
        "......g......g..",
        "......g......g..",
        "......g......g..",
        "......g......g..",
        "......g......g..",
        "......g...gggg..",
        "...gggg...gggg..",
        "...gggg...gggg..",
        "...gggg.........",
        "................",
        "................",
        "................",
    ];
    pub const GAME: Art = [
        "................",
        "................",
        "................",
        "................",
        "...llllllllll...",
        "..l..........l..",
        "..l..l....l..l..",
        "..l.lll......l..",
        "..l..l.....l.l..",
        "..l..........l..",
        "..l...llll...l..",
        "...lll....lll...",
        "................",
        "................",
        "................",
        "................",
    ];
}
use art::*;
