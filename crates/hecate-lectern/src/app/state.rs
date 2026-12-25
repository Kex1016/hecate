//! What Lectern keeps about the files that were read, under `$XDG_STATE_HOME/hecate-lectern/`:
//!
//! - `places.json`: where the reader was in each file, how the pages were shown and the marks
//!   (`M a`), the newest first;
//! - `notes/<id>.json`: a file's highlights and notes.
//!
//! The files themselves are never written to. A file is known by its path and by a fingerprint of
//! its two ends, so it is found again after it was moved, and after it was made anew in place (as
//! LaTeX does). A copy of it is a file of its own, which begins with the same notes. Several windows may write at once: every change is made to what is on disk then,
//! under a lock, and the file is replaced as a whole.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use hecate_lectern::engine::{Rect, Rotation};
use hecate_lectern::viewer::Colour;
use hecate_lectern::{Fit, Look, Spot};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Files remembered. One with notes is never forgotten.
const MOST: usize = 1000;
/// The most files a window without one lists.
const RECENT: usize = 50;
/// How much of each end the fingerprint is made of.
const END: u64 = 64 << 10;
/// Larger than anything Lectern writes.
const LARGEST: u64 = 64 << 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Names the notes. It stays when the file changes.
    pub id: String,
    pub path: PathBuf,
    pub fingerprint: String,
    pub place: Place,
    #[serde(default)]
    pub marks: BTreeMap<char, Place>,
    #[serde(default)]
    pub look: Option<SavedLook>,
    /// When it was read last, in Unix seconds.
    #[serde(default)]
    pub read: i64,
    #[serde(default)]
    pub notes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Place {
    pub page: u32,
    pub down: f32,
}

impl From<Spot> for Place {
    fn from(s: Spot) -> Place {
        Place {
            page: s.page,
            down: s.down,
        }
    }
}

impl From<Place> for Spot {
    fn from(p: Place) -> Spot {
        Spot {
            page: p.page,
            down: if p.down.is_finite() {
                p.down.clamp(-1., 1.)
            } else {
                0.
            },
        }
    }
}

/// How the pages were shown.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SavedLook {
    continuous: bool,
    two_up: bool,
    dark: bool,
    /// Quarter turns clockwise.
    turns: u8,
    fit: SavedFit,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum SavedFit {
    Width,
    Page,
    Zoom(f32),
}

impl From<Look> for SavedLook {
    fn from(l: Look) -> SavedLook {
        SavedLook {
            continuous: l.continuous,
            two_up: l.pairs,
            dark: l.dark,
            turns: match l.rotation {
                Rotation::None => 0,
                Rotation::Quarter => 1,
                Rotation::Half => 2,
                Rotation::ThreeQuarters => 3,
            },
            fit: match l.fit {
                Fit::Width => SavedFit::Width,
                Fit::Page => SavedFit::Page,
                Fit::Zoom(z) => SavedFit::Zoom(z),
            },
        }
    }
}

impl From<SavedLook> for Look {
    fn from(l: SavedLook) -> Look {
        Look {
            continuous: l.continuous,
            pairs: l.two_up,
            dark: l.dark,
            rotation: (0..l.turns % 4).fold(Rotation::None, |r, _| r.clockwise()),
            fit: match l.fit {
                SavedFit::Zoom(z) if z.is_finite() => Fit::Zoom(z),
                SavedFit::Page => Fit::Page,
                _ => Fit::Width,
            },
        }
    }
}

/// A highlight, with or without words of the reader's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: u64,
    pub page: u32,
    /// The characters of the page it is on, and the same as places, for a copy.
    pub from: usize,
    pub to: usize,
    pub rects: Vec<Rect>,
    pub colour: SavedColour,
    /// What is highlighted. Empty for a file that was opened with a password.
    #[serde(default)]
    pub quote: String,
    #[serde(default)]
    pub note: String,
    /// In Unix seconds.
    pub made: i64,
    /// The file changed, and what was highlighted isn't in it any more.
    #[serde(default)]
    pub lost: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SavedColour {
    Gold,
    Foam,
    Rose,
}

impl From<Colour> for SavedColour {
    fn from(c: Colour) -> Self {
        match c {
            Colour::Gold => SavedColour::Gold,
            Colour::Foam => SavedColour::Foam,
            Colour::Rose => SavedColour::Rose,
        }
    }
}

impl From<SavedColour> for Colour {
    fn from(c: SavedColour) -> Self {
        match c {
            SavedColour::Gold => Colour::Gold,
            SavedColour::Foam => Colour::Foam,
            SavedColour::Rose => Colour::Rose,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Change {
    /// Adds it, or takes the place of the one with its id.
    Put(Box<Note>),
    Remove(u64),
    /// All of them were looked up in a changed file.
    Found(Vec<Note>),
}

/// What is known about a file before it is opened.
#[derive(Debug, Clone, Default)]
pub struct Known {
    pub fingerprint: String,
    pub size: u64,
    pub entry: Option<Entry>,
    pub notes: Vec<Note>,
    /// Where the file really is, with links followed: what it is kept under.
    pub path: PathBuf,
    /// The name of an entry of its own, if it needs one.
    pub fresh: String,
    /// It is the same file as when it was read last, to the byte as far as was looked.
    pub same: bool,
}

#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
    turns: Arc<Turns>,
}

/// The order places are written in. Each write has a thread of its own, so an older one can come last.
#[derive(Debug, Default)]
struct Turns {
    last: AtomicU64,
    /// The newest turn written, by the entry's id.
    written: Mutex<BTreeMap<String, u64>>,
}

impl Store {
    pub fn new(state: &Path) -> Store {
        Store {
            dir: state.join("hecate-lectern"),
            turns: Arc::default(),
        }
    }

    fn places(&self) -> PathBuf {
        self.dir.join("places.json")
    }

    fn notes(&self, id: &str) -> Option<PathBuf> {
        // it is part of a path, and the file it comes from can be edited
        let plain = !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_hexdigit());
        plain.then(|| self.dir.join("notes").join(format!("{id}.json")))
    }

    /// Looks a file up: the place it was left at, its notes. Reads the file's two ends.
    pub fn look_up(&self, path: &Path) -> io::Result<Known> {
        let (fingerprint, size) = fingerprint(path)?;
        let real = path.canonicalize().unwrap_or_else(|_| path.into());
        let entries: Vec<Entry> = read(&self.places()).unwrap_or_default();
        let here = |e: &&Entry| e.path == real;
        let same = |e: &&Entry| e.fingerprint == fingerprint;
        // only what isn't where it was can have been moved
        let gone = |e: &&Entry| matches!(e.path.try_exists(), Ok(false));
        let fresh = unused_id(&entries, &fingerprint, &real);
        let mut entry = entries
            .iter()
            .find(|e| here(e) && same(e))
            .or_else(|| entries.iter().find(|e| same(e) && gone(e)))
            .or_else(|| entries.iter().find(here))
            .cloned();
        if entry.is_none()
            && let Some(original) = entries.iter().find(same)
        {
            let copy = Entry {
                id: fresh.clone(),
                path: real.clone(),
                ..original.clone()
            };
            entry = self
                .copy_notes(original, copy)
                .inspect_err(|e| tracing::warn!("the notes of {}: {e}", original.path.display()))
                .ok();
        }
        let notes = entry
            .as_ref()
            .and_then(|e| read(&self.notes(&e.id)?))
            .unwrap_or_default();
        Ok(Known {
            same: entry.as_ref().is_some_and(|e| e.fingerprint == fingerprint),
            fingerprint,
            size,
            entry,
            notes,
            path: real,
            fresh,
        })
    }

    /// Gives a file's copy notes of its own, the same ones to begin with.
    fn copy_notes(&self, original: &Entry, copy: Entry) -> io::Result<Entry> {
        if original.notes == 0 {
            return Ok(copy);
        }
        let _lock = self.lock()?;
        let path = self.places();
        let mut entries: Vec<Entry> = self.read_or_set_aside(&path)?;
        // another window was first
        if let Some(there) = entries.iter().find(|e| e.id == copy.id) {
            return Ok(there.clone());
        }
        let damaged = || io::Error::other("a damaged entry");
        let from = self.notes(&original.id).ok_or_else(damaged)?;
        let notes: Vec<Note> = self.read_or_set_aside(&from)?;
        write(&self.notes(&copy.id).ok_or_else(damaged)?, &notes)?;
        let copy = Entry {
            notes: notes.len(),
            ..copy
        };
        entries.insert(0, copy.clone());
        write(&path, &entries)?;
        Ok(copy)
    }

    /// The files read last that are still there, for a window without one.
    pub fn recent(&self) -> Vec<Entry> {
        let entries: Vec<Entry> = read(&self.places()).unwrap_or_default();
        let there = entries.into_iter().filter(|e| e.path.is_file());
        there.take(RECENT).collect()
    }

    /// A place in the order of writes, taken when what is to be written is made.
    pub fn turn(&self) -> u64 {
        self.turns.last.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Notes where a file was left, unless something newer was written already.
    pub fn remember(&self, entry: Entry, turn: u64) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut written = self.turns.written.lock().unwrap_or_else(PoisonError::into_inner);
        if written.get(&entry.id).is_some_and(|newest| *newest > turn) {
            return Ok(());
        }
        let id = entry.id.clone();
        let path = self.places();
        let mut entries: Vec<Entry> = self.read_or_set_aside(&path)?;
        // the notes are counted where they are changed
        let mut entry = entry;
        if let Some(old) = entries.iter().find(|e| e.id == entry.id) {
            entry.notes = old.notes;
        }
        entries.retain(|e| e.id != entry.id);
        entries.insert(0, entry);
        let mut left = MOST;
        entries.retain(|e| {
            left = left.saturating_sub(1);
            left > 0 || e.notes > 0
        });
        write(&path, &entries)?;
        written.insert(id, turn);
        Ok(())
    }

    /// Changes a file's notes and gives all of them. `entry` says which file they belong to.
    pub fn change_notes(&self, entry: &Entry, changes: Vec<Change>) -> io::Result<Vec<Note>> {
        let notes = {
            let _lock = self.lock()?;
            let path = self
                .notes(&entry.id)
                .ok_or_else(|| io::Error::other("a damaged entry"))?;
            let mut notes: Vec<Note> = self.read_or_set_aside(&path)?;
            for change in changes {
                match change {
                    Change::Put(note) => match notes.iter_mut().find(|n| n.id == note.id) {
                        Some(old) => *old = *note,
                        None => notes.push(*note),
                    },
                    Change::Remove(id) => notes.retain(|n| n.id != id),
                    Change::Found(found) => {
                        for note in found {
                            if let Some(old) = notes.iter_mut().find(|n| n.id == note.id) {
                                // the words may have been changed meanwhile
                                let words = std::mem::take(&mut old.note);
                                *old = Note { note: words, ..note };
                            }
                        }
                    }
                }
            }
            notes.sort_by_key(|n| (n.page, n.from, n.id));
            if notes.is_empty() {
                match fs::remove_file(&path) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
            } else {
                write(&path, &notes)?;
            }
            let path = self.places();
            let mut entries: Vec<Entry> = self.read_or_set_aside(&path)?;
            match entries.iter_mut().find(|e| e.id == entry.id) {
                Some(known) => known.notes = notes.len(),
                None => entries.insert(
                    0,
                    Entry {
                        notes: notes.len(),
                        ..entry.clone()
                    },
                ),
            }
            write(&path, &entries)?;
            notes
        };
        Ok(notes)
    }

    /// Held until it is dropped.
    fn lock(&self) -> io::Result<File> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(self.dir.join("notes"))?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.dir.join("lock"))?;
        lock.lock()?;
        Ok(lock)
    }

    /// A file that doesn't make sense is kept beside the new one, never written over.
    fn read_or_set_aside<T: DeserializeOwned + Default>(&self, path: &Path) -> io::Result<T> {
        if !path.try_exists()? {
            return Ok(T::default());
        }
        match read(path) {
            Some(value) => Ok(value),
            None => {
                let aside = path.with_extension(format!("broken-{}", now()));
                tracing::warn!("{} can't be read, moved to {}", path.display(), aside.display());
                fs::rename(path, aside)?;
                Ok(T::default())
            }
        }
    }
}

fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let mut text = Vec::new();
    File::open(path).ok()?.take(LARGEST).read_to_end(&mut text).ok()?;
    serde_json::from_slice(&text)
        .inspect_err(|e| tracing::warn!("{}: {e}", path.display()))
        .ok()
}

/// Replaces the file as a whole.
fn write(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    // only readable by the person, as `tempfile` makes them
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(&serde_json::to_vec(value)?)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

/// What a file is known by, and its size.
pub fn fingerprint(path: &Path) -> io::Result<(String, u64)> {
    // a pipe must not hang the open
    let mut file = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("not a file"));
    }
    let size = meta.len();
    let mut hash = Sha256::new();
    hash.update(size.to_le_bytes());
    let mut end = Vec::new();
    (&mut file).take(END).read_to_end(&mut end)?;
    hash.update(&end);
    if size > END {
        end.clear();
        file.seek(SeekFrom::Start(size.saturating_sub(END).max(END)))?;
        file.take(END).read_to_end(&mut end)?;
        hash.update(&end);
    }
    Ok((short_hex(hash), size))
}

/// What a new entry is called: like the file, or when another entry has that name already (the file
/// is a copy, or took the place of another one), like the file and where it is.
fn unused_id(entries: &[Entry], fingerprint: &str, path: &Path) -> String {
    let mut id = fingerprint.to_owned();
    while entries.iter().any(|e| e.id == id) {
        let mut hash = Sha256::new();
        hash.update(&id);
        hash.update(path.as_os_str().as_bytes());
        id = short_hex(hash);
    }
    id
}

fn short_hex(hash: Sha256) -> String {
    let all = hash.finalize();
    all.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// A number no other note has.
pub fn new_id() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    // seeded anew each time from the system's random numbers
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn note(id: u64, page: u32) -> Note {
        Note {
            id,
            page,
            from: 0,
            to: 5,
            rects: vec![Rect::new(1., 2., 3., 4.)],
            colour: SavedColour::Gold,
            quote: "pines".into(),
            note: String::new(),
            made: 1,
            lost: false,
        }
    }

    fn entry(path: &Path, page: u32) -> Entry {
        let (fingerprint, _) = fingerprint(path).unwrap();
        Entry {
            id: fingerprint.clone(),
            path: path.into(),
            fingerprint,
            place: Place { page, down: 0.5 },
            marks: [('a', Place { page: 1, down: 0. })].into(),
            look: Some(Look::default().into()),
            read: 7,
            notes: 0,
        }
    }

    #[test]
    fn a_file_is_found_again_where_it_was_moved_to_and_after_it_changed() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(&dir.path().join("state"));
        let file = dir.path().join("a.pdf");
        fs::write(&file, "one").unwrap();
        assert!(store.look_up(&file).unwrap().entry.is_none());
        let kept = entry(&file, 147);
        store.remember(kept.clone(), store.turn()).unwrap();
        let known = store.look_up(&file).unwrap();
        assert_eq!(
            (known.entry.as_ref(), known.same, known.size),
            (Some(&kept), true, 3)
        );

        let moved = dir.path().join("b.pdf");
        fs::rename(&file, &moved).unwrap();
        assert_eq!(store.look_up(&moved).unwrap().entry.as_ref(), Some(&kept));
        fs::write(&file, "another").unwrap();
        let known = store.look_up(&file).unwrap();
        assert_eq!((known.entry, known.same), (Some(kept), false));
        assert!(store.look_up(dir.path()).is_err());
    }

    #[test]
    fn a_copy_has_notes_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(&dir.path().join("state"));
        let (file, copy) = (dir.path().join("thesis.pdf"), dir.path().join("backup.pdf"));
        fs::write(&file, "one").unwrap();
        fs::write(&copy, "one").unwrap();
        let of = entry(&file, 3);
        store
            .change_notes(&of, vec![Change::Put(Box::new(note(1, 0)))])
            .unwrap();
        for _ in 0..2 {
            let known = store.look_up(&copy).unwrap();
            let own = known.entry.unwrap();
            assert_ne!(own.id, of.id);
            assert_eq!((&own.path, own.place.page, known.notes.len()), (&copy, 3, 1));
            store.remember(own, store.turn()).unwrap();
        }
        let own = store.look_up(&copy).unwrap().entry.unwrap();
        store
            .change_notes(&own, vec![Change::Put(Box::new(note(2, 0)))])
            .unwrap();
        // the original is found by its place when it changed, with its own notes
        fs::write(&file, "two").unwrap();
        let known = store.look_up(&file).unwrap();
        assert_eq!((known.entry.unwrap().id, known.notes.len()), (of.id.clone(), 1));
        // the copy still isn't the original, though nothing else is like it now
        fs::write(&copy, "three").unwrap();
        assert_eq!(store.look_up(&copy).unwrap().notes.len(), 2);
        // a name for what comes to a place whose notes stay with another file
        let fresh = store.look_up(&file).unwrap().fresh;
        assert!(![of.id, own.id].contains(&fresh));
    }

    #[test]
    fn a_link_to_a_file_is_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(&dir.path().join("state"));
        let (file, link) = (dir.path().join("thesis.pdf"), dir.path().join("link.pdf"));
        fs::write(&file, "one").unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        store
            .change_notes(&entry(&file, 3), vec![Change::Put(Box::new(note(1, 0)))])
            .unwrap();
        let known = store.look_up(&link).unwrap();
        assert_eq!((&known.path, known.notes.len()), (&file, 1));
    }

    #[test]
    fn what_is_kept_is_only_for_the_person() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(&dir.path().join("state"));
        let file = dir.path().join("a.pdf");
        fs::write(&file, "one").unwrap();
        store
            .change_notes(&entry(&file, 0), vec![Change::Put(Box::new(note(1, 0)))])
            .unwrap();
        for (path, mode) in [
            (store.dir.clone(), 0o700),
            (store.dir.join("notes"), 0o700),
            (store.places(), 0o600),
        ] {
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                mode,
                "{path:?}"
            );
        }
    }

    #[test]
    fn notes_from_two_windows_are_both_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let file = dir.path().join("a.pdf");
        fs::write(&file, "one").unwrap();
        let of = entry(&file, 0);
        std::thread::scope(|s| {
            for id in 0..20 {
                let (store, of) = (&store, &of);
                s.spawn(move || {
                    store.change_notes(of, vec![Change::Put(Box::new(note(id, 20 - id as u32)))])
                });
            }
        });
        store.remember(entry(&file, 3), store.turn()).unwrap();
        let known = store.look_up(&file).unwrap();
        assert_eq!((known.notes.len(), known.entry.unwrap().notes), (20, 20));
        assert!(known.notes.is_sorted_by_key(|n| n.page));
        // words changed while the notes were looked up in a changed file stay
        let words = Note {
            note: "mine".into(),
            ..note(3, 17)
        };
        store
            .change_notes(&of, vec![Change::Put(Box::new(words))])
            .unwrap();
        let moved = Note {
            page: 40,
            ..note(3, 17)
        };
        let all = store.change_notes(&of, vec![Change::Found(vec![moved])]).unwrap();
        let there = all.iter().find(|n| n.id == 3).unwrap();
        assert_eq!((there.page, there.note.as_str()), (40, "mine"));
        for id in 0..20 {
            store.change_notes(&of, vec![Change::Remove(id)]).unwrap();
        }
        assert_eq!(fs::read_dir(store.dir.join("notes")).unwrap().count(), 0);
    }

    #[test]
    fn a_file_with_notes_is_never_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let file = dir.path().join("a.pdf");
        fs::write(&file, "one").unwrap();
        let of = entry(&file, 0);
        store
            .change_notes(&of, vec![Change::Put(Box::new(note(1, 0)))])
            .unwrap();
        let many: Vec<Entry> = (0..MOST + 50)
            .map(|i| Entry {
                id: format!("{i:x}"),
                ..of.clone()
            })
            .chain(read::<Vec<Entry>>(&store.places()).unwrap())
            .collect();
        write(&store.places(), &many).unwrap();
        store
            .remember(
                Entry {
                    id: "ffffff".into(),
                    ..of.clone()
                },
                store.turn(),
            )
            .unwrap();
        let left: Vec<Entry> = read(&store.places()).unwrap();
        assert!(left.len() <= MOST + 1);
        assert_eq!(left.last().unwrap().id, of.id);
    }

    #[test]
    fn a_damaged_file_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let file = dir.path().join("a.pdf");
        fs::write(&file, "one").unwrap();
        store.remember(entry(&file, 1), store.turn()).unwrap();
        fs::write(store.places(), "{ not json").unwrap();
        assert!(store.look_up(&file).unwrap().entry.is_none());
        store.remember(entry(&file, 2), store.turn()).unwrap();
        assert_eq!(store.look_up(&file).unwrap().entry.unwrap().place.page, 2);
        let aside = |e: &fs::DirEntry| e.file_name().to_string_lossy().contains("broken");
        assert_eq!(
            fs::read_dir(&store.dir).unwrap().flatten().filter(aside).count(),
            1
        );
        // an id from an edited file is no way out of the folder
        assert!(store.notes("../../x").is_none());
    }

    #[test]
    fn an_older_place_that_is_written_late_undoes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let file = dir.path().join("a.pdf");
        fs::write(&file, "%PDF a").unwrap();
        let (older, newer) = (store.turn(), store.turn());
        store.clone().remember(entry(&file, 9), newer).unwrap();
        store.clone().remember(entry(&file, 3), older).unwrap();
        assert_eq!(store.recent()[0].place.page, 9);
        store.remember(entry(&file, 4), store.turn()).unwrap();
        assert_eq!(store.recent()[0].place.page, 4);
    }
}
