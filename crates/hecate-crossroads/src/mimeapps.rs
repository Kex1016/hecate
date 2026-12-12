//! `mimeapps.list` files: the default apps for a content type, and "always use this", which
//! goes to `~/.config/hecate-mimeapps.list` because Home Manager owns `mimeapps.list`
//! read-only (plan part 8). The spec reads `<desktop>-mimeapps.list` before `mimeapps.list`
//! in each directory, so a choice made there wins over the Nix defaults and leaves them as
//! they are. Satchel's "open with" (F1b) writes the same file.

use std::path::{Path, PathBuf};

pub const FILE: &str = "hecate-mimeapps.list";

pub fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".config")
        })
}

/// Where runtime choices go.
pub fn choices_path() -> PathBuf {
    config_home().join(FILE)
}

/// Every list file, in the spec's order of precedence.
pub fn lists() -> Vec<PathBuf> {
    let mut dirs = vec![config_home()];
    let config_dirs = std::env::var("XDG_CONFIG_DIRS")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/etc/xdg".into());
    dirs.extend(
        config_dirs
            .split(':')
            .filter(|d| !d.is_empty())
            .map(PathBuf::from),
    );
    dirs.extend(
        crate::desktop::data_dirs()
            .into_iter()
            .map(|d| d.join("applications")),
    );
    dirs.into_iter()
        .flat_map(|d| [d.join(FILE), d.join("mimeapps.list")])
        .collect()
}

/// The values of `key` in `group` of one list, split on `;`, without `.desktop`.
pub fn values(text: &str, group: &str, key: &str) -> Vec<String> {
    let header = format!("[{group}]");
    let mut in_group = false;
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_group = line == header;
            continue;
        }
        if !in_group {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if k.trim() == key {
            out.extend(
                v.split(';')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| crate::desktop::bare(s).to_owned()),
            );
        }
    }
    out
}

/// The default apps for `content_type`, best first: every list's `[Default Applications]`,
/// then their `[Added Associations]`.
pub fn defaults_for(content_type: &str) -> Vec<String> {
    let texts: Vec<String> = lists()
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .collect();
    let mut out: Vec<String> = Vec::new();
    for group in ["Default Applications", "Added Associations"] {
        for text in &texts {
            for id in values(text, group, content_type) {
                if !out.contains(&id) {
                    out.push(id);
                }
            }
        }
    }
    out
}

/// `text` with `content_type` set to `app_id` in `[Default Applications]`; every other line
/// is kept as it was.
pub fn with_default(text: &str, content_type: &str, app_id: &str) -> String {
    let value = format!("{content_type}={}.desktop;", crate::desktop::bare(app_id));
    let mut out: Vec<String> = Vec::new();
    let mut in_group = false;
    let mut group_seen = false;
    let mut written = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            if in_group && !written {
                out.push(value.clone());
                written = true;
            }
            in_group = trimmed == "[Default Applications]";
            group_seen |= in_group;
            out.push(line.to_owned());
            continue;
        }
        if in_group
            && let Some((k, _)) = trimmed.split_once('=')
            && k.trim() == content_type
        {
            if !written {
                out.push(value.clone());
                written = true;
            }
            continue;
        }
        out.push(line.to_owned());
    }
    if !written {
        if !group_seen {
            if out.last().is_some_and(|l| !l.trim().is_empty()) {
                out.push(String::new());
            }
            out.push("[Default Applications]".into());
        }
        out.push(value);
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

/// "Always use this": write the choice to [`choices_path`] (atomically).
pub fn set_default(content_type: &str, app_id: &str) -> std::io::Result<()> {
    set_default_in(&choices_path(), content_type, app_id)
}

pub fn set_default_in(path: &Path, content_type: &str, app_id: &str) -> std::io::Result<()> {
    if content_type.is_empty()
        || content_type.contains(['\n', '=', '['])
        || app_id.is_empty()
        || app_id.contains(['\n', ';', '='])
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "bad content type or app id",
        ));
    }
    let old = std::fs::read_to_string(path).unwrap_or_default();
    let new = with_default(&old, content_type, app_id);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("list.crossroads-tmp");
    std::fs::write(&tmp, new)?;
    std::fs::rename(&tmp, path)
}
