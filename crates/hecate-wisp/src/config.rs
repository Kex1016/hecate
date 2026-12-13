//! Settings and the saved layout.
//!
//! `~/.config/hecate-wisp/config.toml` is the person's, read and never written. The layout (which
//! boxes are hidden, the process view and its sort) is Wisp's own and is saved on every change in
//! `~/.local/state/hecate-wisp/layout.toml`, so it never overwrites a file that has comments.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::table::{Column, Mode};

/// A corner of the game's screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub fn next(self) -> Corner {
        match self {
            Corner::TopLeft => Corner::TopRight,
            Corner::TopRight => Corner::BottomRight,
            Corner::BottomRight => Corner::BottomLeft,
            Corner::BottomLeft => Corner::TopLeft,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Corner::TopLeft => "top left",
            Corner::TopRight => "top right",
            Corner::BottomLeft => "bottom left",
            Corner::BottomRight => "bottom right",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overlay {
    /// Where the overlay sits at rest.
    pub corner: Corner,
    /// How many of the busiest processes it lists.
    pub processes: usize,
}

impl Default for Overlay {
    fn default() -> Self {
        Overlay {
            corner: Corner::TopRight,
            processes: 4,
        }
    }
}

/// Which page the window opens on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Page {
    #[default]
    Overview,
    Processes,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Seconds between samples while a window is open (0.5 to 10).
    pub interval: f64,
    pub page: Page,
    pub overlay: Overlay,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            interval: 1.0,
            page: Page::Overview,
            overlay: Overlay::default(),
        }
    }
}

impl Config {
    pub fn every(&self) -> Duration {
        Duration::from_secs_f64(self.interval.clamp(0.5, 10.))
    }
}

/// The boxes of the overview, in the order they are drawn.
pub const BOXES: [&str; 6] = ["cpu", "memory", "gpu", "network", "disks", "processes"];

/// What is saved between runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub hidden: Vec<String>,
    pub mode: Mode,
    pub sort: Column,
    pub desc: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Layout {
            hidden: Vec::new(),
            mode: Mode::Unit,
            sort: Column::Cpu,
            desc: true,
        }
    }
}

impl Layout {
    pub fn shown(&self, name: &str) -> bool {
        !self.hidden.iter().any(|h| h == name)
    }

    pub fn toggle(&mut self, name: &str) {
        if let Some(i) = self.hidden.iter().position(|h| h == name) {
            self.hidden.remove(i);
        } else if BOXES.contains(&name) {
            self.hidden.push(name.to_owned());
        }
    }
}

/// Where the files are.
#[derive(Debug, Clone)]
pub struct Dirs {
    pub config: PathBuf,
    pub state: PathBuf,
}

impl Dirs {
    pub fn from_env() -> Dirs {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into());
        let var = |k: &str, fallback: &str| {
            std::env::var_os(k)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(fallback))
        };
        Dirs {
            config: var("XDG_CONFIG_HOME", ".config").join("hecate-wisp"),
            state: var("XDG_STATE_HOME", ".local/state").join("hecate-wisp"),
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config.join("config.toml")
    }

    pub fn keymap_file(&self) -> PathBuf {
        self.config.join("keymap.toml")
    }

    pub fn layout_file(&self) -> PathBuf {
        self.state.join("layout.toml")
    }
}

/// A file read as TOML: its value, and a line for the status when it is there but wrong.
fn read<T: Default + for<'de> Deserialize<'de>>(path: &Path) -> (T, Option<String>) {
    match std::fs::read_to_string(path) {
        Ok(text) => match toml::from_str(&text) {
            Ok(v) => (v, None),
            Err(e) => (
                T::default(),
                Some(format!("{}: {}", path.display(), e.message())),
            ),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (T::default(), None),
        Err(e) => (T::default(), Some(format!("{}: {e}", path.display()))),
    }
}

pub fn load_config(dirs: &Dirs) -> (Config, Option<String>) {
    read(&dirs.config_file())
}

pub fn load_layout(dirs: &Dirs) -> Layout {
    read::<Layout>(&dirs.layout_file()).0
}

/// Saves the layout. A failure is only logged: a layout that doesn't stick is not worth a window.
pub fn save_layout(dirs: &Dirs, layout: &Layout) {
    let path = dirs.layout_file();
    let result = (|| -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = toml::to_string(layout).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("toml.part");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)
    })();
    if let Err(e) = result {
        tracing::warn!("saving {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs(d: &Path) -> Dirs {
        Dirs {
            config: d.join("config"),
            state: d.join("state"),
        }
    }

    #[test]
    fn a_missing_config_is_the_default() {
        let d = tempfile::tempdir().unwrap();
        let (c, note) = load_config(&dirs(d.path()));
        assert_eq!(c, Config::default());
        assert!(note.is_none());
        assert_eq!(c.every(), Duration::from_secs(1));
    }

    #[test]
    fn a_config_overrides_what_it_names() {
        let d = tempfile::tempdir().unwrap();
        let ds = dirs(d.path());
        std::fs::create_dir_all(&ds.config).unwrap();
        std::fs::write(
            ds.config_file(),
            "interval = 0.1\npage = \"processes\"\n[overlay]\ncorner = \"bottom-left\"\n",
        )
        .unwrap();
        let (c, note) = load_config(&ds);
        assert!(note.is_none());
        assert_eq!(c.page, Page::Processes);
        assert_eq!(c.overlay.corner, Corner::BottomLeft);
        assert_eq!(c.overlay.processes, 4);
        // clamped
        assert_eq!(c.every(), Duration::from_millis(500));
    }

    #[test]
    fn a_broken_config_says_so_and_falls_back() {
        let d = tempfile::tempdir().unwrap();
        let ds = dirs(d.path());
        std::fs::create_dir_all(&ds.config).unwrap();
        std::fs::write(ds.config_file(), "interval = \"fast\"").unwrap();
        let (c, note) = load_config(&ds);
        assert_eq!(c, Config::default());
        assert!(note.unwrap().contains("config.toml"));
    }

    #[test]
    fn the_layout_is_saved_and_read_back() {
        let d = tempfile::tempdir().unwrap();
        let ds = dirs(d.path());
        let mut l = load_layout(&ds);
        assert_eq!(l, Layout::default());
        l.toggle("gpu");
        l.toggle("nope");
        l.mode = Mode::List;
        l.sort = Column::Mem;
        save_layout(&ds, &l);
        let back = load_layout(&ds);
        assert_eq!(back, l);
        assert!(!back.shown("gpu"));
        assert!(back.shown("cpu"));
        assert!(!back.hidden.contains(&"nope".to_string()));
        let mut back = back;
        back.toggle("gpu");
        assert!(back.shown("gpu"));
    }
}
