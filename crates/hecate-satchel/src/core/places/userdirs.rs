//! `user-dirs.dirs`: where Downloads, Documents and the rest are on this machine.

use std::path::{Path, PathBuf};

use crate::core::config::Dirs;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserDirs {
    pub desktop: Option<PathBuf>,
    pub download: Option<PathBuf>,
    pub templates: Option<PathBuf>,
    pub publicshare: Option<PathBuf>,
    pub documents: Option<PathBuf>,
    pub music: Option<PathBuf>,
    pub pictures: Option<PathBuf>,
    pub videos: Option<PathBuf>,
}

impl UserDirs {
    /// The file's values; any entry it lacks falls back to `~/<English name>`, and an entry
    /// that points at the home folder itself is off (the spec's way of disabling one).
    pub fn load(dirs: &Dirs) -> UserDirs {
        let text = std::fs::read_to_string(dirs.config.join("user-dirs.dirs")).unwrap_or_default();
        UserDirs::parse(&text, &dirs.home)
    }

    pub fn parse(text: &str, home: &Path) -> UserDirs {
        let get = |key: &str, default: &str| -> Option<PathBuf> {
            let found = text.lines().find_map(|l| {
                let l = l.trim();
                let rest = l.strip_prefix(key)?.trim_start().strip_prefix('=')?;
                Some(unquote(rest.trim()))
            });
            let p = match found {
                Some(v) => expand(&v, home)?,
                None => home.join(default),
            };
            (p != home).then_some(p)
        };
        UserDirs {
            desktop: get("XDG_DESKTOP_DIR", "Desktop"),
            download: get("XDG_DOWNLOAD_DIR", "Downloads"),
            templates: get("XDG_TEMPLATES_DIR", "Templates"),
            publicshare: get("XDG_PUBLICSHARE_DIR", "Public"),
            documents: get("XDG_DOCUMENTS_DIR", "Documents"),
            music: get("XDG_MUSIC_DIR", "Music"),
            pictures: get("XDG_PICTURES_DIR", "Pictures"),
            videos: get("XDG_VIDEOS_DIR", "Videos"),
        }
    }
}

fn unquote(s: &str) -> String {
    let s = s.strip_prefix('"').and_then(|r| r.strip_suffix('"')).unwrap_or(s);
    s.replace("\\\"", "\"").replace("\\\\", "\\")
}

fn expand(v: &str, home: &Path) -> Option<PathBuf> {
    let p = match v.strip_prefix("$HOME") {
        Some(rest) => PathBuf::from(format!("{}{rest}", home.display())),
        None => PathBuf::from(v),
    };
    p.is_absolute().then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_file() {
        let u = UserDirs::parse(
            "# comment\nXDG_DOWNLOAD_DIR=\"$HOME/Téléchargements\"\nXDG_MUSIC_DIR=\"/mnt/music\"\nXDG_VIDEOS_DIR=\"$HOME/\"\nXDG_PICTURES_DIR = \"$HOME/Pics\"\n",
            Path::new("/home/u"),
        );
        assert_eq!(u.download.as_deref(), Some(Path::new("/home/u/Téléchargements")));
        assert_eq!(u.music.as_deref(), Some(Path::new("/mnt/music")));
        assert_eq!(u.pictures.as_deref(), Some(Path::new("/home/u/Pics")));
        // $HOME/ is $HOME: disabled.
        assert_eq!(u.videos, None);
        // Not mentioned: the English default.
        assert_eq!(u.documents.as_deref(), Some(Path::new("/home/u/Documents")));
    }

    #[test]
    fn no_file_is_all_defaults() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        let u = UserDirs::load(&d);
        assert_eq!(u.download, Some(d.home.join("Downloads")));
        assert_eq!(u.templates, Some(d.home.join("Templates")));
    }

    #[test]
    fn a_relative_value_is_ignored() {
        let u = UserDirs::parse("XDG_DOWNLOAD_DIR=\"rel/dir\"\n", Path::new("/home/u"));
        assert_eq!(u.download, None);
    }
}
