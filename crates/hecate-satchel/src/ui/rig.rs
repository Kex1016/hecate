//! The whole app without a window, for tests: keys go in, the workers' events are pumped
//! through [`App::update`], and the state is looked at. Everything it reads and writes is in a
//! temporary folder.
//!
//! The workers talk through one process-wide channel ([`super::bus`]), so one rig runs at a time.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use futures::channel::mpsc::UnboundedReceiver;

use haiiro_iced::iced::keyboard::{Key, Modifiers};
use hecate_satchel::core::config::Dirs;
use hecate_satchel::core::mime::{MimeLookup, Mimes, NameGuess};

use super::prompt::{InputFor, Prompt};
use super::{App, Event, Message, Start, bus};
use crate::dbus::udisks::{ASKED, Op};

/// File types by ending, whatever the machine has installed (the Nix sandbox has no database).
struct Types;

impl MimeLookup for Types {
    fn by_name(&self, name: &OsStr) -> NameGuess {
        let ending = Path::new(name).extension().and_then(OsStr::to_str);
        let mime = match ending {
            Some("txt") => "text/plain",
            Some("png") => "image/png",
            Some("pdf") => "application/pdf",
            Some("zip") => "application/zip",
            Some("7z") => "application/x-7z-compressed",
            _ => return NameGuess::default(),
        };
        NameGuess {
            mime: Some(mime.into()),
            ambiguous: false,
        }
    }

    fn by_content(&self, _: &[u8]) -> Option<String> {
        None
    }

    fn is_subclass(&self, mime: &str, of: &str) -> bool {
        mime == of
    }
}

pub fn mimes() -> Mimes {
    Mimes::new(Arc::new(Types))
}

type Events = UnboundedReceiver<Event>;

pub struct Rig {
    pub app: App,
    tmp: tempfile::TempDir,
    events: MutexGuard<'static, Events>,
}

impl Rig {
    /// Satchel in the folder `make` fills.
    pub fn new(make: impl FnOnce(&Path)) -> Rig {
        static EVENTS: OnceLock<Mutex<Events>> = OnceLock::new();
        let mut events = EVENTS
            .get_or_init(|| Mutex::new(bus::stream()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // what the test before left behind
        while events.try_recv().is_ok() {}
        ASKED.lock().unwrap().clear();
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        std::fs::create_dir_all(&dirs.home).unwrap();
        let at = tmp.path().join("work");
        std::fs::create_dir(&at).unwrap();
        make(&at);
        let (app, _) = App::with_dirs(Start::at(at, None), None, dirs);
        let mut rig = Rig { app, tmp, events };
        rig.until("the folder is listed", |a| {
            a.current()
                .is_some_and(|f| f.listing == super::model::Listing::Done)
        });
        rig
    }

    /// A path in the folder it started in.
    pub fn at(&self, p: impl AsRef<Path>) -> PathBuf {
        self.tmp.path().join("work").join(p)
    }

    /// What the workers sent so far, for a test that hands it on itself.
    pub fn sent(&mut self) -> Vec<Event> {
        std::iter::from_fn(|| self.events.try_recv().ok()).collect()
    }

    /// Hands on what the workers sent so far.
    pub fn pump(&mut self) {
        while let Ok(ev) = self.events.try_recv() {
            let _ = self.app.update(Message::Bus(ev));
        }
    }

    /// Pumps events until `done`; fails the test after 20 seconds.
    #[track_caller]
    pub fn until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            self.pump();
            if done(&self.app) {
                return;
            }
            assert!(Instant::now() < end, "still waiting: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// No task runs, and what the last one sent has been handed on.
    #[track_caller]
    pub fn idle(&mut self) {
        self.until("the tasks end", |a| {
            a.sched.tasks().is_empty() && a.tasks.values().all(super::ops::is_over)
        });
        // a quick one can start and end between the last pump and the look above
        self.pump();
    }

    /// Presses keys, as the keymap writes them: `g E`, `<Enter>`.
    pub fn keys(&mut self, keys: &str) {
        for k in keys.split_whitespace() {
            let key = hecate_keys::Key::parse(k).unwrap_or_else(|e| panic!("{k}: {e:?}"));
            let text = match key.code {
                hecate_keys::KeyCode::Char(c) => Some(c.to_string()),
                _ => None,
            };
            let _ = self.app.on_key(key, text, false);
            let _ = self.app.settle();
        }
    }

    /// Holds a key down: a press, then what the keyboard repeats, as the window sends them.
    pub fn hold(&mut self, key: impl Into<Key>, mods: Modifiers) {
        let key = key.into();
        for n in 0..12 {
            let text = match &key {
                Key::Character(c) if mods.is_empty() => Some(c.to_string()),
                _ => None,
            };
            let _ = self.app.update(Message::Key {
                key: key.clone(),
                modified: key.clone(),
                mods,
                text,
                repeat: n > 0,
            });
        }
    }

    /// Types into the open prompt, over what it holds, and presses Enter.
    #[track_caller]
    pub fn answer(&mut self, text: &str) {
        match &mut self.app.prompt {
            Some(Prompt::Input { line, .. }) => line.set(text.into()),
            p => panic!("no prompt to type into: {p:?}"),
        }
        self.keys("<Enter>");
    }

    /// Puts the cursor on a name.
    #[track_caller]
    pub fn on(&mut self, name: &str) {
        let i = self
            .app
            .current()
            .and_then(|f| f.index_of(&name.into()))
            .unwrap_or_else(|| panic!("{name} isn't listed"));
        self.app.set_cursor(i);
        let _ = self.app.settle();
    }

    /// What the open prompt asks for.
    pub fn asked(&self) -> Option<&InputFor> {
        match &self.app.prompt {
            Some(Prompt::Input { purpose, .. }) => Some(purpose),
            _ => None,
        }
    }

    /// The status line's notice.
    pub fn notice(&self) -> &str {
        self.app.notice.as_ref().map_or("", |n| n.text.as_str())
    }

    /// The drives udisks was asked to let go, by label.
    pub fn ejected(&self) -> Vec<String> {
        let asked = ASKED.lock().unwrap();
        asked
            .iter()
            .filter_map(|o| match o {
                Op::Eject(d) | Op::Unmount(d) => Some(d.label.clone()),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod scaled_drag {
    use super::*;
    use crate::dnd::WlEvent;
    use haiiro_iced::iced::Size;

    /// The row lit by a drag resting on row 4 of a 1280x800 window whose text makes `scale`
    /// of the window's units one of iced's.
    fn lit(scale: f32) -> Option<usize> {
        let mut rig = Rig::new(|d| {
            for i in 0..30 {
                std::fs::create_dir(d.join(format!("d{i:02}"))).unwrap();
            }
        });
        let _ = rig
            .app
            .update(Message::Resized(Size::new(1280. / scale, 800. / scale)));
        let (_, r) = *rig
            .app
            .columns()
            .iter()
            .find(|(c, _)| *c == super::super::list::Col::Current)
            .unwrap();
        // the middle of the row on the screen, as the compositor says it
        let x = f64::from((r.x + r.width / 2.) * scale);
        let y = f64::from((r.y + 4.5 * rig.app.row_h) * scale);
        let _ = rig.app.on_wl_at(WlEvent::Enter { x, y, files: true }, scale);
        let _ = rig.app.on_wl_at(WlEvent::Motion { x, y }, scale);
        rig.app.drag_in.as_ref().unwrap().over.map(|(_, i, _)| i)
    }

    #[test]
    fn a_drop_lands_under_the_pointer_at_every_text_size() {
        for scale in [1., 1.5, 2.] {
            assert_eq!(lit(scale), Some(4), "scale {scale}");
        }
    }
}
