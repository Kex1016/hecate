//! What the columns show: a folder's rows as the listing streams them in, sorted and filtered
//! by the folder's view settings, kept live by the watcher.
//!
//! Rows are made on the listing's thread ([`Row::new`]: the type by name, the icon and the
//! sort key), so the UI thread only merges batches and sorts by keys it already has.

use std::collections::HashMap;
use std::ffi::OsString;
use std::time::SystemTime;

use hecate_satchel::core::config::{Linemode, SortBy};
use hecate_satchel::core::mime::Mimes;
use hecate_satchel::core::search::filter::NameFilter;
use hecate_satchel::core::state::folders::ViewSettings;
use hecate_satchel::core::vfs::sort::natural_key;
use hecate_satchel::core::vfs::{Caps, Entry, ListHandle, Loc, WatchMode};

use super::fmt;
use super::icons::{self, Badge, Icon};

/// One file or folder in a column.
#[derive(Clone, Debug)]
pub struct Row {
    pub entry: Entry,
    pub mime: String,
    pub icon: Icon,
    pub badge: Badge,
    /// The name as shown (escapes for bytes that aren't UTF-8).
    pub shown: String,
    /// Natural and plain sort keys of the name.
    nat: Vec<u8>,
    plain: Vec<u8>,
    /// A folder's entry count, filled in after the listing (local folders only).
    pub items: Option<u32>,
    /// The git badge (`M ? ! A D R U`), inside a repository.
    pub git: Option<char>,
}

impl Row {
    pub fn new(entry: Entry, mimes: &Mimes) -> Row {
        let mime = mimes.quick(&entry).mime;
        let icon = icons::for_entry(&entry, &mime);
        let badge = if entry.is_broken_link() {
            Badge::Broken
        } else if entry.is_symlink() {
            Badge::Link
        } else {
            Badge::None
        };
        Row {
            shown: fmt::name(&entry.name),
            nat: natural_key(&entry.name, true),
            plain: natural_key(&entry.name, false),
            entry,
            mime,
            icon,
            badge,
            items: None,
            git: None,
        }
    }

    pub fn is_dir(&self) -> bool {
        self.entry.is_dir()
    }

    pub fn name(&self) -> &OsString {
        &self.entry.name
    }

    /// The text a linemode puts on the right.
    pub fn linemode(&self, mode: Linemode) -> String {
        let e = &self.entry;
        // the trash place: where it was, when it went, its size
        if let (
            hecate_satchel::core::vfs::Extra::Trash {
                original, deleted, ..
            },
            false,
        ) = (&e.extra, mode == Linemode::None)
        {
            let size = if self.is_dir() {
                self.items.map(|n| fmt::items(n as usize)).unwrap_or_default()
            } else {
                fmt::size(e.size)
            };
            return format!(
                "{}   {}   {size:>9}",
                fmt::fit_left(&super::trash::origin(original), 28),
                super::trash::deletion_date(deleted, fmt::civil(SystemTime::now())),
            );
        }
        match mode {
            Linemode::None => String::new(),
            Linemode::Size => {
                if self.is_dir() {
                    self.items.map(|n| fmt::items(n as usize)).unwrap_or_default()
                } else {
                    fmt::size(e.size)
                }
            }
            Linemode::Mtime => fmt::short_time(e.mtime),
            Linemode::Btime => fmt::date(e.btime),
            Linemode::Permissions => fmt::perms(e.mode, e.is_symlink()),
            Linemode::Owner => format!("{} {}", fmt::user_name(e.uid), fmt::group_name(e.gid)),
        }
    }
}

/// How far a listing got.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listing {
    /// Batches are coming in.
    Loading,
    /// Nothing for a second: a slow disk or a stalled server.
    Slow,
    Done,
    Failed(String),
}

/// Which files the file chooser shows under the app's filter (`--portal`); folders always show.
pub type Pick = std::sync::Arc<dyn Fn(&Row) -> bool + Send + Sync>;

/// A folder on screen (or recently on screen): its rows and how it is shown.
pub struct Folder {
    pub loc: Loc,
    pub rows: Vec<Row>,
    /// Indexes into `rows` in display order: sorted, hidden files and the filter applied.
    pub order: Vec<u32>,
    pub view: ViewSettings,
    pub filter: Option<NameFilter>,
    pub listing: Listing,
    pub caps: Caps,
    /// The listing in flight; dropping it cancels it.
    pub handle: Option<ListHandle>,
    /// Rows of a listing that replaces this one (a reload): swapped in when it is done, so the
    /// column never flashes empty.
    pub incoming: Option<Vec<Row>>,
    /// When the folder was last used, for dropping old ones.
    pub used: SystemTime,
    /// A git repository's root, when the folder is inside one.
    pub repo: Option<std::path::PathBuf>,
    /// The file chooser's filter.
    pub pick: Option<Pick>,
    by_name: HashMap<OsString, u32>,
    /// Watcher changes that came in during a reload, played again over the new listing: it may
    /// have read the folder before they happened.
    replay: Vec<(OsString, Option<Row>)>,
}

impl Folder {
    pub fn new(loc: Loc, view: ViewSettings, caps: Caps) -> Folder {
        Folder {
            loc,
            rows: Vec::new(),
            order: Vec::new(),
            view,
            filter: None,
            listing: Listing::Loading,
            caps,
            handle: None,
            incoming: None,
            used: SystemTime::now(),
            repo: None,
            pick: None,
            by_name: HashMap::new(),
            replay: Vec::new(),
        }
    }

    pub fn is_watchable(&self) -> bool {
        self.caps.watch != WatchMode::None
    }

    /// Adds a batch from the listing.
    pub fn push(&mut self, batch: Vec<Row>) {
        match &mut self.incoming {
            Some(rows) => rows.extend(batch),
            None => {
                self.rows.extend(batch);
                // Sorting a growing folder on every batch costs O(n log n) each time; past a
                // few thousand rows it waits for the end.
                if self.rows.len() <= 4096 || self.listing != Listing::Loading {
                    self.resort();
                }
            }
        }
    }

    /// The listing finished.
    pub fn done(&mut self, result: Result<(), String>) {
        self.handle = None;
        if let Some(rows) = self.incoming.take()
            && result.is_ok()
        {
            let old: HashMap<OsString, (Option<u32>, Option<char>)> = self
                .rows
                .iter()
                .map(|r| (r.entry.name.clone(), (r.items, r.git)))
                .collect();
            self.rows = rows;
            for r in &mut self.rows {
                if let Some((items, git)) = old.get(&r.entry.name) {
                    r.items = *items;
                    r.git = *git;
                }
            }
            let replay = std::mem::take(&mut self.replay);
            self.change(replay);
        }
        self.replay.clear();
        self.listing = match result {
            Ok(()) => Listing::Done,
            Err(e) => Listing::Failed(e),
        };
        self.resort();
    }

    /// Lists the folder again without emptying it first.
    pub fn begin_reload(&mut self, handle: ListHandle) {
        self.incoming = Some(Vec::new());
        self.handle = Some(handle);
    }

    /// Changes from the watcher: names that now exist (with their entries) or are gone.
    pub fn apply(&mut self, changes: Vec<(OsString, Option<Row>)>) {
        if self.incoming.is_some() {
            self.replay.extend(changes.iter().cloned());
        }
        self.change(changes);
        self.resort();
    }

    fn change(&mut self, changes: Vec<(OsString, Option<Row>)>) {
        for (name, row) in changes {
            let at = self.rows.iter().position(|r| r.entry.name == name);
            match (at, row) {
                (Some(i), Some(mut row)) => {
                    row.items = self.rows[i].items;
                    row.git = self.rows[i].git;
                    self.rows[i] = row;
                }
                (Some(i), None) => {
                    self.rows.swap_remove(i);
                }
                (None, Some(row)) => self.rows.push(row),
                (None, None) => {}
            }
        }
    }

    pub fn set_view(&mut self, view: ViewSettings) {
        if self.view != view {
            self.view = view;
            self.resort();
        }
    }

    pub fn set_filter(&mut self, filter: Option<NameFilter>) {
        self.filter = filter.filter(|f| !f.is_empty());
        self.refilter();
    }

    /// Sorts `rows` by the view settings and rebuilds the display order.
    pub fn resort(&mut self) {
        let v = &self.view;
        let dirs_first = v.sort_dir_first;
        let by = v.sort_by;
        self.rows.sort_by(|a, b| {
            let group = |r: &Row| u8::from(!(dirs_first && r.is_dir()));
            let primary = match by {
                SortBy::Natural => a.nat.cmp(&b.nat),
                SortBy::Alphabetical => a.plain.cmp(&b.plain),
                SortBy::Size => {
                    let s = |r: &Row| {
                        if r.is_dir() {
                            r.items.unwrap_or(0) as u64
                        } else {
                            r.entry.size
                        }
                    };
                    s(a).cmp(&s(b))
                }
                SortBy::Mtime => a.entry.mtime.cmp(&b.entry.mtime),
                SortBy::Btime => a.entry.btime.cmp(&b.entry.btime),
                SortBy::Extension => {
                    let x = |r: &Row| {
                        r.entry
                            .extension()
                            .map(|e| natural_key(e, true))
                            .unwrap_or_default()
                    };
                    x(a).cmp(&x(b))
                }
                SortBy::Mime => a.mime.cmp(&b.mime),
            };
            let primary = if v.sort_reverse {
                primary.reverse()
            } else {
                primary
            };
            group(a)
                .cmp(&group(b))
                .then(primary)
                .then_with(|| a.nat.cmp(&b.nat))
                .then_with(|| a.entry.name.cmp(&b.entry.name))
        });
        self.by_name = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| (r.entry.name.clone(), i as u32))
            .collect();
        self.refilter();
    }

    /// Set the file chooser's filter.
    pub fn set_pick(&mut self, pick: Option<Pick>) {
        self.pick = pick;
        self.refilter();
    }

    fn refilter(&mut self) {
        let hidden = self.view.show_hidden;
        let filter = self.filter.as_ref();
        let pick = self.pick.as_ref();
        self.order = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| hidden || !r.entry.is_hidden())
            .filter(|(_, r)| filter.is_none_or(|f| f.is_match(&r.entry.name)))
            .filter(|(_, r)| r.is_dir() || pick.is_none_or(|p| p(r)))
            .map(|(i, _)| i as u32)
            .collect();
    }

    /// The row shown at display index `i`.
    pub fn row(&self, i: usize) -> Option<&Row> {
        self.order.get(i).and_then(|&j| self.rows.get(j as usize))
    }

    /// The row with this name, shown or not (hidden, filtered out).
    pub fn row_by_name(&self, name: &OsString) -> Option<&Row> {
        self.rows.get(*self.by_name.get(name)? as usize)
    }

    pub fn row_mut_by_name(&mut self, name: &OsString) -> Option<&mut Row> {
        let i = *self.by_name.get(name)?;
        self.rows.get_mut(i as usize)
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// Where a name is in the display order.
    pub fn index_of(&self, name: &OsString) -> Option<usize> {
        let raw = *self.by_name.get(name)?;
        self.order.iter().position(|&j| j == raw)
    }

    pub fn loc_of(&self, i: usize) -> Option<Loc> {
        self.row(i).map(|r| match &r.entry.extra {
            // the trash lists items by their old names; their place is their id
            hecate_satchel::core::vfs::Extra::Trash { id, .. } => Loc::Trash(std::path::PathBuf::from(id)),
            _ => self.loc.join(&r.entry.name),
        })
    }

    /// Hidden rows and filtered-out rows don't count.
    pub fn hidden_count(&self) -> usize {
        self.rows.len() - self.order.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hecate_satchel::core::vfs::Kind;
    use std::sync::Arc;

    struct NoDb;
    impl hecate_satchel::core::mime::MimeLookup for NoDb {
        fn by_name(&self, _: &std::ffi::OsStr) -> hecate_satchel::core::mime::NameGuess {
            Default::default()
        }
        fn by_content(&self, _: &[u8]) -> Option<String> {
            None
        }
        fn is_subclass(&self, _: &str, _: &str) -> bool {
            false
        }
    }

    fn entry(name: &str, dir: bool, size: u64) -> Entry {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("x");
        if dir {
            std::fs::create_dir(&p).unwrap();
        } else {
            std::fs::write(&p, vec![0u8; size as usize]).unwrap();
        }
        let mut e = Entry::from_path(&p).unwrap();
        e.name = name.into();
        assert_eq!(e.kind, if dir { Kind::Dir } else { Kind::File });
        e
    }

    fn view() -> ViewSettings {
        ViewSettings {
            sort_by: SortBy::Natural,
            sort_reverse: false,
            sort_dir_first: true,
            show_hidden: false,
            linemode: Linemode::Size,
        }
    }

    fn names(f: &Folder) -> Vec<String> {
        (0..f.len()).map(|i| f.row(i).unwrap().shown.clone()).collect()
    }

    #[test]
    fn watcher_changes_during_a_reload_survive_an_older_listing() {
        let mimes = Mimes::new(Arc::new(NoDb));
        let caps = Caps {
            writable: true,
            watch: WatchMode::Notify,
            remote: false,
        };
        let row = |n: &str| Row::new(entry(n, false, 1), &mimes);
        let mut f = Folder::new(Loc::local("/x"), view(), caps);
        f.push(vec![row("a"), row("b")]);
        f.done(Ok(()));
        // a reload starts (as when the folder comes back on screen) ...
        f.incoming = Some(Vec::new());
        // ... the watcher sees c appear and a go while it runs ...
        f.apply(vec![("c".into(), Some(row("c"))), ("a".into(), None)]);
        assert_eq!(names(&f), ["b", "c"]);
        // ... and the listing had read the folder before either.
        f.push(vec![row("a"), row("b")]);
        f.done(Ok(()));
        assert_eq!(names(&f), ["b", "c"]);
        // a later reload doesn't replay them again
        f.incoming = Some(Vec::new());
        f.push(vec![row("a"), row("b")]);
        f.done(Ok(()));
        assert_eq!(names(&f), ["a", "b"]);
    }

    #[test]
    fn folders_first_natural_order_hidden_left_out() {
        let mimes = Mimes::new(Arc::new(NoDb));
        let caps = Caps {
            writable: true,
            watch: WatchMode::Notify,
            remote: false,
        };
        let mut f = Folder::new(Loc::local("/x"), view(), caps);
        f.push(
            [
                ("file10", false),
                ("file2", false),
                ("b", true),
                (".hidden", false),
                ("A", true),
            ]
            .into_iter()
            .map(|(n, d)| Row::new(entry(n, d, 3), &mimes))
            .collect(),
        );
        f.done(Ok(()));
        assert_eq!(names(&f), ["A", "b", "file2", "file10"]);
        let mut v = view();
        v.show_hidden = true;
        v.sort_reverse = true;
        f.set_view(v);
        assert_eq!(names(&f), ["b", "A", "file10", "file2", ".hidden"]);
        f.set_filter(Some(NameFilter::new("file", true, false)));
        assert_eq!(names(&f), ["file10", "file2"]);
        assert_eq!(f.index_of(&"file2".into()), Some(1));
    }

    #[test]
    fn watcher_changes_add_replace_and_remove() {
        let mimes = Mimes::new(Arc::new(NoDb));
        let caps = Caps {
            writable: true,
            watch: WatchMode::Notify,
            remote: false,
        };
        let mut f = Folder::new(Loc::local("/x"), view(), caps);
        f.push(vec![
            Row::new(entry("a", false, 1), &mimes),
            Row::new(entry("b", false, 1), &mimes),
        ]);
        f.done(Ok(()));
        f.apply(vec![
            ("a".into(), None),
            ("c".into(), Some(Row::new(entry("c", false, 9), &mimes))),
            ("b".into(), Some(Row::new(entry("b", false, 5), &mimes))),
        ]);
        assert_eq!(names(&f), ["b", "c"]);
        assert_eq!(f.row(0).unwrap().entry.size, 5);
    }

    #[test]
    fn a_reload_keeps_the_old_rows_until_it_is_done() {
        let mimes = Mimes::new(Arc::new(NoDb));
        let caps = Caps {
            writable: true,
            watch: WatchMode::Notify,
            remote: false,
        };
        let mut f = Folder::new(Loc::local("/x"), view(), caps);
        f.push(vec![Row::new(entry("old", false, 1), &mimes)]);
        f.done(Ok(()));
        f.incoming = Some(Vec::new());
        f.push(vec![Row::new(entry("new", false, 1), &mimes)]);
        assert_eq!(names(&f), ["old"]);
        f.done(Ok(()));
        assert_eq!(names(&f), ["new"]);
    }
}
