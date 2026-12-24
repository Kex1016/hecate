//! `osk`: the pad's dual-stick on-screen keyboard for other programs (plan part 10c). The
//! shell's own fields open the kit's keyboard themselves (Ley, Scribe, Satchel's prompts); this
//! panel is the same keyboard for every other window, typing through `zwp_virtual_keyboard_v1`
//! ([`crate::services::vkbd`]).
//!
//! It never takes the keyboard focus, so the program keeps it and gets the keys. It opens on the
//! pad chord `keyboard` (View+Menu+X by default), `hecate-shell msg osk toggle`, or the shell
//! menu, and closes on View, on Menu (Enter, then close, as CakeTV does) or on the chord again.
//!
//! A terminal asks for its own with `osk terminal`: the kit's [`kb::Keyboard::for_terminal`], with
//! esc, tab, ctrl and a letter, and a Menu that sends Enter and leaves it open.

use haiiro_iced::iced;
use haiiro_iced::pad::keyboard::{self as kb, Key, Named};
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
    /// The keyboard is a terminal's.
    terminal: bool,
}

/// What a key of the keyboard sends to the focused program.
pub fn presses(key: &Key) -> Vec<Press> {
    let press = match key {
        Key::Text(t) => return vkbd::presses(t),
        Key::Close => return vec![],
        Key::Backspace => Press::Backspace,
        Key::Enter => Press::Enter,
        Key::Caret(Dir::Left) => Press::Left,
        Key::Caret(Dir::Right) => Press::Right,
        Key::Caret(Dir::Up) => Press::Up,
        Key::Caret(Dir::Down) => Press::Down,
        Key::Control(c) => Press::Control(*c),
        Key::Named(Named::Escape) => Press::Escape,
        Key::Named(Named::Tab) => Press::Tab,
        Key::Named(Named::Home) => Press::Home,
        Key::Named(Named::End) => Press::End,
        Key::Named(Named::PageUp) => Press::PageUp,
        Key::Named(Named::PageDown) => Press::PageDown,
        Key::Named(Named::Insert) => Press::Insert,
        Key::Named(Named::Delete) => Press::Delete,
    };
    vec![press]
}

impl Osk {
    pub fn is_open(&self) -> bool {
        self.keyboard.is_open()
    }

    /// Opens the text keyboard or a terminal's. One of the same kind that is up already stays as
    /// it is.
    fn open(&mut self, terminal: bool) {
        if self.terminal != terminal {
            self.terminal = terminal;
            self.keyboard = if terminal {
                kb::Keyboard::for_terminal()
            } else {
                kb::Keyboard::new()
            };
        }
        // The chord's own buttons are still down as it opens: the keyboard only acts on a
        // button it saw pressed (View, Menu) or on a new press, so they type nothing.
        self.keyboard.open();
    }

    /// The keyboard closes itself on its own keys.
    fn input(&mut self, input: Input) -> Task<Message> {
        let keys = self.keyboard.input(input);
        vkbd::send(keys.iter().flat_map(presses).collect());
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
            self.keyboard.close();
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
            "toggle" | "close" if self.is_open() => self.keyboard.close(),
            "toggle" | "open" => self.open(false),
            "terminal" => self.open(true),
            "close" => {}
            _ => return Answer::Pass,
        }
        Answer::ok(Task::none())
    }
}

#[cfg(test)]
mod tests {
    use haiiro_iced::pad::Button;

    use super::*;

    #[test]
    fn keys_become_presses() {
        assert_eq!(presses(&Key::Text("a".into())), [Press::Char('a')]);
        assert_eq!(presses(&Key::Text(" ".into())), [Press::Char(' ')]);
        assert_eq!(presses(&Key::Backspace), [Press::Backspace]);
        assert_eq!(presses(&Key::Enter), [Press::Enter]);
        assert_eq!(presses(&Key::Close), []);
        assert_eq!(presses(&Key::Caret(Dir::Left)), [Press::Left]);
        assert_eq!(presses(&Key::Control('c')), [Press::Control('c')]);
        assert_eq!(presses(&Key::Named(Named::Escape)), [Press::Escape]);
        assert_eq!(presses(&Key::Named(Named::PageDown)), [Press::PageDown]);
    }

    fn call(o: &mut Osk, f: &str) {
        let ctx = Ctx::new(std::sync::Arc::new(crate::config::Config::default()));
        let call = crate::ipc::Call::new("osk", f, &[]).check().unwrap();
        let _ = o.ipc(&call, &ctx);
    }

    fn press(o: &mut Osk, b: Button) {
        o.keyboard.input(Input::Pressed(b));
        o.keyboard.input(Input::Released(b));
    }

    /// Seance's: it has the `ctl` layer and Menu leaves it open. Every other way of opening gives
    /// the text keyboard.
    #[test]
    fn a_terminal_gets_its_own_keyboard() {
        let mut o = Osk::default();
        call(&mut o, "terminal");
        assert!(o.is_open());
        assert_eq!(o.keyboard.model().layers(), kb::Layer::TERMINAL);
        press(&mut o, Button::Menu);
        assert!(o.is_open(), "enter runs a line, and the next one follows");
        // asking again leaves it on the layer it is on
        press(&mut o, Button::Y);
        call(&mut o, "terminal");
        assert_eq!(o.keyboard.model().layer(), kb::Layer::Upper);
        press(&mut o, Button::View);
        assert!(!o.is_open());

        call(&mut o, "toggle");
        assert_eq!(o.keyboard.model().layers(), kb::Layer::ALL);
        press(&mut o, Button::Menu);
        assert!(!o.is_open());
        // one that is up changes with who asks
        call(&mut o, "terminal");
        call(&mut o, "open");
        assert_eq!(o.keyboard.model().layers(), kb::Layer::ALL);
        call(&mut o, "terminal");
        assert_eq!(o.keyboard.model().layers(), kb::Layer::TERMINAL);
        call(&mut o, "toggle");
        assert!(!o.is_open());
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
