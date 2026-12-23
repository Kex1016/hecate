//! What a file is and which path draws it (plan part 10d): stills natively in iced, the rest
//! (animated and HDR images, video, audio, and stills the native decoder can't read) through
//! libmpv. Names and the first few KiB only, so picking never blocks on a big file.

use std::path::Path;

use hecate_preview::decode::{self, Probe, Route};
use hecate_preview::gallery;
use hecate_preview::mime::{Mime, MimeDb};

/// What the file is, as far as the viewer cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A still image.
    Still,
    /// An animated image (GIF, APNG, WebP, AVIF, JPEG XL).
    Animated,
    /// An HDR still (PQ or HLG, Radiance, OpenEXR): mpv tone maps it.
    Hdr,
    Video,
    Audio,
    /// A font file with outlines, drawn by itself (`super::font`).
    Font,
    /// Nothing the viewer knows; mpv may still open it.
    Other,
}

impl Kind {
    pub fn is_image(self) -> bool {
        matches!(self, Kind::Still | Kind::Animated | Kind::Hdr)
    }

    /// The word the info pane uses.
    pub fn noun(self) -> &'static str {
        match self {
            Kind::Still => "a still",
            Kind::Animated => "an animation",
            Kind::Hdr => "an hdr still",
            Kind::Video => "a video",
            Kind::Audio => "audio",
            Kind::Font => "a font",
            Kind::Other => "a file",
        }
    }
}

/// Which renderer draws a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Draw {
    /// Decoded by `hecate-preview`, drawn by iced.
    Native,
    /// Played by libmpv (`hecate-mpv`).
    Mpv,
}

impl Draw {
    pub fn other(self) -> Draw {
        match self {
            Draw::Native => Draw::Mpv,
            Draw::Mpv => Draw::Native,
        }
    }
}

/// The result of looking at a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Pick {
    pub mime: Mime,
    pub kind: Kind,
    /// Image headers, when the file is an image format `hecate-preview` knows.
    pub probe: Option<Probe>,
    /// The path chosen for it.
    pub draw: Draw,
}

impl Pick {
    /// Whether the native path can show the file at all (the first frame of an animation, an
    /// HDR still without tone mapping): what `m` toggles to.
    pub fn native_possible(&self) -> bool {
        self.probe
            .as_ref()
            .and_then(|p| p.format)
            .is_some_and(|f| f.native())
    }

    /// Whether mpv can be asked to draw it (anything but a folder).
    pub fn mpv_possible(&self) -> bool {
        self.mime.as_str() != "inode/directory"
    }
}

/// Look at `path`: its mime type (name and content), and the image headers when it is one.
pub fn pick(path: &Path, db: &MimeDb) -> Pick {
    let mime = db.guess_path(path);
    if super::font::is_font(path, mime.as_str()) {
        return Pick {
            mime,
            kind: Kind::Font,
            probe: None,
            draw: Draw::Native,
        };
    }
    let media = gallery::Kind::of(&mime, db);
    // Probe images, and files of unknown type whose bytes may still be an image.
    let probe = match media {
        Some(gallery::Kind::Video | gallery::Kind::Audio) => None,
        _ => decode::probe(path).ok().filter(|p| p.format.is_some()),
    };
    let (kind, draw) = choose(media, probe.as_ref());
    Pick {
        mime,
        kind,
        probe,
        draw,
    }
}

/// The rule, apart from the I/O: image headers decide for images (native unless animated, HDR
/// or a format this build can't decode), the mime type for the rest.
pub fn choose(media: Option<gallery::Kind>, probe: Option<&Probe>) -> (Kind, Draw) {
    if let Some(p) = probe {
        let kind = if p.animated {
            Kind::Animated
        } else if p.hdr {
            Kind::Hdr
        } else {
            Kind::Still
        };
        let draw = match p.route() {
            Route::Native => Draw::Native,
            Route::Mpv => Draw::Mpv,
        };
        return (kind, draw);
    }
    match media {
        // An image format hecate-preview doesn't know: mpv's demuxers are the fallback.
        Some(gallery::Kind::Image) => (Kind::Still, Draw::Mpv),
        Some(gallery::Kind::Video) => (Kind::Video, Draw::Mpv),
        Some(gallery::Kind::Audio) => (Kind::Audio, Draw::Mpv),
        None => (Kind::Other, Draw::Mpv),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hecate_preview::decode::Format;

    fn probe(format: Format, animated: bool, hdr: bool) -> Probe {
        Probe {
            format: Some(format),
            size: Some((10, 10)),
            animated,
            hdr,
        }
    }

    #[test]
    fn stills_are_native_and_the_rest_goes_to_mpv() {
        let img = Some(gallery::Kind::Image);
        assert_eq!(
            choose(img, Some(&probe(Format::Png, false, false))),
            (Kind::Still, Draw::Native)
        );
        assert_eq!(
            choose(img, Some(&probe(Format::Gif, true, false))),
            (Kind::Animated, Draw::Mpv)
        );
        assert_eq!(
            choose(img, Some(&probe(Format::Avif, false, true))),
            (Kind::Hdr, Draw::Mpv)
        );
        assert_eq!(choose(img, None), (Kind::Still, Draw::Mpv));
        assert_eq!(choose(Some(gallery::Kind::Video), None), (Kind::Video, Draw::Mpv));
        assert_eq!(choose(Some(gallery::Kind::Audio), None), (Kind::Audio, Draw::Mpv));
        assert_eq!(choose(None, None), (Kind::Other, Draw::Mpv));
        // Content beats the name: a PNG called .txt is still a still.
        assert_eq!(
            choose(None, Some(&probe(Format::Png, false, false))),
            (Kind::Still, Draw::Native)
        );
    }

    #[test]
    fn real_files_are_picked_by_content() {
        let dir = tempfile::tempdir().unwrap();
        let (_d, db) = crate::widget::tests::db();
        let png = dir.path().join("a.png");
        image::RgbaImage::new(3, 2).save(&png).unwrap();
        let p = pick(&png, &db);
        assert_eq!((p.kind, p.draw), (Kind::Still, Draw::Native));
        assert!(p.native_possible());
        let hidden = dir.path().join("not-a-picture.dat");
        std::fs::copy(&png, &hidden).unwrap();
        assert_eq!(pick(&hidden, &db).draw, Draw::Native);
        let text = dir.path().join("notes.txt");
        std::fs::write(&text, "hello").unwrap();
        let p = pick(&text, &db);
        assert_eq!(p.kind, Kind::Other);
        assert!(!p.native_possible());
    }

    #[test]
    fn a_font_is_scrys_own() {
        let dir = tempfile::tempdir().unwrap();
        let (_d, db) = crate::widget::tests::db();
        let ttf = dir.path().join("face.ttf");
        std::fs::write(&ttf, b"\0\x01\0\0 a font in name").unwrap();
        let p = pick(&ttf, &db);
        assert_eq!((p.kind, p.draw), (Kind::Font, Draw::Native));
        assert!(!p.native_possible());
        assert_eq!(p.kind.noun(), "a font");
        assert!(!p.kind.is_image());
    }
}
