//! `osk`: the pad's dual-stick on-screen keyboard for other programs (plan part 10c). The
//! shell's own fields open the kit's keyboard themselves (Ley, Scribe, Satchel's prompts); this
//! panel is the same keyboard for every other window, typing through `zwp_virtual_keyboard_v1`
//! ([`crate::services::vkbd`]).
//!
//! It never takes the keyboard focus, so the program keeps it and gets the keys. It opens on the
//! pad chord `keyboard` (View+Menu+X by default), `hecate-shell msg osk toggle`, or the shell
//! menu, and closes on View, on Menu (Enter, then close, as CakeTV does) or on the chord again.

use haiiro_iced::iced;
use haiiro_iced::pad::keyboard::{self as kb, Key};
use haiiro_iced::pad::{Dir, Input};
use haiiro_iced::{Ink, deco, draw};
use iced::widget::{column, container};
use iced::{Element, Length, Subscription, Task};

use crate::core::panel::{Answer, Ctx, Event, Panel};
use crate::core::surfaces::{
    Anchor, KeyboardInteractivity, Layer, LayerSize, LayerSpec, Margin, On, Surface, SurfaceKey,
};
use crate::ipc::Checked;
use crate::panels::pad as pp;
use crate::services::vkbd::{self, Press};

/// Room around the keyboard strip.
const PAD: f32 = 16.;
/// Above the bottom edge.
const LIFT: i32 = 24;

#[derive(Debug, Clone)]
pub enum Message {
    Pad(Input),
    Nothing,
}

#[derive(Default)]
pub struct Osk {
    pub keyboard: kb::Keyboard,
}

/// What a key of the keyboard sends to the focused program, and whether the keyboard closes.
pub fn presses(key: &Key) -> (Vec<Press>, bool) {
    match key {
        Key::Text(t) => (vkbd::presses(t), false),
        Key::Backspace => (vec![Press::Backspace], false),
        Key::Enter => (vec![Press::Enter], true),
        Key::Close => (vec![], true),
        Key::Caret(Dir::Left) => (vec![Press::Left], false),
        Key::Caret(Dir::Right) => (vec![Press::Right], false),
        Key::Caret(Dir::Up) => (vec![Press::Up], false),
        Key::Caret(Dir::Down) => (vec![Press::Down], false),
        // only a terminal's keyboard has these
        Key::Control(_) | Key::Named(_) => (vec![], false),
    }
}

impl Osk {
    pub fn is_open(&self) -> bool {
        self.keyboard.is_open()
    }

    fn set_open(&mut self, open: bool) {
        // The chord's own buttons are still down as it opens: the keyboard only acts on a
        // button it saw pressed (View, Menu) or on a new press, so they type nothing.
        if open {
            self.keyboard.open();
        } else {
            self.keyboard.close();
        }
    }

    fn input(&mut self, input: Input) -> Task<Message> {
        let mut out = Vec::new();
        for key in self.keyboard.input(input) {
            let (p, close) = presses(&key);
            out.extend(p);
            if close {
                self.set_open(false);
                break;
            }
        }
        vkbd::send(out);
        Task::none()
    }
}

impl Panel for Osk {
    type Message = Message;

    fn name(&self) -> &'static str {
        "osk"
    }

    fn surfaces(&self, ctx: &Ctx) -> Vec<Surface> {
        pp::set_open(
            "osk",
            haiiro_iced::pad::Icon::Quick,
            self.is_open() && !ctx.locking,
        );
        if !self.is_open() || ctx.locking {
            return vec![];
        }
        let h = (kb::HEIGHT + 2. * PAD).ceil() as u32;
        vec![
            Surface::layer(
                "main",
                On::Focused,
                LayerSpec {
                    layer: Layer::Overlay,
                    anchor: Anchor::Bottom | Anchor::Left | Anchor::Right,
                    size: LayerSize::fill_width(h),
                    exclusive_zone: Some(0),
                    margin: Some(Margin {
                        top: 0,
                        right: 0,
                        bottom: LIFT,
                        left: 0,
                    }),
                    // the program keeps the keyboard focus: the keys are for it
                    keyboard: KeyboardInteractivity::None,
                    ..Default::default()
                },
            )
            .namespace("osk"),
        ]
    }

    fn view<'a>(&'a self, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
        let strip = deco(container(kb::view(&self.keyboard, pp::kind(ctx))).padding(PAD)).under(|r, b| {
            draw::rect(r, b, Ink::Base);
            draw::outline(r, b, 1., Ink::HighlightHigh);
        });
        container(column![strip])
            .center_x(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn update(&mut self, message: Message, _ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Pad(input) => self.input(input),
            Message::Nothing => Task::none(),
        }
    }

    fn event(&mut self, event: &Event, _ctx: &Ctx) -> Task<Message> {
        if let Event::Enabled(false) = event {
            self.set_open(false);
        }
        Task::none()
    }

    fn subscription(&self, ctx: &Ctx) -> Subscription<Message> {
        if self.is_open() {
            pp::input(ctx, true).map(Message::Pad)
        } else {
            Subscription::none()
        }
    }

    fn targets(&self) -> &'static [&'static str] {
        &["osk"]
    }

    fn ipc(&mut self, call: &Checked, _ctx: &Ctx) -> Answer<Message> {
        match call.function() {
            "toggle" => {
                let open = !self.is_open();
                self.set_open(open);
            }
            "open" => self.set_open(true),
            "close" => self.set_open(false),
            _ => return Answer::Pass,
        }
        Answer::ok(Task::none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_become_presses() {
        assert_eq!(presses(&Key::Text("a".into())), (vec![Press::Char('a')], false));
        assert_eq!(presses(&Key::Text(" ".into())), (vec![Press::Char(' ')], false));
        assert_eq!(presses(&Key::Backspace), (vec![Press::Backspace], false));
        assert_eq!(presses(&Key::Enter), (vec![Press::Enter], true));
        assert_eq!(presses(&Key::Close), (vec![], true));
        assert_eq!(presses(&Key::Caret(Dir::Left)), (vec![Press::Left], false));
    }

    #[test]
    fn ipc_opens_and_closes_it() {
        let ctx = Ctx::new(std::sync::Arc::new(crate::config::Config::default()));
        let mut o = Osk::default();
        let call = |f: &str| crate::ipc::Call::new("osk", f, &[]).check().unwrap();
        let _ = o.ipc(&call("toggle"), &ctx);
        assert!(o.is_open());
        let _ = o.ipc(&call("toggle"), &ctx);
        assert!(!o.is_open());
        let _ = o.ipc(&call("open"), &ctx);
        assert!(o.is_open());
        let _ = o.ipc(&call("close"), &ctx);
        assert!(!o.is_open());
    }
}
