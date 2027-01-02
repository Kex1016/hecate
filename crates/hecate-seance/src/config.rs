//! Seance's settings (`$XDG_CONFIG_HOME/hecate-seance/config.toml`):
//!
//! ```toml
//! text_size = 16               # or 32, or 48
//! cursor = "block"             # or "bar", or "line", until a program asks for another
//! tab_line = "two"             # with two tabs; or "always", or "never"
//! status_line = "needed"       # in a mode of Seance's own and for a question; or "always"
//! new_tab = "same"             # it opens in the same folder; or "home"
//! command_marks = true         # the margin marks, set up for nu
//! suggestions = "typing"       # a list while a nu command is typed; or "asked", or "never"
//! suggestion_details = true    # the details beside the list are open at first
//! suggestion_enter = "chosen"  # takes a row once you moved in the list; or "run" the line always
//! scrollback = 10000           # lines kept for each tab
//! toast = true                 # when a command ends that ran for longer than `toast_after`
//! toast_after = 10             # seconds
//! read_clipboard = "ask"       # a program that wants to; or "never"
//! write_clipboard = "yes"      # or "ask", or "never"
//! notifications = "away"       # of programs, when you aren't looking; or "never"
//! pictures = true
//! bell = "mark"                # or "sound" (and a mark), or "nothing"
//! paste_lines = "run"          # ask about several lines if they would run; or "ask", or "paste"
//! one_process = true           # all windows in one process; or each in its own
//! ```
//!
//! What `programs.hecate.seance.settings` sets is in `defaults.toml` beside it, with the same keys, and
//! this file wins over it.
//!
//! A file that doesn't parse, or a key with a bad value, leaves the default and a warning. Open tabs
//! follow the file while they are open, `one_process` aside.
//!
//! `suggestions = "never"` is for new tabs, which leave nushell its own menu. A tab that is already open
//! has given that menu up, so it acts as with `"asked"` and Tab still has a list.

use std::path::PathBuf;

use hecate_seance::input::{Lines, Read, Settings, Write};
use hecate_seance::suggest::{self, Enter, When};
use hecate_seance::widget::{CursorShape, Limits, Zoom};

/// The most lines kept for a tab. Their bytes have a limit of their own ([`Limits::scrollback_bytes`]).
const MOST_LINES: i64 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabLine {
    Two,
    Always,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bell {
    Mark,
    Sound,
    Nothing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub zoom: Zoom,
    pub cursor: CursorShape,
    pub tab_line: TabLine,
    /// The status line is there even when Seance has nothing to say.
    pub status_always: bool,
    pub same_folder: bool,
    pub command_marks: bool,
    /// The list of suggestions while a command is typed.
    pub suggestions: suggest::Settings,
    pub scrollback: usize,
    /// The end of a command that ran for longer than `toast_after` seconds is worth a toast.
    pub toast: bool,
    pub toast_after: u64,
    pub read: Read,
    pub write: Write,
    pub notifications: bool,
    pub pictures: bool,
    pub bell: Bell,
    /// When several lines are asked about before they are pasted.
    pub lines: Lines,
    pub one_process: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            zoom: Zoom::One,
            cursor: CursorShape::Block,
            tab_line: TabLine::Two,
            status_always: false,
            same_folder: true,
            command_marks: true,
            suggestions: suggest::Settings::default(),
            scrollback: 10_000,
            toast: true,
            toast_after: 10,
            read: Read::Ask,
            write: Write::Yes,
            notifications: true,
            pictures: true,
            bell: Bell::Mark,
            lines: Lines::IfTheyRun,
            one_process: true,
        }
    }
}

/// The folders Seance uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dirs {
    pub home: PathBuf,
    pub config: PathBuf,
}

impl Dirs {
    pub fn from_env() -> Dirs {
        let home = std::env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from);
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        Dirs { home, config }
    }

    /// The settings, what they are read on top of first.
    fn files(&self) -> [PathBuf; 2] {
        ["defaults.toml", "config.toml"].map(|f| self.config.join("hecate-seance").join(f))
    }
}

/// One key of the file after the other, so a wrong one costs only itself.
struct File<'a> {
    table: toml::Table,
    wrong: &'a mut Vec<String>,
}

impl File<'_> {
    fn yes(&mut self, key: &str) -> Option<bool> {
        let value = self.table.remove(key)?;
        let yes = value.as_bool();
        if yes.is_none() {
            self.wrong.push(format!("{key} = {value}: true or false"));
        }
        yes
    }

    fn number(&mut self, key: &str, from: i64, to: i64) -> Option<i64> {
        let value = self.table.remove(key)?;
        let number = value.as_integer().filter(|n| (from..=to).contains(n));
        if number.is_none() {
            self.wrong.push(format!("{key} = {value}: from {from} to {to}"));
        }
        number
    }

    fn one<T: Copy>(&mut self, key: &str, of: &[(&str, T)]) -> Option<T> {
        let value = self.table.remove(key)?;
        // a size is written as a number
        let word = value.as_integer().map(|n| n.to_string());
        let word = word.as_deref().or(value.as_str());
        let found = of.iter().find(|(name, _)| Some(*name) == word);
        if found.is_none() {
            let names: Vec<&str> = of.iter().map(|(name, _)| *name).collect();
            self.wrong
                .push(format!("{key} = {value}: one of {}", names.join(", ")));
        }
        found.map(|(_, value)| *value)
    }
}

impl Config {
    /// The settings, and what was wrong with the file.
    pub fn load(dirs: &Dirs) -> (Config, Vec<String>) {
        let mut config = Config::default();
        let mut wrong = vec![];
        for path in dirs.files() {
            let said = match std::fs::read_to_string(&path) {
                Ok(text) => {
                    let said;
                    (config, said) = config.with(&text);
                    said
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => vec![e.to_string()],
            };
            wrong.extend(said.into_iter().map(|w| format!("{}: {w}", path.display())));
        }
        (config, wrong)
    }

    /// These settings with what a file says on top, and what was wrong with the file.
    pub fn with(self, text: &str) -> (Config, Vec<String>) {
        let mut wrong = vec![];
        let mut c = self;
        let table = match text.parse::<toml::Table>() {
            Ok(table) => table,
            Err(e) => return (c, vec![e.message().to_owned()]),
        };
        let mut file = File {
            table,
            wrong: &mut wrong,
        };
        let f = &mut file;
        c.zoom = f
            .one(
                "text_size",
                &[("16", Zoom::One), ("32", Zoom::Two), ("48", Zoom::Three)],
            )
            .unwrap_or(c.zoom);
        let shapes = [
            ("block", CursorShape::Block),
            ("bar", CursorShape::Bar),
            ("line", CursorShape::Underline),
        ];
        c.cursor = f.one("cursor", &shapes).unwrap_or(c.cursor);
        let lines = [
            ("two", TabLine::Two),
            ("always", TabLine::Always),
            ("never", TabLine::Never),
        ];
        c.tab_line = f.one("tab_line", &lines).unwrap_or(c.tab_line);
        c.status_always = f
            .one("status_line", &[("needed", false), ("always", true)])
            .unwrap_or(c.status_always);
        c.same_folder = f
            .one("new_tab", &[("same", true), ("home", false)])
            .unwrap_or(c.same_folder);
        c.command_marks = f.yes("command_marks").unwrap_or(c.command_marks);
        let when = [
            ("typing", When::Typing),
            ("asked", When::Asked),
            ("never", When::Never),
        ];
        c.suggestions.when = f.one("suggestions", &when).unwrap_or(c.suggestions.when);
        c.suggestions.details = f.yes("suggestion_details").unwrap_or(c.suggestions.details);
        let enter = [("chosen", Enter::Chosen), ("run", Enter::Run)];
        c.suggestions.enter = f.one("suggestion_enter", &enter).unwrap_or(c.suggestions.enter);
        c.scrollback = f
            .number("scrollback", 0, MOST_LINES)
            .map_or(c.scrollback, |n| n as usize);
        c.toast = f.yes("toast").unwrap_or(c.toast);
        c.toast_after = f
            .number("toast_after", 0, 86_400)
            .map_or(c.toast_after, |n| n as u64);
        c.read = f
            .one("read_clipboard", &[("ask", Read::Ask), ("never", Read::Never)])
            .unwrap_or(c.read);
        let write = [("yes", Write::Yes), ("ask", Write::Ask), ("never", Write::Never)];
        c.write = f.one("write_clipboard", &write).unwrap_or(c.write);
        c.notifications = f
            .one("notifications", &[("away", true), ("never", false)])
            .unwrap_or(c.notifications);
        c.pictures = f.yes("pictures").unwrap_or(c.pictures);
        let bells = [
            ("mark", Bell::Mark),
            ("sound", Bell::Sound),
            ("nothing", Bell::Nothing),
        ];
        c.bell = f.one("bell", &bells).unwrap_or(c.bell);
        let pastes = [
            ("run", Lines::IfTheyRun),
            ("ask", Lines::Ask),
            ("paste", Lines::Paste),
        ];
        c.lines = f.one("paste_lines", &pastes).unwrap_or(c.lines);
        c.one_process = f.yes("one_process").unwrap_or(c.one_process);
        let unknown: Vec<String> = file
            .table
            .keys()
            .map(|k| format!("{k}: no such setting"))
            .collect();
        wrong.extend(unknown);
        (c, wrong)
    }

    /// What the keys, the mouse and the clipboard go by.
    pub fn hand(&self) -> Settings {
        Settings {
            read: self.read,
            write: self.write,
            lines: self.lines,
        }
    }

    pub fn limits(&self) -> Limits {
        let all = Limits::default();
        Limits {
            scrollback: self.scrollback,
            pictures: if self.pictures { all.pictures } else { 0 },
            ..all
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_value_costs_only_itself() {
        let (config, wrong) = Config::default().with(
            "text_size = 20\ncursor = \"bar\"\nscrollback = -1\npictures = \"no\"\nbell = \"sound\"\nfont = \"x\"",
        );
        let expected = Config {
            cursor: CursorShape::Bar,
            bell: Bell::Sound,
            ..Config::default()
        };
        assert_eq!(config, expected);
        assert_eq!(wrong.len(), 4, "{wrong:?}");
        for key in ["text_size", "scrollback", "pictures", "font"] {
            assert!(wrong.iter().any(|w| w.contains(key)), "{key}: {wrong:?}");
        }
        let (config, wrong) = Config::default().with("cursor = [");
        assert_eq!((config, wrong.len()), (Config::default(), 1));
    }

    #[test]
    fn the_file_in_the_docs_is_the_default() {
        let docs = include_str!("config.rs");
        let file: String = docs
            .lines()
            .skip_while(|l| *l != "//! ```toml")
            .skip(1)
            .take_while(|l| *l != "//! ```")
            .map(|l| format!("{}\n", l.trim_start_matches("//! ")))
            .collect();
        assert!(file.contains("text_size"));
        assert_eq!(Config::default().with(&file), (Config::default(), vec![]));
    }

    #[test]
    fn the_suggestions_are_set_key_by_key() {
        let (config, wrong) = Config::default()
            .with("suggestions = \"asked\"\nsuggestion_details = false\nsuggestion_enter = \"run\"");
        let expected = suggest::Settings {
            when: When::Asked,
            details: false,
            enter: Enter::Run,
        };
        assert_eq!((config.suggestions, wrong), (expected, vec![]));
        let (config, wrong) = config.with("suggestions = \"never\"\nsuggestion_enter = true");
        let expected = suggest::Settings {
            when: When::Never,
            ..expected
        };
        assert_eq!((config.suggestions, wrong.len()), (expected, 1), "{wrong:?}");
    }

    #[test]
    fn a_toast_can_be_turned_off_and_keeps_its_time() {
        let toast = |text| {
            let (config, _) = Config::default().with(text);
            (config.toast, config.toast_after)
        };
        assert_eq!(toast("toast = false\ntoast_after = 30"), (false, 30));
        assert_eq!(toast("toast_after = 30"), (true, 30));
    }

    #[test]
    fn your_file_wins_over_the_nix_config_key_by_key() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = Dirs {
            home: dir.path().to_owned(),
            config: dir.path().to_owned(),
        };
        std::fs::create_dir(dir.path().join("hecate-seance")).unwrap();
        let [nix, own] = dirs.files();
        std::fs::write(nix, "text_size = 32\ncursor = \"bar\"\nbell = \"nothing\"").unwrap();
        std::fs::write(own, "text_size = 48\nbell = \"loud\"").unwrap();
        let (config, wrong) = Config::load(&dirs);
        assert_eq!((config.zoom, config.cursor), (Zoom::Three, CursorShape::Bar));
        // a wrong value leaves the one below it
        assert_eq!((config.bell, wrong.len()), (Bell::Nothing, 1), "{wrong:?}");
    }

    #[test]
    fn no_pictures_means_no_room_for_them() {
        let (config, _) = Config::default().with("pictures = false\nscrollback = 500");
        assert_eq!((config.limits().pictures, config.limits().scrollback), (0, 500));
    }
}
