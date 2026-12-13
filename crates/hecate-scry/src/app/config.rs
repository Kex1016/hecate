//! Scry's settings (`$XDG_CONFIG_HOME/hecate-scry/hecate-scry.toml`) and what it borrows from
//! Satchel's (`hecate-satchel/hecate-satchel.toml`: how folders are sorted and whether hidden
//! files show), so the gallery lists a folder in the order the file manager does.
//!
//! ```toml
//! background = "haiiro"   # black, checker or haiiro
//! info = true             # the facts beside the picture
//! slideshow = 5           # seconds a picture stays in a slideshow
//! hwdec = "vaapi"         # mpv's hwdec; "no" decodes on the CPU
//! volume = 100
//! screenshots = "~/Pictures/Screenshots"
//! pad = true              # the pad layout when pad input comes (no route brings it yet)
//! gallery_size = "medium" # small, medium or large
//!
//! [mpv]                   # more of mpv's options, as its config file spells them
//! audio-device = "pipewire/alsa_output.usb-dac"
//! ```
//!
//! A file that doesn't parse, or a key with a bad value, leaves the defaults and a warning.

use std::path::{Path, PathBuf};

use hecate_preview::widget::Background;
use serde::Deserialize;

/// What a folder is sorted by, as Satchel's `[mgr] sort_by` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortBy {
    #[default]
    Natural,
    Alphabetical,
    Size,
    Mtime,
    Btime,
    Extension,
    Mime,
}

impl SortBy {
    fn parse(s: &str) -> Option<SortBy> {
        Some(match s {
            "natural" => SortBy::Natural,
            "alphabetical" => SortBy::Alphabetical,
            "size" => SortBy::Size,
            "mtime" => SortBy::Mtime,
            "btime" => SortBy::Btime,
            "extension" => SortBy::Extension,
            "mime" => SortBy::Mime,
            _ => return None,
        })
    }
}

/// How the gallery orders a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sort {
    pub by: SortBy,
    pub reverse: bool,
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub background: Background,
    pub info: bool,
    pub slideshow_secs: u64,
    pub hwdec: String,
    pub volume: f64,
    pub screenshots: PathBuf,
    pub pad: bool,
    /// 0 small, 1 medium, 2 large.
    pub gallery_size: usize,
    pub sort: Sort,
    /// `[mpv]`: options passed to mpv as they are.
    pub mpv: Vec<(String, String)>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct File {
    background: Option<String>,
    info: Option<bool>,
    slideshow: Option<u64>,
    hwdec: Option<String>,
    volume: Option<f64>,
    screenshots: Option<String>,
    pad: Option<bool>,
    gallery_size: Option<String>,
    mpv: Option<toml::Table>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SatchelFile {
    mgr: SatchelMgr,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SatchelMgr {
    sort_by: Option<String>,
    sort_reverse: Option<bool>,
    show_hidden: Option<bool>,
}

/// The XDG directories Scry reads.
#[derive(Debug, Clone)]
pub struct Dirs {
    pub home: PathBuf,
    pub config: PathBuf,
}

impl Dirs {
    pub fn from_env() -> Dirs {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| "/".into());
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|c| !c.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        Dirs { home, config }
    }

    pub fn file(&self) -> PathBuf {
        self.config.join("hecate-scry/hecate-scry.toml")
    }
}

/// `$XDG_PICTURES_DIR` from `user-dirs.dirs`, else `~/Pictures`.
pub fn pictures_dir(dirs: &Dirs) -> PathBuf {
    std::fs::read_to_string(dirs.config.join("user-dirs.dirs"))
        .ok()
        .and_then(|text| user_dir(&text, "XDG_PICTURES_DIR", &dirs.home))
        .unwrap_or_else(|| dirs.home.join("Pictures"))
}

fn user_dir(text: &str, key: &str, home: &Path) -> Option<PathBuf> {
    text.lines().find_map(|line| {
        let value = line
            .trim()
            .strip_prefix(key)?
            .trim_start()
            .strip_prefix('=')?
            .trim();
        let value = value.trim_matches('"');
        match value.strip_prefix("$HOME") {
            Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
            None if value.starts_with('/') => Some(PathBuf::from(value)),
            None => None,
        }
    })
}

fn tilde(s: &str, home: &Path) -> PathBuf {
    match s.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if s == "~" => home.to_path_buf(),
        None => PathBuf::from(s),
    }
}

impl Config {
    pub fn defaults(dirs: &Dirs) -> Config {
        Config {
            background: Background::Haiiro,
            info: true,
            slideshow_secs: 5,
            hwdec: "vaapi".into(),
            volume: 100.0,
            screenshots: pictures_dir(dirs).join("Screenshots"),
            pad: true,
            gallery_size: 1,
            sort: Sort::default(),
            mpv: Vec::new(),
        }
    }

    /// Read both files. Returns the settings and what was wrong with them.
    pub fn load(dirs: &Dirs) -> (Config, Vec<String>) {
        let mut c = Config::defaults(dirs);
        let mut warnings = Vec::new();
        let path = dirs.file();
        match std::fs::read_to_string(&path) {
            Ok(text) => match toml::from_str::<File>(&text) {
                Ok(f) => c.apply(f, dirs, &mut warnings),
                Err(e) => warnings.push(format!("{}: {}", path.display(), e.message())),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => warnings.push(format!("{}: {e}", path.display())),
        }
        let satchel = dirs.config.join("hecate-satchel/hecate-satchel.toml");
        if let Ok(text) = std::fs::read_to_string(&satchel)
            && let Ok(f) = toml::from_str::<SatchelFile>(&text)
        {
            if let Some(by) = f.mgr.sort_by.as_deref().and_then(SortBy::parse) {
                c.sort.by = by;
            }
            c.sort.reverse = f.mgr.sort_reverse.unwrap_or(false);
            c.sort.hidden = f.mgr.show_hidden.unwrap_or(false);
        }
        (c, warnings)
    }

    fn apply(&mut self, f: File, dirs: &Dirs, warnings: &mut Vec<String>) {
        if let Some(b) = f.background {
            match b.as_str() {
                "black" => self.background = Background::Black,
                "checker" => self.background = Background::Checker,
                "haiiro" => self.background = Background::Haiiro,
                o => warnings.push(format!("background {o:?}: black, checker or haiiro")),
            }
        }
        if let Some(i) = f.info {
            self.info = i;
        }
        if let Some(s) = f.slideshow {
            self.slideshow_secs = s.clamp(1, 3600);
        }
        if let Some(h) = f.hwdec.filter(|h| !h.trim().is_empty()) {
            self.hwdec = h;
        }
        if let Some(v) = f.volume {
            self.volume = v.clamp(0.0, 130.0);
        }
        if let Some(s) = f.screenshots {
            self.screenshots = tilde(&s, &dirs.home);
        }
        if let Some(p) = f.pad {
            self.pad = p;
        }
        for (k, v) in f.mpv.unwrap_or_default() {
            let v = match v {
                toml::Value::String(s) => s,
                toml::Value::Boolean(b) => (if b { "yes" } else { "no" }).into(),
                toml::Value::Integer(i) => i.to_string(),
                toml::Value::Float(x) => x.to_string(),
                o => {
                    warnings.push(format!("mpv.{k}: a string, number or true/false, not {o}"));
                    continue;
                }
            };
            self.mpv.push((k, v));
        }
        if let Some(s) = f.gallery_size {
            match s.as_str() {
                "small" => self.gallery_size = 0,
                "medium" => self.gallery_size = 1,
                "large" => self.gallery_size = 2,
                o => warnings.push(format!("gallery_size {o:?}: small, medium or large")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs(root: &Path) -> Dirs {
        Dirs {
            home: root.join("home"),
            config: root.join("home/.config"),
        }
    }

    #[test]
    fn defaults_without_files_and_satchels_sort_is_borrowed() {
        let d = tempfile::tempdir().unwrap();
        let ds = dirs(d.path());
        let (c, w) = Config::load(&ds);
        assert!(w.is_empty());
        assert_eq!(c, Config::defaults(&ds));
        assert_eq!(c.screenshots, d.path().join("home/Pictures/Screenshots"));

        std::fs::create_dir_all(ds.config.join("hecate-satchel")).unwrap();
        std::fs::write(
            ds.config.join("hecate-satchel/hecate-satchel.toml"),
            "[mgr]\nsort_by = \"mtime\"\nsort_reverse = true\nshow_hidden = true\n",
        )
        .unwrap();
        std::fs::create_dir_all(ds.config.join("hecate-scry")).unwrap();
        std::fs::write(
            ds.file(),
            "background = \"black\"\nslideshow = 0\nscreenshots = \"~/shots\"\ngallery_size = \"huge\"\n",
        )
        .unwrap();
        std::fs::write(
            ds.config.join("user-dirs.dirs"),
            "XDG_PICTURES_DIR=\"$HOME/Bilder\"\n",
        )
        .unwrap();
        let (c, w) = Config::load(&ds);
        assert_eq!(c.background, Background::Black);
        assert_eq!(c.slideshow_secs, 1);
        assert_eq!(c.screenshots, d.path().join("home/shots"));
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(
            c.sort,
            Sort {
                by: SortBy::Mtime,
                reverse: true,
                hidden: true
            }
        );
        assert_eq!(pictures_dir(&ds), d.path().join("home/Bilder"));
    }

    #[test]
    fn mpv_options_pass_through() {
        let d = tempfile::tempdir().unwrap();
        let dirs = dirs(d.path());
        std::fs::create_dir_all(dirs.file().parent().unwrap()).unwrap();
        std::fs::write(
            dirs.file(),
            "[mpv]\nao = \"null\"\nvolume-max = 150\nloop-file = true\n",
        )
        .unwrap();
        let (c, w) = Config::load(&dirs);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(
            c.mpv,
            vec![
                // In name order (a TOML table keeps no order).
                ("ao".to_string(), "null".to_string()),
                ("loop-file".to_string(), "yes".to_string()),
                ("volume-max".to_string(), "150".to_string()),
            ]
        );
    }

    #[test]
    fn a_broken_file_keeps_the_defaults() {
        let d = tempfile::tempdir().unwrap();
        let ds = dirs(d.path());
        std::fs::create_dir_all(ds.config.join("hecate-scry")).unwrap();
        std::fs::write(ds.file(), "background = [").unwrap();
        let (c, w) = Config::load(&ds);
        assert_eq!(c, Config::defaults(&ds));
        assert_eq!(w.len(), 1);
    }
}
