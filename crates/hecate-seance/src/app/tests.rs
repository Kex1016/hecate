use std::ffi::OsString;
use std::path::Path;
use std::time::{Duration, Instant};

use futures::channel::mpsc::UnboundedReceiver;

use haiiro_iced::iced::Size;
use haiiro_iced::iced::keyboard::Modifiers;
use haiiro_iced::iced::keyboard::key::{Code, Named};
use haiiro_iced::pad::{Cmd, Dir, Kind};
use haiiro_iced::testing::held;
use hecate_seance::widget::{Action, CommandState, Exit, Front, Notice};

use super::close::{Msg, STEADY, What};
use super::keys::Command;
use super::keys::tests::{named, press};
use super::*;
use crate::shell::notify::{Post, Toast};
use crate::tabs::Body;
use hecate_seance::input::DELAY;

mod sight;
mod suggest;

const OURS: Modifiers = Modifiers::CTRL.union(Modifiers::SHIFT);

/// What a yes is held for.
const OF: super::sight::Held = (1, (1, (0, 0)));

struct Rig {
    app: App,
    dir: tempfile::TempDir,
}

impl Rig {
    fn new(settings: &str) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("config/hecate-seance");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("config.toml"), settings).unwrap();
        let dirs = Dirs {
            home: dir.path().to_owned(),
            config: dir.path().join("config"),
        };
        let app = App::new(dirs, None);
        Rig { app, dir }
    }

    /// A window for these arguments, drawn and with the keys.
    fn open(&mut self, args: &[&str]) -> window::Id {
        let env = [
            ("PATH", std::env::var_os("PATH").unwrap()),
            ("SHELL", "/bin/sh".into()),
        ];
        let request = Request {
            args: args.iter().map(OsString::from).collect(),
            cwd: self.dir.path().to_owned(),
            env: env.map(|(name, value)| (name.into(), value)).to_vec(),
        };
        let before: Vec<window::Id> = self.app.windows.keys().copied().collect();
        let _ = self
            .app
            .update(Message::Asked(Arc::new((request, Mutex::new(None)))));
        let id = *self.app.windows.keys().find(|id| !before.contains(id)).unwrap();
        let opened = window::Event::Opened {
            position: None,
            size: FIRST,
        };
        let _ = self.app.update(Message::Window(id, opened));
        let _ = self.app.update(Message::Window(id, window::Event::Focused));
        id
    }

    fn win(&self, id: window::Id) -> &Win {
        &self.app.windows[&id]
    }

    fn tabs(&self, id: window::Id) -> (Vec<u64>, usize) {
        let win = self.win(id);
        (win.tabs.iter().map(|t| t.id).collect(), win.at)
    }

    /// Presses a key and lets it go.
    fn key(&mut self, id: window::Id, key: KeyPress) {
        let up = KeyPress {
            action: Action::Release,
            ..key.clone()
        };
        let _ = self.app.key(id, key);
        let _ = self.app.key(id, up);
    }

    fn chord(&mut self, id: window::Id, at: Code, key: &str) {
        self.key(id, press(at, key, &key.to_uppercase(), OURS));
    }

    /// The keys of a tab that is over were looked at.
    fn wait(&mut self, id: window::Id) {
        let (_, ticket) = self.win(id).over.expect("a tab that is over");
        let _ = self.app.update(Message::OverSeen(id, ticket));
        std::thread::sleep(Duration::from_millis(1010));
    }

    fn cmd(&mut self, cmd: Cmd) {
        let _ = self.app.update(Message::Pad(Routed::Cmd(cmd)));
    }
}

#[test]
fn a_new_tab_comes_beside_the_one_in_front_and_the_keys_change_them() {
    let mut rig = Rig::new("");
    let id = rig.open(&[]);
    let first = rig.tabs(id).0[0];
    assert!(rig.win(id).tabs[0].is_live());
    rig.chord(id, Code::KeyT, "t");
    rig.chord(id, Code::KeyT, "t");
    let (tabs, at) = rig.tabs(id);
    assert_eq!((tabs[0], tabs.len(), at), (first, 3, 2));
    assert!(rig.win(id).tabs.iter().all(Tab::is_live));
    // round and round
    let _ = rig.app.run(id, Command::Tab(1));
    assert_eq!(rig.win(id).at, 0);
    let _ = rig.app.run(id, Command::Tab(-1));
    assert_eq!(rig.win(id).at, 2);
    let _ = rig.app.run(id, Command::TabAt(9));
    assert_eq!(rig.win(id).at, 2);
    let _ = rig.app.run(id, Command::TabMove(-1));
    assert_eq!(rig.tabs(id), (vec![tabs[0], tabs[2], tabs[1]], 1));
    let _ = rig.app.run(id, Command::TabMove(9));
    assert_eq!(rig.tabs(id), (vec![tabs[0], tabs[1], tabs[2]], 2));
    let _ = rig.app.run(id, Command::TabMove(-1));
    // the one in front stays there when another is closed
    let _ = rig.app.close_tab(tabs[0]);
    assert_eq!(rig.tabs(id), (vec![tabs[2], tabs[1]], 0));
    let _ = rig.app.close_tab(tabs[2]);
    let _ = rig.app.close_tab(tabs[1]);
    assert!(rig.app.windows.is_empty());
}

#[test]
fn a_program_never_hears_a_key_that_was_seances() {
    let mut rig = Rig::new("");
    let id = rig.open(&[]);
    let _ = rig.app.key(id, press(Code::KeyT, "t", "T", OURS));
    assert_eq!(rig.win(id).ours, [Physical::Code(Code::KeyT)]);
    // held down it is still one tab
    let again = KeyPress {
        action: Action::Repeat,
        ..press(Code::KeyT, "t", "T", OURS)
    };
    let _ = rig.app.key(id, again);
    assert_eq!(rig.win(id).tabs.len(), 2);
    let up = KeyPress {
        action: Action::Release,
        ..press(Code::KeyT, "t", "t", Modifiers::empty())
    };
    let _ = rig.app.key(id, up);
    assert!(rig.win(id).ours.is_empty());
    // another window took the release
    let _ = rig.app.key(id, press(Code::KeyT, "t", "T", OURS));
    let _ = rig.app.update(Message::Window(id, window::Event::Unfocused));
    assert!(rig.win(id).ours.is_empty());
}

#[test]
fn a_command_that_cannot_start_says_so_and_a_shell_can_take_its_place() {
    let mut rig = Rig::new("");
    let id = rig.open(&["-e", "no-such-program-here"]);
    assert!(matches!(rig.win(id).tabs[0].body, Body::Failed(_)));
    assert_eq!(rig.win(id).tabs[0].result(), 127);
    // other keys do nothing
    rig.key(id, press(Code::KeyR, "r", "r", Modifiers::empty()));
    assert!(matches!(rig.win(id).tabs[0].body, Body::Failed(_)));
    // on its way to the program
    rig.key(id, press(Code::KeyS, "s", "s", Modifiers::empty()));
    assert!(matches!(rig.win(id).tabs[0].body, Body::Failed(_)));
    rig.wait(id);
    rig.key(id, press(Code::KeyS, "s", "s", Modifiers::empty()));
    assert!(rig.win(id).tabs[0].is_live());
    assert!(!rig.win(id).tabs[0].is_command());
    let id = rig.open(&["-e", "no-such-program-here"]);
    rig.wait(id);
    rig.key(id, named(Named::Enter, Modifiers::empty()));
    assert!(!rig.app.windows.contains_key(&id));
}

#[test]
fn what_failed_or_is_held_stays_to_be_read_and_the_rest_closes() {
    let mut rig = Rig::new("");
    let exit = |rig: &mut Rig, id: window::Id, code| {
        let tab = rig.tabs(id).0[0];
        let _ = rig.app.update(Message::Term(tab, Event::Exit(Exit::Code(code))));
    };
    let id = rig.open(&["-e", "sleep", "60"]);
    exit(&mut rig, id, 0);
    assert!(!rig.app.windows.contains_key(&id));

    let id = rig.open(&["-e", "sleep", "60"]);
    exit(&mut rig, id, 3);
    assert_eq!(rig.win(id).tabs[0].result(), 3);
    // typing closes nothing, `r` starts it over once that was read
    rig.key(id, press(Code::KeyX, "x", "x", Modifiers::empty()));
    assert!(rig.win(id).tabs[0].ended.is_some());
    rig.wait(id);
    rig.key(id, press(Code::KeyR, "r", "r", Modifiers::empty()));
    assert!(rig.win(id).tabs[0].is_live());

    let id = rig.open(&["--hold", "-e", "sleep", "60"]);
    exit(&mut rig, id, 0);
    assert!(rig.win(id).tabs[0].ended.is_some());
    rig.wait(id);
    rig.key(id, named(Named::Enter, Modifiers::empty()));
    assert!(!rig.app.windows.contains_key(&id));
}

#[test]
fn the_help_sheet_takes_the_keys_until_one_is_pressed() {
    let mut rig = Rig::new("");
    let id = rig.open(&[]);
    let _ = rig.app.run(id, Command::Help);
    // holding shift is no answer
    rig.key(id, named(Named::Shift, Modifiers::SHIFT));
    assert!(rig.win(id).help);
    rig.key(id, press(Code::KeyL, "l", "l", Modifiers::empty()));
    assert!(!rig.win(id).help);
    // what it shows can be pressed right there
    let _ = rig.app.run(id, Command::Help);
    rig.chord(id, Code::KeyT, "t");
    assert_eq!((rig.win(id).help, rig.win(id).tabs.len()), (false, 2));
}

#[test]
fn a_tab_nobody_looks_at_gets_a_mark_and_loses_it_when_shown() {
    let mut rig = Rig::new("");
    let id = rig.open(&[]);
    rig.chord(id, Code::KeyT, "t");
    let first = rig.tabs(id).0[0];
    let _ = rig.app.update(Message::Term(first, Event::Bell));
    assert!(rig.win(id).tabs[0].mark.is_some());
    let _ = rig.app.update(Message::Show(id, first));
    assert!(rig.win(id).tabs[0].mark.is_none());
    // in front, but the window hasn't the keys
    let _ = rig.app.update(Message::Window(id, window::Event::Unfocused));
    let _ = rig.app.update(Message::Term(first, Event::Bell));
    assert!(rig.win(id).tabs[0].mark.is_some());
    let _ = rig.app.update(Message::Window(id, window::Event::Focused));
    assert!(rig.win(id).tabs[0].mark.is_none());

    let mut rig = Rig::new("bell = \"nothing\"");
    let id = rig.open(&[]);
    rig.chord(id, Code::KeyT, "t");
    let first = rig.tabs(id).0[0];
    let _ = rig.app.update(Message::Term(first, Event::Bell));
    assert!(rig.win(id).tabs[0].mark.is_none());
}

#[test]
fn a_window_has_the_title_and_the_name_it_was_given() {
    let mut rig = Rig::new("");
    let id = rig.open(&["--title", "a\u{1b}]0;b", "-e", "sleep", "60"]);
    assert!(!rig.app.title(id).contains('\u{1b}'));
    let id = rig.open(&["-e", "sleep", "60"]);
    assert!(rig.app.title(id).starts_with("seance: "), "{}", rig.app.title(id));
    assert_eq!(rig.app.title(window::Id::unique()), "seance");
}

#[test]
fn settings_change_what_is_open_except_a_size_chosen_by_hand() {
    let mut rig = Rig::new("");
    let (one, two) = (rig.open(&[]), rig.open(&[]));
    let _ = rig.app.run(two, Command::Size(1));
    let _ = rig.app.run(two, Command::Size(1));
    let file = rig.dir.path().join("config/hecate-seance/config.toml");
    std::fs::write(&file, "text_size = 32\ntab_line = \"always\"").unwrap();
    let _ = rig.app.update(Message::Changed);
    assert_eq!((rig.win(one).zoom, rig.win(two).zoom), (Zoom::Two, Zoom::Three));
    assert!(rig.app.has_tab_line(rig.win(one)));
    // a mistake is said in the window in front
    std::fs::write(&file, "text_size = \"big\"").unwrap();
    let _ = rig.app.update(Message::Changed);
    assert!(rig.win(two).notice.is_some());
}

#[test]
fn by_pad_the_menu_has_the_rest_and_the_text_is_larger() {
    let mut rig = Rig::new("");
    let id = rig.open(&[]);
    let _ = rig.app.update(Message::Pad(Routed::On(Kind::One)));
    assert_eq!(rig.app.zoom_of(id, rig.win(id)), Zoom::Two);
    rig.cmd(Cmd::Step(1));
    assert_eq!(rig.app.zoom_of(id, rig.win(id)), Zoom::Three);
    rig.cmd(Cmd::Y);
    // up from the first entry is the last: close
    rig.cmd(Cmd::Move(Dir::Up));
    rig.cmd(Cmd::Move(Dir::Up));
    rig.cmd(Cmd::A);
    assert_eq!((rig.win(id).tabs.len(), rig.app.pad.menu), (2, None));
    rig.cmd(Cmd::Tab(1));
    assert_eq!(rig.win(id).at, 0);
    rig.cmd(Cmd::Y);
    rig.cmd(Cmd::B);
    assert_eq!(rig.app.pad.menu, None);
    // back at the desk the window's own size is there again
    let _ = rig.app.update(Message::Pad(Routed::Off));
    assert_eq!(rig.app.zoom_of(id, rig.win(id)), Zoom::One);
}

#[test]
fn a_yes_by_pad_is_held_and_letting_go_takes_it_back() {
    let mut rig = Rig::new("");
    let id = rig.open(&[]);
    let _ = rig.app.update(Message::Pad(Routed::On(Kind::One)));
    let _ = rig.app.update(Message::Pad(Routed::LetGo));
    // nothing here takes a yes, so this is enter
    let _ = rig.app.question(id, Cmd::A);
    assert!(
        rig.app
            .pad
            .ticking()
            .is_none_or(|every| every > Duration::from_millis(50))
    );

    assert!(!rig.app.pad.press(OF));
    let ms = Duration::from_millis;
    let mut now = Instant::now();
    let mut ticks = |rig: &mut Rig, count: u32, every: Duration| {
        (0..count).any(|_| {
            now += every;
            rig.app.pad.grow(now)
        })
    };
    assert!(!ticks(&mut rig, 9, ms(50)));
    assert!(rig.app.pad.held() > 0.8);
    // a window that stood still doesn't take that for holding
    assert!(!ticks(&mut rig, 1, ms(5000)));
    assert!(ticks(&mut rig, 2, ms(50)));
    let _ = rig.app.update(Message::Pad(Routed::LetGo));
    assert_eq!(rig.app.pad.held(), 0.);

    // it was for the window it was asked in
    assert!(!rig.app.pad.press(OF));
    let _ = rig.app.update(Message::Window(id, window::Event::Unfocused));
    assert!(!ticks(&mut rig, 20, ms(50)));
}

#[test]
fn a_shell_that_doesnt_say_when_a_is_let_go_takes_a_twice() {
    let mut rig = Rig::new("");
    rig.open(&[]);
    let _ = rig.app.update(Message::Pad(Routed::On(Kind::One)));
    assert!(!rig.app.pad.press(OF));
    let later = Instant::now() + Duration::from_secs(1);
    assert!(!rig.app.pad.grow(later), "time alone is no yes");
    assert!(!rig.app.pad.press(OF), "a bounce is no second press");
    std::thread::sleep(Duration::from_millis(310));
    assert!(rig.app.pad.press(OF));
}

#[test]
fn a_file_opens_in_a_tab_of_its_own() {
    let mut rig = Rig::new("");
    let id = rig.open(&[]);
    let _ = rig.app.edit(id, Path::new("/tmp/a.rs"), Some(3), None);
    let win = rig.win(id);
    assert_eq!((win.tabs.len(), win.at), (2, 1));
    assert_eq!(win.tabs[1].start.command, ["nvim", "+3", "/tmp/a.rs"]);
}

#[test]
fn every_state_can_be_drawn() {
    let mut rig = Rig::new("status_line = \"always\"\ntab_line = \"always\"");
    let id = rig.open(&["-e", "no-such-program-here"]);
    drop(rig.app.view(id));
    let _ = rig.app.run(id, Command::TabNew);
    let _ = rig.app.run(id, Command::Help);
    drop(rig.app.view(id));
    let _ = rig.app.update(Message::Pad(Routed::On(Kind::X360)));
    drop(rig.app.view(id));
    rig.cmd(Cmd::Y);
    drop(rig.app.view(id));
}

impl Rig {
    /// What the app sends to the desktop from here on.
    fn notices(&mut self) -> UnboundedReceiver<Toast> {
        let (post, got) = Post::new();
        self.app.post = Some(post);
        got
    }

    fn hears(&mut self, tab: u64, event: Event) {
        let _ = self.app.update(Message::Term(tab, event));
    }
}

fn said(got: &mut UnboundedReceiver<Toast>) -> Vec<(u64, String)> {
    let mut said = vec![];
    while let Ok(toast) = got.try_recv() {
        said.push((toast.tab, toast.summary));
    }
    said
}

fn ended(text: &str, code: i32, secs: u64) -> Event {
    Event::Command(hecate_seance::widget::Command {
        id: 1,
        text: text.into(),
        state: CommandState::Ended(Some(code)),
        took: Duration::from_secs(secs),
    })
}

fn notice(body: &str) -> Event {
    Event::Notice(Notice {
        title: String::new(),
        body: body.into(),
    })
}

#[test]
fn a_long_command_out_of_sight_is_worth_a_notice() {
    let mut rig = Rig::new("");
    let id = rig.open(&[]);
    rig.chord(id, Code::KeyT, "t");
    let (tabs, _) = rig.tabs(id);
    let mut got = rig.notices();
    // the tab in front of a window with the keys is being looked at
    rig.hears(tabs[1], ended("make", 0, 60));
    rig.hears(tabs[0], ended("too short", 0, 9));
    assert_eq!(said(&mut got), []);
    rig.hears(tabs[0], ended("cargo test", 101, 15));
    assert_eq!(said(&mut got), [(tabs[0], "cargo test failed".into())]);
    // nobody looks at a window without the keys
    let _ = rig.app.update(Message::Window(id, window::Event::Unfocused));
    rig.hears(tabs[1], ended("make", 0, 10));
    assert_eq!(said(&mut got), [(tabs[1], "make finished".into())]);
}

#[test]
fn a_programs_notice_is_named_as_its_tab() {
    let mut rig = Rig::new("");
    let id = rig.open(&["-e", "sleep", "60"]);
    rig.chord(id, Code::KeyT, "t");
    let (tabs, _) = rig.tabs(id);
    let mut got = rig.notices();
    rig.hears(tabs[1], notice("you are looking"));
    assert_eq!(said(&mut got), []);
    rig.hears(tabs[0], notice("done"));
    assert_eq!(said(&mut got), [(tabs[0], "tab 1 · sleep 60".into())]);
}

#[test]
fn each_notice_has_its_setting() {
    for (settings, commands, programs) in [
        ("toast = false", 0, 1),
        ("notifications = \"never\"", 1, 0),
        ("toast_after = 0", 1, 1),
        ("toast_after = 3600", 0, 1),
    ] {
        let mut rig = Rig::new(settings);
        let id = rig.open(&[]);
        rig.chord(id, Code::KeyT, "t");
        let first = rig.tabs(id).0[0];
        let mut got = rig.notices();
        rig.hears(first, ended("make", 0, 60));
        assert_eq!(said(&mut got).len(), commands, "{settings}");
        rig.hears(first, notice("hello"));
        assert_eq!(said(&mut got).len(), programs, "{settings}");
    }
}

#[test]
fn a_command_tab_that_stays_says_that_its_command_ended() {
    let mut rig = Rig::new("toast_after = 0");
    let held = rig.open(&["--hold", "-e", "sleep", "60"]);
    let failed = rig.open(&["-e", "sleep", "60"]);
    let closes = rig.open(&["-e", "sleep", "60"]);
    let _ = rig.app.update(Message::Window(closes, window::Event::Unfocused));
    let [held_tab, failed_tab, closing] = [held, failed, closes].map(|w| rig.tabs(w).0[0]);
    for w in [held, failed] {
        let _ = rig.app.update(Message::Window(w, window::Event::Unfocused));
    }
    let mut got = rig.notices();
    rig.hears(held_tab, Event::Exit(Exit::Code(0)));
    rig.hears(failed_tab, Event::Exit(Exit::Code(3)));
    // it closes on its own: there would be nothing to show
    rig.hears(closing, Event::Exit(Exit::Code(0)));
    assert_eq!(
        said(&mut got),
        [
            (held_tab, "sleep 60 finished".into()),
            (failed_tab, "sleep 60 failed".into()),
        ]
    );
}

#[test]
fn show_marks_the_window_it_means_for_as_long_as_hecate_is_asked() {
    let mut rig = Rig::new("");
    let (one, two) = (rig.open(&[]), rig.open(&[]));
    let title = rig.app.title(two);
    assert_eq!(rig.app.title(one), title, "two alike");
    let tab = rig.tabs(two).0[0];
    let _ = rig.app.update(Message::Toasted(tab));
    let marked = rig.app.title(two);
    assert!(marked != title && marked.ends_with(&title), "{marked:?}");
    assert_eq!(rig.app.title(one), title);
    // asked again before the first answer: that one is late, and the mark stays
    let _ = rig.app.update(Message::Toasted(tab));
    let newer = rig.app.title(two);
    assert_ne!(newer, marked);
    let _ = rig
        .app
        .update(Message::Raised(two, marked[..marked.len() - title.len()].into()));
    assert_eq!(rig.app.title(two), newer);
    let _ = rig
        .app
        .update(Message::Raised(two, newer[..newer.len() - title.len()].into()));
    assert_eq!(rig.app.title(two), title);
}

#[test]
fn show_brings_the_tab_to_the_front() {
    let mut rig = Rig::new("");
    let id = rig.open(&[]);
    rig.chord(id, Code::KeyT, "t");
    let first = rig.tabs(id).0[0];
    assert_eq!(rig.win(id).at, 1);
    let _ = rig.app.update(Message::Toasted(first));
    assert_eq!(rig.win(id).at, 0);
    // one that is gone meanwhile is nothing to show
    let _ = rig.app.close_tab(first);
    let _ = rig.app.update(Message::Toasted(first));
    assert_eq!(rig.tabs(id).0.len(), 1);
}

impl Rig {
    fn asked_to_close(&mut self, id: window::Id) {
        let _ = self
            .app
            .update(Message::Window(id, window::Event::CloseRequested));
    }

    fn asking(&self, id: window::Id) -> Option<What> {
        self.win(id).closing.as_ref().map(|c| c.what)
    }

    /// The question is on the screen, and has been for long enough.
    fn read_it(&mut self, id: window::Id) {
        self.drawn(id);
        std::thread::sleep(DELAY + Duration::from_millis(50));
    }

    fn drawn(&mut self, id: window::Id) {
        let serial = self.win(id).closing.as_ref().unwrap().serial;
        let _ = self.app.update(Message::Closing(id, Msg::Drawn(serial)));
    }

    fn enter(&mut self, id: window::Id) {
        self.key(id, named(Named::Enter, Modifiers::empty()));
    }

    fn esc(&mut self, id: window::Id) {
        self.key(id, named(Named::Escape, Modifiers::empty()));
    }
}

const BUSY: [&str; 3] = ["-e", "sleep", "60"];

#[test]
fn a_busy_tab_is_asked_about_and_a_yes_waits_until_it_was_read() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    let tab = rig.tabs(id).0[0];
    rig.chord(id, Code::KeyW, "w");
    assert_eq!(rig.asking(id), Some(What::Tab(tab)));
    rig.esc(id);
    assert_eq!(rig.asking(id), None);

    rig.chord(id, Code::KeyW, "w");
    rig.enter(id);
    assert!(rig.asking(id).is_some(), "nobody saw it yet");
    rig.drawn(id);
    rig.enter(id);
    assert!(rig.asking(id).is_some(), "nobody can have read it");
    // the button is as deaf as the key
    let serial = rig.serial(id);
    let _ = rig.app.update(Message::Closing(id, Msg::Yes(serial)));
    assert!(rig.asking(id).is_some());
    rig.read_it(id);
    // the last enter began the wait again, and it is longer for somebody who typed
    std::thread::sleep(Duration::from_millis(600));
    rig.enter(id);
    assert!(rig.app.windows.is_empty());
}

#[test]
fn a_tab_at_a_prompt_closes_without_a_word() {
    let mut rig = Rig::new("");
    let id = rig.open(&[]);
    rig.chord(id, Code::KeyT, "t");
    rig.chord(id, Code::KeyW, "w");
    assert_eq!((rig.tabs(id).0.len(), rig.asking(id)), (1, None));
    rig.asked_to_close(id);
    assert!(rig.app.windows.is_empty());
}

#[test]
fn nothing_typed_reaches_the_program_behind_the_question() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    rig.asked_to_close(id);
    rig.read_it(id);
    let x = press(Code::KeyX, "x", "x", Modifiers::empty());
    let _ = rig.app.key(id, x.clone());
    assert_eq!(rig.win(id).ours, [x.physical]);
    assert!(!rig.win(id).arm.waited(), "typing begins the wait again");
    let up = KeyPress {
        action: Action::Release,
        ..x
    };
    let _ = rig.app.key(id, up);
    assert!(rig.win(id).ours.is_empty());
    assert_eq!(rig.asking(id), Some(What::Window));
}

#[test]
fn an_enter_held_from_before_is_no_yes() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    let enter = named(Named::Enter, Modifiers::empty());
    let _ = rig.app.key(id, enter.clone());
    rig.asked_to_close(id);
    rig.read_it(id);
    // a held key comes again, as a repeat or as if pressed anew
    let again = KeyPress {
        action: Action::Repeat,
        ..enter.clone()
    };
    let _ = rig.app.key(id, again);
    let _ = rig.app.key(id, enter);
    assert!(rig.asking(id).is_some());
}

#[test]
fn a_window_names_its_busy_tabs_and_goes_to_one() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    rig.chord(id, Code::KeyT, "t");
    let (tabs, at) = rig.tabs(id);
    assert_eq!(at, 1);
    rig.asked_to_close(id);
    assert_eq!(rig.asking(id), Some(What::Window));
    // asked twice it is still the same question, not a yes
    rig.asked_to_close(id);
    assert_eq!(rig.asking(id), Some(What::Window));
    // the second tab is at its prompt
    rig.key(id, press(Code::Digit2, "2", "2", Modifiers::empty()));
    assert!(rig.asking(id).is_some());
    rig.key(id, press(Code::Digit1, "1", "1", Modifiers::empty()));
    assert_eq!((rig.asking(id), rig.tabs(id).1), (None, 0));

    rig.asked_to_close(id);
    rig.read_it(id);
    rig.enter(id);
    assert!(rig.app.windows.is_empty(), "{tabs:?}");
}

#[test]
fn a_question_that_says_something_else_waits_anew() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    let _ = rig
        .app
        .add(id, BUSY[1..].iter().map(OsString::from).collect(), None);
    let (tabs, _) = rig.tabs(id);
    rig.asked_to_close(id);
    rig.read_it(id);
    let before = rig.win(id).closing.as_ref().unwrap().serial;
    rig.hears(tabs[1], Event::Exit(Exit::Code(0)));
    assert_eq!(rig.tabs(id).0, [tabs[0]]);
    assert_ne!(rig.win(id).closing.as_ref().unwrap().serial, before);
    assert!(!rig.win(id).arm.waited());
    rig.enter(id);
    assert!(rig.asking(id).is_some());
}

impl Rig {
    /// The system says this program is in front of the tab, and the window looks again.
    fn fronts(&mut self, id: window::Id, tab: u64, name: &str) {
        let front = Front {
            pid: 1,
            name: name.into(),
            uid: 1000,
            first: false,
        };
        self.app.tab_mut(tab).unwrap().said.front = Some(front);
        self.app.recheck(id);
    }

    fn serial(&self, id: window::Id) -> u64 {
        self.win(id).closing.as_ref().unwrap().serial
    }
}

#[test]
fn a_question_that_names_another_program_waits_anew() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    let tab = rig.tabs(id).0[0];
    rig.asked_to_close(id);
    // `sleep 3; tail -f x` in a shell that marks nothing
    rig.fronts(id, tab, "sleep");
    rig.read_it(id);
    let before = rig.serial(id);
    rig.fronts(id, tab, "tail");
    assert_ne!(rig.serial(id), before);
    rig.enter(id);
    assert!(rig.asking(id).is_some(), "nobody has read \"tail\" yet");
    // and a title can spin for as long as it likes
    let before = rig.serial(id);
    for title in ["| building", "/ building"] {
        rig.hears(tab, Event::Title(title.into()));
    }
    assert_eq!(rig.serial(id), before);
}

/// The shell of the tab says it runs this line.
fn runs(text: &str) -> Event {
    Event::Command(hecate_seance::widget::Command {
        id: 1,
        text: text.into(),
        state: CommandState::Running,
        took: Duration::ZERO,
    })
}

#[test]
fn a_program_that_always_says_something_new_can_still_be_closed() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    let tab = rig.tabs(id).0[0];
    rig.asked_to_close(id);
    for n in 0..20 {
        rig.hears(tab, runs(&format!("a{n}")));
    }
    rig.read_it(id);
    for n in 20..40 {
        rig.hears(tab, runs(&format!("a{n}")));
        rig.fronts(id, tab, &format!("n{n}"));
    }
    rig.enter(id);
    assert!(rig.app.windows.is_empty());
}

#[test]
fn a_tab_seen_between_two_of_its_programs_keeps_its_question() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    rig.chord(id, Code::KeyT, "t");
    let shell = rig.tabs(id).0[1];
    rig.asked_to_close(id);
    // `while :; do /bin/echo x; done`
    rig.fronts(id, shell, "echo");
    rig.read_it(id);
    let before = rig.serial(id);
    for _ in 0..5 {
        rig.app.tab_mut(shell).unwrap().said.front = None;
        rig.app.recheck(id);
        rig.fronts(id, shell, "echo");
    }
    assert_eq!(rig.serial(id), before);
    rig.enter(id);
    assert!(rig.app.windows.is_empty());
}

#[test]
fn after_a_quiet_while_another_program_is_waited_for_again() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    let tab = rig.tabs(id).0[0];
    rig.asked_to_close(id);
    for name in ["a", "b", "c", "d"] {
        rig.fronts(id, tab, name);
    }
    let before = rig.serial(id);
    rig.fronts(id, tab, "e");
    assert_eq!(rig.serial(id), before, "it has waited often enough for now");
    std::thread::sleep(STEADY);
    rig.fronts(id, tab, "f");
    assert_ne!(rig.serial(id), before);
}

#[test]
fn a_question_about_another_command_line_waits_anew() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    let tab = rig.tabs(id).0[0];
    rig.hears(tab, runs("make"));
    rig.asked_to_close(id);
    rig.read_it(id);
    let before = rig.serial(id);
    // ended and the next begun between two looks
    rig.hears(tab, runs("git push"));
    assert_ne!(rig.serial(id), before);
    rig.enter(id);
    assert!(rig.asking(id).is_some());
}

/// What a click on the close question's yes sends. The kit lets a held button answer only while
/// this stays the same.
fn click_on_yes(rig: &Rig, id: window::Id, size: Size) -> Message {
    let said = held(size, || rig.app.view(id), || rig.app.view(id));
    let mut said = said.into_iter().flat_map(|(was, _)| was);
    let yes = said.find(|m| matches!(m, Message::Closing(_, msg) if !matches!(msg, Msg::Keep)));
    yes.expect("there is a yes to press")
}

#[test]
fn a_held_click_doesnt_answer_a_question_that_changed() {
    let size = Size::new(1000., 600.);
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    let tab = rig.tabs(id).0[0];
    let _ = rig.app.update(Message::Window(id, window::Event::Resized(size)));
    rig.asked_to_close(id);
    rig.read_it(id);
    let before = click_on_yes(&rig, id, size);
    rig.fronts(id, tab, "tail");
    rig.read_it(id);
    let after = click_on_yes(&rig, id, size);
    assert_ne!(format!("{before:?}"), format!("{after:?}"));
    // and the yes to what was asked before is none now
    let _ = rig.app.update(before);
    assert!(rig.asking(id).is_some());
    let _ = rig.app.update(after);
    assert!(rig.app.windows.is_empty());
}

/// A shell that gives each program the terminal for itself: `cat` first, which says nothing, and
/// after it, when `cat` is told to end, `sleep`, which says nothing either.
const SILENT: [&str; 4] = ["-e", "bash", "-c", "set -m; cat; sleep 60"];

/// Which program the system says is in front.
fn in_front(rig: &Rig, id: window::Id) -> Option<String> {
    let term = rig.win(id).tabs[0].term()?;
    term.front().map(|front| front.name)
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_yes_looks_again_at_what_runs_before_it_ends_anything() {
    let mut rig = Rig::new("");
    let id = rig.open(&SILENT);
    wait_for("cat", || in_front(&rig, id).as_deref() == Some("cat"));
    rig.asked_to_close(id);
    rig.read_it(id);
    rig.win(id).tabs[0].term().unwrap().send("\x04");
    wait_for("sleep", || in_front(&rig, id).as_deref() == Some("sleep"));
    rig.enter(id);
    assert!(rig.asking(id).is_some(), "nobody has read \"sleep\" yet");
    let named = rig.win(id).tabs[0].said.front.as_ref().map(|f| f.name.clone());
    assert_eq!(named.as_deref(), Some("sleep"));
    rig.read_it(id);
    std::thread::sleep(Duration::from_millis(600));
    rig.enter(id);
    assert!(rig.app.windows.is_empty());
}

#[test]
fn the_menu_keeps_what_it_listed_when_a_program_ends_under_it() {
    let mut rig = Rig::new("");
    let id = rig.open(&[]);
    let tab = rig.tabs(id).0[0];
    let _ = rig.app.update(Message::Pad(Routed::On(Kind::One)));
    let front = Front {
        pid: 1,
        name: "make".into(),
        uid: 1000,
        first: false,
    };
    rig.app.tab_mut(tab).unwrap().said.front = Some(front);
    rig.cmd(Cmd::Y);
    // up from the first entry: "close", and then "new tab"
    rig.cmd(Cmd::Move(Dir::Up));
    rig.cmd(Cmd::Move(Dir::Up));
    // the program ends, and "stop it" is no longer something to offer
    rig.app.tab_mut(tab).unwrap().said.front = None;
    rig.cmd(Cmd::A);
    assert_eq!(
        rig.tabs(id).0.len(),
        2,
        "\"new tab\" was chosen, and nothing else"
    );
}

#[test]
fn the_menu_goes_when_another_tab_comes_in_under_it() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    let _ = rig
        .app
        .add(id, BUSY[1..].iter().map(OsString::from).collect(), None);
    let front = rig.tabs(id).0[rig.win(id).at];
    let _ = rig.app.update(Message::Pad(Routed::On(Kind::One)));
    rig.cmd(Cmd::Y);
    rig.hears(front, Event::Exit(Exit::Code(0)));
    assert_eq!((rig.tabs(id).0.len(), rig.app.pad.menu), (1, None));
    // a tap that was on its way to the menu's last row, "close"
    let _ = rig.app.update(Message::PadAct(6));
    assert_eq!(rig.asking(id), None, "there is no menu to tap");
}

#[test]
fn stop_it_types_nothing_once_the_program_has_ended() {
    let mut rig = Rig::new("");
    let id = rig.open(&[]);
    let tab = rig.tabs(id).0[0];
    let _ = rig.app.update(Message::Pad(Routed::On(Kind::One)));
    let out = rig.dir.path().join("out");
    let shell = |rig: &Rig, text: &str| rig.win(id).tabs[0].term().unwrap().send(text);
    shell(&rig, "echo ran >out");
    wait_for("the line", || {
        rig.win(id).tabs[0].term().is_some_and(|t| t.front().is_some())
    });
    std::thread::sleep(Duration::from_millis(300));
    let front = Front {
        pid: 1,
        name: "make".into(),
        uid: 1000,
        first: false,
    };
    rig.app.tab_mut(tab).unwrap().said.front = Some(front);
    rig.cmd(Cmd::Y);
    rig.app.tab_mut(tab).unwrap().said.front = None;
    // "stop it" is the first row, and the line typed since is nobody's program
    rig.cmd(Cmd::A);
    assert_eq!(rig.app.pad.menu, None);
    std::thread::sleep(Duration::from_millis(300));
    shell(&rig, "\r");
    wait_for("the line was run", || out.exists());
}

#[test]
fn a_tab_asked_about_that_ends_by_itself_takes_its_question_along() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    rig.chord(id, Code::KeyT, "t");
    let first = rig.tabs(id).0[0];
    let _ = rig.app.close_tab(first);
    assert_eq!((rig.asking(id), rig.tabs(id).1), (Some(What::Tab(first)), 0));
    rig.hears(first, Event::Exit(Exit::Code(0)));
    assert_eq!((rig.asking(id), rig.tabs(id).0.len()), (None, 1));
}

#[test]
fn a_window_too_small_for_the_question_has_no_yes() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    let size = Size::new(220., 90.);
    let _ = rig.app.update(Message::Window(id, window::Event::Resized(size)));
    rig.asked_to_close(id);
    rig.read_it(id);
    std::thread::sleep(Duration::from_millis(600));
    rig.enter(id);
    assert!(rig.asking(id).is_some());
    rig.esc(id);
    assert_eq!(rig.asking(id), None);
}

#[test]
fn by_pad_the_yes_is_held_and_b_keeps_the_window() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    let _ = rig.app.update(Message::Pad(Routed::On(Kind::One)));
    rig.cmd(Cmd::Y);
    assert_eq!(rig.app.pad.menu, Some(0));
    rig.asked_to_close(id);
    assert_eq!(rig.win(id).closing.as_ref().map(|c| c.what), Some(What::Window));
    assert_eq!(rig.app.pad.menu, None);
    rig.cmd(Cmd::B);
    assert_eq!(rig.asking(id), None);
    rig.asked_to_close(id);
    rig.cmd(Cmd::A);
    assert!(rig.asking(id).is_some(), "a press alone is no yes");
    // no shell here says when A is let go: A once more, a moment later, is the yes
    std::thread::sleep(Duration::from_millis(350));
    rig.cmd(Cmd::A);
    assert!(rig.app.windows.is_empty());
}

#[test]
fn a_hold_begun_on_the_question_ends_with_it() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    let _ = rig.app.update(Message::Pad(Routed::On(Kind::One)));
    rig.asked_to_close(id);
    rig.cmd(Cmd::A);
    let holding = Some(Duration::from_millis(50));
    assert_eq!(rig.app.pad.ticking(), holding);
    // or it would be a yes to whatever is asked next
    rig.esc(id);
    assert_ne!(rig.app.pad.ticking(), holding);
}

#[test]
fn a_tabs_question_goes_away_when_another_tab_comes_to_the_front() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    rig.chord(id, Code::KeyT, "t");
    let (tabs, _) = rig.tabs(id);
    let _ = rig.app.close_tab(tabs[0]);
    assert_eq!(rig.asking(id), Some(What::Tab(tabs[0])));
    let _ = rig.app.update(Message::Show(id, tabs[1]));
    assert_eq!(rig.asking(id), None);
    // the window's question stands in any of them
    rig.asked_to_close(id);
    let _ = rig.app.update(Message::Show(id, tabs[0]));
    assert_eq!(rig.asking(id), Some(What::Window));
}

#[test]
fn a_question_that_comes_back_into_sight_waits_anew() {
    let mut rig = Rig::new("");
    let id = rig.open(&BUSY);
    rig.asked_to_close(id);
    rig.read_it(id);
    assert!(rig.win(id).arm.waited());
    // away and back
    let _ = rig.app.update(Message::Window(id, window::Event::Unfocused));
    let _ = rig.app.update(Message::Window(id, window::Event::Focused));
    rig.enter(id);
    assert!(rig.asking(id).is_some(), "nobody looked at it again yet");

    // too small to show a yes, then large enough: the wait begins with that
    let resize = |rig: &mut Rig, w, h| {
        let size = Size::new(w, h);
        let _ = rig.app.update(Message::Window(id, window::Event::Resized(size)));
    };
    resize(&mut rig, 220., 90.);
    rig.drawn(id);
    resize(&mut rig, 900., 600.);
    assert!(rig.win(id).arm.left().is_none());
    rig.read_it(id);
    rig.enter(id);
    assert!(rig.app.windows.is_empty());
}
