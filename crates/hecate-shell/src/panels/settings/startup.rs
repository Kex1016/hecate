//! Settings › startup apps: what starts at login, as ordinary XDG autostart entries (see
//! [`logic`]). The left column lists them, each on or off; the right one adds installed apps.

use std::sync::OnceLock;

use haiiro_iced::{Ink, iced};
use iced::Task;

use super::Settings;
use super::defaults::entries::{Entry as App, Env, apps};
use super::items::{Column, Control, Entry, Op, Setting, btn};
use super::model::{Body, Group, Page};
use super::slot::{Slot, SlotId, Use};
use crate::config::schema::section;
use crate::core::panel::Ctx;

mod logic;

pub(crate) use logic::at_login;
use logic::{Item, Origin, Stuck};

section! {
    /// The shell's own settings for this page (`startupApps`).
    pub struct StartupApps {
        /// Open the apps of the last session again at login.
        reopen: bool = false,
    }
}

pub const PAGE: Page = Page {
    id: "startup apps",
    group: Group::Shell,
    keywords: "autostart login",
    note: "saved to ~/.config/autostart",
    body: Body::Slot(SlotId::Startup),
    hidden: false,
};

/// The most apps a search shows.
const MATCHES: usize = 8;

/// The rows' keys: what they do, then the entry's file name.
const ITEM: &str = "item:";
const RESET: &str = "reset:";
const ADD: &str = "add:";
const FIND: &str = "find";
const REOPEN: &str = "startupApps.reopen";

/// What was read from the autostart directories and the installed apps.
#[derive(Debug, Clone)]
pub struct Data {
    env: Env,
    apps: Vec<App>,
    items: Vec<Item>,
}

impl Data {
    fn read(env: Env) -> Box<Data> {
        Box::new(Data {
            apps: apps(&env),
            items: logic::list(&env),
            env,
        })
    }
}

#[derive(Default)]
pub struct State {
    data: Option<Box<Data>>,
    query: String,
    /// The row whose change could not be written, and why.
    failed: Option<(String, String)>,
    /// How many are on, for the rail before the page was ever shown.
    count: OnceLock<usize>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Read(Box<Data>),
}

fn on_count(items: &[Item]) -> usize {
    items.iter().filter(|i| i.on).count()
}

impl State {
    /// The note of a row whose change could not be written, else `desc`.
    fn say(&self, s: &mut Setting, key: &str, desc: String) {
        match &self.failed {
            Some((failed, why)) if failed == key => {
                s.desc = format!("Not saved: {why}");
                s.desc_ink = Ink::Love;
            }
            _ => s.desc = desc,
        }
    }

    fn item_row(&self, item: &Item) -> Entry {
        let words = if item.on { "on" } else { "off" };
        let ctl = match item.origin {
            Origin::Nix => Control::Info { text: words.into() },
            Origin::Added => {
                let mut buttons = vec![btn("remove", Ink::Love)];
                if item.stuck.is_none() {
                    let flip = if item.on { "turn off" } else { "turn on" };
                    buttons.insert(0, btn(flip, Ink::Text));
                }
                Control::Buttons {
                    lead: Some((words.into(), if item.on { Ink::Foam } else { Ink::Subtle })),
                    buttons,
                }
            }
            Origin::System | Origin::Own if item.stuck.is_some() => Control::Info { text: words.into() },
            Origin::System | Origin::Own => Control::Toggle {
                on: item.on,
                on_text: "on".into(),
                off_text: "off".into(),
            },
        };
        let mut s = Setting::new(
            format!("own:startup:{ITEM}{}", item.id),
            &item.name,
            ctl,
            Op::Slot(format!("{ITEM}{}", item.id)),
        );
        s.mark = item.mark;
        if item.resettable {
            s.reset = Some(Op::Slot(format!("{RESET}{}", item.id)));
        }
        let from = match item.origin {
            Origin::System => "system",
            Origin::Added => "added here",
            Origin::Own => "your own file",
            Origin::Nix => "set by your Nix config",
        };
        let desc = match item.stuck {
            None => format!("{} · {from}", item.command),
            Some(Stuck::NoProgram) => format!("{} · program not found", item.command),
            Some(Stuck::Gone) => "no longer installed".to_owned(),
            Some(Stuck::ShippedOff) => format!("{} · shipped turned off", item.command),
        };
        self.say(&mut s, &item.id, desc);
        Entry::Setting(Box::new(s))
    }

    /// The apps of the last session: a setting of the shell's, not an autostart entry.
    fn last_session(settings: &Settings) -> Column {
        let mut s = Setting::new(
            format!("cfg:{REOPEN}"),
            "reopen at login",
            Control::Toggle {
                on: settings.get(REOPEN).as_bool().unwrap_or(false),
                on_text: "on".into(),
                off_text: "off".into(),
            },
            Op::Cfg(REOPEN.into()),
        );
        s.desc = "The apps that were open when you logged out, back where they were. Not games, and \
                  not what starts by itself."
            .into();
        vec![Entry::Section("last session".into()), Entry::Setting(Box::new(s))]
    }

    fn add_column(&self, data: &Data) -> Column {
        let mut find = Setting::new(
            format!("own:startup:{FIND}"),
            "find an app",
            Control::Text {
                value: self.query.clone(),
                placeholder: "a name, then enter".into(),
                columns: 20,
                secret: false,
                clear: false,
            },
            Op::Slot(FIND.into()),
        );
        let found = logic::matches(&data.env, &data.apps, &data.items, &self.query, MATCHES);
        find.desc = if !self.query.trim().is_empty() && found.is_empty() {
            "No app matches, or it already starts.".into()
        } else {
            "It follows the app's updates.".into()
        };
        let mut out = vec![Entry::Section("add one".into()), Entry::Setting(Box::new(find))];
        for app in found {
            let mut s = Setting::new(
                format!("own:startup:{ADD}{}", app.id),
                app.title(),
                Control::Buttons {
                    lead: None,
                    buttons: vec![btn("add", Ink::Foam)],
                },
                Op::Slot(format!("{ADD}{}", app.id)),
            );
            self.say(&mut s, &app.id, app.id.clone());
            out.push(Entry::Setting(Box::new(s)));
        }
        out
    }
}

impl Slot for State {
    type Msg = Msg;

    const ENTRIES: &'static [(&'static str, &'static str, &'static str)] = &[
        ("at login", "startup apps", "what starts at login, each on or off"),
        ("add one", "find an app", "start another app at login"),
        (
            "last session",
            "reopen at login",
            "the apps that were open, back where they were",
        ),
    ];

    fn meta(&self, _settings: &Settings) -> Option<String> {
        let on = match &self.data {
            Some(d) => on_count(&d.items),
            // tests must not depend on what the machine they run on starts
            None if cfg!(test) => return None,
            None => *self.count.get_or_init(|| on_count(&logic::list(&Env::real()))),
        };
        Some(format!("{on} on"))
    }

    fn columns(&self, settings: &Settings) -> Vec<Column> {
        let note = |text: &str| Entry::Note {
            text: text.into(),
            ink: Ink::Subtle,
            code: false,
        };
        let Some(data) = &self.data else {
            return vec![vec![note("reading what starts at login…")]];
        };
        let mut left = vec![Entry::Section("at login".into())];
        if data.items.is_empty() {
            left.push(note("Nothing starts at login yet."));
        }
        left.extend(data.items.iter().map(|i| self.item_row(i)));
        left.push(note("A change takes effect the next time you log in."));
        let mut right = self.add_column(data);
        right.extend(Self::last_session(settings));
        vec![left, right]
    }

    fn used(&mut self, settings: &mut Settings, key: &str, what: Use, _ctx: &Ctx) -> Task<Msg> {
        if key == FIND {
            if let Use::Text(query) = what {
                self.query = query;
                self.failed = None;
            }
            return Task::none();
        }
        let Some(data) = self.data.as_mut() else {
            return Task::none();
        };
        let env = &data.env;
        let (id, written) = if let Some(id) = key.strip_prefix(ITEM) {
            let written = match what {
                Use::Toggle(on) => logic::set_on(env, id, on),
                Use::Press(button) => {
                    let Some(item) = data.items.iter().find(|i| i.id == id) else {
                        return Task::none();
                    };
                    // a stuck entry has the remove button alone
                    match button {
                        0 if item.stuck.is_none() => logic::set_on(env, id, !item.on),
                        _ => logic::remove(env, id),
                    }
                }
                _ => return Task::none(),
            };
            (id, written)
        } else if let Some(id) = key.strip_prefix(RESET) {
            (id, logic::reset(env, id))
        } else if let Some(id) = key.strip_prefix(ADD) {
            let Some(app) = data.apps.iter().find(|a| a.id == id) else {
                return Task::none();
            };
            (id, logic::add(env, app))
        } else {
            return Task::none();
        };
        self.failed = written.err().map(|e| (id.to_owned(), e.to_string()));
        let at = data.items.iter().position(|i| i.id == id);
        data.items = logic::list(&data.env);
        // a row that was added or taken away: keep the cursor on the list, on a row's first
        // button, so that a second Enter can't remove the next one
        let listed = data.items.iter().any(|i| i.id == id);
        let added = at.is_none() && listed;
        if added || (at.is_some() && !listed) {
            let near = if added {
                Some(id)
            } else {
                let i = at.unwrap_or_default().min(data.items.len().saturating_sub(1));
                data.items.get(i).map(|i| i.id.as_str())
            };
            settings.cursor = match near {
                Some(id) => format!("own:startup:{ITEM}{id}"),
                None => format!("own:startup:{FIND}"),
            };
            settings.sub = 0;
        }
        Task::none()
    }

    fn update(&mut self, _settings: &mut Settings, msg: Msg, _ctx: &Ctx) -> Task<Msg> {
        match msg {
            Msg::Read(data) => self.data = Some(data),
        }
        Task::none()
    }

    fn shown(&mut self, _settings: &mut Settings, _ctx: &Ctx) -> Task<Msg> {
        let read = crate::services::hub::runtime().spawn_blocking(|| Data::read(Env::real()));
        Task::perform(read, |d| d.ok()).and_then(|d| Task::done(Msg::Read(d)))
    }

    fn hidden(&mut self, _settings: &mut Settings, _ctx: &Ctx) {
        self.query.clear();
        self.failed = None;
    }
}

#[cfg(test)]
mod tests;
