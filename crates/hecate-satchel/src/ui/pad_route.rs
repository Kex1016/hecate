//! The pad reaches Satchel through the shell's pad route (`haiiro_iced::pad::route`, portal plan
//! J1): in gamepad mode, with Satchel's window focused, the shell forwards the kit's commands,
//! and View pressed alone. This runs them through F2b's mapping (`crate::pad`): the file list
//! by the keymap's own commands, Y the context menu on the cursor's row, Menu the places (goto's
//! list as a menu), the right stick the preview. While a menu or a prompt is up, the pad is the
//! arrows, Enter (A) and Esc (B), as the keyboard would be; what is typed comes from the shell's
//! on-screen keyboard ([`super::osk`]), which Y brings back.

use haiiro_iced::iced::{Point, Task};
use haiiro_iced::pad::route::Routed;
use haiiro_iced::pad::{Cmd, Dir};
use hecate_keys::Key;

use super::menu::{Act as MenuAct, Item, Menu};
use super::{App, Message};
use crate::pad::{self, Act};

/// Logical pixels of right stick per preview row.
const ROW_PX: f32 = 20.;

impl App {
    /// Whether the pad is answering a menu or a prompt (arrows, Enter, Esc).
    pub fn pad_asking(&self) -> bool {
        self.menu.is_some() || self.prompt.is_some()
    }

    pub fn on_route(&mut self, r: Routed) -> Task<Message> {
        match r {
            Routed::On(kind) => self.pad = Some(kind),
            Routed::Off => self.pad = None,
            _ if self.pad.is_none() => {}
            Routed::Cmd(Cmd::Y) if self.osk_again() => {}
            Routed::Cmd(cmd) if self.pad_asking() => {
                self.osk_gone();
                let key = match cmd {
                    Cmd::Move(Dir::Up) => "<Up>",
                    Cmd::Move(Dir::Down) => "<Down>",
                    Cmd::A => "<Enter>",
                    Cmd::B => "<Esc>",
                    _ => return Task::none(),
                };
                return self.pad_key(key);
            }
            Routed::Cmd(cmd) => {
                self.osk_gone();
                return self.pad_act(pad::act(&cmd));
            }
            Routed::View if !self.pad_asking() => return self.pad_act(Some(pad::VIEW)),
            Routed::View | Routed::Stick(..) | Routed::LetGo => {}
        }
        Task::none()
    }

    fn pad_key(&mut self, key: &str) -> Task<Message> {
        match Key::parse(key) {
            Ok(k) => self.on_key(k, None, false),
            Err(_) => Task::none(),
        }
    }

    fn pad_act(&mut self, act: Option<Act>) -> Task<Message> {
        match act {
            Some(Act::Run(run)) => self.pad_run(run),
            Some(Act::Scroll(px)) => {
                let rows = (px / ROW_PX).round().clamp(-50., 50.) as i64;
                if rows == 0 {
                    return Task::none();
                }
                self.pad_run(&format!("seek {rows}"))
            }
            Some(Act::Actions) => {
                self.context_menu(self.pad_menu_at(), true);
                Task::none()
            }
            Some(Act::Places) => self.places_menu(),
            None => Task::none(),
        }
    }

    fn pad_run(&mut self, run: &str) -> Task<Message> {
        match pad::command(run) {
            Some(c) => self.run_command("mgr", c),
            None => Task::none(),
        }
    }

    /// Where a menu the pad opened floats: over the file list, a third of the way in.
    fn pad_menu_at(&self) -> Point {
        Point::new(self.size.width * 0.28, self.size.height * 0.3)
    }

    /// Menu: goto's places (the keymap's `g` chords, bookmarks, drives, remotes) as a menu to
    /// move through. Picking one presses `g` and its key, as the keyboard would.
    fn places_menu(&mut self) -> Task<Message> {
        let t = self.pad_key("g");
        // `g` waits in the keymap for a second key: the menu stands in for it
        let hints = std::mem::take(&mut self.hints);
        self.pending.clear();
        let items: Vec<Item> = hints
            .iter()
            .filter(|h| !h.key.is_empty())
            .map(|h| {
                let label = if h.note.is_empty() {
                    h.desc.clone()
                } else {
                    format!("{}  {}", h.desc, h.note)
                };
                Item::new(label, h.key.clone(), MenuAct::Keys(format!("g {}", h.key)))
            })
            .collect();
        if items.is_empty() {
            return t;
        }
        self.menu = Some(Menu::new("go to", items, self.pad_menu_at()));
        t
    }

    /// A places entry was picked: press its keys.
    pub fn press_keys(&mut self, keys: &str) -> Task<Message> {
        let Ok(seq) = hecate_keys::parse_sequence(keys) else {
            return Task::none();
        };
        Task::batch(
            seq.into_iter()
                .map(|k| self.on_key(k, None, false))
                .collect::<Vec<_>>(),
        )
    }
}
