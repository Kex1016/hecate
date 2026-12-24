//! Lectern's settings (`$XDG_CONFIG_HOME/hecate-lectern/hecate-lectern.toml`):
//!
//! ```toml
//! layout = "continuous"   # or "page": one page at a time
//! two_up = false          # two pages side by side
//! fit = "width"           # or "page"
//! dark = false            # dark pages
//! rail = "auto"           # the list at the left: "auto" (when there is room), "on" or "off"
//! remember = true         # the place, the look and the marks of each file
//! ```
//!
//! A file that doesn't parse, or a key with a bad value, leaves the default and a warning.

use std::path::PathBuf;

use hecate_lectern::{Fit, Look};
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rail {
    #[default]
    Auto,
    On,
    Off,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub look: Look,
    pub rail: Rail,
    pub remember: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            look: Look::default(),
            rail: Rail::Auto,
            remember: true,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct File {
    layout: Option<String>,
    two_up: Option<bool>,
    fit: Option<String>,
    dark: Option<bool>,
    rail: Option<String>,
    remember: Option<bool>,
}

/// The XDG directories Lectern uses.
#[derive(Debug, Clone)]
pub struct Dirs {
    pub home: PathBuf,
    pub config: PathBuf,
    pub state: PathBuf,
}

impl Dirs {
    pub fn from_env() -> Dirs {
        let home = std::env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from);
        let xdg = |name: &str, or: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(or))
        };
        Dirs {
            config: xdg("XDG_CONFIG_HOME", ".config"),
            state: xdg("XDG_STATE_HOME", ".local/state"),
            home,
        }
    }

    #[cfg(test)]
    pub fn under(root: &std::path::Path) -> Dirs {
        Dirs {
            home: root.to_owned(),
            config: root.join(".config"),
            state: root.join(".local/state"),
        }
    }
}

impl Config {
    /// The settings, and what was wrong with the file.
    pub fn load(dirs: &Dirs) -> (Config, Vec<String>) {
        let path = dirs.config.join("hecate-lectern/hecate-lectern.toml");
        let mut warnings = vec![];
        let mut config = Config::default();
        match std::fs::read_to_string(&path) {
            Ok(text) => match toml::from_str::<File>(&text) {
                Ok(file) => config.apply(file, &mut warnings),
                Err(e) => warnings.push(e.message().to_owned()),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => warnings.push(e.to_string()),
        }
        let named = |w: String| format!("{}: {w}", path.display());
        (config, warnings.into_iter().map(named).collect())
    }

    fn apply(&mut self, file: File, warnings: &mut Vec<String>) {
        let mut pick = |key: &str, value: Option<String>, from: &[&str]| -> Option<usize> {
            let value = value?;
            let at = from.iter().position(|f| *f == value);
            if at.is_none() {
                warnings.push(format!("{key} {value:?}: one of {}", from.join(", ")));
            }
            at
        };
        if let Some(i) = pick("layout", file.layout, &["continuous", "page"]) {
            self.look.continuous = i == 0;
        }
        if let Some(i) = pick("fit", file.fit, &["width", "page"]) {
            self.look.fit = [Fit::Width, Fit::Page][i];
        }
        if let Some(i) = pick("rail", file.rail, &["auto", "on", "off"]) {
            self.rail = [Rail::Auto, Rail::On, Rail::Off][i];
        }
        self.look.pairs = file.two_up.unwrap_or(self.look.pairs);
        self.look.dark = file.dark.unwrap_or(self.look.dark);
        self.remember = file.remember.unwrap_or(self.remember);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_value_costs_only_itself() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(dir.path());
        assert_eq!(Config::load(&dirs), (Config::default(), vec![]));
        let file = dirs.config.join("hecate-lectern/hecate-lectern.toml");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            "layout = \"page\"\nfit = \"huge\"\ndark = true\nremember = false\n",
        )
        .unwrap();
        let (config, warnings) = Config::load(&dirs);
        assert!(!config.look.continuous && config.look.dark && !config.remember);
        assert_eq!(config.look.fit, Fit::Width);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("fit"), "{warnings:?}");
        std::fs::write(&file, "layout = [").unwrap();
        let (config, warnings) = Config::load(&dirs);
        assert_eq!((config, warnings.len()), (Config::default(), 1));
    }
}
