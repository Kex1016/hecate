//! Which application opens which type: the three tiers `O` shows, read from every
//! `mimeapps.list` through [`hecate_mimeapps`], which the other apps share.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::PathBuf;

use hecate_mimeapps::XdgDirs;
pub use hecate_mimeapps::{MimeAppsFile, WRITE_FILE, WriteError, Writer};

use super::desktop::{App, AppIndex};
use crate::core::config::Dirs;

/// The files in the order the spec reads them, highest priority first.
pub fn cascade_paths(dirs: &Dirs, env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let config_dirs: Vec<PathBuf> = env("XDG_CONFIG_DIRS")
        .map(|v| std::env::split_paths(&v).collect::<Vec<_>>())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| vec![PathBuf::from("/etc/xdg")]);
    XdgDirs {
        config_home: dirs.config.clone(),
        config_dirs: config_dirs.into_iter().filter(|p| p.is_absolute()).collect(),
        data_home: dirs.data.clone(),
        data_dirs: dirs.data_dirs(env).into_iter().skip(1).collect(),
    }
    .cascade(env)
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
            .filter_map(|p| MimeAppsFile::read(&p))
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
                    .any(|m| f.defaults(m).iter().any(|id| installed(id)))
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
                removed.extend(f.removed(m).iter().cloned());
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
                for id in f.defaults(m) {
                    if installed(id) && !removed.contains(id) && seen.insert(id.clone()) {
                        out.defaults.push(id.clone());
                    }
                }
            }
        }
        for m in &lookups {
            for f in &self.files {
                for id in f.added(m) {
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

#[cfg(test)]
mod tests {
    use std::path::Path;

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

    /// The shared reader and writer, driven with Satchel's directories.
    #[test]
    fn what_is_written_is_what_opens() {
        let t = tempfile::tempdir().unwrap();
        let d = Dirs::under(t.path());
        let w = Writer::new(&d.config);
        w.set_default("image/png", "gimp.desktop").unwrap();
        w.set_default("image/png", "scry.desktop").unwrap();
        w.remove_association("image/png", "gwenview.desktop").unwrap();
        let env = |_: &str| None;
        assert_eq!(cascade_paths(&d, &env)[0], d.config.join(WRITE_FILE));
        let c = MimeApps::load(&d, &env).candidates("image/png", &[], &index());
        assert_eq!(c.defaults, ["scry.desktop", "gimp.desktop"]);
        assert!(!c.others.contains(&"gwenview.desktop".to_string()));
    }
}
