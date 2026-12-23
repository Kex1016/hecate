//! `~/.config/hecate/keybinds.toml`: the binds set here. The Home Manager module includes it
//! after `shell.toml`. It is a file of its own so that going back to a system whose hecate
//! doesn't know what is in it (`"none"`) leaves it unread instead of breaking the whole config.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::panels::keys::binds::{Combo, Edits};
use crate::panels::settings::hecate;

pub const NAME: &str = "keybinds.toml";
const HEAD: &str =
    "# Written by the shell's keybinds page (settings, keybinds). Edit there, or delete this file.\n";

pub fn path() -> PathBuf {
    hecate::dir().join(NAME)
}

fn table(path: &Path) -> Result<BTreeMap<String, Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map_err(|e| format!("{NAME}: {}", e.message())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(format!("{NAME}: {e}")),
    }
}

/// The binds in the file; none when there is no file.
pub fn read(path: &Path) -> Result<Edits, String> {
    let mut all = table(path)?;
    let binds: BTreeMap<String, Value> = match all.remove("binds") {
        Some(b) => serde_json::from_value(b).map_err(|e| format!("{NAME}: {e}"))?,
        None => BTreeMap::new(),
    };
    Ok(binds
        .into_iter()
        .map(|(keys, value)| (Combo::parse(&keys), (keys, value)))
        .collect())
}

/// Puts `edits` in the file, whole or not at all, and leaves what else is in it. A file that
/// can't be read is left alone.
pub fn write(path: &Path, edits: &Edits) -> Result<(), String> {
    let mut all = table(path)?;
    let binds: BTreeMap<&String, &Value> = edits.values().map(|(k, v)| (k, v)).collect();
    all.insert(
        "binds".into(),
        serde_json::to_value(binds).map_err(|e| e.to_string())?,
    );
    let text = toml::to_string(&all).map_err(|e| e.to_string())?;
    // a link is followed: what it points at is the file
    let path = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let new = path.with_file_name(".keybinds.new");
    let put = || -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut f = std::fs::File::create(&new)?;
        f.write_all(HEAD.as_bytes())?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&new, &path)
    };
    put().map_err(|e| format!("{}: {e}", path.display()))
}
