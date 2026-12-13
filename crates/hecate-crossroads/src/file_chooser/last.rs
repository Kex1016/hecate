//! The last folder each app's file chooser ended in, so the next one starts there
//! (`$XDG_STATE_HOME/hecate-crossroads/file-chooser.json`, URIs keyed by app id; apps outside
//! a sandbox share the empty id).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::uri;

/// Apps remembered at most; the oldest go first.
const KEEP: usize = 256;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Seen {
    folder: String,
    at: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    apps: BTreeMap<String, Seen>,
}

pub fn default_path() -> Option<PathBuf> {
    crate::restore::default_path().map(|p| p.with_file_name("file-chooser.json"))
}

fn read(path: &Path) -> File {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// The folder `app_id` last ended in, if it still exists.
pub fn get(path: &Path, app_id: &str) -> Option<PathBuf> {
    read(path)
        .apps
        .get(app_id)
        .and_then(|s| uri::to_path(&s.folder))
        .filter(|p| p.is_dir())
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Remember `folder` for `app_id` (written whole through a temporary file, 0600).
pub fn set(path: &Path, app_id: &str, folder: &Path) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let Some(folder) = uri::from_path(folder) else {
        return Ok(());
    };
    let mut file = read(path);
    file.apps.insert(app_id.to_owned(), Seen { folder, at: now() });
    while file.apps.len() > KEEP {
        let oldest = file.apps.iter().min_by_key(|(_, s)| s.at).map(|(k, _)| k.clone());
        match oldest {
            Some(k) => file.apps.remove(&k),
            None => break,
        };
    }
    let dir = path.parent().ok_or_else(|| std::io::Error::other("no parent"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = path.with_extension("json.tmp");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(&serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_per_app() {
        let d = tempfile::tempdir().unwrap();
        let store = d.path().join("state/file-chooser.json");
        let a = d.path().join("a");
        std::fs::create_dir_all(&a).unwrap();
        assert_eq!(get(&store, "app.zen"), None);
        set(&store, "app.zen", &a).unwrap();
        set(&store, "", d.path()).unwrap();
        assert_eq!(get(&store, "app.zen"), Some(a.clone()));
        assert_eq!(get(&store, "").as_deref(), Some(d.path()));
        std::fs::remove_dir(&a).unwrap();
        assert_eq!(
            get(&store, "app.zen"),
            None,
            "a folder that is gone isn't offered"
        );
        for i in 0..(KEEP + 5) {
            set(&store, &format!("app{i}"), d.path()).unwrap();
        }
        assert!(read(&store).apps.len() <= KEEP);
    }
}
