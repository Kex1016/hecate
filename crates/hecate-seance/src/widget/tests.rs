//! The widget with real programs in it, and with events sent to it by hand.

use std::pin::Pin;
use std::sync::mpsc;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use futures::Stream;

use super::*;
use crate::vt::fmt::{Format, Formatter};

/// Long enough for a loaded machine; nothing waits this long when it works.
const PATIENCE: Duration = Duration::from_secs(20);

struct Tried {
    term: Term,
    events: Events,
    seen: Vec<Event>,
}

fn options(script: &str) -> Options {
    Options {
        program: Program::Command {
            program: "sh".into(),
            args: vec!["-c".into(), script.into()],
        },
        size: Size {
            cols: 40,
            rows: 6,
            zoom: Zoom::One,
        },
        ..Options::default()
    }
}

fn open(options: Options) -> Tried {
    haiiro_iced::fonts::load();
    let (term, events) = Term::open(options).unwrap();
    Tried {
        term,
        events,
        seen: Vec::new(),
    }
}

impl Tried {
    /// Takes the next event if there is one, and says that a frame was drawn as a window would.
    fn step(&mut self) -> bool {
        match Pin::new(&mut self.events).poll_next(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(Some(event)) => {
                if matches!(event, Event::Frame) {
                    self.term.drawn(&self.term.frame());
                }
                self.seen.push(event);
                true
            }
            _ => false,
        }
    }

    fn until<T>(&mut self, what: &str, mut found: impl FnMut(&mut Self) -> Option<T>) -> T {
        let end = Instant::now() + PATIENCE;
        loop {
            while self.step() {}
            if let Some(found) = found(self) {
                return found;
            }
            assert!(Instant::now() < end, "never came: {what}; saw {:?}", self.seen);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn ask<T: Send + 'static>(&self, f: impl FnOnce(&mut Core) -> T + Send + 'static) -> T {
        let (tell, told) = mpsc::channel();
        self.term.with(move |core| tell.send(f(core)).unwrap());
        told.recv_timeout(PATIENCE)
            .expect("the terminal's thread answers")
    }

    fn text(&self) -> String {
        self.ask(|core| {
            let mut plain = Formatter::new(core.vt()).unwrap();
            plain.set_format(Format::Plain).unwrap();
            String::from_utf8(plain.format_alloc(None).unwrap().to_vec()).unwrap()
        })
    }

    fn shows(&mut self, text: &str) -> String {
        self.until(text, |t| Some(t.text()).filter(|all| all.contains(text)))
    }

    fn exit(&mut self) -> Exit {
        self.until("exit", |t| {
            t.seen.iter().find_map(|e| match e {
                Event::Exit(exit) => Some(*exit),
                _ => None,
            })
        })
    }

    /// Until a frame has it. The one from before the terminal's thread made any has no rows yet.
    fn frame(&mut self, what: &str, found: impl Fn(&Frame) -> bool) -> std::sync::Arc<Frame> {
        self.until(what, |t| {
            Some(t.term.frame()).filter(|f| !f.lines.is_empty() && found(f))
        })
    }
}

mod letters;
mod programs;
mod window;
