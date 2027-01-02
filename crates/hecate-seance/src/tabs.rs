//! A tab: a program, the terminal it is in, and what the tab line says about both.
//!
//! What a program says about itself (its title, its folder, its progress) is a claim. It is shown as
//! one, cleaned of control characters and cut to a length, and nothing is decided by it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use haiiro_iced::Ink;
use hecate_seance::widget::{
    self, CommandState, Event, Events, Exit, Folder, Front, Options, Program, Progress, Size, StartError,
    Term,
};

use crate::app::single::Client;
use crate::config::Config;
use crate::shell;
use hecate_seance::input::{self, Hand};
use hecate_seance::suggest::When;

/// The longest name a program can give its tab.
const LONGEST: usize = 200;
/// A shell that fails this soon never got to its prompt, and its error is worth reading.
const TOO_SOON: Duration = Duration::from_secs(2);

/// The environment of the start that a window came from. What is run in it gets the same one.
pub type Env = Arc<Vec<(OsString, OsString)>>;

/// What a tab was opened for.
#[derive(Debug, Clone)]
pub struct Start {
    /// Empty for the shell.
    pub command: Vec<OsString>,
    pub folder: Option<PathBuf>,
    pub env: Env,
    /// It stays when the command ended well, too.
    pub hold: bool,
}

impl Start {
    fn program(&self) -> Program {
        match self.command.split_first() {
            None => Program::Shell,
            Some((program, args)) => Program::Command {
                program: program.clone(),
                args: args.to_vec(),
            },
        }
    }

    /// The command as it was typed, more or less, with its program's name for its path.
    pub fn words(&self) -> String {
        let mut words = self.command.iter().map(|w| w.to_string_lossy());
        let program = words.next().unwrap_or_default();
        let program = program.rsplit('/').next().unwrap_or_default().to_owned();
        let all: Vec<String> = std::iter::once(program)
            .chain(words.map(|w| w.into_owned()))
            .collect();
        widget::plain(&all.join(" "), LONGEST)
    }
}

/// Something happened in a tab since it was looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// A command ended well.
    Done,
    Failed,
    /// It rang, or it asks something.
    Bell,
}

impl Mark {
    pub fn ink(self) -> Ink {
        match self {
            Mark::Done => Ink::Foam,
            Mark::Failed => Ink::Love,
            Mark::Bell => Ink::Gold,
        }
    }
}

/// What a tab is called.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Name {
    /// In the tab line: `hecate`.
    pub short: String,
    /// In the window's title: `~/src/hecate`.
    pub long: String,
    /// The program in front runs as root, and Seance doesn't.
    pub root: bool,
}

/// What is known about the program from what it said and what the system knows.
#[derive(Debug, Clone, Default)]
pub struct Said {
    pub title: String,
    pub folder: Option<Folder>,
    /// Where the program in front is, for a shell that doesn't tell.
    pub place: Option<PathBuf>,
    pub front: Option<Front>,
    /// The command that runs, when the shell tells.
    pub running: Option<String>,
    pub progress: Option<Progress>,
}

impl Said {
    /// Takes an event in, and gives the mark it leaves on a tab nobody looks at.
    pub fn hear(&mut self, event: &Event) -> Option<Mark> {
        match event {
            Event::Title(title) => self.title = widget::plain(title.trim(), LONGEST),
            Event::Folder(folder) => self.folder = Some(folder.clone()),
            Event::Progress(Progress::None) => self.progress = None,
            Event::Progress(progress) => self.progress = Some(*progress),
            Event::Bell => return Some(Mark::Bell),
            Event::Command(command) => {
                if command.state == CommandState::Running {
                    self.running = Some(widget::plain(command.text.trim(), LONGEST));
                    return None;
                }
                self.running = None;
                // what it said about itself ends with it
                self.progress = None;
                let failed = command.state.failed();
                return Some(if failed { Mark::Failed } else { Mark::Done });
            }
            Event::Exit(_) => {
                self.running = None;
                self.progress = None;
            }
            _ => {}
        }
        None
    }

    /// `command` is what the tab was opened for, empty for the shell.
    pub fn name(&self, command: &str, home: &Path, own_uid: u32) -> Name {
        let root = own_uid != 0 && self.front.as_ref().is_some_and(|f| f.uid == 0);
        let same = |words: &str| Name {
            short: words.to_owned(),
            long: words.to_owned(),
            root,
        };
        // Another machine says what it is, and is named whatever else is going on.
        let host = self.folder.as_ref().and_then(|f| {
            let host = widget::plain(f.host.as_deref()?, 60);
            let what = if self.title.is_empty() || self.is_prompt_title() {
                let path = remote_folder(&f.path);
                widget::plain(&path, LONGEST)
            } else {
                self.title.clone()
            };
            Some(same(&format!("{host}: {what}")))
        });
        if let Some(name) = host {
            return name;
        }
        if !command.is_empty() {
            let shell_in_it = self.running.as_deref().filter(|r| !r.is_empty());
            let title = Some(self.title.as_str()).filter(|t| !t.is_empty());
            return same(shell_in_it.or(title).unwrap_or(command));
        }
        if let Some(running) = self.running.as_deref().filter(|r| !r.is_empty()) {
            return same(running);
        }
        if let Some(front) = self.front.as_ref().filter(|f| !f.first) {
            let title = Some(self.title.as_str()).filter(|t| !t.is_empty());
            return same(title.unwrap_or(&front.name));
        }
        if let Some(folder) = self.folder.as_ref().map(|f| &f.path).or(self.place.as_ref()) {
            let long = widget::plain(&under(home, folder), LONGEST);
            let short = match long.rsplit('/').next() {
                Some(last) if !last.is_empty() => last.to_owned(),
                _ => long.clone(),
            };
            return Name { short, long, root };
        }
        let shell = self.front.as_ref().map(|f| f.name.as_str());
        same(shell.unwrap_or("shell"))
    }

    /// Shells over ssh often put `user@host: folder` in the title, which says nothing new.
    fn is_prompt_title(&self) -> bool {
        self.title.contains('@') && self.title.contains(':')
    }
}

/// A path the way a person writes it.
pub fn under(home: &Path, path: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) if home != Path::new("/") => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

/// The same for another machine, where the home folder is a guess: the user's own name in `/home`.
fn remote_folder(path: &Path) -> String {
    let mut parts = path.components().skip(1);
    let home = match parts.next().map(|p| p.as_os_str().to_owned()) {
        Some(first) if first == "home" && parts.next().is_some() => path.components().take(3).collect(),
        Some(first) if first == "root" => PathBuf::from("/root"),
        _ => return path.display().to_string(),
    };
    under(&home, path)
}

/// How a tab's program ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ended {
    pub exit: Exit,
    pub ran: Duration,
}

impl Ended {
    /// Whether the tab goes with it. One that failed stays, so that its error can be read.
    pub fn closes(self, command: bool, hold: bool) -> bool {
        // ctrl c was the user's own wish
        let well = matches!(self.exit, Exit::Code(0) | Exit::Signal(2));
        if command {
            return well && !hold;
        }
        // A shell ends with what its last command ended with, which was seen already.
        !hold && (well || self.exit != Exit::Lost && self.ran >= TOO_SOON)
    }

    /// The status a shell would give it.
    pub fn status(self) -> i32 {
        match self.exit {
            Exit::Code(code) => code,
            Exit::Signal(signal) => 128 + signal,
            Exit::Lost => 1,
        }
    }

    /// `status 1`, or `ended by signal 9`.
    pub fn words(self) -> String {
        match self.exit {
            Exit::Code(code) => format!("status {code}"),
            Exit::Signal(signal) => format!("ended by signal {signal}"),
            Exit::Lost => "lost".into(),
        }
    }
}

/// How long something took: `3 s`, `4 min 10 s`, `2 h 5 min`.
pub fn took(time: Duration) -> String {
    let s = time.as_secs();
    match s {
        0..60 => format!("{s} s"),
        60..3600 if s.is_multiple_of(60) => format!("{} min", s / 60),
        60..3600 => format!("{} min {} s", s / 60, s % 60),
        _ => format!("{} h {} min", s / 3600, s / 60 % 60),
    }
}

/// What is in a tab.
pub enum Body {
    /// Its window isn't there yet, so it isn't known how large the terminal will be.
    Waiting,
    Open {
        term: Term,
        hand: Box<Hand>,
    },
    Failed(StartError),
}

pub struct Tab {
    pub id: u64,
    pub start: Start,
    pub body: Body,
    pub said: Said,
    pub mark: Option<Mark>,
    /// Which program is in front is to be looked up soon.
    pub looking: bool,
    /// It is in front, the window has the keys, and nothing lies over it.
    pub in_sight: bool,
    began: Instant,
    pub ended: Option<Ended>,
    /// Who waits for it to be closed.
    client: Option<Arc<Client>>,
    /// Hears what is typed, for the suggestions.
    serving: Option<shell::suggest::Serving>,
}

impl Tab {
    pub fn new(id: u64, start: Start, client: Option<Arc<Client>>) -> Tab {
        Tab {
            id,
            start,
            body: Body::Waiting,
            said: Said::default(),
            mark: None,
            looking: false,
            in_sight: false,
            began: Instant::now(),
            ended: None,
            client,
            serving: None,
        }
    }

    /// Starts the program, once more if it ran already.
    pub fn run(&mut self, config: &Config, size: Size) -> Option<Events> {
        self.ended = None;
        self.mark = None;
        self.said = Said::default();
        self.began = Instant::now();
        self.in_sight = false;
        self.serving = None;
        // A shell can begin elsewhere. A command does what it does to the folder it is in.
        if let Some(folder) = self
            .start
            .folder
            .as_ref()
            .filter(|f| self.is_command() && !f.is_dir())
        {
            let program = self.start.command[0].to_string_lossy().into_owned();
            let error = std::io::Error::other(format!("there is no folder {}", folder.display()));
            self.body = Body::Failed(StartError { program, error });
            return None;
        }
        let (program, env, marks) = (self.start.program(), &self.start.env, config.command_marks);
        // what was given to nushell it has for good: a tab begun without suggestions stays without
        let (program, socket) = match config.suggestions.when {
            When::Never => (shell::set_up(program, env, marks), None),
            When::Typing | When::Asked => shell::set_up_suggesting(program, env, marks),
        };
        let options = Options {
            program,
            folder: self.start.folder.clone(),
            env: self.start.env.to_vec(),
            clean: true,
            size,
            limits: config.limits(),
            cursor: config.cursor,
            guest: Some(input::guest()),
            ..Options::default()
        };
        match Term::open(options) {
            Ok((term, events)) => {
                let mut hand = Box::new(Hand::new(config.hand()));
                hand.hides();
                if let Some(socket) = socket {
                    let hears = hand.suggest(&term, config.suggestions, self.start.env.clone());
                    match socket.serve(term.pid(), hears) {
                        Ok(serving) => self.serving = Some(serving),
                        Err(e) => tracing::warn!("no suggestions in this tab: {e}"),
                    }
                }
                self.body = Body::Open { term, hand };
                Some(events)
            }
            Err(e) => {
                tracing::warn!("{e}");
                self.body = Body::Failed(e);
                None
            }
        }
    }

    pub fn term(&self) -> Option<&Term> {
        match &self.body {
            Body::Open { term, .. } => Some(term),
            _ => None,
        }
    }

    pub fn open(&mut self) -> Option<(&Term, &mut Hand)> {
        match &mut self.body {
            Body::Open { term, hand } => Some((term, hand)),
            _ => None,
        }
    }

    pub fn hand(&self) -> Option<&Hand> {
        match &self.body {
            Body::Open { hand, .. } => Some(hand),
            _ => None,
        }
    }

    /// Whether a program runs in it.
    pub fn is_live(&self) -> bool {
        matches!(self.body, Body::Open { .. }) && self.ended.is_none()
    }

    /// Its program has ended, or never began.
    pub fn is_over(&self) -> bool {
        matches!(self.body, Body::Failed(_)) || self.ended.is_some()
    }

    pub fn is_command(&self) -> bool {
        !self.start.command.is_empty()
    }

    /// Takes in what a program said. `seen` is whether the user is looking at it.
    pub fn hear(&mut self, event: &Event, seen: bool) {
        if let Event::Exit(exit) = event {
            let ended = Ended {
                exit: *exit,
                ran: self.began.elapsed(),
            };
            self.ended = Some(ended);
            self.serving = None;
        }
        let mark = self.said.hear(event);
        // a bell isn't covered up by what comes after it
        if !seen && mark.is_some() && self.mark != Some(Mark::Bell) {
            self.mark = mark;
        }
    }

    /// Asks the system which program is in front.
    pub fn look(&mut self) {
        self.looking = false;
        if let Some(term) = self.term() {
            self.said.front = term.front();
            let pid = self.said.front.as_ref().map(|f| f.pid);
            self.said.place = pid.and_then(|pid| std::fs::read_link(format!("/proc/{pid}/cwd")).ok());
        }
    }

    pub fn name(&self, home: &Path) -> Name {
        let own = rustix::process::geteuid().as_raw();
        self.said.name(&self.start.words(), home, own)
    }

    /// The folder of what is in front, for a tab beside it.
    pub fn folder(&self) -> Option<PathBuf> {
        let said = self.said.folder.as_ref();
        let said = said.filter(|f| f.host.is_none() && f.path.is_dir());
        said.map(|f| f.path.clone())
            .or_else(|| {
                let pid = self.term()?.front()?.pid;
                std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
            })
            .or_else(|| self.start.folder.clone())
    }

    /// The status it leaves behind, whether it ended or is closed over a program that still runs.
    pub fn result(&self) -> i32 {
        match (&self.body, self.ended) {
            (Body::Failed(_), _) => 127,
            (_, Some(ended)) => ended.status(),
            // nothing went wrong with a shell that was closed; a command was cut off
            (_, None) if self.is_command() => 129,
            (_, None) => 0,
        }
    }

    pub fn close(self) {
        if let Some(client) = &self.client {
            client.ended(self.result());
        }
    }
}

#[cfg(test)]
mod tests {
    use hecate_seance::widget::Command;

    use super::*;

    fn folder(path: &str, host: Option<&str>) -> Event {
        Event::Folder(Folder {
            path: path.into(),
            host: host.map(Into::into),
        })
    }

    fn command(text: &str, state: CommandState) -> Event {
        Event::Command(Command {
            id: 1,
            text: text.into(),
            state,
            took: Duration::from_secs(1),
        })
    }

    fn front(name: &str, uid: u32, first: bool) -> Option<Front> {
        let name = name.to_owned();
        Some(Front {
            pid: 1,
            name,
            uid,
            first,
        })
    }

    fn name(said: &Said, command: &str) -> (String, String, bool) {
        let name = said.name(command, Path::new("/home/cakes"), 1000);
        (name.short, name.long, name.root)
    }

    #[test]
    fn a_tab_is_named_by_what_runs_in_it_or_by_its_folder() {
        let mut said = Said {
            front: front("nu", 1000, true),
            ..Said::default()
        };
        assert_eq!(name(&said, ""), ("nu".into(), "nu".into(), false));
        said.hear(&folder("/home/cakes/src/hecate", None));
        assert_eq!(name(&said, ""), ("hecate".into(), "~/src/hecate".into(), false));
        // a shell's own title says no more than its folder
        said.hear(&Event::Title("nu /home/cakes".into()));
        assert_eq!(name(&said, "").0, "hecate");
        said.hear(&command("nvim flake.nix", CommandState::Running));
        assert_eq!(name(&said, "").0, "nvim flake.nix");
        assert_eq!(
            said.hear(&command("nvim flake.nix", CommandState::Ended(Some(0)))),
            Some(Mark::Done)
        );
        assert_eq!(name(&said, "").0, "hecate");
        // a shell without marks: the program's title, or its name
        said.front = front("nvim", 1000, false);
        assert_eq!(name(&said, "").0, "nu /home/cakes");
        said.hear(&Event::Title(String::new()));
        assert_eq!(name(&said, "").0, "nvim");
        for (path, short, long) in [
            ("/home/cakes", "~", "~"),
            ("/", "/", "/"),
            ("/etc/nixos", "nixos", "/etc/nixos"),
        ] {
            said.front = front("nu", 1000, true);
            said.hear(&folder(path, None));
            assert_eq!(name(&said, ""), (short.into(), long.into(), false));
        }
    }

    #[test]
    fn another_machine_is_always_named() {
        let mut said = Said::default();
        said.hear(&command("ssh universe", CommandState::Running));
        said.hear(&folder("/home/cakes/media", Some("universe")));
        assert_eq!(name(&said, "").0, "universe: ~/media");
        said.hear(&Event::Title("cakes@universe: ~/media".into()));
        assert_eq!(name(&said, "").0, "universe: ~/media");
        said.hear(&Event::Title("nvim flake.nix".into()));
        assert_eq!(name(&said, "ssh universe").0, "universe: nvim flake.nix");
        said.hear(&folder("/srv", Some("universe")));
        said.hear(&Event::Title(String::new()));
        assert_eq!(name(&said, "").0, "universe: /srv");
    }

    #[test]
    fn a_program_cannot_name_itself_into_the_window() {
        let mut said = Said {
            front: front("sudo", 0, false),
            ..Said::default()
        };
        said.hear(&Event::Title(format!("a\u{202e}b\n{}", "x".repeat(5000))));
        let (short, _, root) = name(&said, "");
        assert!(short.starts_with("ab x") && short.chars().count() <= LONGEST && root);
        assert!(!said.name("", Path::new("/"), 0).root);
    }

    #[test]
    fn a_command_that_ended_well_closes_and_one_that_failed_stays() {
        let ended = |exit, secs| Ended {
            exit,
            ran: Duration::from_secs(secs),
        };
        let command = |exit, hold| ended(exit, 9).closes(true, hold);
        assert!(command(Exit::Code(0), false) && command(Exit::Signal(2), false));
        assert!(!command(Exit::Code(0), true) && !command(Exit::Code(1), false));
        assert!(!command(Exit::Signal(11), false) && !command(Exit::Lost, false));
        let shell = |exit, secs| ended(exit, secs).closes(false, false);
        assert!(shell(Exit::Code(0), 0) && shell(Exit::Code(130), 60));
        assert!(!shell(Exit::Code(1), 0) && !shell(Exit::Lost, 60));
        assert_eq!(ended(Exit::Signal(9), 1).status(), 137);
    }

    #[test]
    fn times_are_said_shortly() {
        let of = |s| took(Duration::from_secs(s));
        assert_eq!(
            [of(3), of(60), of(250), of(7500)],
            ["3 s", "1 min", "4 min 10 s", "2 h 5 min"]
        );
    }
}
