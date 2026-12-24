//! What the columns show: a folder's rows as the listing streams them in, sorted and filtered
//! by the folder's view settings, kept live by the watcher.
//!
//! Rows are made on the listing's thread ([`Row::new`]: the type by name, the icon and the
//! sort key), so the UI thread only merges batches and sorts by keys it already has.

use std::cmp::Ordering;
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

    /// Takes a newer look at the same name, keeping what is counted apart from the listing.
    fn refresh(&mut self, new: Row) {
        *self = Row {
            items: self.items,
            git: self.git,
            ..new
        };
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

/// The view's order of two rows of one folder; equal only for the same name.
fn compare(v: &ViewSettings, a: &Row, b: &Row) -> Ordering {
    let group = |r: &Row| u8::from(!(v.sort_dir_first && r.is_dir()));
    let primary = match v.sort_by {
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
    /// In no order: a row stays where it is while others come and go.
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
    /// Every row's index in the view's order; `order` is the part of it that shows.
    sorted: Vec<u32>,
    /// Rows came in that `sorted` doesn't have yet: a big folder's batches, until the last.
    unsorted: bool,
    /// Watcher changes that came in during a listing, played over it at its end: it may have
    /// read the folder before they happened.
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
            sorted: Vec::new(),
            unsorted: false,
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
                for r in batch {
                    self.add(r);
                }
                self.unsorted = true;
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
            self.rows.clear();
            self.by_name.clear();
            for mut r in rows {
                if let Some((items, git)) = old.get(&r.entry.name) {
                    r.items = *items;
                    r.git = *git;
                }
                self.add(r);
            }
        }
        self.play();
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
        if self.unsorted {
            // still coming in: its end sorts everything once
            self.replay.extend(changes);
            return;
        }
        if self.incoming.is_some() || matches!(self.listing, Listing::Loading | Listing::Slow) {
            self.replay.extend(changes.iter().cloned());
        }
        self.merge(changes);
    }

    /// Adds a row, or renews the one of that name: a listing also brings what the watcher told
    /// of while it ran. Only the trash holds different things under one name.
    fn add(&mut self, r: Row) -> u32 {
        let trashed = matches!(r.entry.extra, hecate_satchel::core::vfs::Extra::Trash { .. });
        if let Some(&i) = self.by_name.get(&r.entry.name)
            && !trashed
        {
            self.rows[i as usize].refresh(r);
            return i;
        }
        let i = self.rows.len() as u32;
        self.by_name.insert(r.entry.name.clone(), i);
        self.rows.push(r);
        i
    }

    /// Plays the changes kept during a listing over its rows; they need sorting after.
    fn play(&mut self) {
        if self.replay.is_empty() {
            return;
        }
        // the last word on each name
        let mut last: HashMap<OsString, Option<Row>> = std::mem::take(&mut self.replay).into_iter().collect();
        self.rows.retain_mut(|r| match last.remove(&r.entry.name) {
            None => true,
            Some(None) => false,
            Some(Some(new)) => {
                r.refresh(new);
                true
            }
        });
        self.rows.extend(last.into_values().flatten());
        self.by_name = (0..)
            .zip(&self.rows)
            .map(|(i, r)| (r.entry.name.clone(), i))
            .collect();
    }

    /// Puts changes into the sorted rows where they belong. A busy folder sends a batch twenty
    /// times a second, so this costs a search per change and a pass over the index lists, never
    /// a sort of the folder.
    fn merge(&mut self, changes: Vec<(OsString, Option<Row>)>) {
        let last: HashMap<OsString, Option<Row>> = changes.into_iter().collect();
        // rows that leave their place in the lists, and the ones that get a (new) one
        let mut taken = vec![false; self.rows.len()];
        let mut gone: Vec<u32> = Vec::new();
        let mut placed: Vec<u32> = Vec::new();
        let mut new: Vec<Row> = Vec::new();
        for (name, row) in last {
            let at = self.by_name.get(&name).copied();
            match (at, row) {
                (Some(i), Some(row)) => {
                    let mut next = self.rows[i as usize].clone();
                    next.refresh(row);
                    let stays = compare(&self.view, &self.rows[i as usize], &next).is_eq();
                    // the chooser's filter may think otherwise of it now
                    if !stays || self.pick.is_some() {
                        taken[i as usize] = true;
                        placed.push(i);
                    }
                    self.rows[i as usize] = next;
                }
                (Some(i), None) => {
                    taken[i as usize] = true;
                    gone.push(i);
                    self.by_name.remove(&name);
                }
                (None, Some(row)) => new.push(row),
                (None, None) => {}
            }
        }
        if placed.is_empty() && gone.is_empty() && new.is_empty() {
            return;
        }

        // the last rows move into the holes: as many stay past `left` as go before it
        let left = (self.rows.len() - gone.len()) as u32;
        let mut dead = vec![false; self.rows.len()];
        for i in &gone {
            dead[*i as usize] = true;
        }
        let mut place: Vec<u32> = (0..self.rows.len() as u32).collect();
        let holes = gone.iter().copied().filter(|i| *i < left);
        let movers = (left..self.rows.len() as u32).filter(|i| !dead[*i as usize]);
        for (hole, from) in holes.zip(movers) {
            place[from as usize] = hole;
            self.rows.swap(from as usize, hole as usize);
            if let Some(at) = self.by_name.get_mut(&self.rows[hole as usize].entry.name)
                && *at == from
            {
                *at = hole;
            }
        }
        self.rows.truncate(left as usize);
        let now_at = |i: u32| place[i as usize];
        for list in [&mut self.sorted, &mut self.order] {
            list.retain(|i| !taken[*i as usize]);
            for i in list.iter_mut() {
                *i = now_at(*i);
            }
        }

        let mut placed: Vec<u32> = placed.into_iter().map(now_at).collect();
        placed.extend(new.into_iter().map(|r| self.add(r)).collect::<Vec<_>>());
        placed.sort_by(|a, b| compare(&self.view, &self.rows[*a as usize], &self.rows[*b as usize]));
        let shown: Vec<u32> = placed
            .iter()
            .copied()
            .filter(|i| self.shows(&self.rows[*i as usize]))
            .collect();
        self.sorted = self.with(&self.sorted, placed);
        self.order = self.with(&self.order, shown);
    }

    /// The indexes of `list` and `add`, both in the view's order, as one.
    fn with(&self, list: &[u32], add: Vec<u32>) -> Vec<u32> {
        let mut out = Vec::with_capacity(list.len() + add.len());
        let mut from = 0;
        for i in add {
            let at = from + self.before(&list[from..], &self.rows[i as usize]);
            out.extend_from_slice(&list[from..at]);
            out.push(i);
            from = at;
        }
        out.extend_from_slice(&list[from..]);
        out
    }

    /// How many of `list` (in the view's order) come before `r`.
    fn before(&self, list: &[u32], r: &Row) -> usize {
        list.partition_point(|&j| compare(&self.view, &self.rows[j as usize], r).is_lt())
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

    /// Sorts the rows by the view settings and rebuilds the display order.
    pub fn resort(&mut self) {
        let (v, rows) = (&self.view, &self.rows);
        self.sorted = (0..rows.len() as u32).collect();
        self.sorted
            .sort_by(|a, b| compare(v, &rows[*a as usize], &rows[*b as usize]));
        self.unsorted = false;
        self.refilter();
    }

    /// Set the file chooser's filter.
    pub fn set_pick(&mut self, pick: Option<Pick>) {
        self.pick = pick;
        self.refilter();
    }

    fn refilter(&mut self) {
        self.order = self
            .sorted
            .iter()
            .copied()
            .filter(|i| self.shows(&self.rows[*i as usize]))
            .collect();
    }

    /// Whether a row shows: hidden files, the filter and the chooser's own.
    fn shows(&self, r: &Row) -> bool {
        (self.view.show_hidden || !r.entry.is_hidden())
            && self.filter.as_ref().is_none_or(|f| f.is_match(&r.entry.name))
            && (r.is_dir() || self.pick.as_ref().is_none_or(|p| p(r)))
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
        let i = *self.by_name.get(name)?;
        let r = &self.rows[i as usize];
        let at = self.before(&self.order, r);
        // the trash can hold one name twice: the one meant is among its equals
        self.order[at..]
            .iter()
            .take_while(|&&j| compare(&self.view, &self.rows[j as usize], r).is_eq())
            .position(|&j| j == i)
            .map(|n| at + n)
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
pub(super) mod tests {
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

    /// A folder with `n` files, for the list's tests.
    pub fn files(n: usize) -> Folder {
        let caps = Caps {
            writable: true,
            watch: WatchMode::Notify,
            remote: false,
        };
        let mimes = Mimes::new(Arc::new(NoDb));
        let mut f = Folder::new(Loc::local("/x"), view(), caps);
        f.push(
            (0..n)
                .map(|i| Row::new(entry(&format!("file{i}"), false, 1), &mimes))
                .collect(),
        );
        f.done(Ok(()));
        f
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

    fn local() -> Folder {
        let caps = Caps {
            writable: true,
            watch: WatchMode::Notify,
            remote: false,
        };
        Folder::new(Loc::local("/x"), view(), caps)
    }

    /// A small generator, so a failing round can be run again.
    struct Dice(u64);
    impl Dice {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
    }

    #[test]
    fn merged_changes_end_where_a_full_sort_puts_them() {
        let mimes = Mimes::new(Arc::new(NoDb));
        let (file, dir) = (entry("f", false, 1), entry("d", true, 0));
        let mut dice = Dice(0x5a7c_4e11);
        let make = |dice: &mut Dice, n: u64| {
            let is_dir = n.is_multiple_of(5);
            let mut e = if is_dir { dir.clone() } else { file.clone() };
            let hidden = if n.is_multiple_of(7) { "." } else { "" };
            let ext = ["txt", "png", "rs"][(n % 3) as usize];
            e.name = format!("{hidden}n{n}.{ext}").into();
            if !is_dir {
                e.size = dice.below(50);
            }
            (e.name.clone(), Row::new(e, &mimes))
        };
        for (round, by) in [
            SortBy::Natural,
            SortBy::Alphabetical,
            SortBy::Size,
            SortBy::Mtime,
            SortBy::Extension,
            SortBy::Mime,
        ]
        .into_iter()
        .cycle()
        .take(60)
        .enumerate()
        {
            let mut f = local();
            f.view.sort_by = by;
            f.view.sort_reverse = round % 2 == 1;
            f.view.sort_dir_first = round % 3 != 0;
            f.view.show_hidden = round % 4 == 0;
            if round % 5 == 0 {
                f.set_filter(Some(NameFilter::new("1", true, false)));
            }
            f.push((0..60).map(|n| make(&mut dice, n).1).collect());
            f.done(Ok(()));
            for _ in 0..8 {
                let changes = (0..dice.below(12))
                    .map(|_| {
                        let n = dice.below(90);
                        let (name, row) = make(&mut dice, n);
                        (name, (dice.below(3) > 0).then_some(row))
                    })
                    .collect();
                f.apply(changes);
                for (i, r) in f.rows.iter().enumerate() {
                    assert_eq!(f.by_name[r.name()], i as u32);
                }
                assert_eq!(f.by_name.len(), f.rows.len());
                for i in 0..f.len() {
                    assert_eq!(f.index_of(f.row(i).unwrap().name()), Some(i));
                }
                let merged = (f.sorted.clone(), f.order.clone());
                f.resort();
                assert_eq!(
                    merged,
                    (f.sorted.clone(), f.order.clone()),
                    "round {round}, {by:?}"
                );
            }
        }
    }

    /// Every row once, found by its name, and the lists in the view's order.
    fn holds_together(f: &mut Folder, what: &str) {
        for (i, r) in f.rows.iter().enumerate() {
            assert_eq!(
                f.by_name.get(r.name()),
                Some(&(i as u32)),
                "{what}: {:?}",
                r.name()
            );
        }
        assert_eq!(f.by_name.len(), f.rows.len(), "{what}");
        let lists = (f.sorted.clone(), f.order.clone());
        f.resort();
        assert_eq!(lists, (f.sorted.clone(), f.order.clone()), "{what}");
    }

    #[test]
    fn a_name_the_watcher_and_the_listing_both_bring_is_one_row() {
        let mimes = Mimes::new(Arc::new(NoDb));
        let row = |n: &str| Row::new(entry(n, false, 1), &mimes);
        for reload in [false, true] {
            let mut f = local();
            f.push(vec![row("a"), row("b")]);
            if reload {
                f.done(Ok(()));
                f.incoming = Some(Vec::new());
                f.push(vec![row("a"), row("b")]);
            }
            // made while the listing runs, which then gets to it too
            f.apply(vec![("c".into(), Some(row("c"))), ("d".into(), Some(row("d")))]);
            f.push(vec![row("c"), row("d"), row("e"), row("e")]);
            f.done(Ok(()));
            assert_eq!(names(&f), ["a", "b", "c", "d", "e"], "reload {reload}");
            holds_together(&mut f, "listed");
            f.apply(vec![("a".into(), None), ("c".into(), None), ("d".into(), None)]);
            assert_eq!(names(&f), ["b", "e"], "reload {reload}");
            holds_together(&mut f, "deleted");
        }
    }

    #[test]
    fn a_file_deleted_before_the_listing_brings_it_stays_away() {
        let mimes = Mimes::new(Arc::new(NoDb));
        let row = |n: &str| Row::new(entry(n, false, 1), &mimes);
        let mut f = local();
        f.push(vec![row("a")]);
        f.apply(vec![("b".into(), None), ("a".into(), None)]);
        f.push(vec![row("b"), row("c")]);
        f.done(Ok(()));
        assert_eq!(names(&f), ["c"]);
    }

    /// The listing reads the folder in pieces while files come and go, and the watcher tells of
    /// each change at some point after it: whatever the order, the end is what is on disk.
    #[test]
    fn a_folder_that_changes_while_it_is_listed_ends_as_it_is() {
        let mimes = Mimes::new(Arc::new(NoDb));
        let file = entry("f", false, 1);
        let row = |n: u64, size: u64| {
            let mut e = file.clone();
            e.name = format!("n{n}").into();
            e.size = size;
            Row::new(e, &mimes)
        };
        for seed in 1..=200u64 {
            let mut dice = Dice(seed * 0x9e37_79b9);
            let mut disk: std::collections::BTreeMap<u64, u64> =
                (0..40).filter(|_| dice.below(3) > 0).map(|n| (n, 1)).collect();
            let mut f = local();
            if seed % 2 == 0 {
                f.push(disk.iter().map(|(n, s)| row(*n, *s)).collect());
                f.done(Ok(()));
                f.incoming = Some(Vec::new());
            }
            let mut told: Vec<(OsString, Option<Row>)> = Vec::new();
            for piece in 0..10 {
                for _ in 0..dice.below(8) {
                    let n = dice.below(40);
                    let now = (dice.below(2) > 0).then(|| dice.below(50) + 2);
                    match now {
                        Some(s) => disk.insert(n, s),
                        None => disk.remove(&n),
                    };
                    told.push((format!("n{n}").into(), now.map(|s| row(n, s))));
                }
                if dice.below(2) > 0 {
                    f.apply(std::mem::take(&mut told));
                }
                let read = disk.range(piece * 4..(piece + 1) * 4);
                f.push(read.map(|(n, s)| row(*n, *s)).collect());
            }
            f.apply(std::mem::take(&mut told));
            f.done(Ok(()));
            for _ in 0..2 {
                holds_together(&mut f, &format!("seed {seed}"));
                let on_screen: HashMap<String, u64> =
                    f.rows.iter().map(|r| (r.shown.clone(), r.entry.size)).collect();
                let there: HashMap<String, u64> = disk.iter().map(|(n, s)| (format!("n{n}"), *s)).collect();
                assert_eq!(on_screen, there, "seed {seed}");
                // and then `rm` of half of it
                let dead: Vec<u64> = disk.keys().copied().filter(|_| dice.below(2) > 0).collect();
                disk.retain(|n, _| !dead.contains(n));
                f.apply(dead.iter().map(|n| (format!("n{n}").into(), None)).collect());
            }
        }
    }

    #[test]
    fn a_changed_file_keeps_its_count_and_badge() {
        let mimes = Mimes::new(Arc::new(NoDb));
        let row = |n: &str, dir, size| Row::new(entry(n, dir, size), &mimes);
        let mut f = local();
        f.push(vec![row("d", true, 0), row("a", false, 1)]);
        f.done(Ok(()));
        f.row_mut_by_name(&"d".into()).unwrap().items = Some(4);
        f.row_mut_by_name(&"a".into()).unwrap().git = Some('M');
        f.apply(vec![
            ("a".into(), None),
            ("d".into(), Some(row("d", true, 0))),
            ("a".into(), Some(row("a", false, 9))),
        ]);
        assert_eq!(f.row_by_name(&"d".into()).unwrap().items, Some(4));
        let a = f.row_by_name(&"a".into()).unwrap();
        assert_eq!((a.git, a.entry.size), (Some('M'), 9));
    }

    #[test]
    fn changes_while_a_big_folder_comes_in_wait_for_its_end() {
        let mimes = Mimes::new(Arc::new(NoDb));
        let e = entry("x", false, 1);
        let row = |n: usize| {
            let mut e = e.clone();
            e.name = format!("{n:05}").into();
            Row::new(e, &mimes)
        };
        let mut f = local();
        f.push((0..5000).map(row).collect());
        let shown = f.len();
        f.apply(vec![("00007".into(), None), ("05000".into(), Some(row(5000)))]);
        assert_eq!(f.len(), shown, "nothing moves until it is in");
        f.done(Ok(()));
        assert_eq!(f.len(), 5000);
        assert_eq!(f.index_of(&"00007".into()), None);
        assert_eq!(f.index_of(&"05000".into()), Some(4999));
    }

    /// `cargo test --release -p hecate-satchel churn -- --ignored --nocapture`: a batch of the
    /// watcher in a folder of 100,000 files has to fit between two frames.
    #[test]
    #[ignore = "a timing, for a release build"]
    fn churn_in_a_big_folder() {
        let mimes = Mimes::new(Arc::new(NoDb));
        let e = entry("x", false, 1);
        let row = |n: usize| {
            let mut e = e.clone();
            e.name = format!("file-{n}.txt").into();
            (e.name.clone(), Row::new(e, &mimes))
        };
        let mut f = local();
        f.push((0..100_000).map(|n| row(n * 2).1).collect());
        f.done(Ok(()));
        let mut worst = std::time::Duration::ZERO;
        let start = std::time::Instant::now();
        for batch in 0..100 {
            // as they come: names all over the folder
            let changes = (0..50)
                .map(|i| row(((batch * 50 + i) * 39 % 200_000) | 1))
                .map(|(n, r)| (n, Some(r)))
                .collect();
            let t = std::time::Instant::now();
            f.apply(changes);
            worst = worst.max(t.elapsed());
        }
        println!("100 batches of 50: {:?}, the slowest {worst:?}", start.elapsed());
        assert!(worst < std::time::Duration::from_millis(16), "{worst:?}");
    }
}
