//! Game art for the tiles: decoded and scaled off the UI thread to the tile size, cached twice
//! in `~/.cache/hecate/pad-art/` (the original and a haiiro copy, ordered 4x4 Bayer to the
//! Rosé Pine palette), keyed by source, id, kind, size and the art file's mtime.
//!
//! What a tile gets:
//! - [`ArtKind::Cover`]: the cover file, else the header centred on a generated background,
//!   else the desktop entry's icon centred on one, else a generated tile (no text: the
//!   background, and a 2x2 checker or block in two palette colours picked by the id's hash).
//! - [`ArtKind::Hero`]: the hero file, else `None`.
//!
//! Every [`Art`] is exactly `w` x `h`. A cover or hero is scaled to cover the tile (aspect kept,
//! centre cropped, Catmull-Rom). The dithered copy is that image reduced to a grid of
//! `cell` x `cell` whole-pixel art pixels (`cell = max(1, w / 96)`: 96 across, as the mockup's
//! covers are, at 4x for a 384 px tile), dithered there, and scaled back up with nearest
//! neighbour, so every art pixel is a whole number of screen pixels.
//!
//! A file that won't decode counts as missing: the next fallback is tried, never a panic.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ::image::imageops::{self, FilterType};
use ::image::{ImageEncoder, RgbaImage};
use haiiro_iced::tokens::palette;
use iced::widget::image::Handle;

use super::{Game, GameId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArtKind {
    /// The portrait tile.
    Cover,
    /// The wide band above the row.
    Hero,
}

/// One piece of art at one size: both copies, same pixel size.
#[derive(Debug, Clone)]
pub struct Art {
    pub original: Handle,
    pub dithered: Handle,
    pub width: u32,
    pub height: u32,
}

/// The art of `kind` for `game` at `w` x `h` (falls back: cover -> header -> generated tile;
/// hero -> None when the game has none). Runs on the services runtime.
pub async fn load(game: Game, kind: ArtKind, w: u32, h: u32) -> Option<Art> {
    crate::services::hub::runtime()
        .spawn_blocking(move || {
            load_blocking(
                &cache_dir(),
                &game,
                kind,
                w,
                h,
                &crate::panels::launcher::apps::data_dirs(),
            )
        })
        .await
        .ok()
        .flatten()
}

/// `$XDG_CACHE_HOME/hecate/pad-art` (else `~/.cache/...`).
pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("hecate/pad-art")
}

/// Art pixels per axis of the dithered copy's grid: `w / ART_COLUMNS` whole pixels per cell.
pub const ART_COLUMNS: u32 = 96;

/// How big one art pixel is on a tile `w` wide.
pub fn cell_for(w: u32) -> u32 {
    (w / ART_COLUMNS).max(1)
}

/// Bump to throw every cached copy away when the drawing changes.
const CACHE_VERSION: u32 = 1;

// ---- picking the file ----

/// How a file is put on the tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fit {
    /// Scaled to cover the tile, the centre kept.
    Cover,
    /// Scaled to the tile's width and centred on a generated background (a header).
    Header,
    /// Centred on a generated background at most half the tile (an icon).
    Icon,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    /// `None`: the generated tile.
    file: Option<PathBuf>,
    fit: Fit,
}

fn candidates(game: &Game, kind: ArtKind, data_dirs: &[PathBuf]) -> Vec<Candidate> {
    let file = |p: &Option<PathBuf>, fit| {
        p.clone()
            .filter(|p| std::fs::metadata(p).is_ok())
            .map(|p| Candidate { file: Some(p), fit })
    };
    let mut out = Vec::new();
    match kind {
        ArtKind::Cover => {
            out.extend(file(&game.art.cover, Fit::Cover));
            out.extend(file(&game.art.header, Fit::Header));
            let icon = game.art.icon.as_deref().and_then(|i| icon_file(i, data_dirs));
            out.extend(file(&icon, Fit::Icon));
            out.push(Candidate {
                file: None,
                fit: Fit::Cover,
            });
        }
        ArtKind::Hero => out.extend(file(&game.art.hero, Fit::Cover)),
    }
    out
}

/// A desktop entry's icon as a file: the path itself, else the icon theme's biggest raster
/// (`hicolor`) or `pixmaps`.
fn icon_file(icon: &str, data_dirs: &[PathBuf]) -> Option<PathBuf> {
    let p = Path::new(icon);
    if p.is_absolute() {
        return p.is_file().then(|| p.to_path_buf());
    }
    const SIZES: [&str; 6] = ["512x512", "256x256", "128x128", "96x96", "64x64", "48x48"];
    for dir in data_dirs {
        for size in SIZES {
            let f = dir.join(format!("icons/hicolor/{size}/apps/{icon}.png"));
            if f.is_file() {
                return Some(f);
            }
        }
        for ext in ["png", "jpg"] {
            let f = dir.join(format!("pixmaps/{icon}.{ext}"));
            if f.is_file() {
                return Some(f);
            }
        }
    }
    None
}

// ---- loading ----

/// [`load`], on the calling thread, with the cache directory given.
pub fn load_blocking(
    cache: &Path,
    game: &Game,
    kind: ArtKind,
    w: u32,
    h: u32,
    data_dirs: &[PathBuf],
) -> Option<Art> {
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return None;
    }
    for cand in candidates(game, kind, data_dirs) {
        let key = cache_key(game, kind, w, h, &cand);
        if let Some(art) = read_cache(cache, &key, w, h) {
            return Some(art);
        }
        let Some(original) = render(game, &cand, w, h) else {
            continue;
        };
        let dithered = dither_haiiro(&original, cell_for(w));
        write_cache(cache, &key, &original, &dithered);
        return Some(art_of(original, dithered));
    }
    None
}

fn art_of(original: RgbaImage, dithered: RgbaImage) -> Art {
    let (width, height) = original.dimensions();
    Art {
        original: Handle::from_rgba(width, height, original.into_raw()),
        dithered: Handle::from_rgba(width, height, dithered.into_raw()),
        width,
        height,
    }
}

/// The `w` x `h` original for a candidate, `None` when its file won't decode.
fn render(game: &Game, cand: &Candidate, w: u32, h: u32) -> Option<RgbaImage> {
    let Some(file) = &cand.file else {
        return Some(generated_tile(&game.id, w, h));
    };
    let src = decode(file)?;
    Some(match cand.fit {
        Fit::Cover => {
            let mut out = solid(w, h, palette::BASE);
            imageops::overlay(&mut out, &cover_fit(&src, w, h), 0, 0);
            out
        }
        Fit::Header => centred(&src, game, w, h, w, h),
        Fit::Icon => centred(&src, game, w, h, (w / 2).max(1), (h / 2).max(1)),
    })
}

fn decode(file: &Path) -> Option<RgbaImage> {
    let img = ::image::ImageReader::open(file)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let img = img.to_rgba8();
    (img.width() > 0 && img.height() > 0).then_some(img)
}

/// `src` scaled to cover `w` x `h`, aspect kept, the centre cropped.
fn cover_fit(src: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let (x, y, cw, ch) = crate::services::images::middle(src.width(), src.height(), w, h);
    let part = imageops::crop_imm(src, x, y, cw, ch);
    imageops::resize(&*part, w, h, FilterType::CatmullRom)
}

/// `src` scaled to fit inside `bw` x `bh`, centred on the game's generated tile.
fn centred(src: &RgbaImage, game: &Game, w: u32, h: u32, bw: u32, bh: u32) -> RgbaImage {
    let (sw, sh) = src.dimensions();
    let scale = f64::min(bw as f64 / sw as f64, bh as f64 / sh as f64);
    let nw = ((sw as f64 * scale).round() as u32).clamp(1, w);
    let nh = ((sh as f64 * scale).round() as u32).clamp(1, h);
    let scaled = imageops::resize(src, nw, nh, FilterType::CatmullRom);
    let mut out = generated_tile(&game.id, w, h);
    imageops::overlay(&mut out, &scaled, ((w - nw) / 2) as i64, ((h - nh) / 2) as i64);
    out
}

// ---- the generated tile ----

fn rgba(hex: u32) -> ::image::Rgba<u8> {
    ::image::Rgba([(hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255])
}

fn solid(w: u32, h: u32, hex: u32) -> RgbaImage {
    RgbaImage::from_pixel(w, h, rgba(hex))
}

/// A game's stand-in tile, the same every time: the base background and, in its middle, a 2x2
/// checker of two palette accents or a block of one, chosen by the id's hash.
pub fn generated_tile(id: &GameId, w: u32, h: u32) -> RgbaImage {
    const ACCENTS: [u32; 6] = [
        palette::LOVE,
        palette::GOLD,
        palette::ROSE,
        palette::PINE,
        palette::FOAM,
        palette::IRIS,
    ];
    let digest = md5::compute(format!("{:?}:{}", id.source, id.id));
    let d = digest.0;
    let a = ACCENTS[d[0] as usize % ACCENTS.len()];
    let b = ACCENTS[(d[0] as usize + 1 + d[1] as usize % (ACCENTS.len() - 1)) % ACCENTS.len()];
    let checker = d[2] % 2 == 0;
    let mut img = solid(w, h, palette::BASE);
    let side = (w.min(h) / 4).max(1);
    let (x0, y0) = (w.saturating_sub(2 * side) / 2, h.saturating_sub(2 * side) / 2);
    for y in 0..(2 * side).min(h) {
        for x in 0..(2 * side).min(w) {
            let (cx, cy) = (x / side, y / side);
            let colour = if !checker || cx == cy { a } else { b };
            img.put_pixel(x0 + x, y0 + y, rgba(colour));
        }
    }
    img
}

// ---- the haiiro dither ----

const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

/// How far the Bayer threshold moves a channel (the mockup's covers.py).
const SPREAD: f32 = 72.0;

fn palette_rgb() -> [[f32; 3]; 15] {
    let mut out = [[0.0; 3]; 15];
    for (o, (_, hex)) in out.iter_mut().zip(palette::ALL.iter()) {
        *o = [
            (hex >> 16 & 0xff) as f32,
            (hex >> 8 & 0xff) as f32,
            (hex & 0xff) as f32,
        ];
    }
    out
}

/// `img` as haiiro art: shrunk to a grid of `cell` x `cell` pixel art pixels, ordered-dithered
/// there (4x4 Bayer, `t = (B + 0.5) / 16 - 0.5`, `c = rgb + t * 72`) to the nearest colour of
/// the whole palette, and scaled back up with nearest neighbour to the size of `img`. Transparent
/// pixels count as the base colour.
pub fn dither_haiiro(img: &RgbaImage, cell: u32) -> RgbaImage {
    let cell = cell.max(1);
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return img.clone();
    }
    let (gw, gh) = (w.div_ceil(cell), h.div_ceil(cell));
    let mut flat = solid(w, h, palette::BASE);
    imageops::overlay(&mut flat, img, 0, 0);
    let small = if (gw, gh) == (w, h) {
        flat
    } else {
        imageops::resize(&flat, gw, gh, FilterType::Triangle)
    };
    let pal = palette_rgb();
    let mut grid = RgbaImage::new(gw, gh);
    for (x, y, p) in small.enumerate_pixels() {
        let t = (BAYER[(y % 4) as usize][(x % 4) as usize] as f32 + 0.5) / 16.0 - 0.5;
        let c = [
            p[0] as f32 + t * SPREAD,
            p[1] as f32 + t * SPREAD,
            p[2] as f32 + t * SPREAD,
        ];
        let mut best = 0;
        let mut best_d = f32::MAX;
        for (i, q) in pal.iter().enumerate() {
            let d = (c[0] - q[0]).powi(2) + (c[1] - q[1]).powi(2) + (c[2] - q[2]).powi(2);
            if d < best_d {
                best = i;
                best_d = d;
            }
        }
        grid.put_pixel(x, y, rgba(palette::ALL[best].1));
    }
    RgbaImage::from_fn(w, h, |x, y| *grid.get_pixel(x / cell, y / cell))
}

// ---- the disk cache ----

/// The file name stem of one cached piece of art.
fn cache_key(game: &Game, kind: ArtKind, w: u32, h: u32, cand: &Candidate) -> String {
    let file = match &cand.file {
        Some(f) => {
            let nanos = std::fs::metadata(f)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            format!("{}@{nanos}", f.display())
        }
        None => "generated".to_owned(),
    };
    let text = format!(
        "v{CACHE_VERSION}|{:?}|{}|{kind:?}|{w}x{h}|{:?}|{file}",
        game.id.source, game.id.id, cand.fit
    );
    format!("{:x}", md5::compute(text))
}

fn paths(cache: &Path, key: &str) -> (PathBuf, PathBuf) {
    (
        cache.join(format!("{key}.png")),
        cache.join(format!("{key}.dither.png")),
    )
}

fn read_cache(cache: &Path, key: &str, w: u32, h: u32) -> Option<Art> {
    let (a, b) = paths(cache, key);
    let original = decode(&a)?;
    let dithered = decode(&b)?;
    (original.dimensions() == (w, h) && dithered.dimensions() == (w, h)).then(|| art_of(original, dithered))
}

fn write_cache(cache: &Path, key: &str, original: &RgbaImage, dithered: &RgbaImage) {
    if let Err(e) = std::fs::create_dir_all(cache) {
        tracing::debug!("games: art cache {}: {e}", cache.display());
        return;
    }
    let (a, b) = paths(cache, key);
    // the dithered copy first: a reader needs both, and the original is the last to appear
    for (img, path) in [(dithered, b), (original, a)] {
        if let Err(e) = write_png(img, &path) {
            tracing::debug!("games: art cache {}: {e}", path.display());
        }
    }
}

fn write_png(img: &RgbaImage, path: &Path) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let file = std::fs::File::create(&tmp)?;
    let enc = ::image::codecs::png::PngEncoder::new_with_quality(
        std::io::BufWriter::new(file),
        ::image::codecs::png::CompressionType::Fast,
        ::image::codecs::png::FilterType::Adaptive,
    );
    enc.write_image(
        img.as_raw(),
        img.width(),
        img.height(),
        ::image::ExtendedColorType::Rgba8,
    )
    .map_err(std::io::Error::other)?;
    std::fs::rename(&tmp, path)
}

// ---- the in-memory cache ----

/// What an [`ArtCache`] is keyed by.
pub type ArtKey = (GameId, ArtKind, u32, u32);

/// The art in memory: least recently used goes first when it is over capacity. The panel keeps
/// the visible tiles plus a row each way by calling [`retain_only`](ArtCache::retain_only) with
/// those keys after each scroll.
#[derive(Debug)]
pub struct ArtCache {
    capacity: usize,
    tick: u64,
    items: HashMap<ArtKey, (Art, u64)>,
}

impl ArtCache {
    pub fn new(capacity: usize) -> ArtCache {
        ArtCache {
            capacity: capacity.max(1),
            tick: 0,
            items: HashMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn contains(&self, id: &GameId, kind: ArtKind, w: u32, h: u32) -> bool {
        self.items.contains_key(&(id.clone(), kind, w, h))
    }

    /// The art, counting as a use.
    pub fn get(&mut self, id: &GameId, kind: ArtKind, w: u32, h: u32) -> Option<Art> {
        self.tick += 1;
        let tick = self.tick;
        let (art, used) = self.items.get_mut(&(id.clone(), kind, w, h))?;
        *used = tick;
        Some(art.clone())
    }

    /// The art without counting as a use (for `view`, which only has `&self`).
    pub fn peek(&self, id: &GameId, kind: ArtKind, w: u32, h: u32) -> Option<&Art> {
        self.items.get(&(id.clone(), kind, w, h)).map(|(a, _)| a)
    }

    /// Add art, dropping the least recently used when over capacity.
    pub fn insert(&mut self, id: GameId, kind: ArtKind, w: u32, h: u32, art: Art) {
        self.tick += 1;
        self.items.insert((id, kind, w, h), (art, self.tick));
        while self.items.len() > self.capacity {
            let Some(oldest) = self
                .items
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.items.remove(&oldest);
        }
    }

    /// Drop everything not in `keep`.
    pub fn retain_only(&mut self, keep: impl IntoIterator<Item = ArtKey>) {
        let keep: std::collections::HashSet<ArtKey> = keep.into_iter().collect();
        self.items.retain(|k, _| keep.contains(k));
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::games::Source;

    #[test]
    fn a_very_thin_cover_is_cut_before_it_is_scaled() {
        for (w, h) in [(60_000, 1), (1, 60_000)] {
            assert_eq!(
                cover_fit(&RgbaImage::new(w, h), 384, 576).dimensions(),
                (384, 576)
            );
        }
    }

    fn img(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            ::image::Rgba([
                (x * 255 / w.max(1)) as u8,
                (y * 255 / h.max(1)) as u8,
                ((x + y) % 256) as u8,
                255,
            ])
        })
    }

    #[test]
    fn dither_uses_only_palette_colours() {
        let out = dither_haiiro(&img(96, 64), 2);
        assert_eq!(out.dimensions(), (96, 64));
        let pal: Vec<[u8; 4]> = palette::ALL.iter().map(|(_, h)| rgba(*h).0).collect();
        for p in out.pixels() {
            assert!(pal.contains(&p.0), "{p:?} is not a palette colour");
        }
        // it is not one flat colour
        let first = out.get_pixel(0, 0);
        assert!(out.pixels().any(|p| p != first));
    }

    #[test]
    fn dither_is_deterministic_and_blocky() {
        let src = img(64, 48);
        let a = dither_haiiro(&src, 4);
        assert_eq!(a, dither_haiiro(&src, 4));
        for (x, y, p) in a.enumerate_pixels() {
            assert_eq!(
                p,
                a.get_pixel(x / 4 * 4, y / 4 * 4),
                "art pixel at {x},{y} is not uniform"
            );
        }
    }

    #[test]
    fn dither_flat_base_stays_near_base_and_transparent_reads_as_base() {
        // the threshold moves a channel by at most +-36: a flat base stays in the dark end
        let flat = RgbaImage::from_pixel(8, 8, rgba(palette::BASE));
        let out = dither_haiiro(&flat, 1);
        let dark = [
            palette::BASE,
            palette::SURFACE,
            palette::OVERLAY,
            palette::HIGHLIGHT_LOW,
            palette::HIGHLIGHT_MED,
        ];
        assert!(out.pixels().all(|p| dark.iter().any(|d| *p == rgba(*d))));
        let bases = out.pixels().filter(|p| **p == rgba(palette::BASE)).count();
        assert!(bases >= 32, "{bases} of 64 are base");
        let clear = RgbaImage::from_pixel(8, 8, ::image::Rgba([255, 255, 255, 0]));
        assert_eq!(dither_haiiro(&clear, 1), out);
    }

    #[test]
    fn dither_handles_odd_sizes() {
        let out = dither_haiiro(&img(10, 7), 4);
        assert_eq!(out.dimensions(), (10, 7));
        let out = dither_haiiro(&img(3, 3), 0);
        assert_eq!(out.dimensions(), (3, 3));
    }

    #[test]
    fn cells_are_whole_pixels_per_art_pixel() {
        assert_eq!(cell_for(384), 4);
        assert_eq!(cell_for(600), 6);
        assert_eq!(cell_for(50), 1);
        assert_eq!(cell_for(0), 1);
    }

    #[test]
    fn generated_tiles_are_deterministic_and_differ() {
        let id = |s: &str| GameId {
            source: Source::Desktop,
            id: s.into(),
        };
        let a = generated_tile(&id("a.desktop"), 96, 144);
        assert_eq!(a, generated_tile(&id("a.desktop"), 96, 144));
        assert_eq!(a.dimensions(), (96, 144));
        let others: Vec<RgbaImage> = ["b.desktop", "c.desktop", "d.desktop", "e.desktop"]
            .iter()
            .map(|s| generated_tile(&id(s), 96, 144))
            .collect();
        assert!(others.iter().any(|o| *o != a));
        // the corners are the background, the middle is not
        assert_eq!(*a.get_pixel(0, 0), rgba(palette::BASE));
        assert_ne!(*a.get_pixel(48, 72), rgba(palette::BASE));
    }

    fn art(n: u32) -> Art {
        let i = RgbaImage::from_pixel(1, 1, ::image::Rgba([n as u8, 0, 0, 255]));
        art_of(i.clone(), i)
    }

    fn gid(s: &str) -> GameId {
        GameId {
            source: Source::Steam,
            id: s.into(),
        }
    }

    #[test]
    fn lru_evicts_the_least_recently_used() {
        let mut c = ArtCache::new(2);
        c.insert(gid("1"), ArtKind::Cover, 1, 1, art(1));
        c.insert(gid("2"), ArtKind::Cover, 1, 1, art(2));
        assert!(c.get(&gid("1"), ArtKind::Cover, 1, 1).is_some()); // 1 is now newer than 2
        c.insert(gid("3"), ArtKind::Cover, 1, 1, art(3));
        assert_eq!(c.len(), 2);
        assert!(c.contains(&gid("1"), ArtKind::Cover, 1, 1));
        assert!(!c.contains(&gid("2"), ArtKind::Cover, 1, 1));
        assert!(c.get(&gid("1"), ArtKind::Hero, 1, 1).is_none());
    }

    #[test]
    fn retain_only_keeps_the_given_keys() {
        let mut c = ArtCache::new(10);
        for n in ["1", "2", "3"] {
            c.insert(gid(n), ArtKind::Cover, 4, 6, art(1));
        }
        c.retain_only([(gid("2"), ArtKind::Cover, 4, 6), (gid("9"), ArtKind::Cover, 4, 6)]);
        assert_eq!(c.len(), 1);
        assert!(c.peek(&gid("2"), ArtKind::Cover, 4, 6).is_some());
    }
}
