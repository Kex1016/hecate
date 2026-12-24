use std::path::Path;
use std::str::FromStr;

use serde::Deserialize;

macro_rules! name_enum {
    ($(#[$m:meta])* $name:ident { $($var:ident = $text:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, serde::Serialize)]
        pub enum $name {
            $(#[serde(rename = $text)] $var),+
        }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$var),+];
            pub fn name(self) -> &'static str {
                match self { $($name::$var => $text),+ }
            }
        }
        impl FromStr for $name {
            type Err = String;
            fn from_str(s: &str) -> Result<Self, String> {
                match s {
                    $($text => Ok($name::$var),)+
                    _ => Err(format!("`{s}` is not one of {}", [$($text),+].join(", "))),
                }
            }
        }
    };
}

name_enum! {
    /// What a folder is sorted by (yazi's names; `natural` is `file2` before `file10`).
    SortBy {
        Natural = "natural",
        Alphabetical = "alphabetical",
        Size = "size",
        Mtime = "mtime",
        Btime = "btime",
        Extension = "extension",
        Mime = "mime",
    }
}

name_enum! {
    /// What each row shows on its right (yazi's linemodes).
    Linemode {
        None = "none",
        Size = "size",
        Mtime = "mtime",
        Btime = "btime",
        Permissions = "permissions",
        Owner = "owner",
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct MgrConfig {
    /// Parent, current and preview widths, as in yazi's `[mgr] ratio`.
    pub ratio: [u16; 3],
    pub show_hidden: bool,
    pub sort_by: SortBy,
    pub sort_reverse: bool,
    pub sort_dir_first: bool,
    pub linemode: Linemode,
    /// The places list beside the columns, for mouse users.
    pub sidebar: bool,
    /// Remember sort, hidden and linemode per folder (Dolphin does, yazi doesn't).
    pub per_folder_state: bool,
}

impl Default for MgrConfig {
    fn default() -> Self {
        MgrConfig {
            ratio: [1, 4, 3],
            show_hidden: false,
            sort_by: SortBy::Natural,
            sort_reverse: false,
            sort_dir_first: true,
            linemode: Linemode::Size,
            sidebar: false,
            per_folder_state: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// One click opens (Dolphin's setting); off by default.
    pub single_click_open: bool,
    /// Ask before moving files to the trash (off: trashing is undoable).
    pub confirm_trash: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct PreviewConfig {
    /// A text file is previewed up to this many bytes.
    pub max_text_bytes: u64,
    /// Thumbnails and image previews on local disks.
    pub thumbnails: bool,
    /// Thumbnails, sniffing and reading ahead on remote mounts (GVfs, rclone, NFS...), off by
    /// default. The file under the cursor previews either way.
    pub remote: bool,
    /// Draw stills dithered to haiiro instead of in colour.
    pub dither: bool,
}

impl Default for PreviewConfig {
    fn default() -> Self {
        PreviewConfig {
            max_text_bytes: 1 << 20,
            thumbnails: true,
            remote: false,
            dither: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct SessionConfig {
    /// Reopen the tabs of the last run.
    pub restore: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        SessionConfig { restore: true }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct KeysConfig {
    /// Read yazi's own `keymap.toml` as well, under Satchel's, so a user's keys carry over.
    pub use_yazi_keymap: bool,
}

impl Default for KeysConfig {
    fn default() -> Self {
        KeysConfig {
            use_yazi_keymap: true,
        }
    }
}

/// How a user action receives the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionMode {
    /// Run the command once per selected file (`%f`). A shell takes it after its script:
    /// `sh -c 'sort "$1" > sorted' sh %f`.
    Each,
    /// Run it once with every selected file (`%F`).
    All,
}

/// When an action is offered.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ActionRule {
    /// Mime patterns: `image/*`, `application/pdf`.
    pub mime: Vec<String>,
    /// File name globs: `*.png`.
    pub glob: Vec<String>,
}

/// A `[[action]]` entry: a context-menu and `:` completion entry of the user's own.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct UserAction {
    pub name: String,
    pub run: String,
    #[serde(default)]
    pub r#match: ActionRule,
    #[serde(default = "default_mode")]
    pub mode: ActionMode,
    /// Run in the default terminal.
    #[serde(default)]
    pub terminal: bool,
}

fn default_mode() -> ActionMode {
    ActionMode::Each
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub mgr: MgrConfig,
    pub ui: UiConfig,
    pub preview: PreviewConfig,
    pub session: SessionConfig,
    pub keys: KeysConfig,
    pub actions: Vec<UserAction>,
    /// yazi's `[plugin]` section, kept for the plugin stub.
    pub plugin: crate::core::plugin::PluginConfig,
}

/// What a load gave back: the config and what was wrong with the file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loaded {
    pub config: Config,
    pub warnings: Vec<String>,
}

const KNOWN: &[(&str, &[&str])] = &[
    (
        "mgr",
        &[
            "ratio",
            "show_hidden",
            "sort_by",
            "sort_reverse",
            "sort_dir_first",
            "linemode",
            "sidebar",
            "per_folder_state",
        ],
    ),
    ("ui", &["single_click_open", "confirm_trash"]),
    ("preview", &["max_text_bytes", "thumbnails", "remote", "dither"]),
    ("session", &["restore"]),
    ("keys", &["use_yazi_keymap"]),
];

impl Config {
    /// Reads `hecate-satchel.toml`. A missing file is the defaults with no warning; a file that
    /// can't be read or isn't TOML is the defaults with one.
    pub fn load(path: &Path) -> Loaded {
        match std::fs::read_to_string(path) {
            Ok(text) => Config::parse(&path.display().to_string(), &text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Loaded::default(),
            Err(e) => Loaded {
                warnings: vec![format!("{}: {e}", path.display())],
                ..Loaded::default()
            },
        }
    }

    pub fn parse(origin: &str, text: &str) -> Loaded {
        let mut out = Loaded::default();
        let table: toml::Table = match text.parse() {
            Ok(t) => t,
            Err(e) => {
                let msg = e.to_string();
                out.warnings.push(format!(
                    "{origin}: not valid TOML, using defaults: {}",
                    msg.lines().next().unwrap_or("")
                ));
                return out;
            }
        };
        let c = &mut out.config;
        section(&table, origin, "mgr", &mut c.mgr, &mut out.warnings);
        section(&table, origin, "ui", &mut c.ui, &mut out.warnings);
        section(&table, origin, "preview", &mut c.preview, &mut out.warnings);
        section(&table, origin, "session", &mut c.session, &mut out.warnings);
        section(&table, origin, "keys", &mut c.keys, &mut out.warnings);
        if let Some(v) = table.get("action") {
            match v.clone().try_into::<Vec<UserAction>>() {
                Ok(list) => {
                    for a in list {
                        if a.name.trim().is_empty() || a.run.trim().is_empty() {
                            out.warnings
                                .push(format!("{origin}: an [[action]] needs a name and a run, skipped"));
                        } else {
                            c.actions.push(a);
                        }
                    }
                }
                Err(e) => out.warnings.push(format!(
                    "{origin}: [[action]] ignored: {}",
                    first_line(&e.to_string())
                )),
            }
        }
        if let Some(v) = table.get("plugin") {
            match v.as_table() {
                Some(t) => c.plugin = crate::core::plugin::PluginConfig::from_table(t, &mut out.warnings),
                None => out
                    .warnings
                    .push(format!("{origin}: [plugin] is not a table, ignored")),
            }
        }
        for k in table.keys() {
            if !KNOWN.iter().any(|(s, _)| s == k) && !matches!(k.as_str(), "action" | "plugin") {
                out.warnings
                    .push(format!("{origin}: unknown section `{k}`, ignored"));
            }
        }
        // The mgr ratio must have a current column to show.
        if c.mgr.ratio[1] == 0 {
            out.warnings.push(format!(
                "{origin}: [mgr] ratio needs a non-zero middle, using 1, 4, 3"
            ));
            c.mgr.ratio = MgrConfig::default().ratio;
        }
        out
    }
}

fn section<T: for<'de> Deserialize<'de>>(
    table: &toml::Table,
    origin: &str,
    name: &str,
    into: &mut T,
    warnings: &mut Vec<String>,
) {
    let Some(v) = table.get(name) else { return };
    if let (Some(t), Some((_, known))) = (v.as_table(), KNOWN.iter().find(|(s, _)| *s == name)) {
        for k in t.keys() {
            if !known.contains(&k.as_str()) {
                warnings.push(format!("{origin}: unknown key `{name}.{k}`, ignored"));
            }
        }
    }
    match v.clone().try_into::<T>() {
        Ok(t) => *into = t,
        Err(e) => warnings.push(format!(
            "{origin}: [{name}] ignored, using defaults: {}",
            first_line(&e.to_string())
        )),
    }
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_file_is_the_defaults() {
        let l = Config::parse("t", "");
        assert_eq!(l.config, Config::default());
        assert!(l.warnings.is_empty());
        assert_eq!(l.config.mgr.ratio, [1, 4, 3]);
        assert!(l.config.session.restore);
        assert!(!l.config.ui.single_click_open);
    }

    #[test]
    fn missing_file_is_the_defaults_without_a_warning() {
        let l = Config::load(Path::new("/nonexistent/hecate-satchel.toml"));
        assert_eq!(l, Loaded::default());
    }

    #[test]
    fn reads_every_section() {
        let l = Config::parse(
            "t",
            r#"
[mgr]
ratio = [2, 3, 5]
show_hidden = true
sort_by = "mtime"
sort_reverse = true
sort_dir_first = false
linemode = "permissions"
sidebar = true
per_folder_state = false
[ui]
single_click_open = true
[preview]
max_text_bytes = 4096
dither = true
[session]
restore = false
[keys]
use_yazi_keymap = false
"#,
        );
        assert!(l.warnings.is_empty(), "{:?}", l.warnings);
        let c = l.config;
        assert_eq!(c.mgr.ratio, [2, 3, 5]);
        assert_eq!(c.mgr.sort_by, SortBy::Mtime);
        assert_eq!(c.mgr.linemode, Linemode::Permissions);
        assert!(c.mgr.sidebar && c.mgr.show_hidden && c.mgr.sort_reverse && !c.mgr.sort_dir_first);
        assert!(c.ui.single_click_open);
        assert_eq!(c.preview.max_text_bytes, 4096);
        assert!(c.preview.thumbnails, "unset keys keep their default");
        assert!(!c.session.restore);
        assert!(!c.keys.use_yazi_keymap);
    }

    #[test]
    fn a_bad_section_falls_back_alone() {
        let l = Config::parse(
            "t",
            r#"
[mgr]
sort_by = "sideways"
[ui]
single_click_open = true
"#,
        );
        assert_eq!(l.config.mgr, MgrConfig::default());
        assert!(l.config.ui.single_click_open);
        assert_eq!(l.warnings.len(), 1);
        assert!(l.warnings[0].contains("[mgr]"), "{:?}", l.warnings);
    }

    #[test]
    fn unknown_keys_and_sections_warn() {
        let l = Config::parse("t", "[mgr]\nshow_hidden = true\ncolour = 3\n[bogus]\nx = 1\n");
        assert!(l.config.mgr.show_hidden);
        assert_eq!(l.warnings.len(), 2, "{:?}", l.warnings);
    }

    #[test]
    fn zero_middle_ratio_is_replaced() {
        let l = Config::parse("t", "[mgr]\nratio = [1, 0, 3]");
        assert_eq!(l.config.mgr.ratio, [1, 4, 3]);
        assert_eq!(l.warnings.len(), 1);
    }

    #[test]
    fn broken_toml_is_the_defaults_and_a_warning() {
        let l = Config::parse("t", "[mgr\n");
        assert_eq!(l.config, Config::default());
        assert_eq!(l.warnings.len(), 1);
    }

    #[test]
    fn user_actions() {
        let l = Config::parse(
            "t",
            r#"
[[action]]
name = "Shrink"
run = "mogrify -resize 50% %f"
match = { mime = ["image/*"], glob = ["*.png"] }

[[action]]
name = "Archive"
run = "tar cf out.tar %F"
mode = "all"
terminal = true

[[action]]
name = ""
run = "x"
"#,
        );
        assert_eq!(l.config.actions.len(), 2);
        assert_eq!(l.config.actions[0].mode, ActionMode::Each);
        assert_eq!(l.config.actions[0].r#match.mime, ["image/*"]);
        assert_eq!(l.config.actions[1].mode, ActionMode::All);
        assert!(l.config.actions[1].terminal);
        assert_eq!(l.warnings.len(), 1);
    }

    #[test]
    fn enum_names_round_trip() {
        for s in SortBy::ALL {
            assert_eq!(s.name().parse::<SortBy>().unwrap(), *s);
        }
        for l in Linemode::ALL {
            assert_eq!(l.name().parse::<Linemode>().unwrap(), *l);
        }
        assert!("nope".parse::<SortBy>().unwrap_err().contains("natural"));
    }
}
