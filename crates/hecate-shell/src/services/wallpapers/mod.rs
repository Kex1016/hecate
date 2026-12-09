//! The wallpaper folder (`Wallpapers.qml`): what is in it, in which order, and setting one.
//! The picker (`panels/wallpapers`) draws it; the `wallpapers` and `wallpaperSelector` targets
//! and the binds use it with the picker closed.
//!
//! One folder, `<pictures>/Wallpapers` (`XDG_PICTURES_DIR`, else `~/Pictures`), its pictures
//! only (the grid never showed folders). Sorting is `wallpaperSelector.sortMode`: name, time
//! or size, each either way, or "custom", the order you dragged them into, kept per folder in
//! `wallpaper_order.json` beside the config (files it doesn't list come after, newest first).
//! Setting a picture writes `background.wallpaperPath`, or with "per monitor" on, that
//! monitor's entry in `background.monitorWallpapers`. Nothing is recoloured: the palette never
//! follows the picture. The dithered copies are `panels/widgets/wallpaper.rs`'s.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

/// What the folder shows (`Wallpapers.extensions`).
pub const EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp", "avif", "bmp", "svg"];

/// The sort modes, in the order the picker offers them.
pub const SORT_MODES: &[&str] = &[
    "custom", "name", "name_rev", "time", "time_rev", "size", "size_rev",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub path: String,
    pub size: u64,
    /// Seconds since the epoch.
    pub modified: i64,
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

/// `XDG_PICTURES_DIR` from `user-dirs.dirs`, else `~/Pictures` (`Directories.pictures`).
pub fn pictures_dir() -> PathBuf {
    let file = crate::config::config_home().join("user-dirs.dirs");
    if let Ok(text) = std::fs::read_to_string(file)
        && let Some(p) = user_dir(&text, "XDG_PICTURES_DIR", &home())
    {
        return p;
    }
    home().join("Pictures")
}

/// One entry of `user-dirs.dirs` (`XDG_PICTURES_DIR="$HOME/Pictures"`).
pub fn user_dir(text: &str, key: &str, home: &Path) -> Option<PathBuf> {
    text.lines().find_map(|line| {
        let line = line.trim();
        let value = line.strip_prefix(key)?.trim_start().strip_prefix('=')?.trim();
        let value = value.trim_matches('"');
        let path = match value.strip_prefix("$HOME") {
            Some(rest) => home.join(rest.trim_start_matches('/')),
            None if value.starts_with('/') => PathBuf::from(value),
            None => return None,
        };
        Some(path)
    })
}

/// The one folder the picker shows.
pub fn folder() -> PathBuf {
    pictures_dir().join("Wallpapers")
}

/// The pictures in `dir`, unsorted.
pub fn list(dir: &Path) -> Vec<Item> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return vec![];
    };
    entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let ext = path.extension()?.to_string_lossy().to_lowercase();
            if !EXTENSIONS.contains(&ext.as_str()) {
                return None;
            }
            let meta = std::fs::metadata(&path).ok().filter(|m| m.is_file())?;
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            Some(Item {
                name,
                path: path.to_string_lossy().into_owned(),
                size: meta.len(),
                modified,
            })
        })
        .collect()
}

/// `localeCompare(..., { numeric: true, sensitivity: "base" })`, near enough: case folded, digit
/// runs compared as numbers.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (na, nb) = (take(&mut a), take(&mut b));
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                let o = x.to_lowercase().cmp(y.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// `Wallpapers.sortItems` (folders left out). `custom` is the saved order for the folder.
pub fn sort(items: &[Item], mode: &str, custom: &[String]) -> Vec<Item> {
    let mut out = items.to_vec();
    let newest = |a: &Item, b: &Item| b.modified.cmp(&a.modified);
    match mode {
        "custom" => {
            let at = |i: &Item| custom.iter().position(|n| *n == i.name);
            out.sort_by(|a, b| match (at(a), at(b)) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => newest(a, b),
            });
        }
        "name" => out.sort_by(|a, b| natural(&a.name, &b.name)),
        "name_rev" => out.sort_by(|a, b| natural(&b.name, &a.name)),
        "time" => out.sort_by(newest),
        "time_rev" => out.sort_by_key(|i| i.modified),
        "size" => out.sort_by_key(|i| std::cmp::Reverse(i.size)),
        "size_rev" => out.sort_by_key(|i| i.size),
        _ => {}
    }
    out
}

/// `applyFilter`'s mode: "custom" when asked for, or when none is set and the folder has an
/// order.
pub fn effective_mode<'a>(mode: &'a str, custom: &[String]) -> &'a str {
    if mode == "custom" || (mode.is_empty() && !custom.is_empty()) {
        "custom"
    } else {
        mode
    }
}

/// `wallpaper_order.json`, beside the config file.
pub fn order_path() -> PathBuf {
    let config = crate::config::path();
    config.parent().map_or_else(
        || PathBuf::from("wallpaper_order.json"),
        |d| d.join("wallpaper_order.json"),
    )
}

/// The saved orders: folder (no trailing slash) to file names.
pub fn load_order(path: &Path) -> Map<String, Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default()
}

/// The order saved for `dir` (`orderMap[dir] || orderMap[dir + "/"]`).
pub fn order_for(map: &Map<String, Value>, dir: &str) -> Vec<String> {
    let dir = dir.trim_end_matches('/');
    map.get(dir)
        .or_else(|| map.get(&format!("{dir}/")))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

/// Write the orders (two-space JSON, as `JSON.stringify(map, null, 2)`), through a temp file.
pub fn save_order(path: &Path, map: &Map<String, Value>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(&Value::Object(map.clone())).unwrap_or_default();
    std::fs::write(&tmp, format!("{text}\n"))?;
    std::fs::rename(tmp, path)
}

/// `moveWallpaper`: the list with one moved, or `None` for indices out of range.
pub fn moved(list: &[Item], from: usize, to: usize) -> Option<Vec<Item>> {
    if from >= list.len() || to >= list.len() || from == to {
        return None;
    }
    let mut out = list.to_vec();
    let it = out.remove(from);
    out.insert(to, it);
    Some(out)
}

/// A monitor's own picture, or "" when it shows the main one.
pub fn monitor_wallpaper(entries: &[Value], monitor: &str) -> String {
    entries
        .iter()
        .find(|e| e.get("monitor").and_then(Value::as_str) == Some(monitor))
        .and_then(|e| e.get("path").and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned()
}

/// `setMonitorWallpaper`: the entries with `monitor`'s replaced ("" takes it out).
pub fn with_monitor(entries: &[Value], monitor: &str, path: &str) -> Vec<Value> {
    let mut rest: Vec<Value> = entries
        .iter()
        .filter(|e| e.get("monitor").and_then(Value::as_str) != Some(monitor))
        .cloned()
        .collect();
    if !path.is_empty() {
        rest.push(json!({ "monitor": monitor, "path": path }));
    }
    rest
}

/// A random picture, not `exclude` when there is another (`getRandomWallpaperPath`).
pub fn random<'a>(items: &'a [Item], exclude: &str, seed: u64) -> Option<&'a Item> {
    let others: Vec<&Item> = items.iter().filter(|i| i.path != exclude).collect();
    let pool: Vec<&Item> = if others.is_empty() {
        items.iter().collect()
    } else {
        others
    };
    if pool.is_empty() {
        return None;
    }
    Some(pool[(seed % pool.len() as u64) as usize])
}

/// A seed for [`random`].
pub fn seed() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    h.finish()
}

/// Set `path` as the main wallpaper (`Wallpapers.apply`). An empty path does nothing, as in
/// the QML: it would clear the wallpaper (R5 #11).
pub fn apply(path: &str) {
    if path.is_empty() {
        return;
    }
    crate::panels::common::set_config("background.wallpaperPath", Value::String(path.to_owned()));
}

/// Give `monitor` its own picture ("" puts it back on the main one).
pub fn apply_to_monitor(config: &crate::config::Config, monitor: &str, path: &str) {
    let entries = with_monitor(&config.background.monitor_wallpapers, monitor, path);
    crate::panels::common::set_config("background.monitorWallpapers", Value::Array(entries));
}

#[cfg(test)]
mod tests;
