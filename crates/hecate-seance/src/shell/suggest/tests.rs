//! Against a real nushell on a real terminal: the `nu` on `PATH`, and the one that `SEANCE_TEST_NU` names. For
//! the one that CakeOS has, see `nix/tests/seance-suggestions/nushell.nix`.

use std::ffi::OsString;
use std::sync::Mutex;

use hecate_seance::suggest::{Hello, List, Look, PlaceKind, Reply, Told, Typed};
use hecate_seance::vt::fmt::{Format, Formatter};
use hecate_seance::widget::{Events, Options, Program, Size, Term, Zoom};

use super::*;
use crate::shell::{set_up, set_up_with};

mod planted;
mod socket;
mod typing;

const ENTER: &str = "\r";
const CLEAR: &str = "\x15";
const END: &str = "\x05";
const RIGHT: &str = "\x1b[C";

/// The shells to test, with the minor number of their version.
fn shells() -> Vec<(PathBuf, u32)> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let first = std::env::split_paths(&path)
        .map(|p| p.join("nu"))
        .find(|p| p.exists());
    let first = first.expect("these tests need nushell on PATH (nix shell nixpkgs#nushell)");
    let mut all = vec![first];
    all.extend(std::env::var_os("SEANCE_TEST_NU").map(PathBuf::from));
    all.into_iter()
        .map(|nu| {
            let version = std::process::Command::new(&nu).arg("--version").output().unwrap();
            let version = String::from_utf8(version.stdout).unwrap();
            let minor = version.split('.').nth(1).unwrap().parse().unwrap();
            assert!(
                minor >= 115,
                "{} is too old to be tested: {version}",
                nu.display()
            );
            (nu, minor)
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
enum Heard {
    Hello(Hello),
    Told(Told),
    List(List),
    Ran(Option<String>),
}

/// Stands where the model will be.
struct Ear {
    heard: Mutex<Vec<Heard>>,
    look: Mutex<Look>,
    rest: Mutex<Option<Typed>>,
    /// How long it takes to answer a line.
    slow: Mutex<Duration>,
}

impl Ear {
    fn new(look: Look) -> Arc<Ear> {
        Arc::new(Ear {
            heard: Mutex::default(),
            look: Mutex::new(look),
            rest: Mutex::default(),
            slow: Mutex::default(),
        })
    }

    fn put(&self, heard: Heard) -> u64 {
        let mut all = self.heard.lock().unwrap();
        all.push(heard);
        all.len() as u64
    }

    fn all(&self) -> Vec<Heard> {
        self.heard.lock().unwrap().clone()
    }

    fn lines(&self) -> Vec<String> {
        let told = |h| match h {
            Heard::Told(told) => Some(told.line().to_owned()),
            _ => None,
        };
        self.all().into_iter().filter_map(told).collect()
    }

    fn ran(&self) -> Vec<Option<String>> {
        let ran = |h| match h {
            Heard::Ran(line) => Some(line),
            _ => None,
        };
        self.all().into_iter().filter_map(ran).collect()
    }

    /// The lists for the line that was told last, if it is this one.
    fn lists(&self, line: &str) -> Vec<List> {
        let all = self.all();
        let last = all.iter().rposition(|h| matches!(h, Heard::Told(_)));
        let Some((at, Heard::Told(told))) = last.map(|at| (at, &all[at])) else {
            return vec![];
        };
        if told.line() != line {
            return vec![];
        }
        let list = |h: &Heard| match h {
            Heard::List(list) if list.number == at as u64 + 1 => Some(list.clone().fit(told)),
            _ => None,
        };
        all.iter().filter_map(list).collect()
    }
}

impl Listener for Ear {
    fn hello(&self, hello: Hello) {
        self.put(Heard::Hello(hello));
    }

    fn told(&self, told: Told) -> Reply {
        let number = self.put(Heard::Told(told));
        std::thread::sleep(*self.slow.lock().unwrap());
        Reply {
            number,
            rest: self.rest.lock().unwrap().clone(),
            look: *self.look.lock().unwrap(),
        }
    }

    fn list(&self, list: List) {
        self.put(Heard::List(list));
    }

    fn ran(&self, line: Option<String>) {
        self.put(Heard::Ran(line));
    }
}

fn until<T>(what: &str, mut found: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(found) = found() {
            return found;
        }
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// A tab with nushell in it.
struct Tab {
    term: Term,
    _events: Events,
    _serving: Option<Serving>,
    ear: Arc<Ear>,
    minor: u32,
    home: tempfile::TempDir,
}

struct Setup<'a> {
    config: &'a str,
    env: &'a [(&'a str, &'a str)],
    look: Look,
    suggestions: bool,
}

impl Default for Setup<'_> {
    fn default() -> Self {
        Setup {
            config: "",
            env: &[],
            look: Look::No,
            suggestions: true,
        }
    }
}

impl Tab {
    fn open((nu, minor): &(PathBuf, u32), setup: Setup<'_>) -> Tab {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("nushell");
        std::fs::create_dir(&config).unwrap();
        let plain =
            "$env.config.show_banner = false\n$env.PROMPT_COMMAND = ''\n$env.PROMPT_COMMAND_RIGHT = ''\n";
        std::fs::write(config.join("config.nu"), format!("{plain}{}", setup.config)).unwrap();
        std::fs::create_dir(home.path().join("here")).unwrap();
        let mut env: Vec<(OsString, OsString)> = vec![
            ("SHELL".into(), nu.into()),
            ("HOME".into(), home.path().into()),
            ("XDG_CONFIG_HOME".into(), home.path().into()),
            ("XDG_DATA_HOME".into(), home.path().join("data").into()),
            ("PATH".into(), std::env::var_os("PATH").unwrap()),
            ("LANG".into(), "C.UTF-8".into()),
        ];
        env.extend(setup.env.iter().map(|(k, v)| (k.into(), v.into())));
        let (program, socket) = if setup.suggestions {
            set_up_with(Program::Shell, &env, true, || Socket::open_in(home.path()))
        } else {
            (set_up(Program::Shell, &env, true), None)
        };
        let (term, events) = Term::open(Options {
            program,
            folder: Some(home.path().join("here")),
            env,
            clean: true,
            size: Size {
                cols: 100,
                rows: 30,
                zoom: Zoom::One,
            },
            ..Options::default()
        })
        .unwrap();
        let ear = Ear::new(setup.look);
        assert_eq!(socket.is_some(), setup.suggestions);
        let serving = socket.map(|s| s.serve(term.pid(), ear.clone()).unwrap());
        Tab {
            term,
            _events: events,
            _serving: serving,
            ear,
            minor: *minor,
            home,
        }
    }

    /// One that stands at its prompt.
    fn ready(shell: &(PathBuf, u32), setup: Setup<'_>) -> Tab {
        let tab = Tab::open(shell, setup);
        until("the first line", || tab.ear.lines().first().map(|_| ()));
        tab
    }

    fn here(&self) -> PathBuf {
        self.home.path().join("here")
    }

    fn text(&self) -> String {
        let (tx, rx) = std::sync::mpsc::channel();
        self.term.with(move |core| {
            let mut plain = Formatter::new(core.vt()).unwrap();
            plain.set_format(Format::Plain).unwrap();
            let _ = tx.send(String::from_utf8(plain.format_alloc(None).unwrap().to_vec()).unwrap());
        });
        rx.recv().unwrap()
    }

    fn shows(&self, text: &str) -> String {
        until(text, || Some(self.text()).filter(|all| all.contains(text)))
    }

    /// Types it and waits until it was told.
    fn types(&self, text: &str) {
        self.term.send(text);
        self.told(text.trim_end_matches(ENTER));
    }

    fn told(&self, line: &str) {
        until(line, || {
            (self.ear.lines().last().map(String::as_str) == Some(line)).then_some(())
        });
    }

    fn clear(&self) {
        self.term.send(CLEAR);
        self.told("");
    }

    /// Runs it. When this returns, nushell is at its next prompt and what it wrote is there.
    fn runs(&self, line: &str) {
        let before = self.ear.ran().len();
        self.types(line);
        self.term.send(ENTER);
        until("its end", || {
            (self.ear.ran().len() > before && self.ear.lines().last()?.is_empty()).then_some(())
        });
    }

    /// What nushell makes of `line`, which gives a text.
    fn asks(&self, line: &str) -> String {
        let file = self.home.path().join("answer");
        self.runs(&format!("{line} | to text | save -f {}", file.display()));
        std::fs::read_to_string(file).unwrap()
    }

    /// The last list of a lookup that is over: none of its jobs is left.
    fn list(&self, line: &str) -> List {
        until("a list", || self.ear.lists(line).pop())
    }
}

fn texts(list: &List) -> Vec<&str> {
    list.rows.iter().map(|r| &*r.text).collect()
}
