//! Who holds what: the store, Crossroads and what runs right now, put together per app.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use super::grants::{Entry, Known, Remembered, Target};
use crate::panels::bar::fmt::app_name;

/// What a program does right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sense {
    Microphone,
    Camera,
    Screen,
    /// It has the pointer and keyboard.
    Control,
}

/// Which marks an app's row in the list shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Holds {
    pub mic: bool,
    pub camera: bool,
    pub screen: bool,
    pub keys: bool,
    pub remote: bool,
    pub background: bool,
}

/// What can be done with one line of an app.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    None,
    /// Take it back, after the question.
    Forget {
        targets: Vec<Target>,
        ask: String,
    },
    /// The settings page that decides it.
    Open(&'static str),
}

/// One line of an app: what it may, how, and since when.
#[derive(Debug, Clone, PartialEq)]
pub struct Grant {
    pub may: &'static str,
    pub how: String,
    /// Seconds since the epoch.
    pub since: Option<u64>,
    pub act: Act,
}

#[derive(Debug, Clone, PartialEq)]
pub struct App {
    /// What tells it apart from the others: its id, or its name when no portal knows it.
    pub key: String,
    pub name: String,
    pub holds: Holds,
    /// What it does right now: `listens now`.
    pub now: Option<&'static str>,
    pub rows: Vec<Grant>,
}

/// What the list is made from, beside the store.
pub struct Around<'a> {
    pub known: &'a Known,
    /// The programs that sense something, by the name they give.
    pub live: &'a [(String, Sense)],
    /// The ids of the programs that start at login.
    pub autostart: &'a BTreeSet<String>,
    /// How the shell shows the notifications of the app of this name.
    pub notify: &'a dyn Fn(&str) -> &'static str,
    /// The page that lists what starts at login is there to open.
    pub startup_page: bool,
}

/// The name of an app the portal couldn't name: every such program shares the empty id.
const UNNAMED: &str = "programs without a name";

/// What is gathered for one app before its lines are written.
#[derive(Default)]
struct Held<'a> {
    id: Option<&'a str>,
    /// The id, or the name a program gives.
    called: String,
    entries: Vec<&'a Entry>,
    remembered: Vec<&'a Remembered>,
    shortcuts: usize,
    live: Vec<Sense>,
}

impl Held<'_> {
    /// Whether there is anything to list it for. That it may notify is no choice anyone made:
    /// the portal writes that down by itself.
    fn listed(&self) -> bool {
        !self.remembered.is_empty()
            || self.shortcuts > 0
            || !self.live.is_empty()
            || self
                .entries
                .iter()
                .any(|e| e.table != "notifications" || self.answer(e) != Some("yes"))
    }

    /// The first word of its answer in `entry`.
    fn answer<'e>(&self, entry: &'e Entry) -> Option<&'e str> {
        entry.apps.get(self.id?)?.first().map(String::as_str)
    }

    fn entry(&self, table: &str, id: &str) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|e| e.table == table && e.id == id)
            .copied()
    }

    fn perm(&self, e: &Entry) -> Target {
        Target::Perm {
            table: e.table,
            id: e.id.clone(),
            app: self.id.unwrap_or_default().to_owned(),
        }
    }

    /// A line for a yes, no or "ask" kept in `entry`. `refused` ends the question that takes a
    /// "no" back, `allowed` the one that takes a "yes" back.
    fn answered(
        &self,
        may: &'static str,
        entry: Option<&Entry>,
        name: &str,
        allowed: &str,
        refused: &str,
    ) -> Grant {
        let (how, ask) = match entry.and_then(|e| self.answer(e)) {
            Some("yes") => ("allowed", Some(format!("forget that {name} {allowed}?"))),
            Some("no") => (
                "refused",
                Some(format!("forget that {name} was refused {refused}?")),
            ),
            Some(_) => ("asks every time", None),
            None => ("never asked", None),
        };
        let act = match (ask, entry) {
            (Some(ask), Some(e)) => Act::Forget {
                targets: vec![self.perm(e)],
                ask,
            },
            _ => Act::None,
        };
        Grant {
            may,
            how: how.into(),
            since: None,
            act,
        }
    }

    /// What Crossroads remembers of the kind `kind` (`None`: a plain share).
    fn of_kind<'s>(&'s self, kind: Option<&'s str>) -> impl Iterator<Item = &'s Remembered> {
        self.remembered
            .iter()
            .copied()
            .filter(move |r| r.grant.as_ref().map(|g| g.kind.as_str()) == kind)
    }
}

/// How long a remembered choice stands.
fn stands(r: &Remembered) -> &'static str {
    if r.persist_mode >= 2 {
        "without asking"
    } else {
        "while it runs"
    }
}

/// `keyboard and pointer`.
fn devices(r: &Remembered) -> String {
    let Some(g) = &r.grant else {
        return String::new();
    };
    let words: Vec<_> = [
        (g.keyboard, "keyboard"),
        (g.pointer, "pointer"),
        (g.touch, "touch"),
        (g.clipboard, "clipboard"),
    ]
    .into_iter()
    .filter_map(|(on, w)| on.then_some(w))
    .collect();
    match words.split_last() {
        None => "nothing".into(),
        Some((last, [])) => (*last).to_owned(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// The lines of the screen: what is remembered, and what the store keeps without Crossroads
/// knowing it.
fn screens(held: &Held, name: &str, rows: &mut Vec<Grant>) {
    let forget = |target, what: &str| Act::Forget {
        targets: vec![target],
        ask: format!("forget that {name} may share {what}?"),
    };
    let before = rows.len();
    for r in held.of_kind(None) {
        let what = match r.sources.as_slice() {
            [] => "the screen".to_owned(),
            s => s.join(", "),
        };
        let how = if r.persist_mode >= 2 {
            "without asking again"
        } else {
            "while it runs"
        };
        rows.push(Grant {
            may: "share the screen",
            how: format!("{what}, {how}"),
            since: r.created.filter(|t| *t > 0),
            act: forget(Target::Token(r.token.clone()), &what),
        });
    }
    kept(
        held,
        "screencast",
        "share the screen",
        "share the screen",
        name,
        rows,
    );
    if rows.len() == before {
        rows.push(Grant {
            may: "share the screen",
            how: "asks every time".into(),
            since: None,
            act: Act::None,
        });
    }
}

/// The lines for what the store keeps in `table` and Crossroads doesn't know of, or can't be
/// asked about: forgettable all the same.
fn kept(held: &Held, table: &str, may: &'static str, ask: &str, name: &str, rows: &mut Vec<Grant>) {
    for e in held.entries.iter().filter(|e| e.table == table) {
        let known = |t: &String| held.remembered.iter().any(|r| r.token == *t);
        if e.token.as_ref().is_some_and(known) {
            continue;
        }
        let target = match &e.token {
            Some(t) => Target::Token(t.clone()),
            None => held.perm(e),
        };
        rows.push(Grant {
            may,
            how: "a choice kept from before".into(),
            since: None,
            act: Act::Forget {
                targets: vec![target],
                ask: format!("forget that {name} may {ask}?"),
            },
        });
    }
}

/// The store's location answer: how precisely, then when it was last used.
fn location(held: &Held, name: &str) -> Grant {
    let entry = held.entry("location", "location");
    let how = match entry.and_then(|e| held.answer(e)) {
        None => "never asked".to_owned(),
        Some(a) => match a.to_ascii_uppercase().as_str() {
            "NONE" => "refused".into(),
            "COUNTRY" => "allowed, to the country".into(),
            "CITY" => "allowed, to the city".into(),
            "NEIGHBORHOOD" => "allowed, to the neighbourhood".into(),
            "STREET" => "allowed, to the street".into(),
            "EXACT" => "allowed, exactly".into(),
            _ => "allowed".into(),
        },
    };
    let act = entry.map_or(Act::None, |e| Act::Forget {
        targets: vec![held.perm(e)],
        ask: format!("forget what {name} was answered about where you are?"),
    });
    Grant {
        may: "know where you are",
        how,
        since: None,
        act,
    }
}

fn rows(held: &Held, name: &str, around: &Around) -> Vec<Grant> {
    let mut rows = Vec::new();
    screens(held, name, &mut rows);
    for (kind, table, may) in [
        ("desktop", "remote-desktop", "control the desktop"),
        ("capture", "input-capture", "take over the input"),
    ] {
        for r in held.of_kind(Some(kind)) {
            rows.push(Grant {
                may,
                how: format!("{}, {}", devices(r), stands(r)),
                since: r.created.filter(|t| *t > 0),
                act: Act::Forget {
                    targets: vec![Target::Token(r.token.clone())],
                    ask: format!("forget that {name} may {may}?"),
                },
            });
        }
        kept(held, table, may, may, name, &mut rows);
    }
    rows.push(held.answered(
        "use the camera",
        held.entry("devices", "camera"),
        name,
        "may use the camera",
        "the camera",
    ));
    for (id, may, what) in [
        ("microphone", "use the microphone", "the microphone"),
        ("speakers", "use the speakers", "the speakers"),
    ] {
        if let Some(e) = held.entry("devices", id) {
            rows.push(held.answered(may, Some(e), name, &format!("may use {what}"), what));
        }
    }
    let shortcuts = match held.shortcuts {
        0 => None,
        1 => Some("1 set of keys".to_owned()),
        n => Some(format!("{n} sets of keys")),
    };
    rows.push(Grant {
        may: "shortcuts",
        act: match shortcuts {
            Some(_) => Act::Open("shortcuts"),
            None => Act::None,
        },
        how: shortcuts.unwrap_or_else(|| "none".into()),
        since: None,
    });
    rows.push(held.answered(
        "run in the background",
        held.entry("background", "background"),
        name,
        "may run in the background",
        "the background",
    ));
    let id = held.id.filter(|i| !i.is_empty());
    let starts = around
        .autostart
        .iter()
        .any(|a| id.is_some_and(|i| a.eq_ignore_ascii_case(i)) || a.eq_ignore_ascii_case(name));
    rows.push(Grant {
        may: "start at login",
        how: if starts { "yes" } else { "no" }.into(),
        since: None,
        act: if around.startup_page {
            Act::Open("startup apps")
        } else {
            Act::None
        },
    });
    let refused = held
        .entry("notifications", "notification")
        .filter(|e| held.answer(e) == Some("no"));
    rows.push(match refused {
        Some(e) => held.answered("notify", Some(e), name, "may notify", "to notify"),
        None => Grant {
            may: "notify",
            how: (around.notify)(name).into(),
            since: None,
            act: Act::Open("notifications"),
        },
    });
    rows.push(location(held, name));
    for (table, may, allowed, refused) in [
        (
            "screenshot",
            "take screenshots",
            "may take screenshots",
            "screenshots",
        ),
        (
            "wallpaper",
            "set the wallpaper",
            "may set the wallpaper",
            "the wallpaper",
        ),
        (
            "inhibit",
            "keep the computer awake",
            "may keep the computer awake",
            "that",
        ),
        (
            "gamemode",
            "turn on game mode",
            "may turn on game mode",
            "game mode",
        ),
        (
            "usb",
            "use a usb device",
            "may use that usb device",
            "a usb device",
        ),
    ] {
        for e in held.entries.iter().filter(|e| e.table == table) {
            // the inhibit table lists what it may inhibit rather than a yes
            let grant = if table == "inhibit" {
                Grant {
                    may,
                    how: "allowed".into(),
                    since: None,
                    act: Act::Forget {
                        targets: vec![held.perm(e)],
                        ask: format!("forget that {name} {allowed}?"),
                    },
                }
            } else {
                held.answered(may, Some(e), name, allowed, refused)
            };
            rows.push(grant);
        }
    }
    rows
}

fn holds(held: &Held) -> Holds {
    let yes = |table, id| held.entry(table, id).and_then(|e| held.answer(e)) == Some("yes");
    let live = |s| held.live.contains(&s);
    let stored = |table| held.entries.iter().any(|e| e.table == table);
    Holds {
        mic: live(Sense::Microphone) || yes("devices", "microphone"),
        camera: live(Sense::Camera) || yes("devices", "camera"),
        screen: live(Sense::Screen) || held.of_kind(None).next().is_some() || stored("screencast"),
        keys: held.shortcuts > 0,
        remote: live(Sense::Control)
            || held.of_kind(Some("desktop")).next().is_some()
            || held.of_kind(Some("capture")).next().is_some()
            || stored("remote-desktop")
            || stored("input-capture"),
        background: yes("background", "background"),
    }
}

fn now(held: &Held) -> Option<&'static str> {
    let live = |s| held.live.contains(&s);
    if live(Sense::Control) {
        Some("controls now")
    } else if live(Sense::Camera) {
        Some("watches now")
    } else if live(Sense::Screen) {
        Some("sees the screen now")
    } else if live(Sense::Microphone) {
        Some("listens now")
    } else {
        None
    }
}

/// Every app that holds something or senses something, by name.
pub fn list(around: &Around) -> Vec<App> {
    let known = around.known;
    let mut held: BTreeMap<&str, Held> = BTreeMap::new();
    fn of<'h, 'a>(held: &'h mut BTreeMap<&'a str, Held<'a>>, id: &'a str) -> &'h mut Held<'a> {
        held.entry(id).or_insert_with(|| Held {
            id: Some(id),
            called: id.to_owned(),
            ..Held::default()
        })
    }
    for e in &known.entries {
        for app in e.apps.keys() {
            of(&mut held, app).entries.push(e);
        }
    }
    for r in &known.remembered {
        of(&mut held, &r.app_id).remembered.push(r);
    }
    for s in &known.shortcuts {
        of(&mut held, &s.app_id).shortcuts += s.shortcuts.len();
    }

    // a program that only gives a name belongs to the app of that name, if there is one
    let short = |id: &str| {
        if id.is_empty() {
            UNNAMED.to_owned()
        } else {
            app_name(id)
        }
    };
    let mut strangers: BTreeMap<String, Held> = BTreeMap::new();
    for (name, sense) in around.live {
        let name = name.to_lowercase();
        match held.values_mut().find(|h| short(&h.called) == name) {
            Some(h) => h.live.push(*sense),
            None => strangers
                .entry(name.clone())
                .or_insert_with(|| Held {
                    called: name,
                    ..Held::default()
                })
                .live
                .push(*sense),
        }
    }

    let all: Vec<Held> = held
        .into_values()
        .chain(strangers.into_values())
        .filter(Held::listed)
        .collect();
    let mut apps: Vec<App> = all
        .iter()
        .map(|h| {
            let mut name = match h.id {
                Some(id) => short(id),
                None => h.called.clone(),
            };
            let twice = all
                .iter()
                .filter(|o| o.id.map_or_else(|| o.called.clone(), short) == name)
                .count()
                > 1;
            if twice && let Some(id) = h.id {
                name = id.to_lowercase();
            }
            App {
                key: h
                    .id
                    .map_or_else(|| format!("program {}", h.called), str::to_owned),
                holds: holds(h),
                now: now(h),
                rows: rows(h, &name, around),
                name,
            }
        })
        .collect();
    apps.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.key.cmp(&b.key)));
    apps
}

impl App {
    /// Everything of the app's that can be taken back.
    pub fn everything(&self) -> Vec<Target> {
        let mut all = Vec::new();
        for row in &self.rows {
            if let Act::Forget { targets, .. } = &row.act {
                all.extend(targets.iter().cloned());
            }
        }
        // shortcuts are opened from their line, but forgetting the app forgets them too
        if self.rows.iter().any(|r| r.act == Act::Open("shortcuts")) {
            all.push(Target::Shortcuts(self.key.clone()));
        }
        all
    }
}

/// The ids of the programs that start at login in this desktop: the autostart entries of `dirs`,
/// the first one of a name deciding.
pub fn autostart(dirs: &[PathBuf], desktop: &str) -> BTreeSet<String> {
    let mine: Vec<&str> = desktop.split(':').filter(|d| !d.is_empty()).collect();
    let mut seen = BTreeSet::new();
    let mut starts = BTreeSet::new();
    for dir in dirs {
        let Ok(files) = std::fs::read_dir(dir) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            let name = file.file_name();
            let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".desktop")) else {
                continue;
            };
            if !seen.insert(id.to_owned()) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let value = |key: &str| {
                text.lines()
                    .skip_while(|l| l.trim() != "[Desktop Entry]")
                    .skip(1)
                    .take_while(|l| !l.starts_with('['))
                    .find_map(|l| {
                        let (k, v) = l.split_once('=')?;
                        (k.trim() == key).then(|| v.trim().to_owned())
                    })
            };
            let names = |v: String| v.split(';').any(|d| mine.contains(&d));
            if value("Hidden").as_deref() == Some("true")
                || value("OnlyShowIn").is_some_and(|v| !names(v))
                || value("NotShowIn").is_some_and(names)
            {
                continue;
            }
            starts.insert(id.to_owned());
        }
    }
    starts
}

#[cfg(test)]
mod tests;
