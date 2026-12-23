//! The facts about the file on show, for the info pane beside the stage (D0's ScrySingle and
//! ScryVideo boards) and Satchel's spot: grouped rows of label and value, built without iced so
//! they are tested as data, and [`view`] to draw them in haiiro.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use haiiro_iced::iced::widget::{column, container, row, space};
use haiiro_iced::iced::{Element, Length};
use haiiro_iced::{Ink, Role, hr, text};
use hecate_preview::exif;

use super::font::{self, Face, Installed};
use super::media::AudioMeta;
use super::pick::{Draw, Kind};

/// What mpv says about the stream it plays (observed properties).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stream {
    pub width: Option<i64>,
    pub height: Option<i64>,
    /// `video-format`: hevc, av1, h264...
    pub video_codec: Option<String>,
    pub fps: Option<f64>,
    /// `hwdec-current`: `no`, `vaapi`, ...
    pub hwdec: Option<String>,
    pub audio_codec: Option<String>,
    pub sample_rate: Option<i64>,
    pub channels: Option<i64>,
    pub duration: Option<f64>,
}

/// Everything known about the file on show.
#[derive(Debug, Clone, Default)]
pub struct Info {
    pub path: PathBuf,
    pub mime: String,
    /// The mime type's comment ("PNG image").
    pub type_name: Option<String>,
    pub bytes: Option<u64>,
    pub modified: Option<SystemTime>,
    pub kind: Option<Kind>,
    /// The path that draws it now.
    pub draw: Option<Draw>,
    /// Pixel size, orientation applied.
    pub pixels: Option<(u32, u32)>,
    pub format: Option<&'static str>,
    /// "fit · 25%", "1:1", ...
    pub shown: Option<String>,
    pub exif: Option<exif::Summary>,
    pub stream: Option<Stream>,
    pub audio: Option<Arc<AudioMeta>>,
    pub font: Option<Arc<FontFacts>>,
}

/// What is known about a font file on show.
#[derive(Debug, Clone, PartialEq)]
pub struct FontFacts {
    pub face: Face,
    pub installed: Installed,
}

/// A group of rows under a heading.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub title: &'static str,
    pub rows: Vec<(&'static str, String)>,
}

impl Info {
    /// The file's name.
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The line under the name: "png image · 1.6 MiB".
    pub fn subtitle(&self) -> String {
        let t = self
            .type_name
            .clone()
            .unwrap_or_else(|| self.mime.clone())
            .to_lowercase();
        match self.bytes {
            Some(b) => format!("{t} · {}", size(b)),
            None => t,
        }
    }

    /// The sections, in reading order. Sections with nothing to say are left out, except EXIF
    /// on a still, which says "none".
    pub fn sections(&self) -> Vec<Section> {
        let mut out = Vec::new();
        let kind = self.kind.unwrap_or(Kind::Other);
        let mut pic = Vec::new();
        // An audio file's cover is a video stream to mpv: not a picture here.
        if let Some(s) = self.stream.as_ref().filter(|_| kind != Kind::Audio) {
            if let (Some(w), Some(h)) = (s.width, s.height) {
                let mut v = format!("{w}×{h}");
                if let Some(c) = &s.video_codec {
                    v += &format!(" · {c}");
                }
                if let Some(f) = s.fps.filter(|f| *f > 0.0) {
                    v += &format!(" · {}", trim_float(f));
                }
                pic.push(("video", v));
            }
            if let Some(hw) = &s.hwdec
                && (s.width.is_some() || kind.is_image())
            {
                pic.push(("decoded", decoded_by(hw)));
            }
        }
        if s_none(&self.stream) {
            if let Some((w, h)) = self.pixels {
                pic.push(("pixels", format!("{w} × {h}")));
            }
            if let Some(f) = self.format {
                pic.push(("format", f.to_lowercase()));
            }
        }
        if let Some(s) = &self.shown {
            pic.push(("shown", s.clone()));
        }
        if let Some(d) = self.draw.filter(|_| kind != Kind::Audio) {
            pic.push(("drawn by", drawn_by(d, kind).into()));
        }
        if !pic.is_empty() {
            out.push(Section {
                title: if kind == Kind::Audio { "sound" } else { "picture" },
                rows: pic,
            });
        }
        if let Some(a) = &self.audio {
            let mut rows = Vec::new();
            if let Some(f) = audio_format(a) {
                rows.push(("format", f));
            }
            if let Some(d) = a.duration {
                rows.push(("length", clock(d.as_secs_f64())));
            }
            if let Some(g) = a
                .album_gain
                .as_ref()
                .map(|g| format!("{g} (album)"))
                .or(a.track_gain.clone())
            {
                rows.push(("gain", g));
            }
            if !rows.is_empty() {
                out.push(Section { title: "sound", rows });
            }
        } else if let Some(s) = &self.stream
            && let Some(c) = &s.audio_codec
        {
            let mut v = c.clone();
            if let Some(r) = s.sample_rate {
                v += &format!(" · {} kHz", trim_float(r as f64 / 1000.0));
            }
            if let Some(ch) = s.channels {
                v += &format!(", {}", channels(ch));
            }
            out.push(Section {
                title: "sound",
                rows: vec![("audio", v)],
            });
        }
        if let Some(f) = &self.font {
            out.push(Section {
                title: "font",
                rows: font_rows(&f.face),
            });
        }
        let mut file = Vec::new();
        if let Some(m) = self.modified {
            file.push(("modified", local_time(m)));
        }
        if let Some(dir) = self.path.parent().filter(|d| !d.as_os_str().is_empty()) {
            file.push(("folder", home_relative(dir)));
        }
        if !file.is_empty() {
            out.push(Section {
                title: "file",
                rows: file,
            });
        }
        if kind.is_image() {
            let rows = match &self.exif {
                Some(e) if !e.fields.is_empty() => e.fields.clone(),
                _ => vec![("camera", "none".into())],
            };
            out.push(Section { title: "exif", rows });
        }
        if let Some(f) = &self.font {
            let installed = match f.installed {
                Installed::ThisFile => "yes (this folder)",
                Installed::AnotherCopy => "yes, another copy",
                Installed::No => "no",
            };
            let mut rows = vec![("installed", installed.to_owned())];
            if let Some(by) = font::used_by(&f.face.family) {
                rows.push(("used by", by.to_owned()));
            }
            out.push(Section {
                title: "on this pc",
                rows,
            });
        }
        out
    }
}

fn font_rows(f: &Face) -> Vec<(&'static str, String)> {
    let mut rows = vec![
        ("family", f.family.clone()),
        ("style", format!("{} · weight {}", f.style, f.weight)),
        ("glyphs", f.glyphs.to_string()),
    ];
    if f.faces > 1 {
        rows.push(("face", format!("the first of {}", f.faces)));
    }
    if !f.covers.is_empty() {
        rows.push(("covers", f.covers.join(", ")));
    }
    if !f.lacks.is_empty() {
        rows.push(("lacks", f.lacks.join(", ")));
    }
    if let Some(v) = &f.version {
        rows.push(("version", v.clone()));
    }
    if let Some(l) = &f.licence {
        rows.push(("licence", l.clone()));
    }
    rows
}

fn s_none(s: &Option<Stream>) -> bool {
    s.as_ref().is_none_or(|s| s.width.is_none())
}

/// Who draws it, as the board says it: "scry (a still)", "mpv".
pub fn drawn_by(d: Draw, kind: Kind) -> &'static str {
    match (d, kind) {
        (Draw::Native, Kind::Animated) => "scry (the first frame)",
        (Draw::Native, Kind::Hdr) => "scry (not tone mapped)",
        (Draw::Native, _) => "scry (a still)",
        (Draw::Mpv, _) => "mpv",
    }
}

/// `hwdec-current` in words.
pub fn decoded_by(hwdec: &str) -> String {
    match hwdec {
        "" | "no" => "by the cpu".into(),
        "vaapi" | "vaapi-copy" => "by the gpu (va-api)".into(),
        other => format!("by the gpu ({other})"),
    }
}

fn audio_format(a: &AudioMeta) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(c) = &a.codec {
        parts.push(c.clone());
    }
    let mut stream = Vec::new();
    if let Some(r) = a.sample_rate {
        stream.push(format!("{} kHz", trim_float(r as f64 / 1000.0)));
    }
    if let Some(b) = a.bit_depth {
        stream.push(format!("{b}-bit"));
    }
    if let Some(c) = a.channels {
        stream.push(channels(c as i64));
    }
    if !stream.is_empty() {
        parts.push(stream.join(", "));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn channels(n: i64) -> String {
    match n {
        1 => "mono".into(),
        2 => "stereo".into(),
        n => format!("{n} ch"),
    }
}

fn trim_float(f: f64) -> String {
    let s = format!("{f:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// "1.6 MiB".
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else if v < 10.0 {
        format!("{v:.1} {}", UNITS[u])
    } else {
        format!("{v:.0} {}", UNITS[u])
    }
}

/// "4:12" or "1:02:03".
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `~/pictures` for paths in the home folder.
pub fn home_relative(p: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && let Ok(rest) = p.strip_prefix(&home)
    {
        return if rest.as_os_str().is_empty() {
            "~".into()
        } else {
            format!("~/{}", rest.display())
        };
    }
    p.display().to_string()
}

/// "9 dec 2026, 22:41" in local time.
pub fn local_time(t: SystemTime) -> String {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let secs = match t.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => d.as_secs() as libc::time_t,
        Err(_) => return "before 1970".into(),
    };
    // SAFETY: localtime_r writes only into `tm`.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
        return String::new();
    }
    format!(
        "{} {} {}, {:02}:{:02}",
        tm.tm_mday,
        MONTHS[tm.tm_mon.clamp(0, 11) as usize],
        tm.tm_year + 1900,
        tm.tm_hour,
        tm.tm_min
    )
}

/// The info pane: name and type at the top, then each section under a hairline.
pub fn view<'a, M: 'a>(info: &Info) -> Element<'a, M> {
    let mut col = column![
        text(Role::Body, info.name()).ink(Ink::Text),
        text(Role::Caption, info.subtitle()).ink(Ink::Subtle),
    ]
    .spacing(2);
    for s in info.sections() {
        col = col.push(hr());
        col = col.push(text(Role::Label, s.title).ink(Ink::InkMuted));
        for (label, value) in s.rows {
            let ink = match label {
                "folder" => Ink::Foam,
                "lacks" => Ink::Gold,
                "installed" if value.starts_with("yes") => Ink::Foam,
                _ => Ink::Text,
            };
            col = col.push(
                row![
                    container(text(Role::Body, label).ink(Ink::Muted)).width(120),
                    text(Role::Body, value).ink(ink),
                    space::horizontal(),
                ]
                .spacing(8),
            );
        }
    }
    container(col.spacing(6))
        .padding([12, 16])
        .width(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn still() -> Info {
        Info {
            path: "/tmp/w/tarn.png".into(),
            mime: "image/png".into(),
            type_name: Some("PNG image".into()),
            bytes: Some(1_677_721),
            kind: Some(Kind::Still),
            draw: Some(Draw::Native),
            pixels: Some((3840, 2400)),
            format: Some("PNG"),
            shown: Some("fit · 25%".into()),
            ..Default::default()
        }
    }

    #[test]
    fn a_still_reads_like_the_board() {
        let i = still();
        assert_eq!(i.name(), "tarn.png");
        assert_eq!(i.subtitle(), "png image · 1.6 MiB");
        let s = i.sections();
        assert_eq!(s[0].title, "picture");
        assert_eq!(
            s[0].rows,
            vec![
                ("pixels", "3840 × 2400".into()),
                ("format", "png".into()),
                ("shown", "fit · 25%".into()),
                ("drawn by", "scry (a still)".into()),
            ]
        );
        assert_eq!(s[1].title, "file");
        assert_eq!(s[1].rows, vec![("folder", "/tmp/w".into())]);
        assert_eq!(s[2].title, "exif");
        assert_eq!(s[2].rows, vec![("camera", "none".into())]);
    }

    #[test]
    fn a_playing_video_says_what_mpv_says() {
        let i = Info {
            path: "/v/timelapse.mkv".into(),
            mime: "video/x-matroska".into(),
            kind: Some(Kind::Video),
            draw: Some(Draw::Mpv),
            stream: Some(Stream {
                width: Some(3840),
                height: Some(2160),
                video_codec: Some("av1".into()),
                fps: Some(60.0),
                hwdec: Some("vaapi".into()),
                audio_codec: Some("opus".into()),
                sample_rate: Some(48000),
                channels: Some(2),
                ..Default::default()
            }),
            ..Default::default()
        };
        let s = i.sections();
        assert_eq!(
            s[0].rows,
            vec![
                ("video", "3840×2160 · av1 · 60".into()),
                ("decoded", "by the gpu (va-api)".into()),
                ("drawn by", "mpv".into()),
            ]
        );
        assert_eq!(s[1].rows, vec![("audio", "opus · 48 kHz, stereo".into())]);
        assert!(s.iter().all(|s| s.title != "exif"));
    }

    #[test]
    fn audio_tags_and_words() {
        let i = Info {
            path: "/m/rain.flac".into(),
            kind: Some(Kind::Audio),
            audio: Some(Arc::new(AudioMeta {
                codec: Some("flac".into()),
                sample_rate: Some(48000),
                channels: Some(2),
                bit_depth: Some(24),
                duration: Some(std::time::Duration::from_secs(372)),
                album_gain: Some("-6.2 dB".into()),
                ..Default::default()
            })),
            ..Default::default()
        };
        let s = i.sections();
        assert_eq!(s[0].title, "sound");
        assert_eq!(
            s[0].rows,
            vec![
                ("format", "flac · 48 kHz, 24-bit, stereo".into()),
                ("length", "6:12".into()),
                ("gain", "-6.2 dB (album)".into()),
            ]
        );
        assert_eq!(size(512), "512 B");
        assert_eq!(size(312 << 20), "312 MiB");
        assert_eq!(clock(3723.4), "1:02:03");
        assert_eq!(decoded_by("no"), "by the cpu");
        assert_eq!(drawn_by(Draw::Native, Kind::Animated), "scry (the first frame)");
        assert!(
            local_time(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(86_400 * 400))
                .contains("1971")
        );
    }

    #[test]
    fn a_font_says_what_it_is_and_whether_it_is_installed() {
        let face = Face {
            family: "Jacquard 24".into(),
            style: "regular".into(),
            weight: 400,
            glyphs: 462,
            faces: 1,
            version: Some("1.000".into()),
            licence: Some("open font licence".into()),
            covers: vec!["latin", "latin extended"],
            lacks: vec!["cyrillic", "greek"],
            ..Face::default()
        };
        let i = Info {
            path: "/tmp/fonts/Jacquard24-Regular.ttf".into(),
            kind: Some(Kind::Font),
            modified: Some(SystemTime::UNIX_EPOCH),
            font: Some(Arc::new(FontFacts {
                face,
                installed: Installed::ThisFile,
            })),
            ..Info::default()
        };
        let s = i.sections();
        let titles: Vec<&str> = s.iter().map(|s| s.title).collect();
        assert_eq!(titles, ["font", "file", "on this pc"]);
        let rows: Vec<(&str, &str)> = s[0].rows.iter().map(|(a, b)| (*a, b.as_str())).collect();
        assert_eq!(
            rows,
            [
                ("family", "Jacquard 24"),
                ("style", "regular · weight 400"),
                ("glyphs", "462"),
                ("covers", "latin, latin extended"),
                ("lacks", "cyrillic, greek"),
                ("version", "1.000"),
                ("licence", "open font licence"),
            ]
        );
        assert_eq!(
            s[2].rows,
            [
                ("installed", "yes (this folder)".to_owned()),
                ("used by", "haiiro's titles".to_owned())
            ]
        );
    }
}
