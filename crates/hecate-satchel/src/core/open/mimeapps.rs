//! `mimeapps.list`: which application opens which type, from every file the spec names, and
//! the one file Satchel writes.
//!
//! cakeos writes `~/.config/mimeapps.list` through Home Manager, a read-only link into the Nix
//! store. Choices made at runtime ("always open with", the AppChooser portal) go to
//! `~/.config/hecate-mimeapps.list` instead: the desktop-specific file the spec reads before
//! `mimeapps.list` when `XDG_CURRENT_DESKTOP` has `hecate` in it. Satchel always reads it,
//! whatever the variable says.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::desktop::{App, AppIndex};
use super::ini::{self, Ini};
use crate::core::config::Dirs;

pub const WRITE_FILE: &str = "hecate-mimeapps.list";
const DEFAULTS: &str = "Default Applications";
const ADDED: &str = "Added Associations";
const REMOVED: &str = "Removed Associations";

/// One parsed file, in cascade order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MimeAppsFile {
    pub path: PathBuf,
    defaults: Vec<(String, Vec<String>)>,
    added: Vec<(String, Vec<String>)>,
    removed: Vec<(String, Vec<String>)>,
}

impl MimeAppsFile {
    pub fn parse(path: &Path, text: &str) -> MimeAppsFile {
        let ini = Ini::parse(text);
        let read = |g: &str| -> Vec<(String, Vec<String>)> {
            ini.group(g)
                .map(|g| g.entries().map(|(k, v)| (k.to_string(), ini::list(v))).collect())
                .unwrap_or_default()
        };
        MimeAppsFile {
            path: path.to_path_buf(),
            defaults: read(DEFAULTS),
            added: read(ADDED),
            removed: read(REMOVED),
        }
    }

    fn ids<'a>(list: &'a [(String, Vec<String>)], mime: &str) -> &'a [String] {
        list.iter()
            .find(|(m, _)| m == mime)
            .map(|(_, v)| v.as_slice())
            .unwrap_or(&[])
    }
}

/// The files in the order the spec reads them, highest priority first.
pub fn cascade_paths(dirs: &Dirs, env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let mut desktops: Vec<String> = vec!["hecate".into()];
    if let Some(cur) = env("XDG_CURRENT_DESKTOP") {
        for d in cur.to_string_lossy().split(':') {
            let d = d.to_ascii_lowercase();
            if !d.is_empty() && !desktops.contains(&d) {
                desktops.push(d);
            }
        }
    }
    let config_dirs: Vec<PathBuf> = env("XDG_CONFIG_DIRS")
        .map(|v| std::env::split_paths(&v).collect::<Vec<_>>())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| vec![PathBuf::from("/etc/xdg")]);
    let mut roots: Vec<PathBuf> = vec![dirs.config.clone()];
    roots.extend(config_dirs.into_iter().filter(|p| p.is_absolute()));
    roots.push(dirs.data.join("applications"));
    roots.extend(
        dirs.data_dirs(env)
            .into_iter()
            .skip(1)
            .map(|d| d.join("applications")),
    );
    let mut out = Vec::new();
    for root in roots {
        for d in &desktops {
            out.push(root.join(format!("{d}-mimeapps.list")));
        }
        out.push(root.join("mimeapps.list"));
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct MimeApps {
    files: Vec<MimeAppsFile>,
    /// Satchel's own choice for text (Scribe): ahead of `mimeapps.list`, behind anything
    /// "always open with" put in `hecate-mimeapps.list`.
    text_editor: Option<String>,
}

/// What a type can be opened with, in the three tiers `O` shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Candidates {
    /// The configured defaults, first choice first.
    pub defaults: Vec<String>,
    /// Added associations, then the apps that declare the type.
    pub others: Vec<String>,
    /// Every other installed application that is listed, by name ("any app").
    pub any: Vec<String>,
}

impl MimeApps {
    pub fn load(dirs: &Dirs, env: &dyn Fn(&str) -> Option<OsString>) -> MimeApps {
        let files = cascade_paths(dirs, env)
            .into_iter()
            .filter_map(|p| {
                let text = std::fs::read_to_string(&p).ok()?;
                Some(MimeAppsFile::parse(&p, &text))
            })
            .collect();
        MimeApps {
            files,
            text_editor: None,
        }
    }

    pub fn from_files(files: Vec<MimeAppsFile>) -> MimeApps {
        MimeApps {
            files,
            text_editor: None,
        }
    }

    /// Opens text (`text/plain` and every type under it) with `id` when it is installed and
    /// `hecate-mimeapps.list` names nothing for the type.
    pub fn prefer_for_text(&mut self, id: impl Into<String>) {
        self.text_editor = Some(id.into());
    }

    /// Whether Satchel's own file (`hecate-mimeapps.list`) sets a default for one of `types`.
    fn own_default(&self, types: &[&str], installed: &dyn Fn(&str) -> bool) -> bool {
        self.files
            .iter()
            .filter(|f| f.path.file_name().is_some_and(|n| n == WRITE_FILE))
            .any(|f| {
                types
                    .iter()
                    .any(|m| MimeAppsFile::ids(&f.defaults, m).iter().any(|id| installed(id)))
            })
    }

    /// The ids that may open `mime`, tiers merged: defaults, added associations, declared types
    /// (`types` is the type and its parents, most specific first), without what any file
    /// removes. Only ids of installed apps are returned.
    pub fn candidates(&self, mime: &str, types: &[String], apps: &AppIndex) -> Candidates {
        let installed = |id: &str| apps.get(id).is_some();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut removed: BTreeSet<String> = BTreeSet::new();
        let mut out = Candidates::default();
        // Defaults and associations for the type itself, then for its parents.
        let lookups: Vec<&str> = std::iter::once(mime)
            .chain(types.iter().map(String::as_str).filter(|t| *t != mime))
            .collect();
        for m in &lookups {
            for f in &self.files {
                removed.extend(MimeAppsFile::ids(&f.removed, m).iter().cloned());
            }
        }
        // Text opens in Satchel's own editor unless the user picked something in Satchel.
        if let Some(id) = &self.text_editor
            && lookups.contains(&"text/plain")
            && installed(id)
            && !removed.contains(id)
            && !self.own_default(&lookups, &installed)
        {
            seen.insert(id.clone());
            out.defaults.push(id.clone());
        }
        // A default is not removable by a file below it, but a removal above it wins; applying
        // every removal to every tier is the simple reading of that.
        for m in &lookups {
            for f in &self.files {
                for id in MimeAppsFile::ids(&f.defaults, m) {
                    if installed(id) && !removed.contains(id) && seen.insert(id.clone()) {
                        out.defaults.push(id.clone());
                    }
                }
            }
        }
        for m in &lookups {
            for f in &self.files {
                for id in MimeAppsFile::ids(&f.added, m) {
                    if installed(id) && !removed.contains(id) && seen.insert(id.clone()) {
                        out.others.push(id.clone());
                    }
                }
            }
        }
        let declared: Vec<String> = lookups.iter().map(|s| s.to_string()).collect();
        for a in apps.declaring(&declared) {
            if !removed.contains(&a.id) && seen.insert(a.id.clone()) {
                out.others.push(a.id.clone());
            }
        }
        let mut rest: Vec<&App> = apps
            .iter()
            .filter(|a| !a.hidden && !seen.contains(&a.id))
            .collect();
        rest.sort_by_cached_key(|a| a.name.to_lowercase());
        out.any = rest.into_iter().map(|a| a.id.clone()).collect();
        out
    }

    /// The app that opens `mime` by default: the first default, or failing that the first app
    /// that declares the type.
    pub fn default_app<'a>(&self, mime: &str, types: &[String], apps: &'a AppIndex) -> Option<&'a App> {
        let c = self.candidates(mime, types, apps);
        c.defaults
            .first()
            .or(c.others.first())
            .and_then(|id| apps.get(id))
    }
}

/// Edits `hecate-mimeapps.list`: the file Satchel owns.
pub struct Writer {
    path: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl Writer {
    pub fn new(dirs: &Dirs) -> Writer {
        Writer {
            path: dirs.config.join(WRITE_FILE),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn edit(&self, f: impl FnOnce(&mut Ini)) -> Result<(), WriteError> {
        let io = |source| WriteError::Io {
            path: self.path.clone(),
            source,
        };
        let mut ini = match std::fs::read_to_string(&self.path) {
            Ok(t) => Ini::parse(&t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ini::default(),
            Err(e) => return Err(io(e)),
        };
        f(&mut ini);
        crate::core::state::write_atomic(&self.path, ini.write().as_bytes()).map_err(io)
    }

    /// Makes `id` the first default for `mime` ("always open with"), keeping the others after.
    pub fn set_default(&self, mime: &str, id: &str) -> Result<(), WriteError> {
        self.edit(|ini| {
            let g = ini.group_mut(DEFAULTS);
            let mut ids = vec![id.to_string()];
            ids.extend(
                g.get(mime)
                    .map(ini::list)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|x| x != id),
            );
            g.set(mime, join(&ids));
            // The app can't be both default and removed.
            let r = ini.group_mut(REMOVED);
            if let Some(v) = r.get(mime) {
                let left: Vec<String> = ini::list(v).into_iter().filter(|x| x != id).collect();
                if left.is_empty() {
                    r.remove(mime);
                } else {
                    r.set(mime, join(&left));
                }
            }
        })
    }

    /// Adds `id` to the apps offered for `mime`.
    pub fn add_association(&self, mime: &str, id: &str) -> Result<(), WriteError> {
        self.edit(|ini| {
            let g = ini.group_mut(ADDED);
            let mut ids = g.get(mime).map(ini::list).unwrap_or_default();
            if !ids.iter().any(|x| x == id) {
                ids.push(id.to_string());
            }
            g.set(mime, join(&ids));
        })
    }

    /// Stops offering `id` for `mime`.
    pub fn remove_association(&self, mime: &str, id: &str) -> Result<(), WriteError> {
        self.edit(|ini| {
            let a = ini.group_mut(ADDED);
            if let Some(v) = a.get(mime) {
                let left: Vec<String> = ini::list(v).into_iter().filter(|x| x != id).collect();
                if left.is_empty() {
                    a.remove(mime);
                } else {
                    a.set(mime, join(&left));
                }
            }
            let r = ini.group_mut(REMOVED);
            let mut ids = r.get(mime).map(ini::list).unwrap_or_default();
            if !ids.iter().any(|x| x == id) {
                ids.push(id.to_string());
            }
            r.set(mime, join(&ids));
        })
    }
}

fn join(ids: &[String]) -> String {
    let mut s = ids.join(";");
    s.push(';');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str, mime: &[&str], hidden: bool) -> App {
        App {
            id: id.into(),
            path: format!("/x/{id}").into(),
            name: name.into(),
            exec: "x %f".into(),
            icon: None,
            mime: mime.iter().map(|s| s.to_string()).collect(),
            terminal: false,
            hidden,
            try_exec: None,
        }
    }

    fn index() -> AppIndex {
        AppIndex::from_apps([
            app("zen.desktop", "Zen", &["text/html"], false),
            app(
                "gwenview.desktop",
                "Gwenview",
                &["image/png", "image/jpeg"],
                false,
            ),
            app("scry.desktop", "Scry", &["image/png"], false),
            app("gimp.desktop", "GIMP", &["image/png"], false),
            app("nvim.desktop", "Neovim", &["text/plain"], false),
            app("hidden.desktop", "Hidden", &["image/png"], true),
            app("mixer.desktop", "Mixer", &[], false),
        ])
    }

    fn file(name: &str, text: &str) -> MimeAppsFile {
        MimeAppsFile::parse(Path::new(name), text)
    }

    #[test]
    fn first_file_with_the_type_wins_and_lower_files_follow() {
        let m = MimeApps::from_files(vec![
            file("hecate", "[Default Applications]\nimage/png=scry.desktop;\n"),
            file(
                "hm",
                "[Default Applications]\nimage/png=gwenview.desktop;scry.desktop;\ntext/html=zen.desktop;\n",
            ),
        ]);
        let c = m.candidates("image/png", &[], &index());
        assert_eq!(c.defaults, ["scry.desktop", "gwenview.desktop"]);
        assert_eq!(
            m.default_app("image/png", &[], &index()).unwrap().id,
            "scry.desktop"
        );
        assert_eq!(
            m.default_app("text/html", &[], &index()).unwrap().id,
            "zen.desktop"
        );
    }

    #[test]
    fn the_three_tiers() {
        let m = MimeApps::from_files(vec![file(
            "f",
            "[Default Applications]\nimage/png=scry.desktop;\n[Added Associations]\nimage/png=mixer.desktop;\n",
        )]);
        let c = m.candidates("image/png", &[], &index());
        assert_eq!(c.defaults, ["scry.desktop"]);
        // Added first, then what declares the type by name; hidden apps are not offered.
        assert_eq!(c.others, ["mixer.desktop", "gimp.desktop", "gwenview.desktop"]);
        // "Any app": everything listed that isn't above, by name, no hidden ones.
        assert_eq!(c.any, ["nvim.desktop", "zen.desktop"]);
    }

    #[test]
    fn uninstalled_defaults_are_skipped() {
        let m = MimeApps::from_files(vec![file(
            "f",
            "[Default Applications]\nimage/png=ghost.desktop;gimp.desktop;\n",
        )]);
        let c = m.candidates("image/png", &[], &index());
        assert_eq!(c.defaults, ["gimp.desktop"]);
    }

    #[test]
    fn removed_associations_drop_apps() {
        let m = MimeApps::from_files(vec![
            file(
                "hecate",
                "[Removed Associations]\nimage/png=gimp.desktop;gwenview.desktop;\n",
            ),
            file("hm", "[Default Applications]\nimage/png=gwenview.desktop;\n"),
        ]);
        let c = m.candidates("image/png", &[], &index());
        assert!(c.defaults.is_empty());
        assert_eq!(c.others, ["scry.desktop"]);
    }

    #[test]
    fn text_opens_in_the_preferred_editor_unless_satchel_was_told_otherwise() {
        let hm = "[Default Applications]\ntext/x-rust=nvim.desktop;\ntext/plain=nvim.desktop;\n";
        let types = vec!["text/x-rust".to_string(), "text/plain".to_string()];
        let mut m = MimeApps::from_files(vec![file("hm", hm)]);
        m.prefer_for_text("mixer.desktop");
        let c = m.candidates("text/x-rust", &types, &index());
        assert_eq!(c.defaults, ["mixer.desktop", "nvim.desktop"]);
        // not text: untouched
        assert_eq!(
            m.candidates("image/png", &[], &index()).defaults,
            Vec::<String>::new()
        );
        // "always open with" in Satchel wins
        let mut m = MimeApps::from_files(vec![
            file(WRITE_FILE, "[Default Applications]\ntext/x-rust=zen.desktop;\n"),
            file("hm", hm),
        ]);
        m.prefer_for_text("mixer.desktop");
        let c = m.candidates("text/x-rust", &types, &index());
        assert_eq!(c.defaults, ["zen.desktop", "nvim.desktop"]);
        // not installed: the usual default
        let mut m = MimeApps::from_files(vec![file("hm", hm)]);
        m.prefer_for_text("ghost.desktop");
        assert_eq!(
            m.candidates("text/x-rust", &types, &index()).defaults,
            ["nvim.desktop"]
        );
    }

    #[test]
    fn parent_types_are_consulted_after_the_type() {
        let m = MimeApps::from_files(vec![file(
            "f",
            "[Default Applications]\ntext/plain=nvim.desktop;\n",
        )]);
        let types = vec!["text/x-rust".to_string(), "text/plain".to_string()];
        let c = m.candidates("text/x-rust", &types, &index());
        assert_eq!(c.defaults, ["nvim.desktop"]);
        assert!(m.default_app("text/x-rust", &[], &index()).is_none());
    }

    #[test]
    fn with_no_default_the_first_declaring_app_opens_it() {
        let m = MimeApps::default();
        let a = index();
        assert_eq!(m.default_app("text/html", &[], &a).unwrap().id, "zen.desktop");
        assert!(m.default_app("video/mp4", &[], &a).is_none());
    }

    #[test]
    fn cascade_order() {
        let d = Dirs::under(Path::new("/r"));
        let env = |k: &str| match k {
            "XDG_CURRENT_DESKTOP" => Some(OsString::from("GNOME:KDE")),
            "XDG_CONFIG_DIRS" => Some(OsString::from("/etc/xdg")),
            "XDG_DATA_DIRS" => Some(OsString::from("/usr/share")),
            _ => None,
        };
        let p = cascade_paths(&d, &env);
        let names: Vec<String> = p.iter().map(|p| p.display().to_string()).collect();
        assert_eq!(names[0], "/r/home/.config/hecate-mimeapps.list");
        assert_eq!(names[1], "/r/home/.config/gnome-mimeapps.list");
        assert_eq!(names[2], "/r/home/.config/kde-mimeapps.list");
        assert_eq!(names[3], "/r/home/.config/mimeapps.list");
        assert_eq!(names[4], "/etc/xdg/hecate-mimeapps.list");
        assert!(names.contains(&"/r/home/.local/share/applications/mimeapps.list".to_string()));
        assert_eq!(names.last().unwrap(), "/usr/share/applications/mimeapps.list");
    }

    #[test]
    fn writer_round_trip() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        std::fs::create_dir_all(&d.config).unwrap();
        let w = Writer::new(&d);
        assert_eq!(w.path(), d.config.join("hecate-mimeapps.list"));

        w.set_default("image/png", "scry.desktop").unwrap();
        w.set_default("image/png", "gimp.desktop").unwrap();
        w.set_default("image/png", "scry.desktop").unwrap();
        w.add_association("image/png", "mixer.desktop").unwrap();
        w.add_association("image/png", "mixer.desktop").unwrap();
        w.remove_association("image/png", "gwenview.desktop").unwrap();

        let text = std::fs::read_to_string(w.path()).unwrap();
        assert!(
            text.contains("[Default Applications]\nimage/png=scry.desktop;gimp.desktop;\n"),
            "{text}"
        );
        assert!(
            text.contains("[Added Associations]\nimage/png=mixer.desktop;\n"),
            "{text}"
        );
        assert!(
            text.contains("[Removed Associations]\nimage/png=gwenview.desktop;\n"),
            "{text}"
        );

        // Read back through the cascade: the app index decides what is installed.
        let env = |_: &str| None;
        let m = MimeApps::load(&d, &env);
        let c = m.candidates("image/png", &[], &index());
        assert_eq!(c.defaults, ["scry.desktop", "gimp.desktop"]);
        assert!(!c.others.contains(&"gwenview.desktop".to_string()));

        // Making a removed app the default un-removes it.
        w.set_default("image/png", "gwenview.desktop").unwrap();
        let text = std::fs::read_to_string(w.path()).unwrap();
        assert!(!text.contains("[Removed Associations]\nimage/png"), "{text}");
    }

    #[test]
    fn writer_keeps_what_it_does_not_know() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        std::fs::create_dir_all(&d.config).unwrap();
        std::fs::write(
            d.config.join(WRITE_FILE),
            "# mine\n[Default Applications]\nx/y=z.desktop;\n[Other]\na=b\n",
        )
        .unwrap();
        Writer::new(&d).set_default("image/png", "scry.desktop").unwrap();
        let text = std::fs::read_to_string(d.config.join(WRITE_FILE)).unwrap();
        assert!(text.contains("x/y=z.desktop;"));
        assert!(text.contains("[Other]\na=b"));
        assert!(text.contains("image/png=scry.desktop;"));
    }

    #[test]
    fn a_missing_config_dir_is_created_by_the_write() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        Writer::new(&d).add_association("a/b", "c.desktop").unwrap();
        assert!(d.config.join(WRITE_FILE).exists());
    }
}
