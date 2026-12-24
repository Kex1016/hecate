//! What of the pads reaches the kit and the apps: everything the shell button and its chords
//! don't use.
//!
//! The shell menu reads the pads itself (it must while it holds them) and acts on the shell
//! button there. This runs the same recognizer ([`ShellButton`]) over gilrs's events, between
//! the pad thread and [`super::events`], and lets through only what it passes on. So View+Menu+RB
//! takes a screenshot without also turning the home's page, and pointing the square menu doesn't
//! move the focus under it. While the shell button is down on a pad its sticks and triggers are
//! held back too, and a stick still pushed when it comes up stays held back until it has been
//! at rest.
//!
//! A View or Menu press alone is held back for [`button::PAIR`] like in the menu, so
//! [`Filter::deadline`] says when [`Filter::tick`] must run; with nothing held back there is no
//! deadline and no timer.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use super::pads::{Axis, Button, Input, PadEvent, PadId};
use crate::config::schema;
use crate::panels::gamepad::menu::button::{self, Binds, Button as Any, Out, ShellButton, Which};

/// A gilrs button as the recognizer's.
pub fn menu_button(b: Button) -> Any {
    match b {
        Button::A => Any::A,
        Button::B => Any::B,
        Button::X => Any::X,
        Button::Y => Any::Y,
        Button::LB => Any::LB,
        Button::RB => Any::RB,
        Button::LT => Any::LT,
        Button::RT => Any::RT,
        Button::View => Any::View,
        Button::Menu => Any::Menu,
        Button::Guide => Any::Guide,
        Button::LStick => Any::LS,
        Button::RStick => Any::RS,
        Button::Up => Any::Up,
        Button::Down => Any::Down,
        Button::Left => Any::Left,
        Button::Right => Any::Right,
    }
}

/// The recognizer's button as the kit's. Capture and the grips have none: only the shell button
/// and chords use them.
pub fn kit_button(b: Any) -> Option<Button> {
    Some(match b {
        Any::A => Button::A,
        Any::B => Button::B,
        Any::X => Button::X,
        Any::Y => Button::Y,
        Any::LB => Button::LB,
        Any::RB => Button::RB,
        Any::LT => Button::LT,
        Any::RT => Button::RT,
        Any::View => Button::View,
        Any::Menu => Button::Menu,
        Any::Guide => Button::Guide,
        Any::LS => Button::LStick,
        Any::RS => Button::RStick,
        Any::Up => Button::Up,
        Any::Down => Button::Down,
        Any::Left => Button::Left,
        Any::Right => Button::Right,
        Any::Capture | Any::L4 | Any::L5 | Any::R4 | Any::R5 => return None,
    })
}

#[derive(Debug, Default)]
struct PadState {
    /// Buttons passed on as pressed and not yet as released.
    down: BTreeSet<Button>,
    /// Each axis as last passed on, while it isn't zero.
    axes: BTreeMap<Axis, f32>,
    /// Axes held back until they have been at rest: pushed while the shell button was down.
    held_back: BTreeSet<Axis>,
    /// Presses nobody is to see, with their releases: see [`Filter::mute_pending`].
    muted: BTreeSet<Any>,
}

#[derive(Debug, Default)]
pub struct Filter {
    button: ShellButton,
    /// An axis within this of zero is at rest (`gamepad.deadzone`).
    rest: f32,
    built_from: Option<(String, BTreeMap<String, String>)>,
    pads: BTreeMap<PadId, PadState>,
}

/// The recognizer's id of a pad.
fn id(pad: PadId) -> u32 {
    pad.0 as u32
}

impl Filter {
    /// Take `gamepad.button`, `gamepad.binds` and `gamepad.deadzone`. Returns the events that let
    /// go of what was down when the shell button changed. (The menu warns about binds nobody can
    /// read.)
    pub fn configure(&mut self, g: &schema::Gamepad, now: Instant) -> Vec<PadEvent> {
        self.rest = g.deadzone as f32;
        let built_from = (g.button.clone(), g.binds.clone());
        if self.built_from.as_ref() == Some(&built_from) {
            return Vec::new();
        }
        let out = self.let_go(now);
        let which = Which::parse(&g.button);
        self.button = ShellButton::new(which, Binds::parse(&g.binds, which));
        self.built_from = Some(built_from);
        out
    }

    /// A button of `pad`, by its map.
    pub fn button(&mut self, pad: PadId, button: Any, pressed: bool, now: Instant) -> Vec<PadEvent> {
        let was = self.button.active_on(id(pad));
        let outs = self.button.feed(
            button::PadEvent {
                pad: id(pad),
                button,
                pressed,
            },
            now,
        );
        let mut out = self.pass(outs, now);
        let p = self.pads.entry(pad).or_default();
        if !pressed {
            p.muted.remove(&button);
        }
        if !was && self.button.active_on(id(pad)) {
            // the shell button took the pad: whatever was pushed comes to rest for the kit
            for (axis, _) in std::mem::take(&mut p.axes) {
                p.held_back.insert(axis);
                out.push(PadEvent {
                    pad,
                    input: Input::Axis(axis, 0.),
                    at: now,
                });
            }
        }
        out
    }

    /// An axis of `pad`.
    pub fn axis(&mut self, pad: PadId, axis: Axis, value: f32, now: Instant) -> Option<PadEvent> {
        let rests = value.abs() <= self.rest;
        let p = self.pads.entry(pad).or_default();
        if self.button.active_on(id(pad)) {
            if rests {
                p.held_back.remove(&axis);
            } else {
                p.held_back.insert(axis);
            }
            return None;
        }
        if p.held_back.contains(&axis) {
            if !rests {
                return None;
            }
            p.held_back.remove(&axis);
        }
        if value == 0. {
            p.axes.remove(&axis);
        } else {
            p.axes.insert(axis, value);
        }
        Some(PadEvent {
            pad,
            input: Input::Axis(axis, value),
            at: now,
        })
    }

    /// Lone presses whose wait ran out by `now`.
    pub fn tick(&mut self, now: Instant) -> Vec<PadEvent> {
        let outs = self.button.tick(now);
        self.pass(outs, now)
    }

    /// When [`Filter::tick`] next has something to do.
    pub fn deadline(&self) -> Option<Instant> {
        self.button.deadline()
    }

    /// The View or Menu press waiting on `pad` is the one that woke gamepad mode: nobody gets it,
    /// as nobody gets any other waking press. It can still turn out to be the shell button.
    pub fn mute_pending(&mut self, pad: PadId) {
        if let Some(b) = self.button.pending(id(pad)) {
            self.pads.entry(pad).or_default().muted.insert(b);
        }
    }

    /// Forget a pad (unplugged, or its map changed). Returns the events that let go of what it
    /// held down: a direction held when the pad went would repeat for ever.
    pub fn forget(&mut self, pad: PadId, now: Instant) -> Vec<PadEvent> {
        self.button.forget(id(pad));
        let Some(p) = self.pads.remove(&pad) else {
            return Vec::new();
        };
        let buttons = p
            .down
            .into_iter()
            // the kit acts on View's and Menu's release, so theirs isn't made up
            .filter(|b| !matches!(b, Button::View | Button::Menu))
            .map(Input::Released);
        let axes = p.axes.into_keys().map(|a| Input::Axis(a, 0.));
        buttons
            .chain(axes)
            .map(|input| PadEvent { pad, input, at: now })
            .collect()
    }

    fn let_go(&mut self, now: Instant) -> Vec<PadEvent> {
        let pads: Vec<PadId> = self.pads.keys().copied().collect();
        pads.into_iter().flat_map(|p| self.forget(p, now)).collect()
    }

    /// The menu had the pads to itself and gave them back. A stick that was held back may have
    /// come to rest unseen, and its next push must not be swallowed, so none is held back now.
    pub fn given_back(&mut self) {
        for p in self.pads.values_mut() {
            p.held_back.clear();
        }
    }

    /// Forget everything without a word: the pad is blocked, and nothing may reach the shell.
    pub fn reset(&mut self) {
        self.button.reset();
        self.pads.clear();
    }

    /// The recognizer's answers as the kit's events. Taps, holds and chords are the menu's.
    fn pass(&mut self, outs: Vec<Out>, now: Instant) -> Vec<PadEvent> {
        let mut out = Vec::new();
        for o in outs {
            let Out::Pass(ev) = o else { continue };
            let pad = PadId(ev.pad as usize);
            let p = self.pads.entry(pad).or_default();
            if p.muted.contains(&ev.button) {
                continue;
            }
            let Some(b) = kit_button(ev.button) else {
                continue;
            };
            let input = if ev.pressed {
                p.down.insert(b);
                Input::Pressed(b)
            } else {
                p.down.remove(&b);
                Input::Released(b)
            };
            out.push(PadEvent { pad, input, at: now });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::time::Duration;

    const PAD: PadId = PadId(0);

    fn filter() -> (Filter, Instant) {
        let mut f = Filter::default();
        let t = Instant::now();
        assert!(f.configure(&Config::default().gamepad, t).is_empty());
        (f, t)
    }

    fn ms(t: Instant, n: u64) -> Instant {
        t + Duration::from_millis(n)
    }

    fn inputs(evs: Vec<PadEvent>) -> Vec<Input> {
        evs.into_iter().map(|e| e.input).collect()
    }

    #[test]
    fn a_chord_reaches_nobody() {
        let (mut f, t) = filter();
        let mut got = Vec::new();
        for (b, down, at) in [
            (Any::View, true, 0),
            (Any::Menu, true, 30),
            (Any::RB, true, 80),
            (Any::RB, false, 160),
            (Any::Menu, false, 200),
            (Any::View, false, 210),
        ] {
            got.extend(f.button(PAD, b, down, ms(t, at)));
            got.extend(f.tick(ms(t, at)));
        }
        assert!(got.is_empty(), "{got:?}");
        assert_eq!(f.deadline(), None, "nothing left to wait for");
        // and the pad is back
        assert_eq!(
            inputs(f.button(PAD, Any::RB, true, ms(t, 300))),
            [Input::Pressed(Button::RB)]
        );
    }

    #[test]
    fn pointing_the_square_menu_moves_nothing_under_it() {
        let (mut f, t) = filter();
        // a stick already pushed comes to rest for the kit
        assert!(f.axis(PAD, Axis::LeftX, 0.9, t).is_some());
        f.button(PAD, Any::View, true, ms(t, 10));
        assert_eq!(
            inputs(f.button(PAD, Any::Menu, true, ms(t, 20))),
            [Input::Axis(Axis::LeftX, 0.)]
        );
        assert!(f.tick(ms(t, 300)).is_empty(), "the hold is the menu's");
        assert!(f.axis(PAD, Axis::LeftY, -1., ms(t, 310)).is_none());
        assert!(f.button(PAD, Any::Up, true, ms(t, 320)).is_empty());
        assert!(f.button(PAD, Any::Up, false, ms(t, 330)).is_empty());
        f.button(PAD, Any::Menu, false, ms(t, 400));
        f.button(PAD, Any::View, false, ms(t, 410));
        // still pushed after the shell button: held back until it rests
        assert!(f.axis(PAD, Axis::LeftY, -0.8, ms(t, 420)).is_none());
        assert!(f.axis(PAD, Axis::LeftX, 0.8, ms(t, 420)).is_none());
        assert!(f.axis(PAD, Axis::LeftY, 0.1, ms(t, 430)).is_some());
        assert!(f.axis(PAD, Axis::LeftY, -0.8, ms(t, 440)).is_some());
        // the other pad never noticed
        assert!(f.axis(PadId(1), Axis::LeftX, 0.8, ms(t, 440)).is_some());
    }

    #[test]
    fn a_stick_let_go_during_the_grab_works_at_once_after_it() {
        let (mut f, t) = filter();
        f.axis(PAD, Axis::LeftX, 0.9, t);
        f.button(PAD, Any::View, true, ms(t, 10));
        f.button(PAD, Any::Menu, true, ms(t, 20));
        f.button(PAD, Any::Menu, false, ms(t, 60));
        f.button(PAD, Any::View, false, ms(t, 70));
        // the menu opened and has the pad: the stick's way back to rest reaches nobody here
        f.given_back();
        assert_eq!(
            f.axis(PAD, Axis::LeftX, 0.8, ms(t, 5000)).map(|e| e.input),
            Some(Input::Axis(Axis::LeftX, 0.8))
        );
    }

    #[test]
    fn a_lone_view_or_menu_comes_late_but_whole() {
        let (mut f, t) = filter();
        assert!(f.button(PAD, Any::Menu, true, t).is_empty());
        assert_eq!(f.deadline(), Some(t + button::PAIR));
        assert_eq!(inputs(f.tick(ms(t, 100))), [Input::Pressed(Button::Menu)]);
        assert_eq!(
            inputs(f.button(PAD, Any::Menu, false, ms(t, 200))),
            [Input::Released(Button::Menu)]
        );
        // a quick one
        assert!(f.button(PAD, Any::View, true, ms(t, 300)).is_empty());
        assert_eq!(
            inputs(f.button(PAD, Any::View, false, ms(t, 340))),
            [Input::Pressed(Button::View), Input::Released(Button::View)]
        );
    }

    #[test]
    fn the_press_that_woke_gamepad_mode_stays_unseen() {
        let (mut f, t) = filter();
        f.button(PAD, Any::Menu, true, t);
        f.mute_pending(PAD);
        assert!(f.tick(ms(t, 100)).is_empty());
        assert!(f.button(PAD, Any::Menu, false, ms(t, 200)).is_empty());
        // the next one is seen
        f.button(PAD, Any::Menu, true, ms(t, 300));
        assert_eq!(inputs(f.tick(ms(t, 400))), [Input::Pressed(Button::Menu)]);
        f.button(PAD, Any::Menu, false, ms(t, 410));

        // let go before the wait ran out
        f.button(PAD, Any::View, true, ms(t, 500));
        f.mute_pending(PAD);
        assert!(f.button(PAD, Any::View, false, ms(t, 540)).is_empty());
        f.button(PAD, Any::View, true, ms(t, 600));
        assert_eq!(f.button(PAD, Any::View, false, ms(t, 640)).len(), 2);

        // it became the shell button: nothing stays muted
        f.button(PAD, Any::View, true, ms(t, 700));
        f.mute_pending(PAD);
        f.button(PAD, Any::Menu, true, ms(t, 720));
        f.button(PAD, Any::Menu, false, ms(t, 760));
        f.button(PAD, Any::View, false, ms(t, 770));
        f.button(PAD, Any::View, true, ms(t, 900));
        assert_eq!(f.button(PAD, Any::View, false, ms(t, 940)).len(), 2);
    }

    #[test]
    fn a_pad_that_goes_lets_go() {
        let (mut f, t) = filter();
        f.button(PAD, Any::Down, true, t);
        f.button(PAD, Any::Menu, true, t);
        f.tick(ms(t, 100));
        f.axis(PAD, Axis::RightY, 0.7, ms(t, 110));
        // Menu's release would act, so it isn't made up
        assert_eq!(
            inputs(f.forget(PAD, ms(t, 120))),
            [Input::Released(Button::Down), Input::Axis(Axis::RightY, 0.)]
        );
        assert!(f.forget(PAD, ms(t, 130)).is_empty());
        // its late releases mean nothing
        assert!(f.button(PAD, Any::Down, false, ms(t, 140)).is_empty());

        // the same when the shell button changes
        f.button(PAD, Any::A, true, ms(t, 200));
        let mut g = Config::default().gamepad;
        g.button = "guide".into();
        assert_eq!(inputs(f.configure(&g, ms(t, 210))), [Input::Released(Button::A)]);
        assert!(f.configure(&g, ms(t, 220)).is_empty());
        assert!(f.button(PAD, Any::Guide, true, ms(t, 230)).is_empty());
        assert!(f.button(PAD, Any::X, true, ms(t, 240)).is_empty());
    }

    #[test]
    fn grips_are_for_the_shell_only() {
        let (mut f, t) = filter();
        assert!(f.button(PAD, Any::L4, true, t).is_empty());
        assert!(f.button(PAD, Any::L4, false, t).is_empty());
        let mut g = Config::default().gamepad;
        g.button = "L4".into();
        f.configure(&g, t);
        f.button(PAD, Any::L4, true, t);
        assert!(f.button(PAD, Any::RB, true, ms(t, 50)).is_empty());
    }
}
