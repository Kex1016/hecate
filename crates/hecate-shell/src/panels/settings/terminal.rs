//! Settings › terminal: Seance's settings, and what opens as the terminal.
//!
//! The rows are the keys of `~/.config/hecate-seance/config.toml`, which Seance follows while it
//! runs. The Nix config (`programs.hecate.seance.settings`) writes its values to `defaults.toml`
//! beside it, which Seance reads first, so a change made here wins and taking it back is taking the
//! key out. The terminal itself is only shown: the system decides it.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use haiiro_iced::{Ink, iced};
use iced::Task;
use serde_json::Value;

use super::Settings;
use super::items::{Column, Control, Entry, Op, Setting, btn};
use super::model::{Body, Group, Page};
use super::region::facts::{self, Os};
use super::slot::{Slot, SlotId, Use};
use super::source::Mark;
use super::source::option::nix_name;
use crate::core::panel::Ctx;
use crate::ipc::compositor::request;

mod file;

use file::Files;

pub const PAGE: Page = Page {
    id: "terminal",
    group: Group::Shell,
    keywords: "seance kitty console tty scrollback paste clipboard bell cursor tab suggestions completion",
    note: "saved to ~/.config/hecate-seance/config.toml · open tabs follow at once",
    body: Body::Slot(SlotId::Terminal),
    hidden: false,
};

/// How a key of Seance's file is worked here.
#[derive(Debug, Clone, Copy)]
enum Kind {
    /// The words of the file and what they are called here.
    Pick(&'static [(&'static str, &'static str)]),
    OnOff,
    /// A number to type, up to this.
    Lines(u64),
    /// Seconds, stepped through [`SECONDS`].
    Seconds,
}

#[derive(Debug, Clone, Copy)]
struct Row {
    key: &'static str,
    name: &'static str,
    desc: &'static str,
    kind: Kind,
    /// What Seance does while the file says nothing.
    fallback: &'static str,
}

const fn row(
    key: &'static str,
    name: &'static str,
    desc: &'static str,
    kind: Kind,
    fallback: &'static str,
) -> Row {
    Row {
        key,
        name,
        desc,
        kind,
        fallback,
    }
}

const TEXT_SIZE: Row = row(
    "text_size",
    "text size",
    "whole steps of the pixel face · ctrl shift + and − change it for one window",
    Kind::Pick(&[("16", "16"), ("32", "32"), ("48", "48")]),
    "16",
);
const CURSOR: Row = row(
    "cursor",
    "cursor",
    "a program can ask for another while it runs",
    Kind::Pick(&[("block", "block"), ("bar", "bar"), ("line", "line")]),
    "block",
);
const TAB_LINE: Row = row(
    "tab_line",
    "tab line",
    "",
    Kind::Pick(&[("two", "with two tabs"), ("always", "always"), ("never", "never")]),
    "two",
);
const STATUS_LINE: Row = row(
    "status_line",
    "status line",
    "needed: a mode of Seance's own, or a question",
    Kind::Pick(&[("needed", "when needed"), ("always", "always")]),
    "needed",
);
const NEW_TAB: Row = row(
    "new_tab",
    "and opens in",
    "",
    Kind::Pick(&[("same", "the same folder"), ("home", "home")]),
    "same",
);
const COMMAND_MARKS: Row = row(
    "command_marks",
    "command marks",
    "set up for nu: the margin marks, [ ] and o, the toast",
    Kind::OnOff,
    "true",
);
const SUGGESTIONS: Row = row(
    "suggestions",
    "suggest commands",
    "in nu · never is for new tabs; open ones then list when asked",
    Kind::Pick(&[
        ("typing", "as you type"),
        ("asked", "when asked"),
        ("never", "never"),
    ]),
    "typing",
);
const SUGGESTION_DETAILS: Row = row(
    "suggestion_details",
    "details beside the list",
    "open at first · ctrl space in the list shows or folds them",
    Kind::OnOff,
    "true",
);
const SUGGESTION_ENTER: Row = row(
    "suggestion_enter",
    "enter takes a row",
    "until you move in the list, it runs the line as typed",
    Kind::Pick(&[("chosen", "once you moved"), ("run", "never")]),
    "chosen",
);
const SCROLLBACK: Row = row(
    "scrollback",
    "lines kept",
    "for each tab, in memory only; never written to disk",
    Kind::Lines(1_000_000),
    "10000",
);
const TOAST: Row = row(
    "toast",
    "a toast when a command ends",
    "only if you were not looking",
    Kind::OnOff,
    "true",
);
const TOAST_AFTER: Row = row("toast_after", "that ran longer than", "", Kind::Seconds, "10");
const READ: Row = row(
    "read_clipboard",
    "read the clipboard",
    "there is no “always”",
    Kind::Pick(&[("ask", "ask"), ("never", "never")]),
    "ask",
);
const WRITE: Row = row(
    "write_clipboard",
    "write the clipboard",
    "yes: only the tab in front, and said at the foot",
    Kind::Pick(&[("yes", "yes"), ("ask", "ask"), ("never", "never")]),
    "yes",
);
const NOTIFICATIONS: Row = row(
    "notifications",
    "send notifications",
    "",
    Kind::Pick(&[("away", "when away"), ("never", "never")]),
    "away",
);
const PICTURES: Row = row(
    "pictures",
    "draw pictures",
    "up to 4,096 a side and 320 MiB for a tab",
    Kind::OnOff,
    "true",
);
const BELL: Row = row(
    "bell",
    "the bell",
    "",
    Kind::Pick(&[
        ("mark", "a mark"),
        ("sound", "mark and sound"),
        ("nothing", "nothing"),
    ]),
    "mark",
);
const PASTE_LINES: Row = row(
    "paste_lines",
    "several lines",
    "control characters are left out whatever this says",
    Kind::Pick(&[("run", "ask if they run"), ("ask", "ask"), ("paste", "paste")]),
    "run",
);

const LOOK: &[Row] = &[TEXT_SIZE, CURSOR, TAB_LINE, STATUS_LINE];
const SHELL: &[Row] = &[NEW_TAB, COMMAND_MARKS];
const KEPT: &[Row] = &[SCROLLBACK, TOAST, TOAST_AFTER];
const SUGGEST: &[Row] = &[SUGGESTIONS, SUGGESTION_DETAILS, SUGGESTION_ENTER];
const INSIDE: &[Row] = &[READ, WRITE, NOTIFICATIONS, PICTURES, BELL];
const PASTE: &[Row] = &[PASTE_LINES];
const ALL: [&[Row]; 6] = [LOOK, SHELL, KEPT, SUGGEST, INSIDE, PASTE];

const SECONDS: [u64; 9] = [5, 10, 15, 20, 30, 60, 120, 300, 600];

/// The key of the row that opens the keymap, and what goes before a key to take its change back.
const KEYMAP: &str = "keymap";
const BACK: &str = "back:";

/// What the system says, which this page only shows.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    os: Os,
    user: String,
    /// `$SHELL`, which a new tab runs.
    shell: String,
    /// `$TERMINAL`, which hecate opens when its own config names no terminal.
    terminal: String,
    /// The key hecate opens a terminal with.
    bind: Option<String>,
    installed: bool,
    files: Files,
}

#[derive(Default)]
pub struct State {
    facts: Facts,
    /// The key that could not be written, and why.
    failed: Option<(String, String)>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Facts(Box<Facts>),
}

/// The program's name of a command or a path to it.
fn program(command: &str) -> &str {
    command.rsplit('/').next().unwrap_or_default()
}

/// `10000` as `10,000`.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn seconds(word: &str) -> u64 {
    word.parse().unwrap_or_default()
}

impl Row {
    /// Whether Seance would take `word` for this key.
    fn takes(&self, word: &str) -> bool {
        match self.kind {
            Kind::Pick(words) => words.iter().any(|(w, _)| *w == word),
            Kind::OnOff => matches!(word, "true" | "false"),
            Kind::Lines(most) => word.parse::<u64>().is_ok_and(|n| n <= most),
            Kind::Seconds => word.parse::<u64>().is_ok_and(|n| n <= 86_400),
        }
    }
}

impl State {
    /// What Seance goes by for a row: a wrong value counts as none.
    fn now(&self, row: &Row) -> &str {
        let files = &self.facts.files;
        [&files.own, &files.nix]
            .into_iter()
            .filter_map(|f| f.get(row.key))
            .map(String::as_str)
            .find(|w| row.takes(w))
            .unwrap_or(row.fallback)
    }

    fn mark(&self, row: &Row) -> Option<Mark> {
        let files = &self.facts.files;
        let nix = files.nix.get(row.key).filter(|w| row.takes(w));
        match (files.own.get(row.key), nix) {
            (Some(_), _) if files.managed => Some(Mark::NixOnly),
            (Some(own), Some(nix)) if row.takes(own) && own != nix => Some(Mark::Yours),
            (_, nix) => nix.map(|_| Mark::Nix),
        }
    }

    fn row(&self, row: &Row) -> Entry {
        let now = self.now(row);
        let ctl = match row.kind {
            Kind::Pick(words) => Control::Segments {
                labels: words.iter().map(|(_, label)| (*label).to_owned()).collect(),
                selected: words.iter().position(|(w, _)| *w == now).unwrap_or(0),
            },
            Kind::OnOff => Control::Toggle {
                on: now == "true",
                on_text: "on".into(),
                off_text: "off".into(),
            },
            Kind::Lines(_) => Control::Text {
                value: grouped(now.parse().unwrap_or_default()),
                placeholder: String::new(),
                columns: 10,
                secret: false,
                clear: false,
            },
            Kind::Seconds => Control::Spin {
                text: format!("{now} s"),
            },
        };
        let id = format!("own:terminal:{}", row.key);
        let mut s = Setting::new(id, row.name, ctl, Op::Slot(row.key.into()));
        s.desc = row.desc.into();
        s.mark = self.mark(row);
        // all of them, or only the ones the file has: Home Manager's link can't be written to
        s.enabled = !self.facts.files.managed;
        if row.key == TOAST_AFTER.key {
            s.enabled &= self.now(&TOAST) == "true";
        }
        match s.mark {
            Some(Mark::Yours) => s.reset = Some(Op::Slot(format!("{BACK}{}", row.key))),
            Some(Mark::NixOnly) => s.option = Some("xdg.configFile.\"hecate-seance/config.toml\"".into()),
            _ => {}
        }
        if let Some((key, why)) = &self.failed
            && key == row.key
        {
            s.desc = format!("Not saved: {why}");
            s.desc_ink = Ink::Love;
        }
        Entry::Setting(Box::new(s))
    }

    /// A row the page only shows. On NixOS it names the `option` that decides it.
    fn told(&self, key: &str, name: &str, says: &str, desc: &str, option: Option<Cow<str>>) -> Entry {
        let text = if says.is_empty() { "unknown" } else { says };
        let ctl = Control::Info { text: text.into() };
        let mut s = Setting::new(format!("own:terminal:{key}"), name, ctl, Op::None);
        s.desc = desc.into();
        if let Some(option) = option.filter(|_| self.facts.os != Os::Other) {
            s.mark = Some(Mark::NixOnly);
            s.option = Some(option.into_owned());
        }
        Entry::Setting(Box::new(s))
    }

    /// An option of Home Manager's, which on CakeOS is in a file that is NixOS's.
    fn home_option(&self, option: &str) -> String {
        match self.facts.os {
            Os::CakeOs => format!("home-manager.users.{}.{option}", nix_name(&self.facts.user)),
            Os::NixOs | Os::Other => option.to_owned(),
        }
    }

    /// What hecate opens as the terminal, going by what it looks at in its order.
    fn default_terminal(&self, settings: &Settings) -> Entry {
        const SAME: &str = "and what “open a terminal here” starts";
        const KEY: &str = "general.terminal";
        let set = settings.hecate.value(KEY, &Value::Null);
        let set = set
            .as_array()
            .and_then(|argv| argv.first())
            .unwrap_or(&set)
            .as_str()
            .map(program);
        let (says, desc, option) = match set {
            Some(set) => (
                set,
                SAME,
                settings
                    .hecate
                    .nix
                    .value(KEY)
                    .map(|_| "wayland.windowManager.hecate.settings.general.terminal"),
            ),
            None if !self.facts.terminal.is_empty() => (
                program(&self.facts.terminal),
                SAME,
                // elsewhere it could be set in more than one place
                (self.facts.os == Os::CakeOs).then_some("home.sessionVariables.TERMINAL"),
            ),
            None => (
                "what is installed",
                "the first of hecate-seance, foot, kitty, alacritty, wezterm, konsole, gnome-terminal",
                None,
            ),
        };
        let option = option.map(|o| self.home_option(o).into());
        let name = match &self.facts.bind {
            Some(bind) => format!("{bind} opens"),
            None => "the terminal key opens".into(),
        };
        self.told("default", &name, says, desc, option)
    }

    fn keymap(&self) -> Entry {
        let ctl = Control::Buttons {
            lead: None,
            buttons: vec![btn("keymap.toml", Ink::C2)],
        };
        let mut s = Setting::new("own:terminal:keymap".into(), "keys", ctl, Op::Slot(KEYMAP.into()));
        s.desc = "in ~/.config/hecate-seance, as Satchel's and Scribe's · opens in Scribe".into();
        Entry::Setting(Box::new(s))
    }

    /// Keeps `word` for a key, or nothing.
    fn keep(&mut self, key: &str, word: Option<&str>) {
        // what the Nix config says anyway follows it from here on
        let files = &mut self.facts.files;
        let word = word.filter(|w| files.nix.get(key).map(String::as_str) != Some(w));
        self.failed = files.set(key, word).err().map(|why| (key.to_owned(), why));
    }
}

impl Facts {
    fn read(root: &Path, config: PathBuf, env: impl Fn(&str) -> Option<String>) -> Facts {
        let path = env("PATH").unwrap_or_default();
        Facts {
            os: facts::os(root),
            user: super::user::whoami(),
            shell: env("SHELL").unwrap_or_default(),
            terminal: env("TERMINAL").unwrap_or_default(),
            bind: None,
            installed: std::env::split_paths(&path).any(|d| d.join("hecate-seance").is_file()),
            files: Files::read(config.join("hecate-seance"), &root.join("nix/store")),
        }
    }
}

/// The first key that opens a terminal.
fn terminal_bind(binds: &[hecate_ipc::Bind]) -> Option<String> {
    let does =
        |b: &&hecate_ipc::Bind| b.action.as_str().or_else(|| b.action["action"].as_str()) == Some("terminal");
    Some(binds.iter().find(does)?.key.clone())
}

fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_default()
}

/// The rows for the search: Seance's keys, and what the page only shows.
const ENTRIES: [(&str, &str, &str); 21] = {
    const SECTIONS: [&str; 6] = [
        "look",
        "shell",
        "scrollback",
        "suggestions",
        "what a program inside may do",
        "paste",
    ];
    let mut out = [("", "", ""); 21];
    let mut at = 0;
    let mut i = 0;
    while i < ALL.len() {
        let mut j = 0;
        while j < ALL[i].len() {
            out[at] = (SECTIONS[i], ALL[i][j].name, ALL[i][j].desc);
            at += 1;
            j += 1;
        }
        i += 1;
    }
    out[at] = ("shell", "a new tab runs", "your login shell");
    out[at + 1] = (
        "default terminal",
        "default terminal",
        "what the terminal key opens",
    );
    out[at + 2] = ("default terminal", "keys", "keymap.toml, opens in Scribe");
    assert!(at + 3 == out.len());
    out
};

impl Slot for State {
    type Msg = Msg;

    const ENTRIES: &'static [(&'static str, &'static str, &'static str)] = &ENTRIES;

    fn meta(&self, _settings: &Settings) -> Option<String> {
        Some("seance".into())
    }

    fn columns(&self, settings: &Settings) -> Vec<Column> {
        let section = |name: &str| Entry::Section(name.to_owned());
        let rows = |rows: &'static [Row]| rows.iter().map(|r| self.row(r));

        let mut left = vec![section("look")];
        if !self.facts.installed {
            left.push(Entry::Note {
                text: "Seance isn't installed. What you set here waits for it.".into(),
                ink: Ink::Subtle,
                code: false,
            });
        }
        left.extend(rows(LOOK));
        left.insert(
            left.len() - 3,
            self.told(
                "colours",
                "colours",
                "haiiro",
                "the sixteen of the design system; part of haiiro, not a setting",
                None,
            ),
        );
        left.push(section("shell"));
        left.push(self.told(
            "shell",
            "a new tab runs",
            program(&self.facts.shell),
            "your login shell",
            Some("users.defaultUserShell".into()),
        ));
        left.extend(rows(SHELL));
        left.push(section("scrollback"));
        left.extend(rows(KEPT));

        let mut right = vec![section("suggestions")];
        right.extend(rows(SUGGEST));
        right.push(section("what a program inside may do"));
        right.extend(rows(INSIDE));
        right.push(section("paste"));
        right.extend(rows(PASTE));
        right.extend([
            section("default terminal"),
            self.default_terminal(settings),
            self.keymap(),
        ]);
        vec![left, right]
    }

    fn used(&mut self, _settings: &mut Settings, key: &str, what: Use, _ctx: &Ctx) -> Task<Msg> {
        if let Some(key) = key.strip_prefix(BACK) {
            self.keep(key, None);
            return Task::none();
        }
        if key == KEYMAP {
            let dir = &self.facts.files.dir;
            let _ = std::fs::create_dir_all(dir);
            let file = dir.join("keymap.toml");
            crate::panels::launcher::apps::spawn(&[
                "hecate-scribe".into(),
                file.to_string_lossy().into_owned(),
            ]);
            return Task::none();
        }
        let Some(row) = ALL.iter().copied().flatten().find(|r| r.key == key) else {
            return Task::none();
        };
        let word = match (row.kind, what) {
            (Kind::Pick(words), Use::Pick(i)) => match words.get(i) {
                Some((word, _)) => (*word).to_owned(),
                None => return Task::none(),
            },
            (Kind::OnOff, Use::Toggle(on)) => on.to_string(),
            (Kind::Lines(most), Use::Text(text)) => {
                let typed: String = text.chars().filter(|c| !matches!(c, ',' | ' ')).collect();
                match typed.parse::<u64>() {
                    Ok(n) if n <= most => n.to_string(),
                    _ => {
                        let why = format!("a number up to {}", grouped(most));
                        self.failed = Some((key.to_owned(), why));
                        return Task::none();
                    }
                }
            }
            (Kind::Seconds, Use::Step(by, _)) => {
                let now = seconds(self.now(row));
                let next = if by > 0 {
                    SECONDS.iter().find(|s| **s > now)
                } else {
                    SECONDS.iter().rev().find(|s| **s < now)
                };
                match next {
                    Some(next) => next.to_string(),
                    None => return Task::none(),
                }
            }
            _ => return Task::none(),
        };
        self.keep(key, Some(&word));
        Task::none()
    }

    fn update(&mut self, _settings: &mut Settings, msg: Msg, _ctx: &Ctx) -> Task<Msg> {
        match msg {
            Msg::Facts(facts) => self.facts = *facts,
        }
        Task::none()
    }

    /// Read each time: the files can be edited by hand, and Seance comes and goes with a rebuild.
    fn shown(&mut self, _settings: &mut Settings, _ctx: &Ctx) -> Task<Msg> {
        Task::perform(
            async {
                let hub = crate::services::hub::runtime();
                let read = hub
                    .spawn_blocking(|| Facts::read(Path::new("/"), config_home(), |k| std::env::var(k).ok()));
                let binds = hub.spawn(request(hecate_ipc::Request::Binds)).await;
                let mut facts = read.await.unwrap_or_default();
                if let Ok(Ok(hecate_ipc::Payload::Binds(binds))) = binds {
                    facts.bind = terminal_bind(&binds);
                }
                Box::new(facts)
            },
            Msg::Facts,
        )
    }

    fn hidden(&mut self, _settings: &mut Settings, _ctx: &Ctx) {
        self.failed = None;
    }
}

#[cfg(test)]
mod tests;
