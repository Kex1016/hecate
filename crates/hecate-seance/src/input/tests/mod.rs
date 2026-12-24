//! The hand over real programs, with a window that is only made of messages.

use std::pin::Pin;
use std::sync::mpsc;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use futures::{Stream, StreamExt};
use haiiro_iced::iced::advanced::clipboard::Kind as Place;
use haiiro_iced::iced::keyboard::key::Named;
use haiiro_iced::iced::keyboard::{Key, Modifiers};
use haiiro_iced::iced::{Event as Heard, Point, Size as Area, Task, mouse};
use haiiro_iced::testing::{Ui, named, redraw, release, typed};
use iced_runtime::{Action as Does, clipboard as clip, task::into_stream};

use super::*;
use crate::widget::{Events, KeyPress, Options, Program};

mod clipboard;
mod modes;
mod pointer;

const PATIENCE: Duration = Duration::from_secs(20);
const COLS: u16 = 60;
const ROWS: u16 = 14;
const AREA: Area = Area::new(24. + COLS as f32 * 8., 16. + ROWS as f32 * 16.);

/// A shell that marks its commands, and what it needs for that.
const MARKS: &str = r#"
    mark() { printf '\033]133;%s\033\\' "$1"; }
    run() { mark A; printf '> '; mark B; echo "$1"; mark C; eval "$1"; mark "D;$?"; }
"#;

struct Tab {
    term: Term,
    events: Events,
    hand: Hand,
    in_front: bool,
    runtime: tokio::runtime::Runtime,
    acts: (mpsc::Sender<Does<Message>>, mpsc::Receiver<Does<Message>>),
    hosts: Vec<Host>,
    /// What is on the clipboard, and what is selected somewhere.
    clipboard: Option<String>,
    primary: Option<String>,
    shown: Option<(u64, Part)>,
    exited: bool,
    area: Area,
}

fn tab(script: &str) -> Tab {
    with(script, Settings::default())
}

fn with(script: &str, settings: Settings) -> Tab {
    haiiro_iced::fonts::load();
    let (term, events) = Term::open(Options {
        program: Program::Command {
            program: "sh".into(),
            args: vec!["-c".into(), script.into()],
        },
        size: widget::Size {
            cols: COLS,
            rows: ROWS,
            zoom: Zoom::One,
        },
        guest: Some(guest()),
        ..Options::default()
    })
    .unwrap();
    let mut hand = Hand::new(settings);
    // no test looks at the clipboard of whoever runs it
    hand.offered = Arc::new(|_| Offer::Unknown);
    Tab {
        term,
        events,
        hand,
        in_front: true,
        runtime: tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_time()
            .build()
            .unwrap(),
        acts: mpsc::channel(),
        hosts: Vec::new(),
        clipboard: None,
        primary: None,
        shown: None,
        exited: false,
        area: AREA,
    }
}

impl Tab {
    fn start(&self, task: Task<Message>) {
        let Some(mut acts) = into_stream(task) else { return };
        let tell = self.acts.0.clone();
        self.runtime.spawn(async move {
            while let Some(act) = acts.next().await {
                let _ = tell.send(act);
            }
        });
    }

    /// Takes a message as the window does.
    fn hear(&mut self, message: Message) {
        let Tab { term, hand, .. } = self;
        let task = match message {
            Message::Input(Input::Key(key)) => {
                hand.takes(&key);
                hand.input(term, Input::Key(key))
            }
            Message::Input(input) => hand.input(term, input),
            Message::Host(host) => {
                self.hosts.push(host);
                return;
            }
            Message::Own(Own::Shown(n, part)) if self.shown.replace((n, part)) == Some((n, part)) => return,
            message => hand.update(term, message),
        };
        self.start(task);
    }

    /// Hands events to what is on the screen.
    fn send(&mut self, cursor: mouse::Cursor, events: &[Heard]) {
        let said = Ui::sized(self.hand.view(&self.term, Look::default()), self.area).send_at(cursor, events);
        for message in said {
            self.hear(message);
        }
    }

    /// Everything that is there to do, and a new picture.
    fn step(&mut self) {
        loop {
            let next = Pin::new(&mut self.events).poll_next(&mut Context::from_waker(Waker::noop()));
            let Poll::Ready(Some(event)) = next else { break };
            self.exited |= matches!(event, Event::Exit(_));
            let task = self.hand.event(&self.term, &event, self.in_front);
            self.start(task);
        }
        while let Ok(act) = self.acts.1.try_recv() {
            match act {
                Does::Output(message) => self.hear(message),
                Does::Clipboard(clip::Action::Read { target, channel }) => {
                    let text = match target {
                        Place::Standard => &self.clipboard,
                        Place::Primary => &self.primary,
                    };
                    let _ = channel.send(text.clone());
                }
                Does::Clipboard(clip::Action::Write { target, contents }) => match target {
                    Place::Standard => self.clipboard = Some(contents),
                    Place::Primary => self.primary = Some(contents),
                },
                act => panic!("{act:?}"),
            }
        }
        if self.in_front {
            self.send(mouse::Cursor::Unavailable, &[redraw()]);
        } else {
            self.term.drawn(&self.term.frame());
        }
    }

    fn until<T>(&mut self, what: &str, mut found: impl FnMut(&mut Self) -> Option<T>) -> T {
        let end = Instant::now() + PATIENCE;
        loop {
            self.step();
            if let Some(found) = found(self) {
                return found;
            }
            assert!(
                Instant::now() < end,
                "never came: {what}; {:?} {:?} {:?}\n{}",
                self.hand,
                self.hand.said,
                self.seen(),
                self.text()
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn seen(&self) -> Seen {
        self.term.frame().guest::<Seen>().cloned().unwrap_or_default()
    }

    /// Until the frame shows everything that was asked for, and `found` in it.
    fn sees<T>(&mut self, what: &str, mut found: impl FnMut(&Seen) -> Option<T>) -> T {
        self.until(what, |t| {
            let seen = t.seen();
            if seen.heard == t.hand.told {
                found(&seen)
            } else {
                None
            }
        })
    }

    fn settle(&mut self) -> Seen {
        self.sees("nothing left to do", |seen| Some(seen.clone()))
    }

    /// Everything that is kept.
    fn text(&self) -> String {
        let (tell, told) = mpsc::channel();
        self.term.with(move |core| {
            let all = 0..rows::total(core.vt());
            let text: Vec<String> = all
                .map(|row| rows::Text::read(core.vt(), row..row + 1).unwrap().text)
                .collect();
            tell.send(text.join("\n")).unwrap();
        });
        told.recv_timeout(PATIENCE)
            .expect("the terminal's thread answers")
    }

    fn shows(&mut self, text: &str) {
        self.until(text, |t| t.text().contains(text).then_some(()));
    }

    fn run(&mut self, line: &str) {
        let command = Command::parse(&hecate_keys::Action::parse(line).unwrap()).unwrap();
        let task = self.hand.run(&self.term, command);
        self.start(task);
    }

    fn event(&mut self, event: Heard) {
        self.send(mouse::Cursor::Unavailable, &[event]);
    }

    /// A key goes down and comes up.
    fn press(&mut self, key: Named) {
        self.event(named(key));
        self.event(release(key));
    }

    fn typed(&mut self, text: &str) {
        for c in text.chars() {
            self.event(typed(c));
            self.event(Heard::Keyboard(haiiro_iced::testing::up(Key::Character(
                c.to_string().into(),
            ))));
        }
    }

    fn mouse(&mut self, col: u16, row: u16, event: mouse::Event) {
        let position = spot(col, row);
        self.send(mouse::Cursor::Available(position), &[Heard::Mouse(event)]);
    }

    /// The question has been up for long enough.
    fn wait(&mut self) {
        self.until("a question that is on the screen", |t| t.hand.arm.left());
        self.hand.arm.backdate();
    }

    /// What the window looks like.
    fn picture(&self) -> Vec<u8> {
        use haiiro_iced::iced::advanced::widget::Tree;
        use haiiro_iced::iced::advanced::{Layout, Renderer as _, Shell, clipboard, layout, renderer};
        use haiiro_iced::iced::{Color, Element, Pixels, Rectangle, Renderer, Theme};
        use renderer::Headless;
        let area = self.area;
        let new = Renderer::new(haiiro_iced::fonts::MONO, Pixels(16.), Some("tiny-skia"));
        let mut r = futures::executor::block_on(new).unwrap();
        let mut root: Element<'_, Message> = self.hand.view(&self.term, Look::default());
        let mut tree = Tree::new(&root);
        let node = root
            .as_widget_mut()
            .layout(&mut tree, &r, &layout::Limits::new(Area::ZERO, area));
        let whole = Rectangle::with_size(area);
        root.as_widget_mut().update(
            &mut tree,
            &redraw(),
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &r,
            &mut clipboard::Null,
            &mut Shell::new(&mut Vec::new()),
            &whole,
        );
        r.start_layer(whole);
        root.as_widget().draw(
            &tree,
            &mut r,
            &Theme::Dark,
            &renderer::Style::default(),
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &whole,
        );
        r.end_layer();
        let (w, h) = (area.width as u32, area.height as u32);
        r.screenshot(Area::new(w, h), 1., Color::BLACK)
    }

    /// Where the pointer is on says where it goes, and that was drawn.
    fn hovers(&mut self) -> Link {
        self.until("a link that is shown", |t| {
            t.hand.hover.clone().filter(|_| t.hand.aimed.1)
        })
    }

    fn row(&self) -> u64 {
        let frame = self.term.frame();
        frame.scroll.top + u64::from(self.seen().place.expect("a place"))
    }
}

fn spot(col: u16, row: u16) -> Point {
    Point::new(12. + f32::from(col) * 8. + 2., 8. + f32::from(row) * 16. + 2.)
}
