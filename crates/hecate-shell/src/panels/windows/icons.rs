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
/// What a picture is read at before it is scaled down.
const BOX: u32 = 64;
/// The grid hecate's own icons are drawn on.
const DRAWN: u32 = 24;
/// The grid of a card's icon.
const CARD: u32 = 32;

/// One row a line, a letter an ink ([`ink`]).
pub type Art = [&'static str; SIDE as usize];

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
        .find_map(|file| read(&file, BOX))
        .map(|img| if own_colours { own(&img) } else { pressed(&img) })
        .or_else(|| of_kind(app?).map(draw))
}

/// The icon of `app` for a card, larger than a bar's: hecate's own from their pixel drawings, any
/// other one [`dithered`]. Reads files: not on the UI's thread.
pub fn card(app: &App, dirs: &[PathBuf]) -> Pixels {
    let id = app.id.trim_end_matches(".desktop");
    let named = PathBuf::from(&app.icon);
    let file = (named.is_absolute() && named.is_file())
        .then_some(named)
        .or_else(|| find(&app.icon, dirs));
    // hecate's own are pixels in the palette already
    let own = |name: &str| name.starts_with("hecate-") || name.starts_with("moe.haiiro.");
    if own(id) {
        let drawn = file.as_ref().filter(|_| own(&app.icon));
        let drawn = drawn.and_then(|f| read(f, DRAWN)).filter(|i| i.width() == DRAWN);
        if let Some(img) = drawn {
            return Pixels {
                side: DRAWN,
                rgba: img.into_raw(),
            };
        }
        if let Some(art) = of_hecate(id) {
            return draw(art);
        }
    }
    file.and_then(|f| read(&f, BOX))
        .map(|img| dithered(&img, CARD))
        .unwrap_or_else(|| draw(of_kind(app).unwrap_or(&APP)))
}

fn of_hecate(id: &str) -> Option<&'static Art> {
    match id {
        "hecate-satchel" => Some(&SATCHEL),
        "moe.haiiro.scribe" => Some(&SCRIBE),
        "hecate-scry" => Some(&SCRY),
        "hecate-lectern" => Some(&LECTERN),
        "hecate-seance" => Some(&SEANCE),
        "hecate-lens" => Some(&LENS),
        "hecate-reliquary" => Some(&RELIQUARY),
        "hecate-orrery" => Some(&ORRERY),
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

pub fn draw(art: &Art) -> Pixels {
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

/// The picture, at most `side` px across and square.
fn read(file: &Path, side: u32) -> Option<RgbaImage> {
    let options = Options {
        fit: Some((side, side)),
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

/// The inks a picture is made of.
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

/// How far apart two colours are, with the eye's weights, near enough.
fn far(a: [i32; 3], b: [i32; 3]) -> i32 {
    let d = |i: usize| a[i] - b[i];
    2 * d(0) * d(0) + 4 * d(1) * d(1) + 3 * d(2) * d(2)
}

fn rgb(px: [u8; 4]) -> [i32; 3] {
    [px[0], px[1], px[2]].map(i32::from)
}

/// Dithered into the shell's inks: where a colour lies between two of them, the two alternate in
/// the 4x4 pattern of the blobs behind, as often as the colour is near each.
pub fn dithered(img: &RgbaImage, side: u32) -> Pixels {
    const BAYER: [i32; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let mut inks: Vec<[u8; 4]> = INKS.map(|i| i.color().into_rgba8()).into();
    // the darkest parts of an icon are the night, a shade over the card
    inks.push(Ink::HighlightMed.color().into_rgba8());
    let mut out = scaled(img, side);
    for (x, y, px) in out.enumerate_pixels_mut() {
        if px.0[3] < 112 {
            px.0 = [0; 4];
            continue;
        }
        let c = rgb(px.0);
        let sixteenth = BAYER[((y % 4) * 4 + x % 4) as usize];
        px.0 = mix(c, &inks, sixteenth);
    }
    Pixels {
        side,
        rgba: out.into_raw(),
    }
}

/// The ink for a pixel of colour `c`, whose place in the pattern is `sixteenth`: the pair of inks
/// that comes nearest mixed, then the one of the two the place asks for.
fn mix(c: [i32; 3], inks: &[[u8; 4]], sixteenth: i32) -> [u8; 4] {
    let mut best = (i32::MAX, inks[0]);
    for (i, &a) in inks.iter().enumerate() {
        for &b in &inks[i..] {
            let (p, q) = (rgb(a), rgb(b));
            let along: i32 = (0..3).map(|k| (c[k] - p[k]) * (q[k] - p[k])).sum();
            let length: i32 = (0..3).map(|k| (q[k] - p[k]).pow(2)).sum();
            // sixteenths of b
            let t = if length == 0 {
                0
            } else {
                (along * 16 / length).clamp(0, 16)
            };
            let mixed = std::array::from_fn(|k| p[k] + (q[k] - p[k]) * t / 16);
            // two inks far apart make a rough mix: a nearer pair is worth a little colour
            let error = far(c, mixed) + far(p, q) * t * (16 - t) / 1024;
            if error < best.0 {
                best = (error, if sixteenth < t { b } else { a });
            }
        }
    }
    best.1
}

/// Pressed into the shell's inks, each pixel the nearest one.
fn pressed(img: &RgbaImage) -> Pixels {
    let inks = INKS.map(|i| i.color().into_rgba8());
    let mut out = scaled(img, SIDE);
    for px in out.pixels_mut() {
        let c = rgb(px.0);
        px.0 = if px.0[3] < 112 {
            [0; 4]
        } else {
            inks.into_iter()
                .min_by_key(|ink| far(rgb(*ink), c))
                .unwrap_or_default()
        };
    }
    Pixels {
        side: SIDE,
        rgba: out.into_raw(),
    }
}

#[rustfmt::skip]
pub mod art {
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
    pub const LENS: Art = [
        "................",
        ".ttt........ttt.",
        ".t............t.",
        ".t....tttt....t.",
        ".....t.r.rt.....",
        "....t.r.r.rt....",
        "....tr.rrr.t....",
        "....t.rrrr.t....",
        "....trrrrr.t....",
        "....t.rrr.rt....",
        ".....t.r.rt.....",
        ".t....tttt....t.",
        ".t............t.",
        ".ttt........ttt.",
        "................",
        "................",
    ];
    pub const RELIQUARY: Art = [
        ".....tttttt.....",
        "....t..rr..t....",
        "...t..r..r..t...",
        ".ttt...rr...ttt.",
        ".tttttttttttttt.",
        ".tr.r.r.r.r.r.t.",
        ".t...........rt.",
        ".tr.ttttttt...t.",
        ".t...........rt.",
        ".tr.ttttttttt.t.",
        ".t...........rt.",
        ".tr.tttttt....t.",
        ".t...........rt.",
        ".tr.r.r.r.r.r.t.",
        ".tttttttttttttt.",
        "................",
    ];
    pub const ORRERY: Art = [
        "................",
        "tttttttttttttttt",
        "t..............t",
        "t....mmmmmmm...t",
        "t..mm......ii..t",
        "t.m....gg..iim.t",
        "t.m...gggg...m.t",
        "t..m...gg...m..t",
        "t...mm....mm...t",
        "t.....mmmm.....t",
        "t..............t",
        "tttttttttttttttt",
        "......t..t......",
        "....tttttttt....",
        "....t......t....",
        "....tttttttt....",
    ];
    /// An app that says nothing about itself: the star on the back of its card.
    pub const APP: Art = [
        "................",
        ".......tt.......",
        ".......tt.......",
        "......titt......",
        "......tiit......",
        ".....tiiiit.....",
        ".tttttiiiittttt.",
        ".tiiiiiiiiiiiit.",
        "..ttiiiiiiiitt..",
        "....tiiiiiit....",
        "....tiiiiiit....",
        "...tiiiiiiiit...",
        "...tiiittiiit...",
        "..tiitt..ttiit..",
        "..ttt......ttt..",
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
