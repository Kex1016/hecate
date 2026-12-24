//! The pad layer (plan part 4): what every panel gets for gamepad mode.
//!
//! - [`Pad`]: raw pad [`Input`] in, [`Cmd`]s out. D-pad and left stick move the focus (350 ms
//!   delay, then every 90 ms; dead zone 0.35), A selects, B goes back, X and Y are the panel's
//!   second action and search, Menu its options, LB/RB switch tabs, LT/RT step sliders by 5%, the
//!   right stick scrolls. A held for a second on a hold part runs it ([`Cmd::HoldDone`]).
//! - [`Item`]: a part the pad can focus, by [`Id`], with what A, X and the triggers do on it.
//!   Focus moves by direction on screen ([`pick`]), never by tab order, and is drawn as pad.css's
//!   rose frame with `»` ([`Look`]).
//! - [`perform`]: does a [`Cmd`] through the items (moves and scrolls the focus into view, runs
//!   `on_a`/`on_x`/`on_step`).
//! - [`hints`]: the hint strip, built from the [`Actions`] a panel declares, with the glyphs of
//!   the pad in use ([`Kind`]: a 360 has Back/Start where a One has View/Menu).
//! - [`keyboard`]: the on-screen keyboard for pad text entry (CakeTV's dual-stick keyboard).
//! - [`route`]: pad commands for an app window, forwarded by the shell (apps never open the
//!   pads).
//! - [`glyph`], [`icon`], [`hold_ring`]: controller glyphs, pad icons (24, 48 or 72 px) and the
//!   held-A ring, generated from cakeos `docs/plans/native-shell/mockup-src` (`gen_art.py`).
//!
//! ```ignore
//! use haiiro_iced::pad;
//!
//! enum Message { Pad(pad::Input), PadTick(Instant), PadEvent(pad::Event), Volume(f32), Close, .. }
//!
//! fn update(&mut self, message: Message) -> Task<Message> {
//!     let cmds = match message {
//!         Message::Pad(input) => self.pad.input(input, Instant::now()),
//!         Message::PadTick(now) => self.pad.tick(now),
//!         Message::PadEvent(e) => { self.pad.apply(e, Instant::now()); return Task::none() }
//!         ..
//!     };
//!     Task::batch(cmds.into_iter().map(|cmd| match cmd {
//!         pad::Cmd::B => Task::done(Message::Close),
//!         cmd => pad::perform(&self.pad, cmd, Message::PadEvent),
//!     }))
//! }
//!
//! fn view(&self) -> Element<'_, Message> {
//!     column![
//!         self.pad.item("volume", volume_row(self.volume))
//!             .look(pad::Look::Row)
//!             .on_step(Message::Volume(self.volume - 5.), Message::Volume(self.volume + 5.)),
//!         pad::hints(&pad::Actions::new().a("toggle").b("back").triggers("adjust"), self.pad.kind()),
//!     ].into()
//! }
//!
//! fn subscription(&self) -> Subscription<Message> {
//!     self.pad.subscription().map(Message::PadTick)
//! }
//! ```

#[rustfmt::skip]
mod art;
mod glyph;
mod hints;
mod input;
mod item;
pub mod keyboard;
mod nav;
pub mod route;
mod tap;

pub use glyph::{
    Glyph, Icon, RING, RingInk, Scale, glyph, glyph_ink, hold_ring, hold_ring_at, icon, icon_ink,
    paint_glyph, paint_icon, paint_ring, paint_rows,
};
pub use hints::{Actions, hints};
pub use input::{
    Axis, Button, Cmd, DEAD_ZONE, Dir, Event, HOLD, HOLD_STEPS, Id, Input, Kind, Pad, REPEAT_DELAY,
    REPEAT_EVERY, TICK,
};
pub use item::{FRAME, Item, Look, frame, item, paint_focus};
pub use keyboard::Keyboard;
pub use nav::{ensure_focus, focus_first, perform, pick};
