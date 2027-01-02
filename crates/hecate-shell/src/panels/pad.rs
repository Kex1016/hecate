//! What the panels share for their pad layouts (plan part 5): whether the shell is in pad mode,
//! the pad in use, whether a shell text field takes the keyboard (part 9), and the pieces every
//! pad layout is drawn from (the 64px row, the on/off box, the panel frame with its hint strip).
//!
//! Each panel keeps a [`pad::Pad`] and draws its pad layout in its own `pad.rs`; the kit's pad
//! layer (`haiiro_iced::pad`) does focus, repeat, hints and the held-A ring.
//!
//! Pad mode is G1's gamepad service (`services::gamepad`): a panel watches its state (the mode
//! flips there) and, while it is open in pad mode, takes the raw pad events ([`Panel`] glue
//! below). `HECATE_SHELL_PAD=1|360` forces pad mode on, for screenshots without a pad.
//!
//! [`Panel`]: crate::core::panel::Panel

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use haiiro_iced::Frame;
use haiiro_iced::iced;
use haiiro_iced::pad::{self, Actions, Icon, Kind, Scale};
use haiiro_iced::tokens::{BAR_HEIGHT, Ink};
use iced::widget::{Row, Space, container, row};
use iced::{Alignment, Element, Length, Padding, Subscription};

use crate::core::panel::Ctx;
use crate::services::gamepad::{self, Gamepad};

/// The pad bar's height (the desktop bar is [`BAR_HEIGHT`]).
pub const BAR: f32 = 64.;
/// A pad row's height (pad.css `.prow`).
pub const ROW: f32 = 64.;
/// Text in pad rows: IBM VGA 8x16 at 24px (pad.css `.md`).
pub const MD: f32 = 24.;
/// Meta text and hints: 16px.
pub const SM: f32 = 16.;

/// `HECATE_SHELL_PAD`: pad mode forced on (`1`, `one`) or on with a 360's glyphs (`360`).
fn forced() -> Option<Kind> {
    static F: OnceLock<Option<Kind>> = OnceLock::new();
    *F.get_or_init(|| match std::env::var("HECATE_SHELL_PAD").as_deref() {
        Ok("1") | Ok("one") => Some(Kind::One),
        Ok("360") => Some(Kind::X360),
        _ => None,
    })
}

/// The kind of the pad that was used last (0: none yet, 1: One, 2: 360).
static LAST_KIND: AtomicU8 = AtomicU8::new(0);

/// Whether the shell is in pad mode (simplified pad layouts).
pub fn on(_ctx: &Ctx) -> bool {
    forced().is_some() || gamepad::mode() == gamepad::Mode::Pad
}

/// The pad in use: its glyph set (a 360 has Back/Start where a One has View/Menu). The pad
/// last pressed, else the first one connected.
pub fn kind(_ctx: &Ctx) -> Kind {
    if let Some(k) = forced() {
        return k;
    }
    match LAST_KIND.load(Ordering::Relaxed) {
        1 => Kind::One,
        2 => Kind::X360,
        _ if gamepad::mode() != gamepad::Mode::Desktop => {
            let state = crate::services::hub::Handle::<Gamepad>::get().state();
            state.pads.first().map_or(Kind::One, |p| kit_kind(p.kind))
        }
        _ => Kind::One,
    }
}

pub fn kit_kind(k: gamepad::Kind) -> Kind {
    match k {
        gamepad::Kind::X360 => Kind::X360,
        gamepad::Kind::One => Kind::One,
    }
}

/// The service's input as the kit's.
pub fn kit_input(i: gamepad::Input) -> pad::Input {
    use gamepad::{Axis as A, Button as B};
    let b = |b: B| match b {
        B::A => pad::Button::A,
        B::B => pad::Button::B,
        B::X => pad::Button::X,
        B::Y => pad::Button::Y,
        B::LB => pad::Button::LB,
        B::RB => pad::Button::RB,
        B::LT => pad::Button::LT,
        B::RT => pad::Button::RT,
        B::View => pad::Button::View,
        B::Menu => pad::Button::Menu,
        B::Guide => pad::Button::Guide,
        B::LStick => pad::Button::LStick,
        B::RStick => pad::Button::RStick,
        B::Up => pad::Button::Up,
        B::Down => pad::Button::Down,
        B::Left => pad::Button::Left,
        B::Right => pad::Button::Right,
    };
    match i {
        gamepad::Input::Pressed(x) => pad::Input::Pressed(b(x)),
        gamepad::Input::Released(x) => pad::Input::Released(b(x)),
        gamepad::Input::Axis(a, v) => pad::Input::Axis(
            match a {
                A::LeftX => pad::Axis::LeftX,
                A::LeftY => pad::Axis::LeftY,
                A::RightX => pad::Axis::RightX,
                A::RightY => pad::Axis::RightY,
                A::LT => pad::Axis::LT,
                A::RT => pad::Axis::RT,
            },
            v,
        ),
    }
}

/// The gamepad service's state, for a panel with a pad layout: the mode flips there, so the
/// panel redraws (and switches layout) on it. Map it with the panel's message.
pub fn watch(ctx: &Ctx) -> Subscription<Arc<gamepad::State>> {
    crate::services::watch::<Gamepad>(ctx)
}

/// Whether a panel hears the pad: in pad mode, and not while the session is locked or the pad is
/// blocked (N18 #2). When this ends a let-go goes to nobody, so whatever is held has to end too.
pub fn heard(ctx: &Ctx) -> bool {
    on(ctx) && !ctx.locking && !gamepad::blocked()
}

/// The pad events, as the kit's input, while the panel is `open` and hears them. Remembers the
/// kind of the pad pressed last for the glyphs.
pub fn input(ctx: &Ctx, open: bool) -> Subscription<pad::Input> {
    if !(open && heard(ctx)) {
        return Subscription::none();
    }
    gamepad::events().map(|e| {
        let kind = crate::services::hub::Handle::<Gamepad>::get()
            .state()
            .pads
            .iter()
            .find(|p| p.id == e.pad)
            .map(|p| kit_kind(p.kind));
        if let Some(k) = kind {
            LAST_KIND.store(if k == Kind::X360 { 2 } else { 1 }, Ordering::Relaxed);
        }
        kit_input(e.input)
    })
}

/// The bar's height now: what panels measured from the top edge leave free.
pub fn bar_height(ctx: &Ctx) -> f32 {
    if on(ctx) { BAR } else { BAR_HEIGHT }
}

/// Part 9: the panels whose text field has the keyboard in pad mode. While any does, keys the
/// shell receives don't leave pad mode (the gamepad service hears it through
/// `gamepad::set_text_field`).
static TYPING: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// A panel's text field took (or left) the keyboard. Call it whenever the answer may have
/// changed; the service hears only real changes.
pub fn set_typing(panel: &'static str, typing: bool) {
    let mut t = TYPING.lock().unwrap_or_else(|e| e.into_inner());
    let before = !t.is_empty();
    t.retain(|p| *p != panel);
    if typing {
        t.push(panel);
    }
    let after = !t.is_empty();
    if before != after {
        gamepad::set_text_field(after);
    }
}

/// Whether a shell text field has the keyboard in pad mode.
pub fn typing() -> bool {
    !TYPING.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// Where you are, for the pad bar's crumb: the panel open on top, with its pages when it has
/// some (LB/RB; the controller home's home · games · apps).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crumb {
    pub name: &'static str,
    pub icon: Icon,
    pub pages: Vec<&'static str>,
    pub page: usize,
}

fn crumbs_tx() -> &'static tokio::sync::watch::Sender<Vec<Crumb>> {
    static TX: OnceLock<tokio::sync::watch::Sender<Vec<Crumb>>> = OnceLock::new();
    TX.get_or_init(|| tokio::sync::watch::channel(Vec::new()).0)
}

/// A panel opened or closed: the pad bar's crumb names the one opened last that is still open.
/// Call it whenever `open` may have changed; only real changes reach the bar.
pub fn set_open(name: &'static str, icon: Icon, open: bool) {
    crumbs_tx().send_if_modified(|v| {
        let had = v.iter().position(|c| c.name == name);
        match (had, open) {
            (Some(_), true) | (None, false) => false,
            (Some(i), false) => {
                v.remove(i);
                true
            }
            (None, true) => {
                v.push(Crumb {
                    name,
                    icon,
                    pages: Vec::new(),
                    page: 0,
                });
                true
            }
        }
    });
}

/// An open panel's pages and the one shown (the controller home).
pub fn set_pages(name: &'static str, pages: Vec<&'static str>, page: usize) {
    crumbs_tx().send_if_modified(|v| match v.iter_mut().find(|c| c.name == name) {
        Some(c) if c.pages != pages || c.page != page => {
            c.pages = pages;
            c.page = page;
            true
        }
        _ => false,
    });
}

/// The crumb now (`None`: nothing of the shell is open, the crumb says "desktop").
pub fn crumb() -> Option<Crumb> {
    crumbs_tx().borrow().last().cloned()
}

/// The crumb's changes, for the bar.
pub fn crumbs() -> Subscription<Option<Crumb>> {
    Subscription::run_with("pad-crumbs", |_| {
        let rx = crumbs_tx().subscribe();
        futures::stream::unfold(rx, |mut rx| async move {
            rx.changed().await.ok()?;
            let top = rx.borrow_and_update().last().cloned();
            Some((top, rx))
        })
    })
}

/// A 24px pad icon in an ink.
pub fn icon<'a, M: 'a>(i: Icon, ink: Ink) -> Element<'a, M> {
    pad::icon_ink(i, Scale::X1, ink.color())
}

/// The inside of a 64px pad row: an icon, the label (24px), then `meta` (16px, muted) and
/// `right` pushed to the right edge. Wrap it in `pad.item(..).look(Look::Row)`.
pub fn row_content<'a, M: 'a>(
    icon_: Option<Icon>,
    label: impl Into<String>,
    ink: Ink,
    meta: Option<(String, Ink)>,
    right: Option<Element<'a, M>>,
) -> Element<'a, M> {
    let mut r = Row::new().spacing(20.).align_y(Alignment::Center);
    if let Some(i) = icon_ {
        r = r.push(icon(i, ink));
    }
    r = r.push(haiiro_iced::body(label).size(MD).ink(ink));
    r = r.push(Space::new().width(Length::Fill));
    if let Some((m, mink)) = meta {
        r = r.push(haiiro_iced::body(m).size(SM).ink(mink));
    }
    if let Some(e) = right {
        r = r.push(e);
    }
    container(r)
        .height(ROW)
        .width(Length::Fill)
        .padding(Padding::from([0., 20.]))
        .align_y(Alignment::Center)
        .into()
}

/// The on/off box at the end of a toggle row (`✓ on` boxed in text, `off` dotted in muted).
pub fn state_box<'a, M: 'a>(on: bool, word: impl Into<String>) -> Element<'a, M> {
    let word = word.into();
    let (label, ink, border) = if on {
        (format!("✓ {word}"), Ink::Text, Ink::Text)
    } else {
        (word, Ink::Muted, Ink::Muted)
    };
    container(haiiro_iced::body(label).size(SM).ink(ink))
        .padding(Padding::from([6., 10.]))
        .style(move |_| container::Style {
            border: iced::Border {
                color: border.color(),
                width: 2.,
                radius: 0.into(),
            },
            ..Default::default()
        })
        .into()
}

/// A panel in pad layout: the panel's frame (`hecate: ~/<name>`), its body and the hint strip
/// built from `actions` for the pad in use. `keys` are keyboard hints shown first, for a text
/// field that has the keyboard (part 9: "type", "enter").
pub fn frame<'a, M: 'a>(
    label: impl Into<String>,
    width: f32,
    body: impl Into<Element<'a, M>>,
    keys: &[(&str, &str)],
    actions: &Actions,
    kind: Kind,
) -> Element<'a, M> {
    let mut strip = Row::new().spacing(40.).align_y(Alignment::Center);
    for (key, does) in keys {
        strip = strip.push(haiiro_iced::hint(key.to_string(), does.to_string()));
    }
    strip = strip.push(pad::hints(actions, kind));
    Frame::new()
        .label(label)
        .width(width)
        .gap(12.)
        .padding(Padding::from([20., 24.]))
        .push(body)
        .push(Space::new().height(12.))
        .push(strip)
        .into()
}

/// What a focused text field says in pad mode: no on-screen keyboard, type on the real one.
pub const TYPE_HINT: (&str, &str) = ("type", "on your keyboard");

/// Runs what the pad asked for: `own` turns the panel's own commands (B, Y, Menu, Tab, or any
/// it wants to take over) into a message; the rest go through the kit ([`pad::perform`]).
pub fn handle<M: Clone + Send + 'static>(
    pad_: &pad::Pad,
    cmds: Vec<pad::Cmd>,
    wrap: fn(pad::Event) -> M,
    own: impl Fn(&pad::Cmd) -> Option<M>,
) -> iced::Task<M> {
    iced::Task::batch(cmds.into_iter().map(|cmd| match own(&cmd) {
        Some(m) => iced::Task::done(m),
        None => pad::perform(pad_, cmd, wrap),
    }))
}

/// A labelled gap between groups of rows.
pub fn rule<'a, M: 'a>() -> Element<'a, M> {
    row![haiiro_iced::hr()].padding(Padding::from([8., 0.])).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_crumb_is_the_last_panel_opened() {
        set_open("quick", Icon::Quick, true);
        set_open("launcher", Icon::Search, true);
        assert_eq!(crumb().map(|c| c.name), Some("launcher"));
        set_open("launcher", Icon::Search, false);
        assert_eq!(crumb().map(|c| c.name), Some("quick"));
        set_pages("quick", vec!["a", "b"], 1);
        assert_eq!(crumb().map(|c| c.page), Some(1));
        set_open("quick", Icon::Quick, false);
        assert_eq!(crumb(), None);
    }

    #[test]
    fn typing_is_per_panel() {
        set_typing("launcher", true);
        set_typing("session", true);
        set_typing("launcher", false);
        assert!(typing());
        set_typing("session", false);
        assert!(!typing());
    }
}
