//! A tab: where it is, where it has been, its selection and its visual range. Folders
//! themselves live in the app (two tabs on one folder share its listing).

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;

use hecate_satchel::core::search::{Hit, Summary};
use hecate_satchel::core::search::{NameFilter, Search};
use hecate_satchel::core::vfs::Loc;

use super::model::Folder;

/// A search view in a tab (`s`, `S`): its results stand in for the current column.
pub struct SearchView {
    pub query: String,
    pub content: bool,
    /// The results as a folder of rows named by their path under `root`.
    pub folder: Folder,
    /// The hits behind the rows, by row name.
    pub hits: HashMap<OsString, Hit>,
    pub run: Option<std::sync::Arc<std::sync::Mutex<Search>>>,
    pub done: Option<Summary>,
    pub cursor: usize,
    pub offset: usize,
}

/// The find query (`/`, `?`) after the prompt closed: `n` and `N` use it.
#[derive(Clone, Debug)]
pub struct Find {
    pub filter: NameFilter,
    pub text: String,
}

pub struct Tab {
    pub cwd: Loc,
    pub back: Vec<Loc>,
    pub forward: Vec<Loc>,
    /// The cursor's name in each folder this tab has been in (so `h` then `l` comes back).
    pub cursors: HashMap<Loc, OsString>,
    pub cursor: usize,
    pub offset: usize,
    pub parent_offset: usize,
    pub preview_offset: usize,
    pub selected: HashSet<Loc>,
    /// Visual mode: where it started and whether it unselects (`V`).
    pub visual: Option<(usize, bool)>,
    pub find: Option<Find>,
    pub search: Option<SearchView>,
}

impl Tab {
    pub fn new(cwd: Loc) -> Tab {
        Tab {
            cwd,
            back: Vec::new(),
            forward: Vec::new(),
            cursors: HashMap::new(),
            cursor: 0,
            offset: 0,
            parent_offset: 0,
            preview_offset: 0,
            selected: HashSet::new(),
            visual: None,
            find: None,
            search: None,
        }
    }

    /// The label on the tab bar: the folder's name.
    pub fn label(&self) -> String {
        match &self.cwd {
            Loc::Trash(p) if p.as_os_str().is_empty() => "trash".into(),
            l => l.name().map(super::fmt::name).unwrap_or_else(|| "/".into()),
        }
    }

    /// The rows the visual range covers, in order.
    pub fn visual_range(&self) -> Option<std::ops::RangeInclusive<usize>> {
        self.visual
            .map(|(start, _)| start.min(self.cursor)..=start.max(self.cursor))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_visual_range_runs_either_way() {
        let mut t = Tab::new(Loc::local("/"));
        t.cursor = 2;
        t.visual = Some((5, false));
        assert_eq!(t.visual_range(), Some(2..=5));
        t.cursor = 7;
        assert_eq!(t.visual_range(), Some(5..=7));
    }

    #[test]
    fn a_tab_is_named_after_its_folder() {
        assert_eq!(Tab::new(Loc::local("/home/x/Downloads")).label(), "Downloads");
        assert_eq!(Tab::new(Loc::local("/")).label(), "/");
        assert_eq!(Tab::new(Loc::trash_root()).label(), "trash");
    }
}
