//! What the window list shows: an entry for each app with windows and each pinned app, in the
//! order they have in the bar, and what of it fits. Plain functions, so they are tested without a
//! display.

use std::collections::HashMap;
use std::sync::Arc;

use haiiro_iced::text::cells;
use hecate_ipc::Workspace;

use crate::config::Config;
use crate::ipc::compositor;
use crate::panels::bar::fmt;
use crate::panels::launcher::apps::App;

/// A cell of the bar's text, an icon's side and the room in and between entries, in px.
const CH: f32 = 8.;
const ICON: f32 = 16.;
pub const PAD: f32 = 8.;
pub const GAP: f32 = 4.;
/// The least of a title worth showing.
const TITLE_MIN: usize = 6;
/// At most this many windows have a line.
pub const LINES: usize = 4;

/// The installed apps, and which of them a window belongs to.
#[derive(Debug, Default, Clone)]
pub struct Apps {
    pub list: Vec<Arc<App>>,
    /// By the app id a window gives itself. An id nothing matches is remembered too.
    known: HashMap<String, Option<usize>>,
}

/// An entry's id without `.desktop`, as pins are kept.
pub fn stem(app: &App) -> &str {
    app.id.trim_end_matches(".desktop")
}

impl Apps {
    pub fn new(list: Vec<App>) -> Self {
        Apps {
            list: list.into_iter().map(Arc::new).collect(),
            known: HashMap::new(),
        }
    }

    /// Looks the app ids up, and gives back the new ones that have no app: it may have been
    /// installed since the list was read.
    pub fn learn<'a>(&mut self, app_ids: impl Iterator<Item = &'a str>) -> Vec<String> {
        let mut strangers = Vec::new();
        for id in app_ids.filter(|id| !id.is_empty()) {
            if !self.known.contains_key(id) {
                let at = self.find(id);
                if at.is_none() {
                    strangers.push(id.to_owned());
                }
                self.known.insert(id.to_owned(), at);
            }
        }
        strangers
    }

    /// The app whose windows call themselves `app_id`.
    pub fn of(&self, app_id: &str) -> Option<&Arc<App>> {
        self.known.get(app_id).copied().flatten().map(|i| &self.list[i])
    }

    /// A pinned app.
    pub fn pinned(&self, id: &str) -> Option<&Arc<App>> {
        self.list.iter().find(|a| stem(a) == id)
    }

    fn find(&self, app_id: &str) -> Option<usize> {
        let same = |a: &str| a.eq_ignore_ascii_case(app_id);
        let last = |id: &str| id.rsplit('.').next().unwrap_or(id).to_ascii_lowercase();
        let program = |a: &App| {
            let word = a
                .exec
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .trim_matches('"');
            word.rsplit('/').next().unwrap_or(word).to_owned()
        };
        // the surest sign first; within one, apps in menus before hidden ones
        let rules: [&dyn Fn(&App) -> bool; 5] = [
            &|a| stem(a) == app_id,
            &|a| same(stem(a)),
            &|a| same(&a.wm_class),
            // `kate` and `org.kde.kate`, but not two apps of the same name from different makers
            &|a| !(stem(a).contains('.') && app_id.contains('.')) && last(stem(a)) == last(app_id),
            &|a| same(&program(a)),
        ];
        rules.iter().find_map(|rule| {
            let hits = || (0..self.list.len()).filter(|i| rule(&self.list[*i]));
            hits().find(|i| !self.list[*i].hidden).or_else(|| hits().next())
        })
    }
}

/// One window of an entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Win {
    pub id: u64,
    pub title: String,
    /// Its workspace's number.
    pub workspace: Option<u8>,
    pub focused: bool,
    pub minimized: bool,
    pub urgent: bool,
    serial: u64,
}

/// One app in the list.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The desktop entry's id without `.desktop`; the windows' app id without one.
    pub key: String,
    pub name: String,
    pub app: Option<Arc<App>>,
    /// The app id its windows have, for the icon.
    pub app_id: String,
    pub pinned: bool,
    /// Oldest first.
    pub windows: Vec<Win>,
    /// Its windows are the list's to show. Not so for a pinned app that has them only on other
    /// workspaces, when the list is about this one: it looks closed, and a click goes there.
    pub here: bool,
}

impl Entry {
    /// The window in use, if it is this app's.
    pub fn in_use(&self) -> Option<&Win> {
        self.windows.iter().find(|w| w.focused && self.here)
    }

    pub fn urgent(&self) -> bool {
        self.here && self.windows.iter().any(|w| w.urgent)
    }

    /// The window a click goes to: the last one used, and with one in use the next in order.
    pub fn next(&self) -> Option<&Win> {
        if let Some(at) = self.windows.iter().position(|w| w.focused) {
            return self.windows.get((at + 1) % self.windows.len());
        }
        self.recent()
    }

    /// The window `forward` or back from the one in use.
    pub fn step(&self, forward: bool) -> Option<&Win> {
        let n = self.windows.len();
        match self.windows.iter().position(|w| w.focused) {
            Some(at) => self.windows.get((at + if forward { 1 } else { n - 1 }) % n),
            None => self.recent(),
        }
    }

    /// The window in use, else the last one that was.
    pub fn current(&self) -> Option<&Win> {
        self.windows.iter().find(|w| w.focused).or_else(|| self.recent())
    }

    fn recent(&self) -> Option<&Win> {
        self.windows.iter().max_by_key(|w| (!w.minimized, w.serial, w.id))
    }

    /// The windows with a line: at most [`LINES`], the one in use among them.
    pub fn lines(&self) -> &[Win] {
        if !self.here {
            return &[];
        }
        let n = self.windows.len();
        let used = self.windows.iter().position(|w| w.focused).unwrap_or(0);
        let from = (used + 1).saturating_sub(LINES).min(n.saturating_sub(LINES));
        &self.windows[from..n.min(from + LINES)]
    }
}

/// The list for the bar of `output`: pinned apps that are open, the other open ones in the order
/// they came, then pinned apps that are not open.
pub fn entries(
    c: &compositor::State,
    apps: &Apps,
    pinned: &[String],
    this_workspace: bool,
    output: Option<&str>,
) -> Vec<Entry> {
    let active = |w: &&Workspace| w.is_active && (w.output.is_none() || w.output.as_deref() == output);
    let shown = c.workspaces.iter().find(active).map(|w| w.id);
    let mut windows: Vec<&hecate_ipc::Window> = c.windows.iter().filter(|w| !w.skip_taskbar).collect();
    windows.sort_by_key(|w| w.id);

    let mut open: Vec<Entry> = Vec::new();
    for w in windows {
        let app_id = w.app_id.as_deref().unwrap_or("");
        let app = apps.of(app_id);
        let title = fmt::one_line(w.title.as_deref().unwrap_or(""));
        let key = match app {
            Some(a) => stem(a).to_owned(),
            None if app_id.is_empty() => format!("window {}", w.id),
            None => app_id.to_owned(),
        };
        let here =
            !this_workspace || w.workspace_id == shown || (w.omnipresent && w.output.as_deref() == output);
        let name = match app {
            Some(a) => a.name.to_lowercase(),
            None if app_id.is_empty() => title.to_lowercase(),
            None => fmt::app_name(app_id),
        };
        let win = Win {
            id: w.id,
            title: own_title(&title, &name),
            workspace: c
                .workspaces
                .iter()
                .find(|s| Some(s.id) == w.workspace_id)
                .map(|s| s.idx),
            focused: Some(w.id) == c.focused_window,
            minimized: w.is_minimized,
            urgent: w.is_urgent,
            serial: w.focus_serial,
        };
        let at = open.iter().position(|e| e.key == key).unwrap_or_else(|| {
            open.push(Entry {
                pinned: pinned.contains(&key),
                key,
                name,
                app: app.cloned(),
                app_id: app_id.to_owned(),
                windows: Vec::new(),
                here: false,
            });
            open.len() - 1
        });
        let e = &mut open[at];
        if here && !e.here {
            // those before it are elsewhere
            e.windows.clear();
            e.here = true;
        }
        if here == e.here {
            e.windows.push(win);
        }
    }
    let mut out: Vec<Entry> = Vec::new();
    let mut closed: Vec<Entry> = Vec::new();
    for id in pinned {
        match open.iter().position(|e| e.key == *id) {
            Some(at) => {
                let e = open.remove(at);
                if e.here { out.push(e) } else { closed.push(e) }
            }
            // an app that is gone has nothing to show or start
            None => {
                if let Some(app) = apps.pinned(id)
                    && !closed.iter().chain(&out).any(|e| e.key == *id)
                {
                    closed.push(Entry {
                        key: id.clone(),
                        name: app.name.to_lowercase(),
                        app: Some(app.clone()),
                        app_id: String::new(),
                        pinned: true,
                        windows: Vec::new(),
                        here: false,
                    });
                }
            }
        }
    }
    out.extend(open.into_iter().filter(|e| e.here));
    out.extend(closed);
    out
}

/// A window's title without its app's name at the end (`notes.md — Scribe`): the icon says it.
fn own_title(title: &str, name: &str) -> String {
    for dash in [" — ", " – ", " - "] {
        if let Some((rest, app)) = title.rsplit_once(dash)
            && !rest.trim().is_empty()
            && (app.eq_ignore_ascii_case(name) || app.to_lowercase().ends_with(&format!(" {name}")))
        {
            return rest.trim().to_owned();
        }
    }
    if title.is_empty() {
        name.to_owned()
    } else {
        title.to_owned()
    }
}

/// What of the list the bar has room for.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Fit {
    /// The entries shown, by index.
    pub shown: Vec<usize>,
    /// Those behind `+N`.
    pub hidden: Vec<usize>,
    /// How many cells ([`cells`]) the title of the app in use gets; 0 for none.
    pub title: usize,
}

/// The unread count as it is written.
pub fn count(unread: usize) -> String {
    if unread > 99 {
        "99+".into()
    } else {
        unread.to_string()
    }
}

fn badge(unread: usize) -> f32 {
    if unread == 0 {
        0.
    } else {
        PAD + CH * (count(unread).len() + 1) as f32
    }
}

/// Fits `entries` into `width`: the title gives way first, then pinned apps that are not open go,
/// from the end, then open ones, and at last the title. The app in use stays.
pub fn fit(entries: &[Entry], unread: &[usize], title: bool, width: f32) -> Fit {
    let used = entries.iter().position(|e| e.in_use().is_some());
    let wanted = used
        .filter(|_| title)
        .and_then(|i| entries[i].in_use())
        .map_or(0, |w| cells(&w.title));
    let least = wanted.min(TITLE_MIN);
    let mut shown: Vec<usize> = (0..entries.len()).collect();
    let mut hidden: Vec<usize> = Vec::new();
    let room = |shown: &[usize], hidden: usize| {
        let icons = |i: &usize| 2. * PAD + ICON + badge(unread.get(*i).copied().unwrap_or(0)) + GAP;
        let more = if hidden == 0 { 0. } else { more_width(hidden) };
        width - shown.iter().map(icons).sum::<f32>() - more
    };
    let words = |cells: usize| if cells == 0 { 0. } else { PAD + CH * cells as f32 };
    while room(&shown, hidden.len()) < words(least) {
        let from_end = |open: bool| {
            shown
                .iter()
                .rposition(|i| Some(*i) != used && entries[*i].here == open)
        };
        let Some(at) = from_end(false).or_else(|| from_end(true)) else {
            break;
        };
        hidden.push(shown.remove(at));
    }
    hidden.sort_unstable();
    let left = (room(&shown, hidden.len()) - PAD) / CH;
    let title = (left.max(0.) as usize).min(wanted);
    Fit {
        title: if title < least { 0 } else { title },
        shown,
        hidden,
    }
}

/// `+N` with 6 px on both sides.
fn more_width(hidden: usize) -> f32 {
    12. + CH * (1 + hidden.to_string().len()) as f32
}

/// `title` in `room` cells, ending in `...` where it is cut.
pub fn cut(title: &str, room: usize) -> String {
    if cells(title) <= room {
        return title.to_owned();
    }
    let room = room.saturating_sub(3);
    let fits = |end: &usize| cells(&title[..*end]) <= room;
    let end = title.char_indices().map(|(i, _)| i).take_while(fits).last();
    format!("{}...", title[..end.unwrap_or(0)].trim_end())
}

/// The list this bar shows with `cfg`.
pub fn of(cfg: &Config, c: &compositor::State, apps: &Apps, output: Option<&str>) -> Vec<Entry> {
    let this_workspace = cfg.window_list.from == super::THIS_WORKSPACE;
    entries(c, apps, &cfg.window_list.pinned, this_workspace, output)
}

/// `pinned` with `id` pinned, or not any more.
pub fn pin(pinned: &[String], id: &str) -> Vec<String> {
    let mut out: Vec<String> = pinned.iter().filter(|p| *p != id).cloned().collect();
    if out.len() == pinned.len() {
        out.push(id.to_owned());
    }
    out
}
