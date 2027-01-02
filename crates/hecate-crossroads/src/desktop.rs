//! Desktop entries: an app id's name, icon and whether it is D-Bus activatable.

use std::path::PathBuf;

/// What the dialogs and notifications need from an app's `.desktop` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    /// The desktop file id without `.desktop`.
    pub id: String,
    pub name: String,
    pub icon: String,
    pub comment: String,
    pub dbus_activatable: bool,
}

/// `$XDG_DATA_HOME`, then `$XDG_DATA_DIRS`, as the spec orders them.
pub fn data_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("XDG_DATA_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".local/share")
        });
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    std::iter::once(home)
        .chain(dirs.split(':').filter(|d| !d.is_empty()).map(PathBuf::from))
        .collect()
}

/// The id without a `.desktop` suffix.
pub fn bare(id: &str) -> &str {
    id.strip_suffix(".desktop").unwrap_or(id)
}

/// Find `id`'s desktop file (`org.kde.okular` or `org.kde.okular.desktop`). An id with
/// dashes may live in a subdirectory (`kde-foo` as `kde/foo.desktop`), as the spec allows.
pub fn find(id: &str) -> Option<Entry> {
    let id = bare(id);
    if id.is_empty() || id.contains("..") || id.starts_with('/') {
        return None;
    }
    let mut names = vec![format!("{id}.desktop")];
    if let Some((dir, rest)) = id.split_once('-') {
        names.push(format!("{dir}/{rest}.desktop"));
    }
    for dir in data_dirs() {
        for name in &names {
            let path = dir.join("applications").join(name);
            if let Ok(text) = std::fs::read_to_string(&path) {
                return parse(&text, id);
            }
        }
    }
    None
}

/// The `[Desktop Entry]` group's unlocalised keys. `None` when the file has no such group or
/// is `Hidden`.
pub fn parse(text: &str, id: &str) -> Option<Entry> {
    let mut entry = Entry {
        id: id.to_owned(),
        ..Entry::default()
    };
    let mut in_group = false;
    let mut seen = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_group = line == "[Desktop Entry]";
            seen |= in_group;
            continue;
        }
        if !in_group || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        // escapes undone, and on one line still: these go into dialogs
        let text = || hecate_mimeapps::ini::unescape(value).replace(char::is_control, " ");
        match key {
            "Name" => entry.name = text(),
            "Icon" => entry.icon = text(),
            "Comment" => entry.comment = text(),
            "GenericName" if entry.comment.is_empty() => entry.comment = text(),
            "DBusActivatable" => entry.dbus_activatable = value == "true",
            "Hidden" if value == "true" => return None,
            _ => {}
        }
    }
    seen.then_some(entry)
}

/// A name to show for `app_id`: its desktop file's `Name`, else the id, else "a program".
pub fn display_name(app_id: &str) -> String {
    if app_id.is_empty() {
        return "a program".into();
    }
    find(app_id)
        .map(|e| e.name)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| app_id.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_in_an_entry_are_undone() {
        let e = parse("[Desktop Entry]\nName=A\\sB\nComment=one\\\\two\n", "x").unwrap();
        assert_eq!((e.name.as_str(), e.comment.as_str()), ("A B", "one\\two"));
    }
}
