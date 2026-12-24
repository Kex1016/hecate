//! The list of recently opened files: GTK's `recently-used.xbel`, which the file chooser and
//! Satchel read, and the switches GTK and KDE each have for it.

use std::path::{Path, PathBuf};

/// How long GTK can be told to keep an entry, in days; `None` is for ever.
pub const DAYS: [Option<u32>; 6] = [None, Some(1), Some(7), Some(30), Some(90), Some(365)];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recent {
    pub remember: bool,
    pub days: Option<u32>,
    pub count: usize,
}

/// Where the list and its switches are.
#[derive(Debug, Clone)]
pub struct Places {
    pub xbel: PathBuf,
    pub kdeglobals: PathBuf,
    /// The `dconf` command, with what goes before its arguments.
    pub dconf: Vec<String>,
}

/// What GTK reads: whether to remember, and for how many days.
const REMEMBER: &str = "/org/gnome/desktop/privacy/remember-recent-files";
const MAX_AGE: &str = "/org/gnome/desktop/privacy/recent-files-max-age";
/// The section and key KDE reads.
const KDE: (&str, &str) = ("[RecentDocuments]", "UseRecent");

/// An empty list, as GTK writes one.
const EMPTY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0"
      xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks"
      xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info">
</xbel>
"#;

impl Places {
    pub fn session() -> Places {
        let data = std::env::var_os("XDG_DATA_HOME")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".local/share")
            });
        Places {
            xbel: data.join("recently-used.xbel"),
            kdeglobals: crate::config::config_home().join("kdeglobals"),
            dconf: vec!["dconf".into()],
        }
    }
}

fn dconf(at: &Places, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new(&at.dconf[0])
        .args(&at.dconf[1..])
        .args(args)
        .output()
        .map_err(|e| format!("dconf: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(format!("dconf: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// A file that may not be there yet.
fn text(path: &Path) -> Result<String, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// The value of `key` in `section` of an ini file.
fn ini<'a>(text: &'a str, section: &str, key: &str) -> Option<&'a str> {
    text.lines()
        .skip_while(|l| l.trim() != section)
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == key).then(|| v.trim())
        })
}

/// The same file with `key` of `section` set to `value`, and nothing else changed.
fn with(text: &str, section: &str, key: &str, value: &str) -> String {
    let line = format!("{key}={value}");
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    match lines.iter().position(|l| l.trim() == section) {
        Some(head) => {
            let end = lines[head + 1..]
                .iter()
                .position(|l| l.starts_with('['))
                .map_or(lines.len(), |n| head + 1 + n);
            let has = lines[head + 1..end]
                .iter()
                .position(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == key));
            match has {
                Some(n) => lines[head + 1 + n] = line,
                None => lines.insert(head + 1, line),
            }
        }
        None => {
            if lines.last().is_some_and(|l| !l.is_empty()) {
                lines.push(String::new());
            }
            lines.push(section.to_owned());
            lines.push(line);
        }
    }
    lines.join("\n") + "\n"
}

/// Write `body` whole: beside the file, then over it.
fn replace(path: &Path, body: &str, mode: u32) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    let dir = path.parent().ok_or("no directory")?;
    std::fs::create_dir_all(dir).map_err(failed)?;
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".hecate-{}", std::process::id()));
    let new = dir.join(name);
    let _ = std::fs::remove_file(&new);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&new)
        .and_then(|mut f| {
            // the umask has no say over a mode that is being kept
            f.set_permissions(std::fs::Permissions::from_mode(mode))?;
            f.write_all(body.as_bytes())?;
            f.sync_all()
        })
        .and_then(|()| std::fs::rename(&new, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    written.map_err(failed)
}

pub fn read(at: &Places) -> Result<Recent, String> {
    let gtk = dconf(at, &["read", REMEMBER])? != "false";
    let kde = ini(&text(&at.kdeglobals)?, KDE.0, KDE.1) != Some("false");
    // unset, -1 and 0 keep them for ever
    let days = dconf(at, &["read", MAX_AGE])?
        .parse::<i64>()
        .ok()
        .and_then(|d| u32::try_from(d).ok())
        .filter(|d| *d > 0);
    let count = text(&at.xbel)?
        .split("<bookmark")
        .skip(1)
        // `<bookmark:applications>` is inside one
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .count();
    Ok(Recent {
        remember: gtk && kde,
        days,
        count,
    })
}

pub fn set_remember(at: &Places, on: bool) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let value = if on { "true" } else { "false" };
    dconf(at, &["write", REMEMBER, value])?;
    let file = target(&at.kdeglobals);
    let now = text(&file)?;
    // a kdeglobals that Nix links into the store says what it says
    if file.starts_with("/nix/store") {
        let remembers = ini(&now, KDE.0, KDE.1) != Some("false");
        return match remembers {
            _ if remembers == on => Ok(()),
            true => Err("Nix sets kdeglobals, so KDE apps still remember what you open.".into()),
            false => Err("Nix sets kdeglobals, so KDE apps don't remember what you open.".into()),
        };
    }
    let mode = std::fs::metadata(&file).map_or(0o600, |m| m.permissions().mode() & 0o777);
    replace(&file, &with(&now, KDE.0, KDE.1, value), mode)
}

/// The file `path` leads to through its links, so that writing it keeps them. It need not exist.
fn target(path: &Path) -> PathBuf {
    let mut at = path.to_owned();
    for _ in 0..40 {
        let Ok(to) = std::fs::read_link(&at) else {
            break;
        };
        at = at.parent().unwrap_or(Path::new("/")).join(to);
    }
    // the directories on the way may be links too
    let dir = at.parent().and_then(|d| std::fs::canonicalize(d).ok());
    match (dir, at.file_name()) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => at,
    }
}

pub fn set_days(at: &Places, days: Option<u32>) -> Result<(), String> {
    let value = days.map_or("-1".to_owned(), |d| d.to_string());
    dconf(at, &["write", MAX_AGE, &value]).map(|_| ())
}

/// Forget every entry. The files stay, only the list goes.
pub fn clear(at: &Places) -> Result<(), String> {
    replace(&at.xbel, EMPTY, 0o600)
}

/// The value `by` steps from `now` in `values`, which are in order and stop at both ends. A value
/// that isn't one of them steps to its neighbour.
pub fn step<T: Copy + Ord>(values: &[T], now: T, by: i32) -> T {
    let found = match by {
        1.. => values.iter().find(|v| **v > now),
        0 => None,
        _ => values.iter().rev().find(|v| **v < now),
    };
    found.copied().unwrap_or(now)
}

#[cfg(test)]
mod tests;
