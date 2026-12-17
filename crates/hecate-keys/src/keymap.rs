//! The keymap: sections of chords, loaded from one or more `keymap.toml` files in yazi's
//! format and matched one key at a time.
//!
//! ```toml
//! [mgr]
//! prepend_keymap = [
//!     { on = "<C-s>", run = "shell 'kitty .' --block", desc = "Terminal here" },
//! ]
//! keymap = [ ... ]          # replaces everything loaded before it
//! append_keymap = [ ... ]
//! ```
//!
//! Sections are plain names (`mgr`, `tasks`, `spot`, `pick`, `input`, `confirm`, `cmp`, `help`
//! are yazi's; apps add their own, such as `editor`). `manager` is read as `mgr`.
//!
//! A file never fails as a whole: a chord with a bad key, an empty `run` or an unknown command
//! is left out and reported in [`Keymap::diagnostics`]; a command the app doesn't have is kept
//! out of the active map and listed in the help with the reason ([`Support`]).

use std::collections::BTreeMap;

use crate::action::Action;
use crate::key::{Key, parse_sequence};

/// What an app says about a command a keymap names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Support {
    /// The command exists; the chord is active.
    Yes,
    /// The app has no such command; the chord is listed as unknown in the help and a
    /// diagnostic says so.
    Unknown,
    /// The command exists but its arguments are wrong (`arrow sideways`): listed with the
    /// reason and reported as a diagnostic.
    Invalid(String),
    /// The command is known but not available (yazi plugins today); the chord is listed with
    /// this reason in the help.
    Unsupported(String),
}

/// The commands an app implements. A closure `(section, name) -> Support` works.
pub trait CommandSet {
    fn support(&self, section: &str, action: &Action) -> Support;

    /// Whether the app can bind these keys in this section at all, whatever they run: a
    /// prompt that is always typing can't bind a plain letter. Anything but `Yes` lists the
    /// chord in the help with the reason, as for a command the app lacks. Asked before
    /// [`CommandSet::support`].
    fn chord(&self, _section: &str, _keys: &[Key]) -> Support {
        Support::Yes
    }
}

impl<F: Fn(&str, &Action) -> Support> CommandSet for F {
    fn support(&self, section: &str, action: &Action) -> Support {
        self(section, action)
    }
}

/// Accepts everything. For tools that only read keymaps (tests, linters).
pub struct AnyCommand;

impl CommandSet for AnyCommand {
    fn support(&self, _: &str, _: &Action) -> Support {
        Support::Yes
    }
}

/// One binding: the keys, what they run (one or more commands) and the line for the help.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chord {
    pub keys: Vec<Key>,
    pub run: Vec<Action>,
    pub desc: String,
    /// The source it came from (the name given to [`Loader::add`]).
    pub origin: String,
}

impl Chord {
    pub fn keys_text(&self) -> String {
        self.keys.iter().map(Key::to_string).collect::<Vec<_>>().join(" ")
    }

    pub fn run_text(&self) -> String {
        self.run
            .iter()
            .map(Action::to_string)
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// A chord the app cannot run, kept for the help.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inactive {
    pub chord: Chord,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub origin: String,
    pub section: String,
    pub message: String,
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.section.is_empty() {
            write!(f, "{}: {}", self.origin, self.message)
        } else {
            write!(f, "{} [{}]: {}", self.origin, self.section, self.message)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HelpState {
    Active,
    /// Listed, not bound.
    Inactive(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelpEntry {
    pub keys: String,
    pub desc: String,
    pub run: String,
    pub state: HelpState,
}

/// What a key press leads to.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome<'a> {
    /// A chord is complete: run it.
    Run(&'a Chord),
    /// More keys can follow; show these as the hint. If one of them is itself complete
    /// (`g` and `g g` both bound), [`Keymap::resolve_pending`] picks it on a timeout.
    Pending(Vec<Candidate<'a>>),
    /// Nothing starts with these keys.
    None,
}

/// What may come next in a pending chord.
#[derive(Debug, PartialEq, Eq)]
pub struct Candidate<'a> {
    /// The next key.
    pub next: Key,
    /// The description of the chord, or of one of them when several continue from `next`.
    pub desc: &'a str,
    /// True when pressing `next` completes a chord.
    pub complete: bool,
    pub chord: &'a Chord,
}

#[derive(Clone, Debug, Default)]
pub struct Keymap {
    active: BTreeMap<String, Vec<Chord>>,
    inactive: BTreeMap<String, Vec<Inactive>>,
    diagnostics: Vec<Diagnostic>,
}

/// The canonical name of a section (`manager` is yazi's old name for `mgr`).
pub fn section_name(s: &str) -> &str {
    match s {
        "manager" => "mgr",
        other => other,
    }
}

/// Merges keymap sources in the order they are added. Later sources add before and after
/// what is there, or replace it with `keymap`.
pub struct Loader<'c> {
    commands: &'c dyn CommandSet,
    // Raw chords per section, in priority order (first wins), before the command check.
    sections: BTreeMap<String, Vec<Chord>>,
    diagnostics: Vec<Diagnostic>,
}

impl<'c> Loader<'c> {
    pub fn new(commands: &'c dyn CommandSet) -> Self {
        Loader {
            commands,
            sections: BTreeMap::new(),
            diagnostics: Vec::new(),
        }
    }

    /// Adds one file's text. `origin` names it in diagnostics and on the chords. A file that
    /// isn't TOML adds one diagnostic and nothing else.
    pub fn add(&mut self, origin: &str, text: &str) -> &mut Self {
        let table: toml::Table = match text.parse() {
            Ok(t) => t,
            Err(e) => {
                self.diagnostics.push(Diagnostic {
                    origin: origin.into(),
                    section: String::new(),
                    message: format!("not valid TOML, skipped: {}", one_line(&e.to_string())),
                });
                return self;
            }
        };
        for (name, value) in &table {
            let section = section_name(name).to_string();
            let Some(body) = value.as_table() else {
                self.warn(origin, "", format!("`{name}` is not a section, skipped"));
                continue;
            };
            let prepend = self.chords(origin, &section, body.get("prepend_keymap"), "prepend_keymap");
            let replace = body
                .get("keymap")
                .map(|v| self.chords(origin, &section, Some(v), "keymap"));
            let append = self.chords(origin, &section, body.get("append_keymap"), "append_keymap");
            for k in body.keys() {
                if !matches!(k.as_str(), "prepend_keymap" | "keymap" | "append_keymap") {
                    self.warn(origin, &section, format!("unknown key `{k}`, ignored"));
                }
            }
            let list = self.sections.entry(section).or_default();
            let base = match replace {
                Some(r) => r,
                None => std::mem::take(list),
            };
            let mut merged = prepend;
            merged.extend(base);
            merged.extend(append);
            *list = merged;
        }
        self
    }

    fn warn(&mut self, origin: &str, section: &str, message: String) {
        self.diagnostics.push(Diagnostic {
            origin: origin.into(),
            section: section.into(),
            message,
        });
    }

    fn chords(
        &mut self,
        origin: &str,
        section: &str,
        value: Option<&toml::Value>,
        field: &str,
    ) -> Vec<Chord> {
        let Some(value) = value else {
            return Vec::new();
        };
        let Some(items) = value.as_array() else {
            self.warn(origin, section, format!("`{field}` is not an array, skipped"));
            return Vec::new();
        };
        let mut out = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let at = format!("{field}[{i}]");
            match self.chord(origin, item) {
                Ok(Some(c)) => out.push(c),
                Ok(None) => {}
                Err(e) => self.warn(origin, section, format!("{at}: {e}, skipped")),
            }
        }
        out
    }

    fn chord(&mut self, origin: &str, item: &toml::Value) -> Result<Option<Chord>, String> {
        let t = item.as_table().ok_or("not a table")?;
        if let Some(f) = t.get("for") {
            let f = f.as_str().ok_or("`for` is not a string")?;
            if !matches!(f, "unix" | "linux") {
                return Ok(None);
            }
        }
        let keys = match t.get("on").ok_or("no `on`")? {
            toml::Value::String(s) => parse_sequence(s).map_err(|e| e.to_string())?,
            toml::Value::Array(a) => {
                let mut keys = Vec::new();
                for v in a {
                    let s = v.as_str().ok_or("`on` has a value that is not a string")?;
                    keys.extend(parse_sequence(s).map_err(|e| e.to_string())?);
                }
                if keys.is_empty() {
                    return Err("`on` is empty".into());
                }
                keys
            }
            _ => return Err("`on` is neither a string nor an array".into()),
        };
        let run: Vec<Action> = match t.get("run").ok_or("no `run`")? {
            toml::Value::String(s) => vec![Action::parse(s).map_err(|e| e.to_string())?],
            toml::Value::Array(a) => {
                let mut run = Vec::new();
                for v in a {
                    let s = v.as_str().ok_or("`run` has a value that is not a string")?;
                    run.push(Action::parse(s).map_err(|e| e.to_string())?);
                }
                if run.is_empty() {
                    return Err("`run` is empty".into());
                }
                run
            }
            _ => return Err("`run` is neither a string nor an array".into()),
        };
        let desc = match t.get("desc") {
            Some(d) => d.as_str().ok_or("`desc` is not a string")?.to_string(),
            None => run.iter().map(Action::to_string).collect::<Vec<_>>().join("; "),
        };
        Ok(Some(Chord {
            keys,
            run,
            desc,
            origin: origin.to_string(),
        }))
    }

    /// Checks every chord against the app's commands and builds the keymap.
    pub fn build(self) -> Keymap {
        let mut km = Keymap {
            diagnostics: self.diagnostics,
            ..Keymap::default()
        };
        for (section, chords) in self.sections {
            let active = km.active.entry(section.clone()).or_default();
            let inactive = km.inactive.entry(section.clone()).or_default();
            for chord in chords {
                // An earlier chord on the same keys wins, as in yazi.
                if active.iter().any(|c| c.keys == chord.keys) {
                    continue;
                }
                let mut verdict = self.commands.chord(&section, &chord.keys);
                // The command that was refused, for the messages (a chord can run several).
                let mut refused = &chord.run[0];
                if verdict == Support::Yes {
                    for a in &chord.run {
                        match self.commands.support(&section, a) {
                            Support::Yes => {}
                            other => {
                                verdict = other;
                                refused = a;
                                break;
                            }
                        }
                    }
                }
                match verdict {
                    Support::Yes => active.push(chord),
                    Support::Unknown => {
                        let reason = format!("unknown command `{}`", refused.name);
                        km.diagnostics.push(Diagnostic {
                            origin: chord.origin.clone(),
                            section: section.clone(),
                            message: format!("`{}` runs {reason}, not bound", chord.keys_text()),
                        });
                        inactive.push(Inactive { chord, reason });
                    }
                    Support::Invalid(reason) => {
                        km.diagnostics.push(Diagnostic {
                            origin: chord.origin.clone(),
                            section: section.clone(),
                            message: format!("`{}`: {reason}, not bound", chord.keys_text()),
                        });
                        inactive.push(Inactive { chord, reason });
                    }
                    Support::Unsupported(reason) => inactive.push(Inactive { chord, reason }),
                }
            }
        }
        km
    }
}

impl Keymap {
    pub fn load(commands: &dyn CommandSet, sources: &[(&str, &str)]) -> Keymap {
        let mut l = Loader::new(commands);
        for (origin, text) in sources {
            l.add(origin, text);
        }
        l.build()
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// Adds problems found outside the loader (an unreadable file).
    pub fn push_diagnostics(&mut self, more: impl IntoIterator<Item = Diagnostic>) {
        self.diagnostics.extend(more);
    }

    pub fn sections(&self) -> impl Iterator<Item = &str> {
        self.active.keys().map(String::as_str)
    }

    /// Active chords of a section, highest priority first.
    pub fn chords(&self, section: &str) -> &[Chord] {
        self.active
            .get(section_name(section))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Chords left out because the app lacks their command, with the reason.
    pub fn inactive(&self, section: &str) -> &[Inactive] {
        self.inactive
            .get(section_name(section))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// What the keys pressed so far lead to.
    pub fn step<'a>(&'a self, section: &str, pressed: &[Key]) -> Outcome<'a> {
        if pressed.is_empty() {
            return Outcome::None;
        }
        let mut exact: Option<&Chord> = None;
        let mut longer: Vec<Candidate<'a>> = Vec::new();
        for c in self.chords(section) {
            if !c.keys.starts_with(pressed) {
                continue;
            }
            if c.keys.len() == pressed.len() {
                exact.get_or_insert(c);
            } else {
                let next = c.keys[pressed.len()];
                if longer.iter().any(|l| l.next == next) {
                    continue;
                }
                longer.push(Candidate {
                    next,
                    desc: &c.desc,
                    complete: c.keys.len() == pressed.len() + 1,
                    chord: c,
                });
            }
        }
        match (exact, longer.is_empty()) {
            (Some(c), true) => Outcome::Run(c),
            (_, false) => Outcome::Pending(longer),
            (None, true) => Outcome::None,
        }
    }

    /// The chord a pending sequence stands for when no key follows (`g` with `g g` bound too).
    pub fn resolve_pending(&self, section: &str, pressed: &[Key]) -> Option<&Chord> {
        self.chords(section).iter().find(|c| c.keys == pressed)
    }

    /// The first chord that runs exactly this command (`yank --cut`), for menus that show the
    /// key beside an entry.
    pub fn keys_for(&self, section: &str, run: &str) -> Option<String> {
        let want = Action::parse(run).ok()?;
        self.chords(section)
            .iter()
            .find(|c| c.run.len() == 1 && c.run[0] == want)
            .map(Chord::keys_text)
    }

    /// The help list of a section: active chords in priority order, then the ones that are
    /// listed but not bound, with the reason.
    pub fn help(&self, section: &str) -> Vec<HelpEntry> {
        let entry = |c: &Chord, state: HelpState| HelpEntry {
            keys: c.keys_text(),
            desc: c.desc.clone(),
            run: c.run_text(),
            state,
        };
        let mut out: Vec<HelpEntry> = self
            .chords(section)
            .iter()
            .map(|c| entry(c, HelpState::Active))
            .collect();
        out.extend(
            self.inactive(section)
                .iter()
                .map(|i| entry(&i.chord, HelpState::Inactive(i.reason.clone()))),
        );
        out
    }
}

fn one_line(s: &str) -> String {
    s.lines().next().unwrap_or("").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(s: &str) -> Key {
        Key::parse(s).unwrap()
    }

    const BASE: &str = r#"
[mgr]
keymap = [
  { on = "q", run = "quit", desc = "Quit" },
  { on = [ "g", "g" ], run = "arrow top", desc = "To the top" },
  { on = [ "g", "h" ], run = "cd ~", desc = "Home" },
  { on = "G", run = "arrow bot" },
  { on = "<C-a>", run = [ "toggle_all --state=on", "arrow 1" ] },
  { on = "y", run = "yank" },
  { on = "x", run = "yank --cut" },
]
"#;

    fn base() -> Keymap {
        Keymap::load(&AnyCommand, &[("default", BASE)])
    }

    #[test]
    fn exact_chords_run() {
        let km = base();
        match km.step("mgr", &[k("q")]) {
            Outcome::Run(c) => assert_eq!(c.run[0].name, "quit"),
            o => panic!("{o:?}"),
        }
        assert_eq!(km.step("mgr", &[k("z")]), Outcome::None);
        assert_eq!(km.step("mgr", &[]), Outcome::None);
        assert_eq!(km.step("tasks", &[k("q")]), Outcome::None);
    }

    #[test]
    fn prefixes_are_pending_with_a_hint() {
        let km = base();
        let Outcome::Pending(c) = km.step("mgr", &[k("g")]) else {
            panic!()
        };
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].next, k("g"));
        assert_eq!(c[0].desc, "To the top");
        assert!(c[0].complete);
        assert_eq!(c[1].next, k("h"));
        match km.step("mgr", &[k("g"), k("h")]) {
            Outcome::Run(c) => assert_eq!(c.desc, "Home"),
            o => panic!("{o:?}"),
        }
        assert_eq!(km.step("mgr", &[k("g"), k("x")]), Outcome::None);
    }

    #[test]
    fn a_key_bound_alone_and_as_a_prefix_waits_then_resolves() {
        let km = Keymap::load(
            &AnyCommand,
            &[(
                "t",
                r#"[mgr]
keymap = [
  { on = "g", run = "alone" },
  { on = ["g","g"], run = "top" },
]"#,
            )],
        );
        assert!(matches!(km.step("mgr", &[k("g")]), Outcome::Pending(_)));
        assert_eq!(km.resolve_pending("mgr", &[k("g")]).unwrap().run[0].name, "alone");
        assert!(km.resolve_pending("mgr", &[k("h")]).is_none());
    }

    #[test]
    fn multiple_commands_in_run() {
        let km = base();
        let Outcome::Run(c) = km.step("mgr", &[k("<C-a>")]) else {
            panic!()
        };
        assert_eq!(c.run.len(), 2);
        assert_eq!(c.run[0].value("state"), Some("on"));
        assert_eq!(c.run_text(), "toggle_all --state=on; arrow 1");
    }

    #[test]
    fn prepend_append_and_replace() {
        let user = r#"
[mgr]
prepend_keymap = [ { on = "q", run = "close", desc = "Mine" } ]
append_keymap = [ { on = "Q", run = "quit --no-cwd-file" } ]
"#;
        let km = Keymap::load(&AnyCommand, &[("default", BASE), ("user", user)]);
        let Outcome::Run(c) = km.step("mgr", &[k("q")]) else {
            panic!()
        };
        assert_eq!(c.run[0].name, "close");
        assert_eq!(c.origin, "user");
        assert!(matches!(km.step("mgr", &[k("Q")]), Outcome::Run(_)));
        // The shadowed default is gone from the help.
        assert_eq!(km.help("mgr").iter().filter(|h| h.keys == "q").count(), 1);

        let replace = r#"[mgr]
keymap = [ { on = "z", run = "only" } ]"#;
        let km = Keymap::load(&AnyCommand, &[("default", BASE), ("user", replace)]);
        assert_eq!(km.chords("mgr").len(), 1);
        assert_eq!(km.step("mgr", &[k("q")]), Outcome::None);
    }

    #[test]
    fn other_sections_are_untouched_by_a_replace() {
        let tasks = r#"[tasks]
keymap = [ { on = "<Esc>", run = "close" } ]"#;
        let replace = r#"[mgr]
keymap = [ { on = "z", run = "only" } ]"#;
        let km = Keymap::load(&AnyCommand, &[("a", tasks), ("b", replace)]);
        assert_eq!(km.chords("tasks").len(), 1);
        assert_eq!(km.chords("mgr").len(), 1);
    }

    #[test]
    fn manager_is_mgr() {
        let km = Keymap::load(
            &AnyCommand,
            &[("old", "[manager]\nkeymap = [ { on = \"q\", run = \"quit\" } ]")],
        );
        assert_eq!(km.chords("mgr").len(), 1);
        assert_eq!(km.chords("manager").len(), 1);
    }

    #[test]
    fn bad_entries_are_skipped_with_a_diagnostic() {
        let text = r#"[mgr]
keymap = [
  { on = "<Nope>", run = "quit" },
  { on = "a" },
  { run = "quit" },
  { on = "b", run = "" },
  { on = "c", run = "shell \"oops" },
  "not a table",
  { on = "d", run = "quit", desc = 3 },
  { on = "ok", run = "fine" },
]
nonsense = 1
"#;
        let km = Keymap::load(&AnyCommand, &[("f", text)]);
        // "ok" is two keys, o then k: the good chord survived.
        assert_eq!(km.chords("mgr").len(), 1);
        assert_eq!(km.chords("mgr")[0].keys.len(), 2);
        assert_eq!(km.diagnostics().len(), 8, "{:#?}", km.diagnostics());
        assert!(km.diagnostics()[0].to_string().contains("f [mgr]"));
    }

    #[test]
    fn broken_toml_is_one_diagnostic() {
        let km = Keymap::load(&AnyCommand, &[("ok", BASE), ("bad", "[mgr\nkeymap = ")]);
        assert_eq!(km.diagnostics().len(), 1);
        assert_eq!(km.diagnostics()[0].origin, "bad");
        assert!(!km.chords("mgr").is_empty());
    }

    #[test]
    fn a_section_that_is_not_a_table() {
        let km = Keymap::load(&AnyCommand, &[("f", "mgr = 3")]);
        assert_eq!(km.diagnostics().len(), 1);
    }

    #[test]
    fn unknown_and_unsupported_commands_go_to_the_help() {
        let cmds = |_: &str, a: &Action| match a.name.as_str() {
            "quit" | "arrow" | "yank" | "cd" | "toggle_all" => Support::Yes,
            "plugin" => Support::Unsupported("plugins aren't supported yet".into()),
            _ => Support::Unknown,
        };
        let text = r#"[mgr]
keymap = [
  { on = "q", run = "quit" },
  { on = "z", run = "plugin zoxide", desc = "Jump" },
  { on = "w", run = "frobnicate" },
  { on = "m", run = [ "yank", "frobnicate" ] },
]"#;
        let km = Keymap::load(&cmds, &[("f", text)]);
        assert_eq!(km.chords("mgr").len(), 1);
        assert_eq!(km.step("mgr", &[k("z")]), Outcome::None);
        let help = km.help("mgr");
        assert_eq!(help.len(), 4);
        assert_eq!(help[0].state, HelpState::Active);
        assert_eq!(
            help[1].state,
            HelpState::Inactive("plugins aren't supported yet".into())
        );
        assert_eq!(help[1].desc, "Jump");
        assert_eq!(
            help[2].state,
            HelpState::Inactive("unknown command `frobnicate`".into())
        );
        // Only the unknown ones are diagnostics; unsupported is expected and quiet.
        assert_eq!(km.diagnostics().len(), 2);
    }

    #[test]
    fn for_other_systems_is_skipped_silently() {
        let text = r#"[mgr]
keymap = [
  { on = "a", run = "x", for = "windows" },
  { on = "b", run = "x", for = "macos" },
  { on = "c", run = "x", for = "unix" },
  { on = "d", run = "x", for = "linux" },
]"#;
        let km = Keymap::load(&AnyCommand, &[("f", text)]);
        assert_eq!(km.chords("mgr").len(), 2);
        assert!(km.diagnostics().is_empty());
    }

    #[test]
    fn desc_defaults_to_the_command() {
        let km = base();
        let Outcome::Run(c) = km.step("mgr", &[k("G")]) else {
            panic!()
        };
        assert_eq!(c.desc, "arrow bot");
    }

    #[test]
    fn keys_for_finds_the_key_of_a_command() {
        let km = base();
        assert_eq!(km.keys_for("mgr", "yank --cut").as_deref(), Some("x"));
        assert_eq!(km.keys_for("mgr", "yank").as_deref(), Some("y"));
        assert_eq!(km.keys_for("mgr", "arrow top").as_deref(), Some("g g"));
        assert_eq!(km.keys_for("mgr", "nope"), None);
    }

    #[test]
    fn help_keeps_priority_order_and_spells_keys() {
        let km = base();
        let h = km.help("mgr");
        assert_eq!(h[0].keys, "q");
        assert_eq!(h[1].keys, "g g");
        assert_eq!(h[4].keys, "<C-a>");
        assert_eq!(h[4].run, "toggle_all --state=on; arrow 1");
    }

    #[test]
    fn typed_keys_match_written_keys() {
        use crate::key::{KeyCode, Mods};
        let text = r#"[mgr]
keymap = [ { on = "<C-S-z>", run = "redo" }, { on = "G", run = "bottom" } ]"#;
        let km = Keymap::load(&AnyCommand, &[("f", text)]);
        let typed = Key::new(KeyCode::Char('Z'), Mods::CTRL);
        assert!(matches!(km.step("mgr", &[typed]), Outcome::Run(_)));
        let typed = Key::new(KeyCode::Char('g'), Mods::SHIFT);
        assert!(matches!(km.step("mgr", &[typed]), Outcome::Run(_)));
    }

    #[test]
    fn an_app_can_refuse_keys_whatever_they_run() {
        struct NoPlain;
        impl CommandSet for NoPlain {
            fn support(&self, _: &str, _: &Action) -> Support {
                Support::Yes
            }
            fn chord(&self, _: &str, keys: &[Key]) -> Support {
                if keys == [k("x")] {
                    Support::Unsupported("no plain x".into())
                } else {
                    Support::Yes
                }
            }
        }
        let km = Keymap::load(
            &NoPlain,
            &[(
                "t",
                "[s]\nkeymap = [ { on = \"x\", run = \"a\" }, { on = \"y\", run = \"a\" } ]\n",
            )],
        );
        assert_eq!(km.chords("s").len(), 1);
        assert_eq!(km.inactive("s")[0].reason, "no plain x");
        assert!(km.diagnostics().is_empty());
        assert!(matches!(km.step("s", &[k("x")]), Outcome::None));
    }

    #[test]
    fn a_diagnostic_names_the_command_that_was_refused_not_the_first() {
        let commands = |_: &str, a: &Action| {
            if a.name == "bad" {
                Support::Unknown
            } else {
                Support::Yes
            }
        };
        let km = Keymap::load(
            &commands,
            &[(
                "t",
                "[s]\nkeymap = [ { on = \"x\", run = [ \"fine\", \"bad\" ] } ]\n",
            )],
        );
        let d = km.diagnostics();
        assert_eq!(d.len(), 1);
        assert!(
            d[0].message.contains("`bad`") && !d[0].message.contains("`fine`"),
            "{}",
            d[0].message
        );
    }
}
