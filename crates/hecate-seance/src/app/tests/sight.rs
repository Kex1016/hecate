//! What comes into sight, with real programs and the real view: every message the view and the tasks have
//! goes back to the app, as in a window.

use std::sync::mpsc;

use haiiro_iced::iced::{Size as Area, mouse};
use haiiro_iced::testing::{Ui, redraw};
use iced_runtime::{Action as Does, clipboard as clip, task::into_stream};

use super::*;

pub(super) struct Live {
    pub rig: Rig,
    pub id: window::Id,
    rt: tokio::runtime::Runtime,
    does: (mpsc::Sender<Does<Message>>, mpsc::Receiver<Does<Message>>),
    /// What the view said already: a part of it that stays the same says it once.
    said: Vec<String>,
    copied: Vec<String>,
}

const ASK: &str = "write_clipboard = \"ask\"";
/// Copies "hello".
const COPY: &str = "printf '\\033]52;c;aGVsbG8=\\007'";
/// Copies "other".
const OTHER: &str = "printf '\\033]52;c;b3RoZXI=\\007'";

impl Live {
    /// A window with this script in it.
    pub fn new(script: &str) -> Live {
        let mut live = Live::empty(ASK);
        live.window(script);
        live
    }

    /// One with these settings and no window yet.
    pub fn empty(settings: &str) -> Live {
        fonts::load();
        let mut rig = Rig::new(settings);
        let id = rig.open(&["-e", "true"]);
        rig.app.windows.clear();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_time()
            .build();
        Live {
            rig,
            id,
            rt: rt.unwrap(),
            does: mpsc::channel(),
            said: vec![],
            copied: vec![],
        }
    }

    pub fn window(&mut self, script: &str) {
        let path = std::env::var_os("PATH").unwrap();
        self.starts(&["-e", "sh", "-c", script], vec![("PATH".into(), path)]);
    }

    /// A window with what these arguments say in it, drawn and with the keys.
    pub fn starts(&mut self, args: &[&str], env: Vec<(OsString, OsString)>) {
        let request = Request {
            args: args.iter().map(OsString::from).collect(),
            cwd: self.rig.dir.path().to_owned(),
            env,
        };
        self.say(Message::Asked(Arc::new((request, Mutex::new(None)))));
        self.id = *self.rig.app.windows.keys().next().unwrap();
        self.say(Message::Window(
            self.id,
            window::Event::Opened {
                position: None,
                size: Area::new(1280., 720.),
            },
        ));
        self.say(Message::Window(self.id, window::Event::Focused));
    }

    fn tab(&mut self, script: &str) {
        let command = ["sh", "-c", script].map(OsString::from).to_vec();
        let task = self.rig.app.add(self.id, command, None);
        self.run(task);
    }

    pub fn say(&mut self, message: Message) {
        let task = self.rig.app.update(message);
        self.run(task);
    }

    pub fn run(&mut self, task: Task<Message>) {
        let Some(mut all) = into_stream(task) else { return };
        let tell = self.does.0.clone();
        self.rt.spawn(async move {
            while let Some(does) = all.next().await {
                let _ = tell.send(does);
            }
        });
    }

    /// Everything that is to be done now.
    pub fn hears(&mut self) {
        while let Ok(does) = self.does.1.try_recv() {
            match does {
                Does::Output(message) => self.say(message),
                Does::Clipboard(clip::Action::Write { contents, .. }) => self.copied.push(contents),
                _ => {}
            }
        }
    }

    /// That, and a frame.
    pub fn step(&mut self) {
        self.hears();
        let Some(win) = self.rig.app.windows.get(&self.id) else {
            return;
        };
        let size = win.size;
        let said =
            Ui::sized(self.rig.app.view(self.id), size).send_at(mouse::Cursor::Unavailable, &[redraw()]);
        for message in said {
            let words = format!("{message:?}");
            if !self.said.contains(&words) {
                self.said.push(words);
                self.say(message);
            }
        }
        if self
            .rig
            .app
            .pad
            .ticking()
            .is_some_and(|every| every < Duration::from_millis(100))
        {
            self.say(Message::PadTick);
        }
    }

    pub fn for_ms(&mut self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            self.step();
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    pub fn until(&mut self, what: &str, done: impl Fn(&Live) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(Instant::now() < end, "never: {what}");
            self.step();
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    pub fn press(&mut self, key: KeyPress) {
        let up = KeyPress {
            action: Action::Release,
            ..key.clone()
        };
        for key in [key, up] {
            let task = self.rig.app.update(Message::Key(self.id, key));
            self.run(task);
        }
    }

    fn enter(&mut self) {
        self.press(KeyPress {
            physical: Physical::Code(Code::Enter),
            ..named(Named::Enter, Modifiers::empty())
        });
    }

    fn letter(&mut self, letter: &str) {
        self.press(press(Code::KeyR, letter, letter, Modifiers::empty()));
    }

    pub fn pad(&mut self) {
        self.say(Message::Pad(Routed::On(Kind::One)));
        self.say(Message::Pad(Routed::LetGo));
    }

    pub fn cmd(&mut self, cmd: Cmd) {
        self.say(Message::Pad(Routed::Cmd(cmd)));
    }

    pub fn win(&self) -> &Win {
        self.rig.win(self.id)
    }

    pub fn asks(&self) -> bool {
        self.win().tab().and_then(Tab::hand).is_some_and(hand::Hand::asks)
    }

    /// Enter counts for nothing now, and does once the question was looked at.
    fn only_later(&mut self) {
        assert!(self.asks());
        self.enter();
        self.for_ms(60);
        assert!(self.asks() && self.copied.is_empty(), "{:?}", self.copied);
        self.for_ms(1100);
        self.enter();
        self.until("the answer", |l| l.copied == ["hello"]);
    }
}

#[test]
fn a_question_closes_the_menu_and_a_tap_meant_for_it_is_no_yes() {
    let mut live = Live::new(&format!("read x; {COPY}; cat"));
    live.pad();
    live.for_ms(200);
    live.cmd(Cmd::Y);
    assert!(live.rig.app.pad.menu.is_some());
    live.enter();
    live.until("the question", Live::asks);
    assert_eq!(live.rig.app.pad.menu, None);
    live.cmd(Cmd::A);
    live.for_ms(200);
    live.say(Message::Pad(Routed::LetGo));
    live.for_ms(600);
    assert!(live.asks() && live.copied.is_empty());
    // seen and held
    live.cmd(Cmd::A);
    live.until("the answer", |l| l.copied == ["hello"]);
}

#[test]
fn a_question_closes_the_help_and_the_enter_for_that_is_no_yes() {
    let mut live = Live::new(&format!("sleep 0.5; {COPY}; cat"));
    let task = live.rig.app.run(live.id, Command::Help);
    live.run(task);
    live.for_ms(100);
    assert!(live.win().help);
    live.until("the question", Live::asks);
    assert!(!live.win().help);
    live.only_later();
}

#[test]
fn a_question_waits_until_the_shells_keyboard_is_gone() {
    let mut live = Live::new(&format!("sleep 0.5; {COPY}; cat"));
    live.pad();
    live.for_ms(100);
    live.cmd(Cmd::X);
    assert!(live.rig.app.pad.keys);
    live.until("the question", Live::asks);
    assert!(!live.rig.app.pad.keys);
    // longer than a question that is in sight waits
    live.for_ms(600);
    live.only_later();
}

#[test]
fn a_question_that_comes_back_into_sight_waits_again() {
    // its tab is shown again
    let mut live = Live::new(&format!("{COPY}; cat"));
    live.until("the question", Live::asks);
    live.for_ms(700);
    live.tab("cat");
    live.for_ms(200);
    let task = live.rig.app.run(live.id, Command::Tab(-1));
    live.run(task);
    live.step();
    live.only_later();

    // the tab over it ends
    let mut live = Live::new(&format!("{COPY}; cat"));
    live.until("the question", Live::asks);
    live.for_ms(700);
    live.tab("read x");
    live.for_ms(300);
    live.enter();
    live.until("the other tab is gone", |l| l.win().tabs.len() == 1);
    live.only_later();

    // the window has the keys again
    let mut live = Live::new(&format!("{COPY}; cat"));
    live.until("the question", Live::asks);
    live.for_ms(700);
    live.say(Message::Window(live.id, window::Event::Unfocused));
    live.for_ms(100);
    live.say(Message::Window(live.id, window::Event::Focused));
    live.step();
    live.only_later();
}

#[test]
fn a_yes_that_is_held_for_one_question_is_none_for_the_next() {
    let mut live = Live::new(&format!("{COPY}; cat"));
    live.until("the question", Live::asks);
    live.pad();
    live.for_ms(700);
    live.tab(&format!("{OTHER}; sleep 1.5"));
    live.until("the second question", |l| l.win().at == 1 && l.asks());
    live.for_ms(700);
    live.cmd(Cmd::A);
    live.for_ms(100);
    assert!(live.rig.app.pad.held() > 0.);
    // the program ends under it, and A stays down
    let tab = live.win().tabs[1].id;
    let task = live.rig.app.close_tab(tab);
    live.run(task);
    live.for_ms(1500);
    assert_eq!((live.copied.len(), live.asks()), (0, true));
}

#[test]
fn what_is_typed_as_a_command_ends_neither_starts_nor_closes_it() {
    let mut live = Live::new("echo run >> runs; read x; sleep 0.2; exit 1");
    let runs = live.rig.dir.path().join("runs");
    let runs = || std::fs::read_to_string(&runs).unwrap_or_default().lines().count();
    live.for_ms(200);
    live.enter();
    for _ in 0..30 {
        live.letter("r");
        live.for_ms(30);
    }
    assert!(live.win().tabs[0].ended.is_some());
    assert_eq!(runs(), 1);
    live.enter();
    live.for_ms(1100);
    live.letter("r");
    live.for_ms(300);
    assert!(live.win().tabs[0].is_live());
    assert_eq!(runs(), 2);
}

#[test]
fn a_command_runs_in_its_folder_or_not_at_all() {
    let mut rig = Rig::new("");
    let id = rig.open(&["-d", "/no/such/folder", "-e", "true"]);
    assert!(
        matches!(&rig.win(id).tabs[0].body, Body::Failed(e) if e.to_string().contains("/no/such/folder"))
    );
    // a shell begins at home then
    let id = rig.open(&["-d", "/no/such/folder"]);
    assert!(rig.win(id).tabs[0].is_live());
}

#[test]
fn a_programs_question_under_the_one_about_closing_waits_until_that_is_gone() {
    let mut live = Live::new(&format!("sleep 0.5; {COPY}; cat"));
    live.for_ms(100);
    live.say(Message::Window(live.id, window::Event::CloseRequested));
    assert!(live.rig.app.asks_close(live.id));
    live.until("the question", Live::asks);
    live.for_ms(1500);
    assert!(
        live.rig.app.asks_close(live.id),
        "a program's question takes nothing away"
    );
    live.press(named(Named::Escape, Modifiers::empty()));
    assert!(!live.rig.app.asks_close(live.id));
    live.only_later();
}

#[test]
fn the_view_says_when_the_question_about_closing_was_drawn() {
    let mut live = Live::new("cat");
    live.for_ms(100);
    live.say(Message::Window(live.id, window::Event::CloseRequested));
    live.enter();
    live.for_ms(100);
    assert!(live.rig.app.asks_close(live.id), "it was only just seen");
    // somebody typed: the wait is the longer one
    live.for_ms(1100);
    live.enter();
    live.until("the window is closed", |l| l.rig.app.windows.is_empty());
}

#[test]
fn the_question_about_closing_sees_a_program_that_took_over_without_a_word() {
    let mut live = Live::new("exec bash -c 'set -m; cat; sleep 60'");
    let named = |live: &Live| {
        let front = live.rig.win(live.id).tabs[0].said.front.as_ref();
        front.map(|f| f.name.clone())
    };
    let cat = |live: &Live| {
        let term = live.rig.win(live.id).tabs[0].term();
        term.and_then(|t| t.front()).is_some_and(|f| f.name == "cat")
    };
    live.until("cat", cat);
    // whatever was said as the terminal came up has been looked at
    live.for_ms(600);
    let task = live.rig.app.close_asked(live.id);
    live.run(task);
    assert_eq!(named(&live).as_deref(), Some("cat"));
    live.rig.win(live.id).tabs[0].term().unwrap().send("\x04");
    live.until("the question names sleep", |live| {
        named(live).as_deref() == Some("sleep")
    });
    // nothing more changes, so the looks that go on don't begin its wait again
    live.for_ms(900);
    live.enter();
    assert!(live.rig.app.windows.is_empty());
}
