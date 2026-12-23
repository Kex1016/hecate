//! Desktop entries as the default apps and startup apps pages need them: what a file says,
//! with the keys the launcher's own reader leaves out (`MimeType`, `Hidden`, `OnlyShowIn`).

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use hecate_mimeapps::XdgDirs;
use hecate_mimeapps::ini::{self, Ini};

/// The group every desktop entry keeps its keys in.
pub const GROUP: &str = "Desktop Entry";
/// No desktop entry comes near this; anything larger is not read.
const MAX_BYTES: u64 = 1024 * 1024;

/// Where the two pages look: the XDG directories and what the session says about itself.
#[derive(Debug, Clone)]
pub struct Env {
    pub xdg: XdgDirs,
    /// `XDG_CURRENT_DESKTOP`, for `OnlyShowIn` and `NotShowIn`.
    pub desktops: Vec<String>,
    /// `PATH`, for `TryExec`.
    pub path: Option<OsString>,
    /// `de_DE` and `de`, for localised names.
    lang: (String, String),
    /// What counts as the Nix store.
    pub store: PathBuf,
}

impl Env {
    pub fn from_env(env: &dyn Fn(&str) -> Option<OsString>) -> Env {
        let text = |k: &str| env(k).map(|v| v.to_string_lossy().into_owned());
        let raw = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|k| text(k).filter(|v| !v.is_empty()))
            .unwrap_or_default();
        let full = raw.split(['.', '@']).next().unwrap_or_default().to_owned();
        let short = full.split('_').next().unwrap_or_default().to_owned();
        let mut desktops: Vec<String> = text("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .split(':')
            .filter(|d| !d.is_empty())
            .map(str::to_owned)
            .collect();
        if desktops.is_empty() {
            desktops.push("hecate".into());
        }
        Env {
            xdg: XdgDirs::from_env(env),
            desktops,
            path: env("PATH"),
            lang: (full, short),
            store: "/nix/store".into(),
        }
    }

    pub fn real() -> Env {
        Env::from_env(&|k| std::env::var_os(k))
    }

    pub fn in_store(&self, path: &Path) -> bool {
        hecate_mimeapps::in_store(path, &self.store)
    }
}

/// One desktop file's `[Desktop Entry]`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    /// `org.kde.okular.desktop`; a file in a folder below is `folder-name.desktop`.
    pub id: String,
    pub path: PathBuf,
    /// `Type=`, empty in a file that only overrides another.
    pub kind: String,
    pub name: String,
    pub exec: String,
    pub mime: Vec<String>,
    pub terminal: bool,
    pub no_display: bool,
    pub hidden: bool,
    pub only_show_in: Vec<String>,
    pub not_show_in: Vec<String>,
    pub try_exec: String,
    /// `X-systemd-skip`: systemd makes no autostart unit of it.
    pub skip: bool,
    /// Written by the startup apps page: the app was added there.
    pub added: bool,
    /// Written by the startup apps page: it only turns the system's entry off.
    pub over: bool,
    /// Written by the startup apps page when an added app is turned off: its desktop file.
    pub app: String,
}

/// The startup apps page's own marks in a file.
pub const ADDED_KEY: &str = "X-Hecate-Added";
pub const OVERRIDE_KEY: &str = "X-Hecate-Override";
pub const APP_KEY: &str = "X-Hecate-App";

impl Entry {
    pub fn parse(env: &Env, id: &str, path: &Path, text: &str) -> Option<Entry> {
        let ini = Ini::parse(text);
        let group = ini.group(GROUP)?;
        let string = |k: &str| group.get(k).map(ini::unescape).unwrap_or_default();
        let truthy = |k: &str| group.get(k).is_some_and(|v| v.trim() == "true");
        let list = |k: &str| group.get(k).map(ini::list).unwrap_or_default();
        let name = [&env.lang.0, &env.lang.1]
            .iter()
            .filter(|l| !l.is_empty())
            .find_map(|l| group.get(&format!("Name[{l}]")))
            .map(ini::unescape)
            .unwrap_or_else(|| string("Name"));
        Some(Entry {
            id: id.to_owned(),
            path: path.to_owned(),
            kind: string("Type"),
            name,
            exec: string("Exec"),
            mime: list("MimeType"),
            terminal: truthy("Terminal"),
            no_display: truthy("NoDisplay"),
            hidden: truthy("Hidden"),
            only_show_in: list("OnlyShowIn"),
            not_show_in: list("NotShowIn"),
            try_exec: string("TryExec"),
            skip: truthy("X-systemd-skip"),
            added: truthy(ADDED_KEY),
            over: truthy(OVERRIDE_KEY),
            app: string(APP_KEY),
        })
    }

    /// The entry in the file at `path`, if it is a regular file of a sane size.
    pub fn read(env: &Env, id: &str, path: &Path) -> Option<Entry> {
        Entry::parse(env, id, path, &read_text(path)?)
    }

    /// Whether `OnlyShowIn` and `NotShowIn` allow this desktop.
    pub fn shown_here(&self, env: &Env) -> bool {
        let here = |list: &[String]| list.iter().any(|d| env.desktops.contains(d));
        (self.only_show_in.is_empty() || here(&self.only_show_in)) && !here(&self.not_show_in)
    }

    /// What to call it: its name, else its file's.
    pub fn title(&self) -> &str {
        if self.name.is_empty() {
            self.id.trim_end_matches(".desktop")
        } else {
            &self.name
        }
    }
}

pub fn read_text(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out, depth + 1);
        } else if p.extension().is_some_and(|x| x == "desktop") {
            out.push(p);
        }
    }
}

/// Every installed application, the first file of an id winning, by name. Entries that are
/// `Hidden` (deleted) are left out; `NoDisplay` ones are kept, since they can still open files.
pub fn apps(env: &Env) -> Vec<Entry> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let dirs = std::iter::once(&env.xdg.data_home).chain(&env.xdg.data_dirs);
    for dir in dirs {
        let root = dir.join("applications");
        let mut files = Vec::new();
        walk(&root, &mut files, 0);
        files.sort();
        for file in files {
            let Ok(rel) = file.strip_prefix(&root) else {
                continue;
            };
            let id = rel.to_string_lossy().replace('/', "-");
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(e) = Entry::read(env, &id, &file)
                && e.kind == "Application"
                && !e.hidden
            {
                out.push(e);
            }
        }
    }
    out.sort_by_cached_key(|e| (e.title().to_lowercase(), e.id.clone()));
    out
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A pretend system under `root`: `home`, `etc/xdg`, `share` and `store`.
    pub fn env(root: &Path) -> Env {
        let vars = [
            ("HOME", root.join("home")),
            ("XDG_CONFIG_DIRS", root.join("etc/xdg")),
            ("XDG_DATA_DIRS", root.join("share")),
            ("XDG_CURRENT_DESKTOP", "hecate".into()),
            ("PATH", root.join("bin")),
        ];
        let mut env = Env::from_env(&|k| {
            vars.iter()
                .find(|(key, _)| *key == k)
                .map(|(_, v)| v.as_os_str().to_owned())
        });
        env.store = root.join("store");
        env
    }

    pub fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// `text` put in the pretend store, with a link to it at `path`, as Home Manager does.
    pub fn from_nix(env: &Env, path: &Path, text: &str) {
        let name = path.to_string_lossy().replace('/', "_");
        let real = env.store.join(name);
        write(&real, text);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(real, path).unwrap();
    }

    /// A program on the pretend `PATH`.
    pub fn program(root: &Path, name: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = root.join("bin").join(name);
        write(&path, "");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub fn app(root: &Path, id: &str, name: &str, mime: &str) {
        write(
            &root.join("share/applications").join(id),
            &format!("[Desktop Entry]\nType=Application\nName={name}\nExec={name} %U\nMimeType={mime}\n"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn the_first_file_of_an_id_wins_and_deleted_ones_are_left_out() {
        let t = tempfile::tempdir().unwrap();
        let env = env(t.path());
        app(t.path(), "b.desktop", "Bee", "image/png;");
        app(t.path(), "a.desktop", "Ay", "");
        write(
            &env.xdg.data_home.join("applications/a.desktop"),
            "[Desktop Entry]\nType=Application\nName=Mine\nExec=mine\n",
        );
        app(t.path(), "gone.desktop", "Gone", "");
        write(
            &env.xdg.data_home.join("applications/gone.desktop"),
            "[Desktop Entry]\nType=Application\nName=Gone\nHidden=true\n",
        );
        app(t.path(), "kde/x.desktop", "Kay", "");
        let found = apps(&env);
        let ids: Vec<&str> = found.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["b.desktop", "kde-x.desktop", "a.desktop"]);
        assert_eq!(found[2].title(), "Mine");
        assert_eq!(found[0].mime, ["image/png"]);
    }

    #[test]
    fn only_and_not_show_in() {
        let t = tempfile::tempdir().unwrap();
        let env = env(t.path());
        let entry = |extra: &str| {
            Entry::parse(&env, "x", Path::new("x"), &format!("[Desktop Entry]\n{extra}\n")).unwrap()
        };
        assert!(entry("").shown_here(&env));
        assert!(entry("OnlyShowIn=KDE;hecate;").shown_here(&env));
        assert!(!entry("OnlyShowIn=GNOME;").shown_here(&env));
        assert!(!entry("NotShowIn=hecate;").shown_here(&env));
        assert!(entry("NotShowIn=GNOME;").shown_here(&env));
    }
}
