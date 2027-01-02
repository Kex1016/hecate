//! The shell's config: the QML shell's JSON file, read with serde.
//!
//! - [`path`]: `$HECATE_SHELL_CONFIG`, else `$XDG_CONFIG_HOME/illogical-impulse/config.json`
//!   (Config.qml's `Directories.shellConfigPath`).
//! - [`Store::load`] is lenient like Config.qml: a missing file is the defaults, a key of the
//!   wrong type falls back to its default with a warning, and nothing else is lost.
//! - [`Store::set`] follows Config.qml's `setNestedValue` (dotted keys, `"true"`/numbers in
//!   strings become JSON values) and replaces the file whole (a new one renamed over it).
//! - [`watch`] reloads when the file changes on disk, from either shell.

pub mod schema;
pub mod watch;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub use schema::{Config, TERMINAL};
use serde_json::{Map, Value};

/// Environment variable naming another config file (tests, demo mode).
pub const PATH_ENV: &str = "HECATE_SHELL_CONFIG";

/// Where the config lives.
pub fn path() -> PathBuf {
    if let Some(p) = std::env::var_os(PATH_ENV).filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    config_home().join("illogical-impulse").join("config.json")
}

pub fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".config")
        })
}

/// A key that didn't fit the schema and was left at its default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    /// Dotted path, e.g. `bar.workspaces.shown`.
    pub key: String,
    pub message: String,
}

impl std::fmt::Display for Warning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {} (using the default)", self.key, self.message)
    }
}

/// The file as read: its raw JSON (what gets written back) and the typed view of it.
#[derive(Debug, Clone)]
pub struct Store {
    path: PathBuf,
    /// The file's JSON exactly as read, plus what `set` changed. Written back as it is, so
    /// keys this version doesn't know (or got wrong) are never lost.
    raw: Value,
    config: Arc<Config>,
    warnings: Vec<Warning>,
}

impl Store {
    /// The defaults, for a path that is never read (demo mode).
    pub fn defaults(path: PathBuf) -> Store {
        Store {
            path,
            raw: Value::Object(Map::new()),
            config: Arc::new(Config::default()),
            warnings: Vec::new(),
        }
    }

    /// Read `path`. A missing file gives the defaults; an unreadable or broken one is an error
    /// (the caller keeps what it had).
    pub fn load(path: &Path) -> anyhow::Result<Store> {
        let raw = match std::fs::read(path) {
            // an editor or a crash mid-write leaves this: taking it for the defaults would let
            // the next `set` replace the user's file with its one key
            Ok(bytes) if bytes.iter().all(u8::is_ascii_whitespace) => {
                return Err(anyhow::anyhow!(
                    "{}: the file is empty (delete it to start from the defaults)",
                    path.display()
                ));
            }
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Object(Map::new()),
            Err(e) => return Err(anyhow::anyhow!("{}: {e}", path.display())),
        };
        Ok(Store::from_value(path.to_owned(), raw))
    }

    /// Type `raw`, dropping (for the typed view only) every key that doesn't fit.
    pub fn from_value(path: PathBuf, raw: Value) -> Store {
        let (config, warnings) = parse_lenient(&raw);
        Store {
            path,
            raw,
            config: Arc::new(config),
            warnings,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn config(&self) -> &Arc<Config> {
        &self.config
    }

    pub fn raw(&self) -> &Value {
        &self.raw
    }

    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// Read a dotted key from the file, or from the defaults when the file doesn't have it.
    pub fn get(&self, key: &str) -> Option<Value> {
        lookup(&self.raw, key).cloned().or_else(|| {
            let defaults = serde_json::to_value(&*self.config).ok()?;
            lookup(&defaults, key).cloned()
        })
    }

    /// Set a dotted key like Config.qml's `setNestedValue` and write the file. A string that
    /// reads as `true`, `false` or a number is stored as that value.
    pub fn set(&mut self, key: &str, value: Value) -> anyhow::Result<()> {
        self.set_exact(key, coerce(value))
    }

    /// [`Store::set`] for a caller that knows the type: a string stays one, whatever it reads as.
    pub fn set_exact(&mut self, key: &str, value: Value) -> anyhow::Result<()> {
        let keys: Vec<&str> = key.split('.').collect();
        if keys.iter().any(|k| k.is_empty()) {
            anyhow::bail!("bad key {key:?}");
        }
        let mut obj = &mut self.raw;
        for k in &keys[..keys.len() - 1] {
            let map = as_object(obj);
            let next = map
                .entry(k.to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if !next.is_object() {
                *next = Value::Object(Map::new());
            }
            obj = next;
        }
        as_object(obj).insert(keys[keys.len() - 1].to_owned(), value);
        let (config, warnings) = parse_lenient(&self.raw);
        self.config = Arc::new(config);
        self.warnings = warnings;
        self.write()
    }

    /// The text written to the file, in the shape Qt's `QJsonDocument::Indented` gives it
    /// (what Quickshell's JsonAdapter writes): keys sorted, four-space indent, empty arrays
    /// and objects split over two lines, a final newline. A file the QML shell wrote comes
    /// back byte for byte when nothing changed.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        qt_indented(&self.raw, 0, &mut text);
        text.push('\n');
        text
    }

    /// Write the file whole: a new one beside it, renamed over it, so a reader never sees half
    /// of it. A symlink is written through and stays a link, and the file keeps its mode.
    pub fn write(&self) -> anyhow::Result<()> {
        replace(&self.path, self.to_text().as_bytes())
            .map_err(|e| anyhow::anyhow!("{}: {e}", self.path.display()))
    }
}

/// Write a file whole: a new one beside it, renamed over it. A link is written through and stays one,
/// and the file keeps its mode. A read-only file is refused.
pub(crate) fn replace(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    static NEXT: AtomicU64 = AtomicU64::new(0);

    let target = std::fs::canonicalize(path).unwrap_or_else(|_| {
        // a link to a file that isn't there yet
        match std::fs::read_link(path) {
            Ok(to) => path.parent().unwrap_or(Path::new("")).join(to),
            Err(_) => path.to_owned(),
        }
    });
    let dir = target.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let old = std::fs::metadata(&target).ok().map(|m| m.permissions());
    if old.as_ref().is_some_and(std::fs::Permissions::readonly) {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    let mut name = std::ffi::OsString::from(".");
    name.push(target.file_name().unwrap_or_default());
    name.push(format!(
        ".{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp = dir.join(name);
    let written = (|| {
        // private until it has the old file's mode: the file can hold a token
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(if old.is_some() { 0o600 } else { 0o644 })
            .open(&tmp)?;
        if let Some(mode) = old {
            file.set_permissions(mode)?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&tmp, &target)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

fn qt_indented(v: &Value, depth: usize, out: &mut String) {
    let pad = |n: usize, out: &mut String| out.extend(std::iter::repeat_n("    ", n));
    match v {
        Value::Object(map) => {
            out.push_str("{\n");
            for (i, (k, v)) in map.iter().enumerate() {
                pad(depth + 1, out);
                out.push_str(&Value::String(k.clone()).to_string());
                out.push_str(": ");
                qt_indented(v, depth + 1, out);
                out.push_str(if i + 1 < map.len() { ",\n" } else { "\n" });
            }
            pad(depth, out);
            out.push('}');
        }
        Value::Array(items) => {
            out.push_str("[\n");
            for (i, v) in items.iter().enumerate() {
                pad(depth + 1, out);
                qt_indented(v, depth + 1, out);
                out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
            }
            pad(depth, out);
            out.push(']');
        }
        // Qt keeps every number as a double and writes a whole one without the point
        Value::Number(n) if n.is_f64() => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 9e15 => out.push_str(&(f as i64).to_string()),
            _ => out.push_str(&n.to_string()),
        },
        scalar => out.push_str(&scalar.to_string()),
    }
}

fn as_object(v: &mut Value) -> &mut Map<String, Value> {
    if !v.is_object() {
        *v = Value::Object(Map::new());
    }
    v.as_object_mut().expect("just made an object")
}

fn lookup<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    key.split('.').try_fold(v, |v, k| v.as_object()?.get(k))
}

/// Config.qml's string conversion: `"true"`, `"false"` and numbers become JSON values.
fn coerce(value: Value) -> Value {
    let Value::String(s) = &value else {
        return value;
    };
    let t = s.trim();
    if (t == "true" || t == "false" || (!t.is_empty() && t.parse::<f64>().is_ok()))
        && let Ok(v) = serde_json::from_str::<Value>(t)
    {
        return v;
    }
    value
}

/// Type `raw`; every key that doesn't fit is taken out (of a copy) and reported, then typing
/// is tried again, so one bad key costs only itself.
pub fn parse_lenient(raw: &Value) -> (Config, Vec<Warning>) {
    let mut value = raw.clone();
    if !value.is_object() {
        return (
            Config::default(),
            vec![Warning {
                key: "(file)".into(),
                message: "not a JSON object".into(),
            }],
        );
    }
    let mut warnings = Vec::new();
    // Each round removes at least one value, so this ends; the cap is a guard.
    for _ in 0..256 {
        match serde_path_to_error::deserialize::<_, Config>(&value) {
            Ok(config) => return (config, warnings),
            Err(err) => {
                let segments = segments(err.path());
                let message = err.inner().to_string();
                let key = if segments.is_empty() {
                    "(file)".to_owned()
                } else {
                    segments.join(".")
                };
                warnings.push(Warning { key, message });
                if !remove(&mut value, &segments) {
                    break;
                }
            }
        }
    }
    (Config::default(), warnings)
}

fn segments(path: &serde_path_to_error::Path) -> Vec<String> {
    use serde_path_to_error::Segment;
    path.iter()
        .filter_map(|s| match s {
            Segment::Map { key } => Some(key.clone()),
            Segment::Seq { index } => Some(index.to_string()),
            Segment::Enum { variant } => Some(variant.clone()),
            Segment::Unknown => None,
        })
        .collect()
}

/// Remove the value at `segments`; when the path ends above a leaf (a flattened struct's
/// error can point at its parent), the deepest existing value goes.
fn remove(value: &mut Value, segments: &[String]) -> bool {
    let Some((last, parents)) = segments.split_last() else {
        return false;
    };
    let mut v = value;
    for s in parents {
        let next = match v {
            Value::Object(m) => m.get_mut(s),
            Value::Array(a) => s.parse::<usize>().ok().and_then(|i| a.get_mut(i)),
            _ => None,
        };
        match next {
            Some(n) => v = n,
            None => return false,
        }
    }
    match v {
        Value::Object(m) => m.remove(last).is_some(),
        Value::Array(a) => match last.parse::<usize>() {
            Ok(i) if i < a.len() => {
                a.remove(i);
                true
            }
            _ => false,
        },
        _ => false,
    }
}

/// The JSON Schema of the file, for `hecate-shell config schema`.
pub fn json_schema() -> Value {
    serde_json::to_value(schemars::schema_for!(Config)).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests;
