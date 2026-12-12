//! The native still decoder: what Scry and Satchel draw themselves, without mpv.
//!
//! [`probe`] reads only headers: the format (by content, then by name), the size, whether the
//! file is animated or HDR, and so which [`Route`] shows it. [`decode`] turns a still into
//! straight (not premultiplied) RGBA8 with its EXIF orientation applied, optionally scaled down
//! to fit a box, off the UI thread (it blocks).
//!
//! Formats: the `image` crate's PNG, JPEG, GIF, WebP, BMP, TIFF, ICO, TGA, PNM, QOI; JPEG XL
//! (`jxl`, jxl-oxide), SVG (`svg`, resvg) and HEIC/HEIF/AVIF (`heif`, libheif). Animated images
//! (GIF, APNG, WebP, AVIF sequences, JXL animations), HDR stills (PQ or HLG HEIF/AVIF/JXL/PNG,
//! Radiance HDR, OpenEXR) and anything the decoder fails on go to mpv ([`Route::Mpv`]): the
//! viewer falls back to it when [`decode`] errors, too.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageDecoder, ImageReader, Limits};

/// What a file holds, as far as headers tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    Png,
    Jpeg,
    Gif,
    WebP,
    Bmp,
    Tiff,
    Ico,
    Tga,
    Pnm,
    Qoi,
    /// Radiance RGBE
    Hdr,
    Exr,
    Jxl,
    Svg,
    /// HEIC and other HEIF
    Heif,
    Avif,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Png => "PNG",
            Format::Jpeg => "JPEG",
            Format::Gif => "GIF",
            Format::WebP => "WebP",
            Format::Bmp => "BMP",
            Format::Tiff => "TIFF",
            Format::Ico => "ICO",
            Format::Tga => "TGA",
            Format::Pnm => "PNM",
            Format::Qoi => "QOI",
            Format::Hdr => "Radiance HDR",
            Format::Exr => "OpenEXR",
            Format::Jxl => "JPEG XL",
            Format::Svg => "SVG",
            Format::Heif => "HEIF",
            Format::Avif => "AVIF",
        }
    }

    /// Whether this build can decode the format natively.
    pub fn native(self) -> bool {
        match self {
            Format::Jxl => cfg!(feature = "jxl"),
            Format::Svg => cfg!(feature = "svg"),
            Format::Heif | Format::Avif => cfg!(feature = "heif"),
            // Decoded for thumbnails; [`Probe::route`] sends them to mpv for tone mapping.
            Format::Hdr | Format::Exr => cfg!(feature = "hdr-formats"),
            _ => true,
        }
    }

    fn image_format(self) -> Option<image::ImageFormat> {
        use image::ImageFormat as F;
        Some(match self {
            Format::Png => F::Png,
            Format::Jpeg => F::Jpeg,
            Format::Gif => F::Gif,
            Format::WebP => F::WebP,
            Format::Bmp => F::Bmp,
            Format::Tiff => F::Tiff,
            Format::Ico => F::Ico,
            Format::Tga => F::Tga,
            Format::Pnm => F::Pnm,
            Format::Qoi => F::Qoi,
            #[cfg(feature = "hdr-formats")]
            Format::Hdr => F::Hdr,
            #[cfg(feature = "hdr-formats")]
            Format::Exr => F::OpenExr,
            _ => return None,
        })
    }
}

/// The extensions [`Format::from_name`] knows, lowercase.
pub const EXTENSIONS: &[&str] = &[
    "png", "apng", "jpg", "jpeg", "jpe", "jfif", "gif", "webp", "bmp", "tif", "tiff", "ico", "tga", "pbm",
    "pgm", "ppm", "pnm", "pam", "qoi", "hdr", "exr", "jxl", "svg", "svgz", "heic", "heif", "hif", "avif",
];

impl Format {
    /// By extension only.
    pub fn from_name(path: &Path) -> Option<Format> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "png" | "apng" => Format::Png,
            "jpg" | "jpeg" | "jpe" | "jfif" => Format::Jpeg,
            "gif" => Format::Gif,
            "webp" => Format::WebP,
            "bmp" => Format::Bmp,
            "tif" | "tiff" => Format::Tiff,
            "ico" => Format::Ico,
            "tga" => Format::Tga,
            "pbm" | "pgm" | "ppm" | "pnm" | "pam" => Format::Pnm,
            "qoi" => Format::Qoi,
            "hdr" => Format::Hdr,
            "exr" => Format::Exr,
            "jxl" => Format::Jxl,
            "svg" | "svgz" => Format::Svg,
            "heic" | "heif" | "hif" => Format::Heif,
            "avif" => Format::Avif,
            _ => return None,
        })
    }

    /// By the first bytes of the file.
    pub fn from_content(head: &[u8]) -> Option<Format> {
        let starts = |m: &[u8]| head.starts_with(m);
        if starts(b"\x89PNG\r\n\x1a\n") {
            return Some(Format::Png);
        }
        if starts(b"\xff\xd8\xff") {
            return Some(Format::Jpeg);
        }
        if starts(b"GIF87a") || starts(b"GIF89a") {
            return Some(Format::Gif);
        }
        if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
            return Some(Format::WebP);
        }
        if starts(b"\xff\x0a") || starts(b"\0\0\0\x0cJXL \r\n\x87\n") {
            return Some(Format::Jxl);
        }
        if head.len() >= 12 && &head[4..8] == b"ftyp" {
            let brands = ftyp_brands(head);
            if brands.iter().any(|b| b == b"avif" || b == b"avis") {
                return Some(Format::Avif);
            }
            if brands.iter().any(|b| {
                matches!(
                    b,
                    b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"mif1" | b"msf1"
                )
            }) {
                return Some(Format::Heif);
            }
            return None;
        }
        if starts(b"qoif") {
            return Some(Format::Qoi);
        }
        if starts(b"BM") && head.len() > 14 {
            return Some(Format::Bmp);
        }
        if starts(b"II*\0") || starts(b"MM\0*") {
            return Some(Format::Tiff);
        }
        if starts(b"\0\0\x01\0") {
            return Some(Format::Ico);
        }
        if starts(b"#?RADIANCE") || starts(b"#?RGBE") {
            return Some(Format::Hdr);
        }
        if starts(b"\x76\x2f\x31\x01") {
            return Some(Format::Exr);
        }
        if head.len() > 2
            && head[0] == b'P'
            && (b'1'..=b'7').contains(&head[1])
            && head[2].is_ascii_whitespace()
        {
            return Some(Format::Pnm);
        }
        if starts(b"\x1f\x8b") {
            // svgz, by name only
            return None;
        }
        let text = String::from_utf8_lossy(&head[..head.len().min(512)]);
        let t = text.trim_start_matches('\u{feff}').trim_start();
        if (t.starts_with("<?xml") || t.starts_with("<svg") || t.starts_with("<!--")) && text.contains("<svg")
        {
            return Some(Format::Svg);
        }
        None
    }
}

/// The ISO-BMFF `ftyp` major and compatible brands.
fn ftyp_brands(head: &[u8]) -> Vec<[u8; 4]> {
    let size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
    let end = size.min(head.len());
    let mut out = Vec::new();
    if end >= 12 {
        out.push(head[8..12].try_into().unwrap());
    }
    let mut i = 16;
    while i + 4 <= end {
        out.push(head[i..i + 4].try_into().unwrap());
        i += 4;
    }
    out
}

/// Which renderer shows a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Decoded here and drawn by iced.
    Native,
    /// Played by mpv (`hecate-mpv`): animated, HDR, or not decodable here.
    Mpv,
}

/// Headers only.
#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    pub format: Option<Format>,
    /// Pixel size as stored (before orientation), when the header gives it.
    pub size: Option<(u32, u32)>,
    pub animated: bool,
    pub hdr: bool,
}

impl Probe {
    pub fn route(&self) -> Route {
        match self.format {
            Some(f) if f.native() && !self.animated && !self.hdr => Route::Native,
            _ => Route::Mpv,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Image(#[from] image::ImageError),
    #[error("not a still this build decodes")]
    Unsupported,
    #[error("{0}")]
    Other(String),
}

/// Read the headers of `path`.
pub fn probe(path: &Path) -> Result<Probe, Error> {
    let mut f = File::open(path)?;
    let mut head = vec![0u8; 4096];
    let n = read_up_to(&mut f, &mut head)?;
    head.truncate(n);
    let format = Format::from_content(&head).or_else(|| Format::from_name(path));
    let mut p = Probe {
        format,
        size: None,
        animated: false,
        hdr: false,
    };
    let Some(format) = format else { return Ok(p) };
    match format {
        Format::Gif => {
            f.seek(SeekFrom::Start(0))?;
            p.animated = gif_frames(BufReader::new(&mut f), 2)? > 1;
        }
        Format::Png => {
            f.seek(SeekFrom::Start(0))?;
            let (animated, hdr) = png_flags(BufReader::new(&mut f))?;
            p.animated = animated;
            p.hdr = hdr;
        }
        Format::WebP => {
            // VP8X: flags at byte 20, animation is bit 1.
            p.animated = head.len() > 20 && &head[12..16] == b"VP8X" && head[20] & 0x02 != 0;
        }
        Format::Avif => {
            p.animated = ftyp_brands(&head).iter().any(|b| b == b"avis");
        }
        Format::Hdr | Format::Exr => p.hdr = true,
        _ => {}
    }
    #[cfg(feature = "heif")]
    if matches!(format, Format::Heif | Format::Avif) {
        heif::probe(path, &mut p);
    }
    #[cfg(feature = "jxl")]
    if format == Format::Jxl
        && let Ok(img) = jxl_oxide::JxlImage::builder().open(path)
    {
        let h = img.image_header();
        p.animated = h.metadata.animation.is_some();
        p.hdr = img.hdr_type().is_some();
        p.size = Some((h.size.width, h.size.height));
    }
    if p.size.is_none()
        && let Some(f) = format.image_format()
        && let Ok(d) = ImageReader::with_format(BufReader::new(File::open(path)?), f).into_dimensions()
    {
        p.size = Some(d);
    }
    Ok(p)
}

fn read_up_to(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// How many image descriptors a GIF has, counting up to `stop`.
fn gif_frames(mut r: impl Read, stop: usize) -> std::io::Result<usize> {
    let mut b = [0u8; 13];
    r.read_exact(&mut b)?;
    if b[10] & 0x80 != 0 {
        skip(&mut r, 3 * (1usize << ((b[10] & 7) + 1)))?;
    }
    let mut frames = 0;
    loop {
        let mut t = [0u8; 1];
        if r.read(&mut t)? == 0 {
            return Ok(frames);
        }
        match t[0] {
            0x2c => {
                frames += 1;
                if frames >= stop {
                    return Ok(frames);
                }
                let mut d = [0u8; 9];
                r.read_exact(&mut d)?;
                if d[8] & 0x80 != 0 {
                    skip(&mut r, 3 * (1usize << ((d[8] & 7) + 1)))?;
                }
                skip(&mut r, 1)?; // LZW minimum code size
                sub_blocks(&mut r)?;
            }
            0x21 => {
                skip(&mut r, 1)?;
                sub_blocks(&mut r)?;
            }
            _ => return Ok(frames),
        }
    }
}

fn skip(r: &mut impl Read, n: usize) -> std::io::Result<()> {
    std::io::copy(&mut r.take(n as u64), &mut std::io::sink()).map(|_| ())
}

fn sub_blocks(r: &mut impl Read) -> std::io::Result<()> {
    loop {
        let mut len = [0u8; 1];
        r.read_exact(&mut len)?;
        if len[0] == 0 {
            return Ok(());
        }
        skip(r, len[0] as usize)?;
    }
}

/// (APNG, HDR): an `acTL` chunk before `IDAT`, and a `cICP` chunk with PQ (16) or HLG (18).
fn png_flags(mut r: impl Read) -> std::io::Result<(bool, bool)> {
    let mut sig = [0u8; 8];
    r.read_exact(&mut sig)?;
    let (mut animated, mut hdr) = (false, false);
    loop {
        let mut h = [0u8; 8];
        if r.read_exact(&mut h).is_err() {
            break;
        }
        let len = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as usize;
        let kind = &h[4..8];
        match kind {
            b"IDAT" | b"IEND" => break,
            b"acTL" => {
                let mut d = [0u8; 8];
                r.read_exact(&mut d)?;
                animated = u32::from_be_bytes([d[0], d[1], d[2], d[3]]) > 1;
                skip(&mut r, len - 8 + 4)?;
            }
            b"cICP" if len >= 2 => {
                let mut d = [0u8; 2];
                r.read_exact(&mut d)?;
                hdr = matches!(d[1], 16 | 18);
                skip(&mut r, len - 2 + 4)?;
            }
            _ => skip(&mut r, len + 4)?,
        }
    }
    Ok((animated, hdr))
}

/// Decoding choices.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Scale down to fit this box (pixels), keeping the aspect; never up, except SVG, which is
    /// rendered at the box's size. `None` keeps the full size.
    pub fit: Option<(u32, u32)>,
    /// Refuse images whose decoded buffer would be larger than this.
    pub max_bytes: u64,
}

impl Default for Options {
    fn default() -> Self {
        // 512 MiB: a 134-megapixel RGBA image.
        Options {
            fit: None,
            max_bytes: 512 << 20,
        }
    }
}

/// A decoded still, RGBA8, straight alpha, orientation applied.
#[derive(Clone)]
pub struct Still {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub format: Format,
    /// The full size, orientation applied (so it matches what is shown), before any `fit`.
    pub source_size: (u32, u32),
    pub path: PathBuf,
}

impl std::fmt::Debug for Still {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Still")
            .field("size", &(self.width, self.height))
            .field("source_size", &self.source_size)
            .field("format", &self.format)
            .field("path", &self.path)
            .finish()
    }
}

impl Still {
    fn from_image(
        img: DynamicImage,
        format: Format,
        source_size: (u32, u32),
        opts: &Options,
        path: &Path,
    ) -> Still {
        let img = fit(img, opts.fit);
        let rgba = img.into_rgba8();
        Still {
            width: rgba.width(),
            height: rgba.height(),
            rgba: rgba.into_raw(),
            format,
            source_size,
            path: path.to_path_buf(),
        }
    }

    /// Bytes held (for cache budgets).
    pub fn bytes(&self) -> usize {
        self.rgba.len()
    }

    /// Mirror left to right.
    pub fn flip_horizontal(&mut self) {
        let w = self.width as usize * 4;
        for row in self.rgba.chunks_exact_mut(w) {
            let px: &mut [[u8; 4]] = as_pixels(row);
            px.reverse();
        }
    }

    /// Mirror top to bottom.
    pub fn flip_vertical(&mut self) {
        let w = self.width as usize * 4;
        let h = self.height as usize;
        for y in 0..h / 2 {
            let (top, bottom) = self.rgba.split_at_mut((h - 1 - y) * w);
            top[y * w..y * w + w].swap_with_slice(&mut bottom[..w]);
        }
    }
}

fn as_pixels(row: &mut [u8]) -> &mut [[u8; 4]] {
    let (px, rest) = row.as_chunks_mut::<4>();
    debug_assert!(rest.is_empty());
    px
}

fn fit(img: DynamicImage, fit: Option<(u32, u32)>) -> DynamicImage {
    match fit {
        Some((w, h)) if img.width() > w || img.height() > h => img.thumbnail(w.max(1), h.max(1)),
        _ => img,
    }
}

/// Decode `path` (blocking).
pub fn decode(path: &Path, opts: &Options) -> Result<Still, Error> {
    let mut head = vec![0u8; 512];
    let n = read_up_to(&mut File::open(path)?, &mut head)?;
    head.truncate(n);
    let format = Format::from_content(&head)
        .or_else(|| Format::from_name(path))
        .ok_or(Error::Unsupported)?;
    match format {
        #[cfg(feature = "jxl")]
        Format::Jxl => {
            let dec = jxl_oxide::integration::JxlDecoder::new(BufReader::new(File::open(path)?))?;
            check_size(dec.dimensions(), opts)?;
            let img = DynamicImage::from_decoder(dec)?;
            let size = (img.width(), img.height());
            Ok(Still::from_image(img, format, size, opts, path))
        }
        #[cfg(feature = "svg")]
        Format::Svg => svg::decode(path, opts),
        #[cfg(feature = "heif")]
        Format::Heif | Format::Avif => heif::decode(path, format, opts),
        f => {
            let image_format = f.image_format().ok_or(Error::Unsupported)?;
            let mut reader = ImageReader::with_format(BufReader::new(File::open(path)?), image_format);
            let mut limits = Limits::default();
            limits.max_alloc = Some(opts.max_bytes);
            reader.limits(limits);
            let mut dec = reader.into_decoder()?;
            check_size(dec.dimensions(), opts)?;
            let orientation = dec
                .orientation()
                .unwrap_or(image::metadata::Orientation::NoTransforms);
            let mut img = DynamicImage::from_decoder(dec)?;
            img.apply_orientation(orientation);
            let size = (img.width(), img.height());
            Ok(Still::from_image(img, format, size, opts, path))
        }
    }
}

fn check_size((w, h): (u32, u32), opts: &Options) -> Result<(), Error> {
    if w as u64 * h as u64 * 4 > opts.max_bytes {
        return Err(Error::Other(format!("{w}×{h} is larger than the decode limit")));
    }
    Ok(())
}

#[cfg(feature = "svg")]
mod svg {
    use super::*;
    use std::sync::{Arc, OnceLock};

    fn fonts() -> Arc<resvg::usvg::fontdb::Database> {
        static DB: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
        DB.get_or_init(|| {
            let mut db = resvg::usvg::fontdb::Database::new();
            db.load_system_fonts();
            Arc::new(db)
        })
        .clone()
    }

    pub fn decode(path: &Path, opts: &Options) -> Result<Still, Error> {
        let data = std::fs::read(path)?;
        let options = resvg::usvg::Options {
            resources_dir: path.parent().map(Path::to_path_buf),
            fontdb: fonts(),
            ..Default::default()
        };
        let tree = resvg::usvg::Tree::from_data(&data, &options).map_err(|e| Error::Other(e.to_string()))?;
        let size = tree.size();
        let (sw, sh) = (size.width().max(1.0), size.height().max(1.0));
        // A vector has no pixel size: render at its own size, or to fill the box.
        let scale = match opts.fit {
            Some((w, h)) => (w as f32 / sw).min(h as f32 / sh),
            None => 1.0,
        };
        let (w, h) = (
            ((sw * scale).round() as u32).max(1),
            ((sh * scale).round() as u32).max(1),
        );
        check_size((w, h), opts)?;
        let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h).ok_or(Error::Unsupported)?;
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );
        // tiny-skia is premultiplied.
        let mut rgba = pixmap.take();
        for px in rgba.as_chunks_mut::<4>().0 {
            let a = px[3] as u32;
            if a != 0 && a != 255 {
                for c in &mut px[..3] {
                    *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        Ok(Still {
            width: w,
            height: h,
            rgba,
            format: Format::Svg,
            source_size: (sw.round() as u32, sh.round() as u32),
            path: path.to_path_buf(),
        })
    }
}

#[cfg(feature = "heif")]
mod heif {
    use super::*;
    use libheif_rs::{ColorSpace, HeifContext, LibHeif, RgbChroma, TransferCharacteristics};

    fn path_str(path: &Path) -> Result<&str, Error> {
        path.to_str()
            .ok_or_else(|| Error::Other("libheif needs a UTF-8 path".into()))
    }

    fn context(path: &Path) -> Result<HeifContext<'static>, Error> {
        // Non-UTF-8 paths are read into memory instead.
        match path_str(path) {
            Ok(p) => HeifContext::read_from_file(p).map_err(|e| Error::Other(e.to_string())),
            Err(_) => {
                let bytes: &'static [u8] = Box::leak(std::fs::read(path)?.into_boxed_slice());
                HeifContext::read_from_bytes(bytes).map_err(|e| Error::Other(e.to_string()))
            }
        }
    }

    pub fn probe(path: &Path, p: &mut Probe) {
        let Ok(ctx) = context(path) else { return };
        p.animated |= ctx.has_sequence();
        if let Ok(h) = ctx.primary_image_handle() {
            p.size = Some((h.width(), h.height()));
            if let Some(nclx) = h.color_profile_nclx() {
                p.hdr = matches!(
                    nclx.transfer_characteristics(),
                    TransferCharacteristics::ITU_R_BT_2100_0_PQ
                        | TransferCharacteristics::ITU_R_BT_2100_0_HLG
                );
            }
        }
    }

    pub fn decode(path: &Path, format: Format, opts: &Options) -> Result<Still, Error> {
        let ctx = context(path)?;
        let handle = ctx
            .primary_image_handle()
            .map_err(|e| Error::Other(e.to_string()))?;
        check_size((handle.width(), handle.height()), opts)?;
        // libheif applies the file's rotation, mirror and crop itself (EXIF orientation must
        // not be applied again).
        let image = LibHeif::new()
            .decode(&handle, ColorSpace::Rgb(RgbChroma::Rgba), None)
            .map_err(|e| Error::Other(e.to_string()))?;
        let planes = image.planes();
        let plane = planes.interleaved.ok_or(Error::Unsupported)?;
        let (w, h) = (plane.width, plane.height);
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        for row in plane.data.chunks(plane.stride).take(h as usize) {
            rgba.extend_from_slice(&row[..w as usize * 4]);
        }
        let img = image::RgbaImage::from_raw(w, h, rgba).ok_or(Error::Unsupported)?;
        Ok(Still::from_image(
            DynamicImage::ImageRgba8(img),
            format,
            (w, h),
            opts,
            path,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(path: &Path, w: u32, h: u32) {
        image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([x as u8, y as u8, 9, 255]))
            .save_with_format(path, image::ImageFormat::Png)
            .unwrap();
    }

    #[test]
    fn content_beats_extension() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("really-a-png.jpg");
        png(&p, 4, 3);
        let pr = probe(&p).unwrap();
        assert_eq!(pr.format, Some(Format::Png));
        assert_eq!(pr.size, Some((4, 3)));
        assert_eq!(pr.route(), Route::Native);
        let s = decode(&p, &Options::default()).unwrap();
        assert_eq!((s.width, s.height), (4, 3));
        assert_eq!(&s.rgba[4..8], &[1, 0, 9, 255]);
    }

    #[test]
    fn fit_scales_down_only() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.png");
        png(&p, 400, 100);
        let s = decode(
            &p,
            &Options {
                fit: Some((100, 100)),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!((s.width, s.height), (100, 25));
        assert_eq!(s.source_size, (400, 100));
        let s = decode(
            &p,
            &Options {
                fit: Some((1000, 1000)),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!((s.width, s.height), (400, 100));
        assert!(
            decode(
                &p,
                &Options {
                    fit: None,
                    max_bytes: 1000
                }
            )
            .is_err()
        );
    }

    #[test]
    fn animated_gif_and_webp_go_to_mpv() {
        use image::codecs::gif::GifEncoder;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.gif");
        {
            let mut enc = GifEncoder::new(File::create(&p).unwrap());
            for i in 0..3u8 {
                let f = image::Frame::new(image::RgbaImage::from_pixel(
                    8,
                    8,
                    image::Rgba([i * 80, 0, 0, 255]),
                ));
                enc.encode_frame(f).unwrap();
            }
        }
        let pr = probe(&p).unwrap();
        assert!(pr.animated);
        assert_eq!(pr.route(), Route::Mpv);
        let still = d.path().join("b.gif");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 255]))
            .save(&still)
            .unwrap();
        assert!(!probe(&still).unwrap().animated);

        // A VP8X header with the animation bit.
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x02\0\0\0".to_vec();
        webp.resize(64, 0);
        let w = d.path().join("anim.webp");
        std::fs::write(&w, &webp).unwrap();
        assert!(probe(&w).unwrap().animated);
    }

    #[test]
    fn apng_and_hdr_png() {
        // Signature, then a fake acTL (2 frames) then IDAT: only the chunk walk matters.
        let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
        let chunk = |kind: &[u8], body: &[u8], out: &mut Vec<u8>| {
            out.extend((body.len() as u32).to_be_bytes());
            out.extend(kind);
            out.extend(body);
            out.extend([0u8; 4]);
        };
        chunk(b"IHDR", &[0; 13], &mut data);
        chunk(b"cICP", &[9, 16, 0, 1], &mut data);
        chunk(b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0], &mut data);
        chunk(b"IDAT", &[], &mut data);
        assert_eq!(png_flags(&data[..]).unwrap(), (true, true));
    }

    #[test]
    fn exif_orientation_is_applied() {
        // A 2x1 JPEG tagged "rotate 90 CW" (orientation 6) shows as 1x2.
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("rot.jpg");
        let mut jpeg = Vec::new();
        image::RgbImage::from_pixel(2, 1, image::Rgb([200, 10, 10]))
            .write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        // APP1 Exif with one IFD0 entry: Orientation (0x0112) SHORT = 6, big-endian TIFF.
        let tiff: &[u8] = b"MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend(tiff);
        let mut seg = vec![0xff, 0xe1];
        seg.extend(((app1.len() + 2) as u16).to_be_bytes());
        seg.extend(&app1);
        let mut out = jpeg[..2].to_vec();
        out.extend(seg);
        out.extend(&jpeg[2..]);
        std::fs::write(&p, out).unwrap();
        let s = decode(&p, &Options::default()).unwrap();
        assert_eq!((s.width, s.height), (1, 2));
        assert_eq!(s.source_size, (1, 2));
    }

    #[test]
    fn flips() {
        let mut s = Still {
            width: 2,
            height: 2,
            rgba: vec![1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 4, 0, 0, 0],
            format: Format::Png,
            source_size: (2, 2),
            path: PathBuf::new(),
        };
        s.flip_horizontal();
        assert_eq!(
            s.rgba.iter().step_by(4).copied().collect::<Vec<_>>(),
            [2, 1, 4, 3]
        );
        s.flip_vertical();
        assert_eq!(
            s.rgba.iter().step_by(4).copied().collect::<Vec<_>>(),
            [4, 3, 2, 1]
        );
    }

    #[cfg(feature = "svg")]
    #[test]
    fn svg_renders_to_the_box() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.svg");
        std::fs::write(
            &p,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="#ff0000" fill-opacity="0.5"/></svg>"##,
        )
        .unwrap();
        assert_eq!(probe(&p).unwrap().format, Some(Format::Svg));
        let s = decode(
            &p,
            &Options {
                fit: Some((200, 200)),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!((s.width, s.height), (200, 100));
        assert_eq!(&s.rgba[..4], &[255, 0, 0, 128]);
    }
}
