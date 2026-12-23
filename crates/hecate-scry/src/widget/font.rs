//! Font files: what a face says about itself, and its letters drawn by that file alone.

use std::path::Path;
use std::sync::Arc;

use cosmic_text::fontdb;
use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, Wrap};
use haiiro_iced::fonts::{DISPLAY_FAMILY, FALLBACK, MONO_FAMILY};
use ttf_parser::name_id;

use super::font_helper::{self, Ask};

/// The sizes of the sample rows, in logical pixels.
pub const SIZES: [u16; 5] = [96, 64, 40, 24, 16];
/// The letters of the grid under the rows (the ScryFont board).
const BOARD: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789&@#%!?.,;:()[]/*+-=";
const PHRASE: &str = "Sphinx of black quartz, judge my vow.";
/// The widest picture of one line, in pixels.
pub const MAX_PICTURE: u32 = 4096;
/// The biggest font file read.
const MAX_FILE: u64 = 64 << 20;

/// What a font file says about its first face.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Face {
    pub family: String,
    /// "regular", "semibold italic".
    pub style: String,
    pub weight: u16,
    pub glyphs: u16,
    /// "truetype font", "opentype font", "font collection".
    pub format: &'static str,
    /// Faces in the file (a collection has several).
    pub faces: u32,
    pub version: Option<String>,
    pub licence: Option<String>,
    pub covers: Vec<&'static str>,
    pub lacks: Vec<&'static str>,
    /// Every printable character the face maps, in order.
    pub chars: Arc<Vec<char>>,
}

/// The bytes of a font file, if it is a size a font can be. Blocks.
pub(super) fn file(path: &Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    // A pipe or a device named like a font would never end.
    if !meta.is_file() {
        return Err("not a file".into());
    }
    if meta.len() > MAX_FILE {
        return Err("too big a font to show".into());
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

/// "Ag" drawn by the file, in the middle of a clear `width`×`height` card: the gallery's
/// thumbnail of a font. A face without those letters shows its own first two. Blocks.
pub fn thumbnail(path: &Path, width: u32, height: u32) -> Option<Bitmap> {
    let data = Arc::new(file(path).ok()?);
    let ask = Ask::Thumbnail { width, height };
    let stop = std::sync::atomic::AtomicBool::new(false);
    font_helper::pictures(&ask, data, &stop).ok()?.pop()?
}

/// The card of [`thumbnail`], drawn here.
pub(super) fn card(data: Arc<Vec<u8>>, width: u32, height: u32) -> Option<Bitmap> {
    let face = read(&data).ok()?;
    let letters: String = if has(&face.chars, 'A') && has(&face.chars, 'g') {
        "Ag".into()
    } else {
        face.chars.iter().take(2).collect()
    };
    let ink = Pen::new(data)?.draw(&letters, height as f32 * 0.45, haiiro_iced::tokens::palette::TEXT)?;
    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    // Centred; whatever hangs over is cut.
    let (dx, dy) = (
        (width as i64 - ink.width as i64) / 2,
        (height as i64 - ink.height as i64) / 2,
    );
    for y in 0..i64::from(ink.height) {
        for x in 0..i64::from(ink.width) {
            let (tx, ty) = (x + dx, y + dy);
            if tx < 0 || ty < 0 || tx >= i64::from(width) || ty >= i64::from(height) {
                continue;
            }
            let to = (ty as u32 * width + tx as u32) as usize * 4;
            let from = (y as u32 * ink.width + x as u32) as usize * 4;
            rgba[to..to + 4].copy_from_slice(&ink.rgba[from..from + 4]);
        }
    }
    Some(Bitmap { width, height, rgba })
}

/// The face at the start of `data`, or why it can't be read, in words for the stage.
pub fn read(data: &[u8]) -> Result<Face, &'static str> {
    if data.starts_with(b"wOFF") || data.starts_with(b"wOF2") {
        return Err("a compressed web font: scry can't open it up");
    }
    let face = ttf_parser::Face::parse(data, 0).map_err(|_| "not a font scry can read")?;
    let faces = ttf_parser::fonts_in_collection(data);
    let name = |ids: &[u16]| {
        ids.iter().find_map(|id| {
            let mut all = face
                .names()
                .into_iter()
                .filter(|n| n.name_id == *id)
                .filter_map(|n| Some((n.language(), n.to_string()?)))
                .filter(|(_, s)| !s.trim().is_empty());
            let first = all.next()?;
            if first.0 == ttf_parser::Language::English_UnitedStates {
                return Some(first.1);
            }
            Some(
                all.find(|(l, _)| *l == ttf_parser::Language::English_UnitedStates)
                    .map_or(first.1, |n| n.1),
            )
        })
    };
    // each character once, however often the tables name it
    let mut seen = vec![false; char::MAX as usize + 1];
    let mut chars = Vec::new();
    if let Some(cmap) = face.tables().cmap {
        for table in cmap.subtables.into_iter().filter(|t| t.is_unicode()) {
            table.codepoints(|c| {
                if let Some(ch) = char::from_u32(c)
                    && !seen[c as usize]
                    && !ch.is_control()
                    && !ch.is_whitespace()
                    && table.glyph_index(c).is_some_and(|g| g.0 != 0)
                {
                    seen[c as usize] = true;
                    chars.push(ch);
                }
            });
        }
    }
    chars.sort_unstable();
    let (covers, lacks) = coverage(&chars);
    Ok(Face {
        family: name(&[name_id::TYPOGRAPHIC_FAMILY, name_id::FAMILY]).unwrap_or_default(),
        style: name(&[name_id::TYPOGRAPHIC_SUBFAMILY, name_id::SUBFAMILY])
            .unwrap_or_default()
            .to_lowercase(),
        weight: face.weight().to_number(),
        glyphs: face.number_of_glyphs(),
        format: match faces {
            Some(_) => "font collection",
            None if face.tables().glyf.is_some() => "truetype font",
            None => "opentype font",
        },
        faces: faces.unwrap_or(1),
        version: name(&[name_id::VERSION]).map(|v| {
            let v = v.strip_prefix("Version ").unwrap_or(&v);
            v.split(';').next().unwrap_or_default().trim().to_owned()
        }),
        licence: licence(
            name(&[name_id::LICENSE]).as_deref(),
            name(&[name_id::LICENSE_URL]).as_deref(),
        ),
        covers,
        lacks,
        chars: Arc::new(chars),
    })
}

/// The licence in a few words, from the font's own licence text and address.
fn licence(text: Option<&str>, url: Option<&str>) -> Option<String> {
    let all = format!("{} {}", text.unwrap_or_default(), url.unwrap_or_default()).to_lowercase();
    let known = [
        ("open font license", "open font licence"),
        ("scripts.sil.org/ofl", "open font licence"),
        ("openfontlicense.org", "open font licence"),
        ("apache license", "apache licence"),
        ("apache.org/licenses", "apache licence"),
        ("general public license", "gpl"),
        ("cc0", "public domain (cc0)"),
        ("public domain", "public domain"),
    ];
    if let Some((_, words)) = known.iter().find(|(sign, _)| all.contains(sign)) {
        return Some((*words).to_owned());
    }
    let line = text?.lines().next()?.trim();
    if line.is_empty() {
        return None;
    }
    let mut short: String = line.chars().take(40).collect();
    if short.len() < line.len() {
        short.push('…');
    }
    Some(short.to_lowercase())
}

fn has(chars: &[char], c: char) -> bool {
    chars.binary_search(&c).is_ok()
}

/// The scripts a face has letters for, and the common ones it lacks.
pub(super) fn coverage(chars: &[char]) -> (Vec<&'static str>, Vec<&'static str>) {
    // At least nine in ten of the sample, so one odd missing letter doesn't hide a script.
    let most = |sample: &mut dyn Iterator<Item = char>| {
        let (mut all, mut there) = (0, 0);
        for c in sample {
            all += 1;
            there += usize::from(has(chars, c));
        }
        there * 10 >= all * 9
    };
    let scripts: [(&str, bool); 11] = [
        ("latin", most(&mut ('a'..='z').chain('A'..='Z'))),
        ("latin extended", most(&mut "ĀāĄąĆćČčĘęŁłŃńŐőŘřŚśŠšŰűŽž".chars())),
        ("cyrillic", most(&mut ('а'..='я'))),
        ("greek", most(&mut ('α'..='ω'))),
        ("hebrew", most(&mut ('א'..='ת'))),
        ("arabic", most(&mut "ابتجدرسمنه".chars())),
        ("devanagari", most(&mut ('क'..='ह'))),
        ("thai", most(&mut ('ก'..='ฮ'))),
        ("japanese kana", most(&mut ('ぁ'..='ん'))),
        ("chinese", most(&mut "的一是在不了有和人这".chars())),
        ("korean", most(&mut "가나다라마바사아자차".chars())),
    ];
    let covers = scripts.iter().filter(|s| s.1).map(|s| s.0).collect();
    let lacks = scripts
        .iter()
        .filter(|s| !s.1 && matches!(s.0, "latin" | "cyrillic" | "greek"))
        .map(|s| s.0)
        .collect();
    (covers, lacks)
}

/// Whether the file is a font with outlines, by its type or its name. Web fonts count, so
/// that the stage can say why it can't draw them.
pub fn is_font(path: &Path, mime: &str) -> bool {
    matches!(
        mime,
        "font/ttf"
            | "font/otf"
            | "font/sfnt"
            | "font/collection"
            | "font/woff"
            | "font/woff2"
            | "application/font-woff"
            | "application/x-font-ttf"
            | "application/x-font-otf"
            | "application/vnd.ms-opentype"
    ) || path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["ttf", "otf", "ttc", "otc", "woff", "woff2"]
            .iter()
            .any(|f| e.eq_ignore_ascii_case(f))
    })
}

/// The sample rows as (size, words): the board's, or `own`, or the face's own letters when it
/// has no latin ones.
pub fn sample_lines(face: &Face, own: Option<&str>) -> [(u16, String); 5] {
    if let Some(own) = own.filter(|o| !o.is_empty()) {
        return SIZES.map(|s| (s, own.to_owned()));
    }
    if !('a'..='z').all(|c| has(&face.chars, c)) {
        let mut letters: Vec<char> = face.chars.iter().copied().filter(|c| c.is_alphabetic()).collect();
        if letters.is_empty() {
            letters = face.chars.to_vec();
        }
        let line: String = letters.iter().take(24).collect();
        return SIZES.map(|s| (s, line.clone()));
    }
    // Digits and marks only as far as the face has them: a tofu box would say nothing.
    let mapped = |s: &str| -> String { s.chars().filter(|&c| c == ' ' || has(&face.chars, c)).collect() };
    let text = |size| match size {
        96 => "Hecate at the crossroads".to_owned(),
        24 => format!("{PHRASE} {}", mapped("0123456789")),
        16 => format!("{PHRASE} {}", mapped("0123456789 & (.,;:!?)")),
        _ => PHRASE.to_owned(),
    };
    SIZES.map(|s| (s, text(s).trim_end().to_owned()))
}

/// The letters of the grid: the board's, as far as the face has them, else its first ones.
pub fn grid_chars(face: &Face) -> Vec<char> {
    let board: Vec<char> = BOARD.chars().filter(|&c| has(&face.chars, c)).collect();
    if board.is_empty() {
        face.chars.iter().copied().take(BOARD.len()).collect()
    } else {
        board
    }
}

/// A picture of some letters: straight RGBA, clear where there is no ink.
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Draws with one file's first face and nothing else: a font system whose database holds only
/// that file, so no installed font can stand in for a letter it lacks.
pub struct Pen {
    fonts: FontSystem,
    cache: SwashCache,
    family: String,
    weight: fontdb::Weight,
    style: fontdb::Style,
    stretch: fontdb::Stretch,
}

impl Pen {
    pub fn new(data: Arc<Vec<u8>>) -> Option<Pen> {
        let mut db = fontdb::Database::new();
        db.load_font_source(fontdb::Source::Binary(data));
        let face = db.faces().next()?;
        let family = face.families.first()?.0.clone();
        let (weight, style, stretch) = (face.weight, face.style, face.stretch);
        Some(Pen {
            fonts: FontSystem::new_with_locale_and_db("en-US".into(), db),
            cache: SwashCache::new(),
            family,
            weight,
            style,
            stretch,
        })
    }

    /// One line at `px` pixels in the colour `rgb`; `None` for no text. A line wider than
    /// [`MAX_PICTURE`] is cut there.
    pub fn draw(&mut self, text: &str, px: f32, rgb: u32) -> Option<Bitmap> {
        self.draw_in(text, px, rgb, MAX_PICTURE)
    }

    /// [`Pen::draw`], cut at `widest` pixels.
    pub(super) fn draw_in(&mut self, text: &str, px: f32, rgb: u32, widest: u32) -> Option<Bitmap> {
        if text.is_empty() {
            return None;
        }
        let line = (px * 1.25).ceil();
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(px, line));
        buffer.set_wrap(&mut self.fonts, Wrap::None);
        buffer.set_size(&mut self.fonts, None, None);
        let attrs = Attrs::new()
            .family(Family::Name(&self.family))
            .weight(self.weight)
            .style(self.style)
            .stretch(self.stretch);
        buffer.set_text(&mut self.fonts, text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.fonts, false);
        // Room for ink that hangs out past its advance (italics, black letter).
        let pad = (px / 8.0).ceil();
        let wide = buffer.layout_runs().map(|r| r.line_w).fold(0.0, f32::max);
        let width = ((wide + 2.0 * pad).ceil() as u32).clamp(1, widest.clamp(1, MAX_PICTURE));
        let height = line as u32;
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        let [_, r, g, b] = rgb.to_be_bytes();
        let ink = cosmic_text::Color::rgb(r, g, b);
        buffer.draw(&mut self.fonts, &mut self.cache, ink, |x, y, w, h, colour| {
            if colour.a() == 0 {
                return;
            }
            for dy in 0..h as i32 {
                for dx in 0..w as i32 {
                    let (px, py) = (x + dx + pad as i32, y + dy);
                    if px < 0 || py < 0 || px >= width as i32 || py >= height as i32 {
                        continue;
                    }
                    let at = (py as u32 * width + px as u32) as usize * 4;
                    if colour.a() >= rgba[at + 3] {
                        rgba[at..at + 4].copy_from_slice(&[colour.r(), colour.g(), colour.b(), colour.a()]);
                    }
                }
            }
        });
        Some(Bitmap { width, height, rgba })
    }
}

/// Whether the file, or another copy of its family, is among the installed fonts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installed {
    ThisFile,
    AnotherCopy,
    No,
}

pub fn installed(path: &Path, family: &str, db: &fontdb::Database) -> Installed {
    let this = std::fs::canonicalize(path).ok();
    let mut copy = false;
    for face in db.faces() {
        if !face.families.iter().any(|(name, _)| name == family) {
            continue;
        }
        copy = true;
        if let fontdb::Source::File(p) | fontdb::Source::SharedFile(p, _) = &face.source
            && this.is_some()
            && std::fs::canonicalize(p).ok() == this
        {
            return Installed::ThisFile;
        }
    }
    if copy {
        Installed::AnotherCopy
    } else {
        Installed::No
    }
}

/// What the desktop sets in this family, if anything.
pub fn used_by(family: &str) -> Option<&'static str> {
    if family == DISPLAY_FAMILY {
        Some("haiiro's titles")
    } else if family == MONO_FAMILY {
        Some("haiiro's text")
    } else if FALLBACK.contains(&family) {
        Some("haiiro's missing letters")
    } else {
        None
    }
}

#[cfg(test)]
mod tests;
