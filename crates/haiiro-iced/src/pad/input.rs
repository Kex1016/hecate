//! Raw pad input in, panel commands out: dead zone, D-pad and stick repeat, triggers, right-stick
//! scroll and the held-A timer. Pure state, no iced: the pad service (G1) feeds [`Input`], the
//! panel feeds the [`Cmd`]s it gets to [`super::perform`] or handles them itself.

use std::sync::Arc;
use std::time::{Duration, Instant};

/// Wait before a held direction or trigger repeats.
pub const REPEAT_DELAY: Duration = Duration::from_millis(350);
/// Then one step every this long.
pub const REPEAT_EVERY: Duration = Duration::from_millis(90);
/// Stick dead zone, as a fraction of full travel.
pub const DEAD_ZONE: f32 = 0.35;
/// How long A is held to confirm something that can't be undone.
pub const HOLD: Duration = Duration::from_millis(1000);
/// The most one tick adds to a held A: after a stall the release may still be waiting to be
/// heard. Where every frame is slow the hold takes longer, but it gets there.
pub const HOLD_STEP: Duration = Duration::from_millis(50);
/// The held-A ring fills in this many steps (one every ~42 ms).
pub const HOLD_STEPS: u32 = 24;
/// Let go early and the ring drains in this many steps.
pub const DRAIN_STEPS: u32 = 4;
/// Right stick at full travel scrolls this many logical pixels a second.
pub const SCROLL_SPEED: f32 = 1600.;
/// How often [`Pad::subscription`] ticks while something is held.
pub const TICK: Duration = Duration::from_millis(15);
const STEP_TIME: Duration = Duration::from_millis(1000 / HOLD_STEPS as u64);
/// A trigger counts as pressed past this, released under [`TRIGGER_OFF`].
const TRIGGER_ON: f32 = 0.5;
const TRIGGER_OFF: f32 = 0.3;

/// Which pad is in use, for the glyphs: a 360 has Back and Start where a One has View and Menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Xbox One and Series pads (and anything unknown).
    #[default]
    One,
    /// Xbox 360 pads, wired or through the wireless receiver.
    X360,
}

impl Kind {
    /// The kind from a pad's USB or Bluetooth vendor and product ids.
    pub fn from_ids(vendor: u16, product: u16) -> Self {
        match (vendor, product) {
            // wired, play and charge, the wireless receiver (two revisions), Steam's virtual pad
            (0x045e, 0x028e | 0x028f | 0x0291 | 0x02a1 | 0x0719) | (0x28de, 0x11ff) => Kind::X360,
            _ => Kind::One,
        }
    }
}

/// A pad button, Xbox names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    A,
    B,
    X,
    Y,
    LB,
    RB,
    LT,
    RT,
    /// View on a One, Back on a 360.
    View,
    /// Menu on a One, Start on a 360.
    Menu,
    Guide,
    LStick,
    RStick,
    Up,
    Down,
    Left,
    Right,
}

/// A pad axis. Sticks run -1..1 with y growing **down** (gilrs reports up as positive, so the
/// pad service negates it); triggers run 0..1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    LeftX,
    LeftY,
    RightX,
    RightY,
    LT,
    RT,
}

/// One raw event from a pad.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Pressed(Button),
    Released(Button),
    Axis(Axis, f32),
}

/// A direction on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

/// What a focusable part is called, so the panel knows which one has the focus.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(Arc<str>);

impl Id {
    /// An id from any string.
    pub fn new(name: impl AsRef<str>) -> Self {
        Id(Arc::from(name.as_ref()))
    }
    /// The string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Id {
    fn from(s: &str) -> Self {
        Id::new(s)
    }
}

impl From<String> for Id {
    fn from(s: String) -> Self {
        Id(Arc::from(s))
    }
}

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// What the pad asks the panel to do. [`super::perform`] does `Move`, `A`, `X`, `Step`,
/// `Scroll` and `HoldDone` through the panel's [`super::Item`]s; `B`, `Y`, `Menu` and `Tab` are
/// the panel's own.
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    /// D-pad or left stick: move the focus (repeats while held).
    Move(Dir),
    /// A pressed: activate the focused part, or start its hold.
    A,
    /// B: back (closes the panel at its top level).
    B,
    /// X: the panel's second action (the focused part's `on_x`).
    X,
    /// Y: the panel's search or details.
    Y,
    /// Menu released without View: the panel's options.
    Menu,
    /// LB (-1) or RB (+1): switch tabs.
    Tab(i8),
    /// LT (-1) or RT (+1): step the focused slider by 5% (repeats while held).
    Step(i8),
    /// Right stick: scroll by this many logical pixels (down is positive).
    Scroll(f32),
    /// A was held on a hold part for the whole second: run it (and rumble).
    HoldDone(Id),
}

/// What the focus operations report back; give it to [`Pad::apply`].
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The focus moved here (`None`: the panel has nothing focusable).
    Focus(Option<Id>),
    /// A landed on a part that needs A held: start the ring.
    Hold(Id),
}

#[derive(Clone, Debug)]
struct Hold {
    id: Id,
    /// How long A has been held, counted by the ticks, and the last of them.
    held: Duration,
    last: Instant,
    /// Let go early: when, and how many steps were filled then.
    drain: Option<(Instant, u32)>,
    done: bool,
}

/// The pad state a panel keeps: focus, repeat timers, the held-A ring.
#[derive(Clone, Debug)]
pub struct Pad {
    kind: Kind,
    focus: Option<Id>,
    dead_zone: f32,
    dpad: Vec<Dir>,
    stick: Option<Dir>,
    left: (f32, f32),
    /// The held direction and when it next repeats.
    repeat: Option<(Dir, Instant)>,
    triggers: [bool; 2],
    trigger_next: Option<(i8, Instant)>,
    right: (f32, f32),
    scrolled: Option<Instant>,
    a_down: bool,
    view_down: bool,
    menu: Option<bool>,
    hold: Option<Hold>,
}

impl Default for Pad {
    fn default() -> Self {
        Pad::new(Kind::One)
    }
}

impl Pad {
    /// Pad state for a pad of this kind, nothing focused.
    pub fn new(kind: Kind) -> Self {
        Pad {
            kind,
            focus: None,
            dead_zone: DEAD_ZONE,
            dpad: Vec::new(),
            stick: None,
            left: (0., 0.),
            repeat: None,
            triggers: [false; 2],
            trigger_next: None,
            right: (0., 0.),
            scrolled: None,
            a_down: false,
            view_down: false,
            menu: None,
            hold: None,
        }
    }

    /// The kind of the pad in use (the glyph set).
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The pad in use changed.
    pub fn set_kind(&mut self, kind: Kind) {
        self.kind = kind;
    }

    /// The stick dead zone (`gamepad.deadzone`, 0.35 by default).
    pub fn set_dead_zone(&mut self, dead_zone: f32) {
        self.dead_zone = dead_zone.clamp(0.05, 0.95);
    }

    /// The focused part.
    pub fn focused(&self) -> Option<&Id> {
        self.focus.as_ref()
    }

    /// Whether `id` has the focus.
    pub fn is_focused(&self, id: &Id) -> bool {
        self.focus.as_ref() == Some(id)
    }

    /// Puts the focus somewhere (or nowhere) without the pad.
    pub fn set_focus(&mut self, id: Option<Id>) {
        if self.focus != id {
            self.cancel_hold();
        }
        self.focus = id;
    }

    /// Takes what a focus operation reported.
    pub fn apply(&mut self, event: Event, now: Instant) {
        match event {
            Event::Focus(id) => self.set_focus(id),
            Event::Hold(id) => {
                // a quick tap can be over before the operation reports back
                if self.a_down && self.focus.as_ref() == Some(&id) {
                    self.hold = Some(Hold {
                        id,
                        held: Duration::ZERO,
                        last: now,
                        drain: None,
                        done: false,
                    });
                }
            }
        }
    }

    /// Forgets every held button (the pad went away, the panel closed).
    pub fn release_all(&mut self) {
        let kind = self.kind;
        let focus = self.focus.take();
        let dead_zone = self.dead_zone;
        *self = Pad::new(kind);
        self.focus = focus;
        self.dead_zone = dead_zone;
    }

    /// Whether anything is held that needs [`Pad::tick`].
    pub fn ticking(&self) -> bool {
        self.repeat.is_some()
            || self.trigger_next.is_some()
            || self.right_amount() != 0.
            || self.hold.as_ref().is_some_and(|h| !h.done)
    }

    /// Ticks while something is held (repeat, scroll, the ring), nothing otherwise, so an idle
    /// panel draws no frames.
    pub fn subscription(&self) -> iced::Subscription<Instant> {
        if self.ticking() {
            iced::time::every(TICK)
        } else {
            iced::Subscription::none()
        }
    }

    /// The held-A ring's fill for `id`, 0..1 in whole steps, while A is held on it (or it drains).
    pub fn hold_progress(&self, id: &Id) -> Option<f32> {
        self.hold_progress_at(id, Instant::now())
    }

    /// [`Pad::hold_progress`] at a given time.
    pub fn hold_progress_at(&self, id: &Id, now: Instant) -> Option<f32> {
        let hold = self.hold.as_ref().filter(|h| &h.id == id)?;
        Some(hold_steps(hold, now) as f32 / HOLD_STEPS as f32)
    }

    /// Whether the ring on `id` is full (the ticks show until A is let go).
    pub fn hold_done(&self, id: &Id) -> bool {
        self.hold.as_ref().is_some_and(|h| &h.id == id && h.done)
    }

    fn cancel_hold(&mut self) {
        self.hold = None;
    }

    /// One raw event. Returns what the panel should do now.
    pub fn input(&mut self, input: Input, now: Instant) -> Vec<Cmd> {
        let mut out = Vec::new();
        match input {
            Input::Pressed(b) => self.press(b, now, &mut out),
            Input::Released(b) => self.release(b, now, &mut out),
            Input::Axis(axis, value) => self.axis(axis, value, now, &mut out),
        }
        out
    }

    fn press(&mut self, b: Button, now: Instant, out: &mut Vec<Cmd>) {
        match b {
            Button::Up | Button::Down | Button::Left | Button::Right => {
                let d = dpad_dir(b);
                self.dpad.retain(|x| *x != d);
                self.dpad.push(d);
                self.redirect(now, true, out);
            }
            Button::A => {
                if !self.a_down {
                    self.a_down = true;
                    out.push(Cmd::A);
                }
            }
            Button::B => out.push(Cmd::B),
            Button::X => out.push(Cmd::X),
            Button::Y => out.push(Cmd::Y),
            Button::LB => out.push(Cmd::Tab(-1)),
            Button::RB => out.push(Cmd::Tab(1)),
            Button::LT => self.trigger(0, true, now, out),
            Button::RT => self.trigger(1, true, now, out),
            Button::View => {
                self.view_down = true;
                if let Some(spoiled) = &mut self.menu {
                    *spoiled = true;
                }
            }
            Button::Menu => self.menu = Some(self.view_down),
            Button::Guide | Button::LStick | Button::RStick => {}
        }
    }

    fn release(&mut self, b: Button, now: Instant, out: &mut Vec<Cmd>) {
        match b {
            Button::Up | Button::Down | Button::Left | Button::Right => {
                let d = dpad_dir(b);
                self.dpad.retain(|x| *x != d);
                self.redirect(now, false, out);
            }
            Button::A => {
                self.a_down = false;
                if let Some(hold) = &mut self.hold {
                    if hold.done {
                        self.hold = None;
                    } else if hold.drain.is_none() {
                        let filled = hold_steps(hold, now);
                        hold.drain = Some((now, filled));
                    }
                }
            }
            Button::LT => self.trigger(0, false, now, out),
            Button::RT => self.trigger(1, false, now, out),
            Button::View => self.view_down = false,
            Button::Menu => {
                // released with nothing else pressed meanwhile: the panel's options. View + Menu
                // is the shell button, which the shell (G7) reads on its own.
                let alone = self.menu.take() == Some(false) && !self.view_down;
                if alone {
                    out.push(Cmd::Menu);
                }
            }
            _ => {}
        }
    }

    fn axis(&mut self, axis: Axis, value: f32, now: Instant, out: &mut Vec<Cmd>) {
        let value = if value.is_finite() { value } else { 0. };
        match axis {
            Axis::LeftX | Axis::LeftY => {
                if axis == Axis::LeftX {
                    self.left.0 = value;
                } else {
                    self.left.1 = value;
                }
                let dir = stick_dir(self.left, self.dead_zone, self.stick);
                if dir != self.stick {
                    self.stick = dir;
                    self.redirect(now, dir.is_some() && self.dpad.is_empty(), out);
                }
            }
            Axis::RightX | Axis::RightY => {
                let was = self.right_amount() != 0.;
                if axis == Axis::RightX {
                    self.right.0 = value;
                } else {
                    self.right.1 = value;
                }
                let is = self.right_amount() != 0.;
                if is && !was {
                    self.scrolled = Some(now);
                } else if !is {
                    self.scrolled = None;
                }
            }
            Axis::LT | Axis::RT => {
                let i = usize::from(axis == Axis::RT);
                if !self.triggers[i] && value >= TRIGGER_ON {
                    self.trigger(i, true, now, out);
                } else if self.triggers[i] && value <= TRIGGER_OFF {
                    self.trigger(i, false, now, out);
                }
            }
        }
    }

    /// The held direction changed: the newest D-pad arm wins, then the stick. A new press moves
    /// at once; falling back to a direction still held only restarts its delay.
    fn redirect(&mut self, now: Instant, pressed: bool, out: &mut Vec<Cmd>) {
        let dir = self.dpad.last().copied().or(self.stick);
        let before = self.repeat.map(|(d, _)| d);
        match dir {
            None => self.repeat = None,
            Some(d) => {
                if pressed || before != Some(d) {
                    self.repeat = Some((d, now + REPEAT_DELAY));
                }
                if pressed {
                    out.push(Cmd::Move(d));
                }
            }
        }
    }

    fn trigger(&mut self, i: usize, down: bool, now: Instant, out: &mut Vec<Cmd>) {
        if self.triggers[i] == down {
            return;
        }
        self.triggers[i] = down;
        let step = if i == 0 { -1 } else { 1 };
        if down {
            out.push(Cmd::Step(step));
            self.trigger_next = Some((step, now + REPEAT_DELAY));
        } else if self.triggers[1 - i] {
            self.trigger_next = Some((-step, now + REPEAT_DELAY));
        } else {
            self.trigger_next = None;
        }
    }

    /// The right stick's vertical travel past the dead zone, -1..1.
    fn right_amount(&self) -> f32 {
        let y = self.right.1;
        if y.abs() < self.dead_zone {
            0.
        } else {
            y.signum() * (y.abs() - self.dead_zone) / (1. - self.dead_zone)
        }
    }

    /// Time passed (from [`Pad::subscription`]): repeats, scrolling, the ring.
    pub fn tick(&mut self, now: Instant) -> Vec<Cmd> {
        let mut out = Vec::new();
        if let Some((d, next)) = &mut self.repeat
            && now >= *next
        {
            out.push(Cmd::Move(*d));
            *next = (*next + REPEAT_EVERY).max(now);
        }
        if let Some((s, next)) = &mut self.trigger_next
            && now >= *next
        {
            out.push(Cmd::Step(*s));
            *next = (*next + REPEAT_EVERY).max(now);
        }
        let amount = self.right_amount();
        if amount != 0.
            && let Some(last) = self.scrolled
        {
            let dt = now.saturating_duration_since(last).min(Duration::from_millis(50));
            let px = amount * SCROLL_SPEED * dt.as_secs_f32();
            if px != 0. {
                out.push(Cmd::Scroll(px));
            }
            self.scrolled = Some(now);
        }
        if let Some(hold) = &mut self.hold {
            match hold.drain {
                None if !hold.done => {
                    hold.held += now.saturating_duration_since(hold.last).min(HOLD_STEP);
                    hold.last = now;
                    if hold.held >= HOLD {
                        hold.done = true;
                        out.push(Cmd::HoldDone(hold.id.clone()));
                    }
                }
                Some((at, _)) if now.saturating_duration_since(at) >= STEP_TIME * DRAIN_STEPS => {
                    self.hold = None;
                }
                _ => {}
            }
        }
        out
    }
}

/// The stick's direction: the longer axis past the dead zone. A direction already held stays
/// until the stick drops under 80% of the dead zone, so it doesn't flicker at the edge.
fn stick_dir((x, y): (f32, f32), dead_zone: f32, held: Option<Dir>) -> Option<Dir> {
    let reach = x.abs().max(y.abs());
    let edge = if held.is_some() {
        dead_zone * 0.8
    } else {
        dead_zone
    };
    if reach < edge {
        return None;
    }
    Some(if x.abs() > y.abs() {
        if x > 0. { Dir::Right } else { Dir::Left }
    } else if y > 0. {
        Dir::Down
    } else {
        Dir::Up
    })
}

fn dpad_dir(b: Button) -> Dir {
    match b {
        Button::Up => Dir::Up,
        Button::Down => Dir::Down,
        Button::Left => Dir::Left,
        _ => Dir::Right,
    }
}

fn hold_steps(hold: &Hold, now: Instant) -> u32 {
    if hold.done {
        return HOLD_STEPS;
    }
    match hold.drain {
        None => {
            let t = hold.held;
            ((t.as_millis() * HOLD_STEPS as u128 / HOLD.as_millis()) as u32).min(HOLD_STEPS)
        }
        Some((at, filled)) => {
            let gone = (now.saturating_duration_since(at).as_millis() / STEP_TIME.as_millis()) as u32;
            // drains in DRAIN_STEPS equal steps, whatever was filled
            let left = DRAIN_STEPS.saturating_sub(gone);
            (filled * left).div_ceil(DRAIN_STEPS)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(t0: Instant, n: u64) -> Instant {
        t0 + Duration::from_millis(n)
    }

    /// Ticks every 5 ms from `from` to `to` and collects the commands.
    fn run(pad: &mut Pad, t0: Instant, from: u64, to: u64) -> Vec<(u64, Cmd)> {
        let mut out = Vec::new();
        let mut t = from;
        while t <= to {
            for c in pad.tick(ms(t0, t)) {
                out.push((t, c));
            }
            t += 5;
        }
        out
    }

    #[test]
    fn dpad_repeats_after_350_then_every_90() {
        let t0 = Instant::now();
        let mut pad = Pad::default();
        assert_eq!(
            pad.input(Input::Pressed(Button::Down), t0),
            vec![Cmd::Move(Dir::Down)]
        );
        assert!(pad.ticking());
        let moves: Vec<u64> = run(&mut pad, t0, 0, 700).into_iter().map(|(t, _)| t).collect();
        assert_eq!(moves, vec![350, 440, 530, 620]);
        pad.input(Input::Released(Button::Down), ms(t0, 701));
        assert!(!pad.ticking());
        assert!(run(&mut pad, t0, 705, 1500).is_empty());
    }

    #[test]
    fn newest_dpad_arm_wins_and_release_falls_back_quietly() {
        let t0 = Instant::now();
        let mut pad = Pad::default();
        pad.input(Input::Pressed(Button::Down), t0);
        assert_eq!(
            pad.input(Input::Pressed(Button::Right), ms(t0, 100)),
            vec![Cmd::Move(Dir::Right)]
        );
        assert!(pad.input(Input::Released(Button::Right), ms(t0, 200)).is_empty());
        // Down is still held: it repeats again 350 ms after the fall-back
        let ticks = run(&mut pad, t0, 205, 560);
        assert_eq!(ticks, vec![(550, Cmd::Move(Dir::Down))]);
    }

    #[test]
    fn stick_uses_the_dead_zone_and_doesnt_flicker() {
        let t0 = Instant::now();
        let mut pad = Pad::default();
        assert!(pad.input(Input::Axis(Axis::LeftX, 0.3), t0).is_empty());
        assert_eq!(
            pad.input(Input::Axis(Axis::LeftX, 0.36), t0),
            vec![Cmd::Move(Dir::Right)]
        );
        // back under the dead zone but above 80% of it: still held, no new move
        assert!(pad.input(Input::Axis(Axis::LeftX, 0.3), t0).is_empty());
        assert!(pad.ticking());
        assert!(pad.input(Input::Axis(Axis::LeftX, 0.1), t0).is_empty());
        assert!(!pad.ticking());
        // y grows down
        assert_eq!(
            pad.input(Input::Axis(Axis::LeftY, -0.9), t0),
            vec![Cmd::Move(Dir::Up)]
        );
        // the longer axis wins
        assert_eq!(
            pad.input(Input::Axis(Axis::LeftX, -0.95), t0),
            vec![Cmd::Move(Dir::Left)]
        );
    }

    #[test]
    fn buttons_map_to_commands() {
        let t0 = Instant::now();
        let mut pad = Pad::default();
        for (b, c) in [
            (Button::A, Cmd::A),
            (Button::B, Cmd::B),
            (Button::X, Cmd::X),
            (Button::Y, Cmd::Y),
            (Button::LB, Cmd::Tab(-1)),
            (Button::RB, Cmd::Tab(1)),
            (Button::LT, Cmd::Step(-1)),
            (Button::RT, Cmd::Step(1)),
        ] {
            assert_eq!(pad.input(Input::Pressed(b), t0), vec![c]);
            pad.input(Input::Released(b), t0);
        }
        // A held doesn't repeat
        pad.input(Input::Pressed(Button::A), t0);
        assert!(pad.input(Input::Pressed(Button::A), t0).is_empty());
    }

    #[test]
    fn menu_alone_is_options_and_view_plus_menu_is_not() {
        let t0 = Instant::now();
        let mut pad = Pad::default();
        assert!(pad.input(Input::Pressed(Button::Menu), t0).is_empty());
        assert_eq!(pad.input(Input::Released(Button::Menu), t0), vec![Cmd::Menu]);
        // View first
        pad.input(Input::Pressed(Button::View), t0);
        pad.input(Input::Pressed(Button::Menu), t0);
        pad.input(Input::Released(Button::View), t0);
        assert!(pad.input(Input::Released(Button::Menu), t0).is_empty());
        // Menu first, View during it
        pad.input(Input::Pressed(Button::Menu), t0);
        pad.input(Input::Pressed(Button::View), t0);
        assert!(pad.input(Input::Released(Button::Menu), t0).is_empty());
    }

    #[test]
    fn triggers_from_axes_step_and_repeat() {
        let t0 = Instant::now();
        let mut pad = Pad::default();
        assert!(pad.input(Input::Axis(Axis::RT, 0.4), t0).is_empty());
        assert_eq!(pad.input(Input::Axis(Axis::RT, 0.8), t0), vec![Cmd::Step(1)]);
        // gilrs also sends the button: no second step
        assert!(pad.input(Input::Pressed(Button::RT), t0).is_empty());
        assert_eq!(
            run(&mut pad, t0, 0, 450),
            vec![(350, Cmd::Step(1)), (440, Cmd::Step(1))]
        );
        assert!(pad.input(Input::Axis(Axis::RT, 0.4), ms(t0, 451)).is_empty());
        assert!(pad.input(Input::Axis(Axis::RT, 0.1), ms(t0, 452)).is_empty());
        assert!(!pad.ticking());
    }

    #[test]
    fn right_stick_scrolls_by_time() {
        let t0 = Instant::now();
        let mut pad = Pad::default();
        pad.input(Input::Axis(Axis::RightY, 1.), t0);
        let total: f32 = run(&mut pad, t0, 5, 1000)
            .into_iter()
            .map(|(_, c)| match c {
                Cmd::Scroll(px) => px,
                _ => 0.,
            })
            .sum();
        assert!((total - SCROLL_SPEED).abs() < 1., "{total}");
        pad.input(Input::Axis(Axis::RightY, 0.2), t0);
        assert!(!pad.ticking());
    }

    #[test]
    fn hold_fills_in_a_second_and_fires_once() {
        let t0 = Instant::now();
        let id = Id::from("reboot");
        let mut pad = Pad::default();
        pad.set_focus(Some(id.clone()));
        assert_eq!(pad.input(Input::Pressed(Button::A), t0), vec![Cmd::A]);
        pad.apply(Event::Hold(id.clone()), t0);
        let mut fired = Vec::new();
        for (from, at, ring) in [(0, 40, 0.), (45, 45, 1. / 24.), (50, 500, 0.5)] {
            fired.extend(run(&mut pad, t0, from, at));
            assert_eq!(pad.hold_progress_at(&id, ms(t0, at)), Some(ring), "{at}");
        }
        fired.extend(run(&mut pad, t0, 505, 1200));
        assert_eq!(fired, vec![(1000, Cmd::HoldDone(id.clone()))]);
        assert!(pad.hold_done(&id));
        assert!(
            !pad.ticking(),
            "a full ring waits for A to be let go without ticking"
        );
        pad.input(Input::Released(Button::A), ms(t0, 1300));
        assert_eq!(pad.hold_progress(&id), None);
    }

    /// After a stall the release may still be waiting to be heard: a tap is not a held A.
    #[test]
    fn a_stall_is_not_a_held_a() {
        let t0 = Instant::now();
        let id = Id::from("off");
        let mut pad = Pad::default();
        pad.set_focus(Some(id.clone()));
        pad.input(Input::Pressed(Button::A), t0);
        pad.apply(Event::Hold(id.clone()), t0);
        assert!(pad.tick(ms(t0, 5000)).is_empty());
        assert!(pad.tick(ms(t0, 10_000)).is_empty());
        assert!(!pad.hold_done(&id));
    }

    #[test]
    fn hold_let_go_early_drains_in_four_steps() {
        let t0 = Instant::now();
        let id = Id::from("off");
        let mut pad = Pad::default();
        pad.set_focus(Some(id.clone()));
        pad.input(Input::Pressed(Button::A), t0);
        pad.apply(Event::Hold(id.clone()), t0);
        assert!(run(&mut pad, t0, 0, 500).is_empty());
        pad.input(Input::Released(Button::A), ms(t0, 500));
        let p: Vec<f32> = [500, 545, 590, 630, 680]
            .iter()
            .map(|t| pad.hold_progress_at(&id, ms(t0, *t)).unwrap_or(-1.))
            .collect();
        assert_eq!(p, vec![12. / 24., 9. / 24., 6. / 24., 3. / 24., 0.]);
        assert!(run(&mut pad, t0, 500, 800).is_empty(), "nothing runs");
        assert_eq!(pad.hold_progress(&id), None);
    }

    #[test]
    fn a_tap_never_starts_a_hold_and_moving_focus_cancels_it() {
        let t0 = Instant::now();
        let id = Id::from("off");
        let mut pad = Pad::default();
        pad.set_focus(Some(id.clone()));
        pad.input(Input::Pressed(Button::A), t0);
        pad.input(Input::Released(Button::A), t0);
        pad.apply(Event::Hold(id.clone()), t0);
        assert_eq!(pad.hold_progress(&id), None);
        pad.input(Input::Pressed(Button::A), t0);
        pad.apply(Event::Hold(id.clone()), t0);
        pad.apply(Event::Focus(Some(Id::from("other"))), t0);
        assert_eq!(pad.hold_progress(&id), None);
    }

    #[test]
    fn kinds_from_ids() {
        assert_eq!(Kind::from_ids(0x045e, 0x028e), Kind::X360);
        assert_eq!(Kind::from_ids(0x045e, 0x0b12), Kind::One);
        assert_eq!(Kind::from_ids(0x28de, 0x11ff), Kind::X360);
    }
}
