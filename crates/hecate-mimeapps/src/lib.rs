//! `mimeapps.list`: which application opens which type, from every file the spec names, and
//! the one file hecate writes. Satchel, Crossroads and the shell's default apps page all go
//! through here, so they agree on what a file says.
//!
//! cakeos writes `~/.config/mimeapps.list` through Home Manager, a read-only link into the Nix
//! store. Choices made at runtime ("always open with", the AppChooser portal, Settings) go to
//! `~/.config/hecate-mimeapps.list` instead: the desktop-specific file the spec reads before
//! `mimeapps.list` when `XDG_CURRENT_DESKTOP` has `hecate` in it. These readers always read it,
//! whatever the variable says.

pub mod ini;

use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ini::{Group, Ini};

/// The file hecate writes, in `$XDG_CONFIG_HOME`.
pub const WRITE_FILE: &str = "hecate-mimeapps.list";
const DEFAULTS: &str = "Default Applications";
const ADDED: &str = "Added Associations";
const REMOVED: &str = "Removed Associations";
/// No list of associations comes near this; anything larger is not read.
const MAX_BYTES: u64 = 1024 * 1024;

type Entries = Vec<(String, Vec<String>)>;

/// One parsed file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MimeAppsFile {
    pub path: PathBuf,
    defaults: Entries,
    added: Entries,
    removed: Entries,
}

impl MimeAppsFile {
    pub fn parse(path: &Path, text: &str) -> MimeAppsFile {
        let ini = Ini::parse(text);
        let read = |g: &str| -> Entries {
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

    /// The file at `path`, if it is a readable regular file of a sane size.
    pub fn read(path: &Path) -> Option<MimeAppsFile> {
        // asked before opening: a pipe by this name would never answer
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return None;
        }
        let text = std::fs::read_to_string(path).ok()?;
        Some(MimeAppsFile::parse(path, &text))
    }

    fn ids<'a>(list: &'a Entries, mime: &str) -> &'a [String] {
        list.iter()
            .find(|(m, _)| m == mime)
            .map(|(_, v)| v.as_slice())
            .unwrap_or(&[])
    }

    /// The desktop ids of `mime` in `[Default Applications]`, first choice first.
    pub fn defaults(&self, mime: &str) -> &[String] {
        Self::ids(&self.defaults, mime)
    }

    /// `[Added Associations]`.
    pub fn added(&self, mime: &str) -> &[String] {
        Self::ids(&self.added, mime)
    }

    /// `[Removed Associations]`.
    pub fn removed(&self, mime: &str) -> &[String] {
        Self::ids(&self.removed, mime)
    }

    /// Every type `[Default Applications]` names.
    pub fn default_types(&self) -> impl Iterator<Item = &str> {
        self.defaults.iter().map(|(m, _)| m.as_str())
    }
}

/// A directory from `key`, as the XDG spec reads one: an empty or relative value is no value.
fn dir_from(env: &dyn Fn(&str) -> Option<OsString>, key: &str) -> Option<PathBuf> {
    env(key).map(PathBuf::from).filter(|p| p.is_absolute())
}

fn dirs_from(env: &dyn Fn(&str) -> Option<OsString>, key: &str, unset: &str) -> Vec<PathBuf> {
    let value = env(key).filter(|v| !v.is_empty()).unwrap_or_else(|| unset.into());
    std::env::split_paths(&value)
        .filter(|p| p.is_absolute())
        .collect()
}

/// The XDG directories the files live in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XdgDirs {
    /// `$XDG_CONFIG_HOME`, where [`WRITE_FILE`] is.
    pub config_home: PathBuf,
    pub config_dirs: Vec<PathBuf>,
    pub data_home: PathBuf,
    pub data_dirs: Vec<PathBuf>,
}

impl XdgDirs {
    pub fn from_env(env: &dyn Fn(&str) -> Option<OsString>) -> XdgDirs {
        let home = env("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into());
        XdgDirs {
            config_home: dir_from(env, "XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")),
            config_dirs: dirs_from(env, "XDG_CONFIG_DIRS", "/etc/xdg"),
            data_home: dir_from(env, "XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share")),
            data_dirs: dirs_from(env, "XDG_DATA_DIRS", "/usr/local/share:/usr/share"),
        }
    }

    /// The files in the order the spec reads them, highest priority first. `env` gives
    /// `XDG_CURRENT_DESKTOP`; hecate's own file is read whatever it says.
    pub fn cascade(&self, env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
        let mut desktops: Vec<String> = vec!["hecate".into()];
        if let Some(cur) = env("XDG_CURRENT_DESKTOP") {
            for d in cur.to_string_lossy().split(':') {
                let d = d.to_ascii_lowercase();
                if !d.is_empty() && !desktops.contains(&d) {
                    desktops.push(d);
                }
            }
        }
        let mut roots: Vec<PathBuf> = vec![self.config_home.clone()];
        roots.extend(self.config_dirs.iter().cloned());
        roots.push(self.data_home.join("applications"));
        roots.extend(self.data_dirs.iter().map(|d| d.join("applications")));
        let mut out = Vec::new();
        for root in roots {
            for d in &desktops {
                out.push(root.join(format!("{d}-mimeapps.list")));
            }
            out.push(root.join("mimeapps.list"));
        }
        out
    }

    /// Every file of the cascade that exists, in its order.
    pub fn load(&self, env: &dyn Fn(&str) -> Option<OsString>) -> Vec<MimeAppsFile> {
        self.cascade(env)
            .iter()
            .filter_map(|p| MimeAppsFile::read(p))
            .collect()
    }
}

/// The apps set up for `mime`, best first: every file's `[Default Applications]`, then their
/// `[Added Associations]`, without what any file removes.
pub fn configured(files: &[MimeAppsFile], mime: &str) -> Vec<String> {
    let removed: Vec<&String> = files.iter().flat_map(|f| f.removed(mime)).collect();
    let mut out: Vec<String> = Vec::new();
    let defaults = files.iter().flat_map(|f| f.defaults(mime));
    let added = files.iter().flat_map(|f| f.added(mime));
    for id in defaults.chain(added) {
        if !removed.contains(&id) && !out.contains(id) {
            out.push(id.clone());
        }
    }
    out
}

#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("bad content type or app id")]
    Invalid,
    #[error("{0} is set by your Nix config")]
    Managed(PathBuf),
}

/// Edits [`WRITE_FILE`], keeping every line it does not change.
pub struct Writer {
    path: PathBuf,
    store: PathBuf,
}

/// The open file, for [`Writer::edit`].
pub struct Choices(Ini);

fn check(mime: &str, id: &str) -> Result<(), WriteError> {
    let bad_type = mime.is_empty() || mime.contains(['\n', '\r', '=', '[']);
    let bad_id = id.is_empty() || id.contains(['\n', '\r', ';', '=']);
    if bad_type || bad_id {
        Err(WriteError::Invalid)
    } else {
        Ok(())
    }
}

fn join(ids: &[String]) -> String {
    let mut s = ids.join(";");
    s.push(';');
    s
}

fn without(value: &str, id: &str) -> Vec<String> {
    ini::list(value).into_iter().filter(|x| x != id).collect()
}

/// Takes `id` off the type's list, and the line with it when nothing is left.
fn strike(group: &mut Group, mime: &str, id: &str) {
    if let Some(v) = group.get(mime) {
        let left = without(v, id);
        if left.is_empty() {
            group.remove(mime);
        } else {
            group.set(mime, join(&left));
        }
    }
}

impl Choices {
    /// The group, only if the file already has it: looking must not add one.
    fn existing(&mut self, name: &str) -> Option<&mut Group> {
        self.0.groups.iter_mut().find(|g| g.name == name)
    }

    /// Makes `id` the first default for `mime`, keeping the others after it.
    pub fn set_default(&mut self, mime: &str, id: &str) -> Result<(), WriteError> {
        check(mime, id)?;
        let g = self.0.group_mut(DEFAULTS);
        let mut ids = vec![id.to_string()];
        ids.extend(g.get(mime).map(|v| without(v, id)).unwrap_or_default());
        g.set(mime, join(&ids));
        // The app can't be both default and removed.
        if let Some(removed) = self.existing(REMOVED) {
            strike(removed, mime, id);
        }
        Ok(())
    }

    /// Drops this file's defaults for `mime`, so that the files below it decide again.
    pub fn clear_default(&mut self, mime: &str) {
        if let Some(defaults) = self.existing(DEFAULTS) {
            defaults.remove(mime);
        }
    }

    /// Adds `id` to the apps offered for `mime`.
    pub fn add_association(&mut self, mime: &str, id: &str) -> Result<(), WriteError> {
        check(mime, id)?;
        let g = self.0.group_mut(ADDED);
        let mut ids = g.get(mime).map(ini::list).unwrap_or_default();
        if !ids.iter().any(|x| x == id) {
            ids.push(id.to_string());
        }
        g.set(mime, join(&ids));
        Ok(())
    }

    /// Stops offering `id` for `mime`.
    pub fn remove_association(&mut self, mime: &str, id: &str) -> Result<(), WriteError> {
        check(mime, id)?;
        if let Some(added) = self.existing(ADDED) {
            strike(added, mime, id);
        }
        let r = self.0.group_mut(REMOVED);
        let mut ids = r.get(mime).map(ini::list).unwrap_or_default();
        if !ids.iter().any(|x| x == id) {
            ids.push(id.to_string());
        }
        r.set(mime, join(&ids));
        Ok(())
    }
}

impl Writer {
    pub fn new(config_home: &Path) -> Writer {
        Writer {
            path: config_home.join(WRITE_FILE),
            store: "/nix/store".into(),
        }
    }

    /// For tests: what counts as the Nix store.
    pub fn store(mut self, store: &Path) -> Writer {
        self.store = store.to_path_buf();
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn target(&self) -> Result<PathBuf, WriteError> {
        write_target(&self.path, &self.store)
    }

    /// Whether the Nix config owns the file, so that nothing can be written to it.
    pub fn managed(&self) -> bool {
        matches!(self.target(), Err(WriteError::Managed(_)))
    }

    /// Reads the file, lets `change` edit it and writes it back, once.
    pub fn edit(
        &self,
        change: impl FnOnce(&mut Choices) -> Result<(), WriteError>,
    ) -> Result<(), WriteError> {
        let target = self.target()?;
        let io = |source| WriteError::Io {
            path: self.path.clone(),
            source,
        };
        let ini = match std::fs::read_to_string(&target) {
            Ok(t) => Ini::parse(&t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ini::default(),
            Err(e) => return Err(io(e)),
        };
        let mut choices = Choices(ini);
        change(&mut choices)?;
        write_atomic(&target, choices.0.write().as_bytes()).map_err(io)
    }

    /// "Always open with": [`Choices::set_default`] on its own.
    pub fn set_default(&self, mime: &str, id: &str) -> Result<(), WriteError> {
        self.edit(|c| c.set_default(mime, id))
    }

    /// [`Choices::add_association`] on its own.
    pub fn add_association(&self, mime: &str, id: &str) -> Result<(), WriteError> {
        self.edit(|c| c.add_association(mime, id))
    }

    /// [`Choices::remove_association`] on its own.
    pub fn remove_association(&self, mime: &str, id: &str) -> Result<(), WriteError> {
        self.edit(|c| c.remove_association(mime, id))
    }
}

/// Whether `path` is, or leads to, a file in `store`.
pub fn in_store(path: &Path, store: &Path) -> bool {
    let store = std::fs::canonicalize(store).unwrap_or_else(|_| store.to_path_buf());
    std::fs::canonicalize(path).is_ok_and(|p| p.starts_with(store))
}

/// Where a write to `path` goes: through a link to the file behind it, never over a link into
/// the store (Home Manager would refuse to activate over the file left there).
pub fn write_target(path: &Path, store: &Path) -> Result<PathBuf, WriteError> {
    if in_store(path, store) {
        return Err(WriteError::Managed(path.to_path_buf()));
    }
    Ok(std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
}

/// Writes a temporary file beside `path` and renames it over, so a reader sees the old file or
/// the new one.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".tmp{}-{n}", std::process::id()));
    let tmp = path.with_file_name(name);
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests;
