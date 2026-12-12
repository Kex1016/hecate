//! Reliquary's store: `$XDG_STATE_HOME/hecate/clipboard/`, one file per kept type of an entry
//! plus `index.json`, all readable by the user only (the directory 0700, the files 0600).
//!
//! No Wayland and no async in here: the service decides what to keep, this keeps it. The
//! index is rewritten whole after each change (temp file, then rename), so a crash leaves
//! either the old index or the new one, and a blob with no index entry (a crash between the
//! two) is deleted on the next start.

use std::collections::HashSet;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const INDEX: &str = "index.json";
const VERSION: u32 = 1;
const DAY_MS: u64 = 86_400_000;

/// What an entry is, which decides how it is shown and which type is its primary one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    /// `text/uri-list`: files copied in a file manager.
    Uris,
    Image,
}

/// One kept type of an entry (`text/plain;charset=utf-8`, `image/png`, ...).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub mime: String,
    /// File name inside the store directory.
    pub file: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    pub kind: Kind,
    /// Milliseconds since the epoch of the copy (a repeated copy moves it to the new time).
    pub time: u64,
    pub pinned: bool,
    /// MD5 of the primary part: the same content copied again is the same entry.
    pub hash: String,
    /// A line for lists: the start of the text, the file names, or the image's size.
    pub preview: String,
    /// The primary part first.
    pub parts: Vec<Part>,
    /// Width and height of an image entry.
    #[serde(default)]
    pub dimensions: Option<(u32, u32)>,
}

impl Entry {
    pub fn primary(&self) -> &Part {
        &self.parts[0]
    }
}

/// What the service hands in for a new copy.
#[derive(Debug, Clone)]
pub struct Copy {
    pub kind: Kind,
    pub time: u64,
    pub preview: String,
    pub dimensions: Option<(u32, u32)>,
    /// `(mime, bytes)`, the primary one first.
    pub parts: Vec<(String, Vec<u8>)>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Index {
    version: u32,
    next_id: u64,
    entries: Vec<Entry>,
}

/// Where the limits cut: `clipboard.max` and `clipboard.days`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Unpinned entries kept.
    pub max: usize,
    /// Days an unpinned entry lives.
    pub days: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max: 200, days: 7 }
    }
}

pub struct Store {
    dir: PathBuf,
    next_id: u64,
    /// Newest first.
    entries: Vec<Entry>,
}

/// `$XDG_STATE_HOME/hecate/clipboard`.
pub fn default_dir() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state"));
    base.join("hecate/clipboard")
}

pub fn md5_hex(bytes: &[u8]) -> String {
    format!("{:x}", md5::compute(bytes))
}

impl Store {
    /// Open the store, creating the directory. A damaged index is moved aside (`index.json.bad`)
    /// and the history starts empty rather than failing the service.
    pub fn open(dir: &Path) -> std::io::Result<Store> {
        std::fs::create_dir_all(dir)?;
        // The state directory's parents are the user's; the clipboard's own directory is
        // private whatever it was created with.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        let index = match std::fs::read(dir.join(INDEX)) {
            Ok(bytes) => match serde_json::from_slice::<Index>(&bytes) {
                Ok(i) if i.version == VERSION => Some(i),
                _ => {
                    tracing::warn!("clipboard: unreadable index, starting empty");
                    let _ = std::fs::rename(dir.join(INDEX), dir.join("index.json.bad"));
                    None
                }
            },
            Err(_) => None,
        };
        let mut store = Store {
            dir: dir.to_owned(),
            next_id: 1,
            entries: Vec::new(),
        };
        if let Some(index) = index {
            store.next_id = index.next_id.max(1);
            store.entries = index
                .entries
                .into_iter()
                .filter(|e| {
                    // An entry whose blob is gone, or that names a file outside the
                    // directory, is dropped.
                    !e.parts.is_empty()
                        && e.parts
                            .iter()
                            .all(|p| safe_name(&p.file) && dir.join(&p.file).is_file())
                })
                .collect();
            let max_id = store.entries.iter().map(|e| e.id).max().unwrap_or(0);
            store.next_id = store.next_id.max(max_id + 1);
        }
        store.sort();
        store.sweep_orphans();
        Ok(store)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Newest first.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// The path of an entry's primary blob (an image's file, for a thumbnail).
    pub fn primary_path(&self, id: u64) -> Option<PathBuf> {
        self.get(id).map(|e| self.dir.join(&e.primary().file))
    }

    fn sort(&mut self) {
        self.entries
            .sort_by(|a, b| b.time.cmp(&a.time).then(b.id.cmp(&a.id)));
    }

    /// Remove blob files no entry names.
    fn sweep_orphans(&self) {
        let named: HashSet<&str> = self
            .entries
            .iter()
            .flat_map(|e| e.parts.iter().map(|p| p.file.as_str()))
            .collect();
        let Ok(read) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for f in read.flatten() {
            let name = f.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(".blob") && !named.contains(name.as_ref()) {
                let _ = std::fs::remove_file(f.path());
            }
        }
        if let Ok(read) = std::fs::read_dir(&self.dir) {
            for f in read.flatten() {
                if f.file_name().to_string_lossy().ends_with(".tmp") {
                    let _ = std::fs::remove_file(f.path());
                }
            }
        }
    }

    fn write_blob(&self, name: &str, bytes: &[u8]) -> std::io::Result<()> {
        let tmp = self.dir.join(format!("{name}.tmp"));
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_data()?;
        std::fs::rename(tmp, self.dir.join(name))
    }

    fn save(&self) -> std::io::Result<()> {
        let index = Index {
            version: VERSION,
            next_id: self.next_id,
            entries: self.entries.clone(),
        };
        let bytes = serde_json::to_vec(&index).map_err(std::io::Error::other)?;
        self.write_blob(INDEX, &bytes)
    }

    fn remove_files(&self, entry: &Entry) {
        for p in &entry.parts {
            let _ = std::fs::remove_file(self.dir.join(&p.file));
        }
    }

    /// Keep a copy. The same content as an existing entry moves that entry to the new time
    /// (keeping its pin) and returns its id. Returns `None` when `copy` has nothing to keep.
    pub fn add(&mut self, copy: Copy, limits: Limits) -> std::io::Result<Option<u64>> {
        let Some((_, primary)) = copy.parts.first() else {
            return Ok(None);
        };
        let hash = md5_hex(primary);
        if let Some(e) = self
            .entries
            .iter_mut()
            .find(|e| e.hash == hash && e.kind == copy.kind)
        {
            e.time = e.time.max(copy.time);
            let id = e.id;
            self.sort();
            self.save()?;
            return Ok(Some(id));
        }
        let id = self.next_id;
        self.next_id += 1;
        let mut parts: Vec<Part> = Vec::new();
        for (n, (mime, bytes)) in copy.parts.iter().enumerate() {
            let file = format!("{id}-{n}.blob");
            if let Err(e) = self.write_blob(&file, bytes) {
                for p in &parts {
                    let _ = std::fs::remove_file(self.dir.join(&p.file));
                }
                return Err(e);
            }
            parts.push(Part {
                mime: mime.clone(),
                file,
                size: bytes.len() as u64,
            });
        }
        self.entries.push(Entry {
            id,
            kind: copy.kind,
            time: copy.time,
            pinned: false,
            hash,
            preview: copy.preview,
            parts,
            dimensions: copy.dimensions,
        });
        self.sort();
        self.prune(copy.time, limits);
        self.save()?;
        Ok(Some(id))
    }

    /// Apply the limits: unpinned entries past `days`, then the oldest unpinned past `max`.
    /// Pinned entries are never touched. Returns whether anything went.
    pub fn prune(&mut self, now: u64, limits: Limits) -> bool {
        let horizon = now.saturating_sub(limits.days.saturating_mul(DAY_MS));
        let mut kept_unpinned = 0usize;
        let mut gone = Vec::new();
        self.entries.retain(|e| {
            if e.pinned {
                return true;
            }
            let keep = e.time >= horizon && kept_unpinned < limits.max;
            if keep {
                kept_unpinned += 1;
            } else {
                gone.push(e.clone());
            }
            keep
        });
        for e in &gone {
            self.remove_files(e);
        }
        !gone.is_empty()
    }

    /// Prune and write the index if something went (the service calls this on a timer).
    pub fn prune_and_save(&mut self, now: u64, limits: Limits) -> std::io::Result<bool> {
        let changed = self.prune(now, limits);
        if changed {
            self.save()?;
        }
        Ok(changed)
    }

    pub fn set_pinned(&mut self, id: u64, pinned: bool) -> std::io::Result<bool> {
        let Some(e) = self.entries.iter_mut().find(|e| e.id == id) else {
            return Ok(false);
        };
        if e.pinned == pinned {
            return Ok(false);
        }
        e.pinned = pinned;
        self.save()?;
        Ok(true)
    }

    /// Move an entry to the top, as if it had just been copied.
    pub fn touch(&mut self, id: u64, now: u64) -> std::io::Result<()> {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.time = e.time.max(now);
            self.sort();
            self.save()?;
        }
        Ok(())
    }

    pub fn delete(&mut self, id: u64) -> std::io::Result<bool> {
        let Some(pos) = self.entries.iter().position(|e| e.id == id) else {
            return Ok(false);
        };
        let e = self.entries.remove(pos);
        self.remove_files(&e);
        self.save()?;
        Ok(true)
    }

    /// Remove every entry, or every unpinned one.
    pub fn clear(&mut self, include_pinned: bool) -> std::io::Result<()> {
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.entries)
            .into_iter()
            .partition(|e| include_pinned || !e.pinned);
        self.entries = kept;
        for e in &gone {
            self.remove_files(e);
        }
        self.save()
    }

    /// An entry's parts with their bytes, primary first, for putting it back.
    pub fn read(&self, id: u64) -> std::io::Result<Vec<(String, Vec<u8>)>> {
        let e = self
            .get(id)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no such entry"))?;
        e.parts
            .iter()
            .map(|p| Ok((p.mime.clone(), std::fs::read(self.dir.join(&p.file))?)))
            .collect()
    }
}

/// A blob name the store itself would have written: no separators, no `..`.
fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !name.starts_with('.')
}
