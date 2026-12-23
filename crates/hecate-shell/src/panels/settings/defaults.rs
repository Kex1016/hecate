//! Settings › default apps: one picker per role (see [`roles`]). A pick goes to
//! `~/.config/hecate-mimeapps.list`, which Satchel and Crossroads read and write too.

use haiiro_iced::{Ink, iced};
use iced::Task;

use super::Settings;
use super::items::{Column, Control, Entry, Op, Setting};
use super::model::{Body, Group, Page};
use super::slot::{Slot, SlotId, Use};
use super::source::Mark;
use crate::config::schema::section;
use crate::core::panel::Ctx;

pub mod entries;
mod roles;

use roles::{Role, Shown, Table};

section! {
    /// The shell's own settings for this page (`defaultApps`).
    pub struct DefaultApps {}
}

pub const PAGE: Page = Page {
    id: "default apps",
    group: Group::Shell,
    keywords: "mime open with browser file manager editor",
    note: "saved to ~/.config/hecate-mimeapps.list",
    body: Body::Slot(SlotId::Defaults),
    hidden: false,
};

/// Satchel opens text in Scribe until the page's file names an editor.
const SCRIBE: &str = "moe.haiiro.scribe.desktop";

/// The rows' keys are the roles' keys; this before one takes its change back.
const RESET: &str = "reset:";

/// The two columns: sections and the roles under them.
const LEFT: [(&str, &[&Role]); 3] = [
    ("internet", &[&roles::BROWSER, &roles::EMAIL]),
    ("files", &[&roles::FILES, &roles::ARCHIVE]),
    ("writing", &[&roles::EDITOR, &roles::DOCUMENT]),
];
const RIGHT: [(&str, &[&Role]); 1] = [(
    "pictures and sound",
    &[&roles::IMAGES, &roles::VIDEO, &roles::MUSIC],
)];

#[derive(Default)]
pub struct State {
    table: Option<Box<Table>>,
    /// One per [`roles::ROLES`], worked out when the table is read.
    shown: Vec<Shown>,
    /// The role whose pick could not be written, and why.
    failed: Option<(&'static str, String)>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Read(Box<Table>),
}

impl State {
    fn work_out(&mut self) {
        self.shown = match &self.table {
            Some(t) => roles::ROLES.iter().map(|r| t.shown(r)).collect(),
            None => Vec::new(),
        };
    }

    fn row(&self, table: &Table, role: &'static Role, shown: &Shown) -> Entry {
        let text = shown
            .current
            .as_deref()
            .map_or_else(|| "none".to_owned(), |id| table.label(id));
        let ctl = if shown.mark == Some(Mark::NixOnly) {
            Control::Info { text }
        } else {
            Control::Spin { text }
        };
        let mut s = Setting::new(
            format!("own:defaults:{}", role.key),
            role.name,
            ctl,
            Op::Slot(role.key.into()),
        );
        s.mark = shown.mark;
        if shown.mark == Some(Mark::Yours) {
            s.reset = Some(Op::Slot(format!("{RESET}{}", role.key)));
        }
        s.desc = role.desc.to_owned();
        if let Some((key, why)) = &self.failed
            && *key == role.key
        {
            s.desc = format!("Not saved: {why}");
            s.desc_ink = Ink::Love;
        } else if let Some(nix) = &shown.nix {
            s.desc = format!("your Nix config says {}", table.label(nix));
        } else if shown.current.is_none() && shown.candidates.is_empty() {
            s.desc = format!("Nothing installed opens {}.", role.desc);
        } else if shown.unpicked && table.app(SCRIBE).is_some() && shown.current.as_deref() != Some(SCRIBE) {
            s.desc = "Satchel opens text in Scribe until one is picked here.".into();
        }
        Entry::Setting(Box::new(s))
    }

    fn column(&self, table: &Table, sections: &[(&str, &[&'static Role])]) -> Column {
        let mut out = Vec::new();
        for (name, members) in sections {
            out.push(Entry::Section((*name).to_owned()));
            for role in *members {
                let shown = roles::ROLES
                    .iter()
                    .position(|r| r.key == role.key)
                    .and_then(|i| self.shown.get(i));
                if let Some(shown) = shown {
                    out.push(self.row(table, role, shown));
                }
            }
        }
        out
    }
}

impl Slot for State {
    type Msg = Msg;

    const ENTRIES: &'static [(&'static str, &'static str, &'static str)] = &[
        ("internet", "web browser", "links and web pages"),
        ("internet", "email", "mail links"),
        ("files", "file manager", "folders"),
        ("files", "archives", "zip, tar, 7z, rar and disc images"),
        ("writing", "text editor", "text, code and config files"),
        ("writing", "documents", "pdf, epub, comics and djvu"),
        ("pictures and sound", "images", "pictures"),
        ("pictures and sound", "video", "films and clips"),
        ("pictures and sound", "music", "audio files and playlists"),
    ];

    fn meta(&self, _settings: &Settings) -> Option<String> {
        Some(format!("{} defaults", roles::ROLES.len()))
    }

    fn columns(&self, _settings: &Settings) -> Vec<Column> {
        let Some(table) = &self.table else {
            return vec![vec![Entry::Note {
                text: "reading the installed apps…".into(),
                ink: Ink::Subtle,
                code: false,
            }]];
        };
        let mut left = self.column(table, &LEFT);
        if table.managed() {
            left.push(Entry::Note {
                text: "Your Nix config writes hecate-mimeapps.list, so these are set there.".into(),
                ink: Ink::Subtle,
                code: false,
            });
        }
        vec![left, self.column(table, &RIGHT)]
    }

    fn used(&mut self, _settings: &mut Settings, key: &str, what: Use, _ctx: &Ctx) -> Task<Msg> {
        let (reset, key) = match key.strip_prefix(RESET) {
            Some(rest) => (true, rest),
            None => (false, key),
        };
        let (Some(role), Some(table)) = (roles::by_key(key), self.table.as_mut()) else {
            return Task::none();
        };
        let written = match what {
            Use::Press(_) if reset => table.reset(role),
            Use::Step(by, _) if !reset => match table.neighbour(role, by) {
                Some(id) => table.choose(role, &id),
                None => return Task::none(),
            },
            _ => return Task::none(),
        };
        self.failed = written.err().map(|e| (role.key, e.to_string()));
        self.work_out();
        Task::none()
    }

    fn update(&mut self, _settings: &mut Settings, msg: Msg, _ctx: &Ctx) -> Task<Msg> {
        match msg {
            Msg::Read(table) => {
                self.table = Some(table);
                self.work_out();
            }
        }
        Task::none()
    }

    fn shown(&mut self, _settings: &mut Settings, _ctx: &Ctx) -> Task<Msg> {
        // apps come and go with a rebuild, and Satchel writes the same file: read it each time
        let read =
            crate::services::hub::runtime().spawn_blocking(|| Box::new(Table::load(entries::Env::real())));
        Task::perform(read, |t| t.ok()).and_then(|t| Task::done(Msg::Read(t)))
    }

    fn hidden(&mut self, _settings: &mut Settings, _ctx: &Ctx) {
        self.failed = None;
    }
}

#[cfg(test)]
mod tests;
