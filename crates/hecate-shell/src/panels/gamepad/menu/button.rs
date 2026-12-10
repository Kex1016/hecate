//! The shell button and its chords (plan parts 7 and 8): View and Menu pressed within 100 ms of
//! each other are the shell button (Guide instead with `gamepad.button = "guide"`). Released
//! within 250 ms it is a tap, held longer a hold (the square menu); a third button pressed while
//! it is down fires the chord bound to it in `gamepad.binds`.
//!
//! [`ShellButton`] is pure: it takes pad button events with their time and returns what they
//! mean. A View or Menu press alone is held back until its partner comes, it is released, or
//! 100 ms pass, and only then passed on ([`Out::Pass`]), so the kit never acts on a press that
//! turns out to be half of the shell button. Everything the shell button and its chords used,
//! releases included, is swallowed.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// The wait for the partner button.
pub const PAIR: Duration = Duration::from_millis(100);
/// Released before this: a tap. Held this long: a hold.
pub const HOLD: Duration = Duration::from_millis(250);

/// A pad button, by its Xbox name. The D-pad (and the left stick past the dead zone, when the
/// reader folds it in) are the four directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Button {
    A,
    B,
    X,
    Y,
    LB,
    RB,
    LT,
    RT,
    /// Back on a 360.
    View,
    /// Start on a 360.
    Menu,
    Guide,
    LS,
    RS,
    Up,
    Down,
    Left,
    Right,
}

impl Button {
    pub const ALL: [Button; 17] = [
        Button::A,
        Button::B,
        Button::X,
        Button::Y,
        Button::LB,
        Button::RB,
        Button::LT,
        Button::RT,
        Button::View,
        Button::Menu,
        Button::Guide,
        Button::LS,
        Button::RS,
        Button::Up,
        Button::Down,
        Button::Left,
        Button::Right,
    ];

    /// The name `gamepad.binds` uses.
    pub fn name(self) -> &'static str {
        match self {
            Button::A => "A",
            Button::B => "B",
            Button::X => "X",
            Button::Y => "Y",
            Button::LB => "LB",
            Button::RB => "RB",
            Button::LT => "LT",
            Button::RT => "RT",
            Button::View => "View",
            Button::Menu => "Menu",
            Button::Guide => "Guide",
            Button::LS => "LS",
            Button::RS => "RS",
            Button::Up => "Up",
            Button::Down => "Down",
            Button::Left => "Left",
            Button::Right => "Right",
        }
    }

    /// A name from `gamepad.binds`, any case; a 360's Back and Start are View and Menu.
    pub fn parse(name: &str) -> Option<Button> {
        let n = name.trim().to_ascii_lowercase();
        match n.as_str() {
            "back" | "select" => return Some(Button::View),
            "start" => return Some(Button::Menu),
            "xbox" | "home" => return Some(Button::Guide),
            _ => {}
        }
        Button::ALL
            .into_iter()
            .find(|b| b.name().eq_ignore_ascii_case(&n))
    }

    pub fn is_direction(self) -> bool {
        matches!(self, Button::Up | Button::Down | Button::Left | Button::Right)
    }
}

/// A button going down or up on one pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PadEvent {
    pub pad: u32,
    pub button: Button,
    pub pressed: bool,
}

/// Where the stick or D-pad points while the shell button is held (the square menu's cells).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
    UpLeft,
    UpRight,
    DownLeft,
    DownRight,
    Centre,
}

impl Dir {
    /// From the directions held now.
    pub fn of(held: &BTreeSet<Button>) -> Dir {
        let up = held.contains(&Button::Up) && !held.contains(&Button::Down);
        let down = held.contains(&Button::Down) && !held.contains(&Button::Up);
        let left = held.contains(&Button::Left) && !held.contains(&Button::Right);
        let right = held.contains(&Button::Right) && !held.contains(&Button::Left);
        match (up, down, left, right) {
            (true, _, true, _) => Dir::UpLeft,
            (true, _, _, true) => Dir::UpRight,
            (_, true, true, _) => Dir::DownLeft,
            (_, true, _, true) => Dir::DownRight,
            (true, ..) => Dir::Up,
            (_, true, ..) => Dir::Down,
            (_, _, true, _) => Dir::Left,
            (_, _, _, true) => Dir::Right,
            _ => Dir::Centre,
        }
    }
}

/// What a pad event (or the passing time) means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Out {
    /// Not the shell button's: for the kit (gamepad mode) or nobody.
    Pass(PadEvent),
    /// The shell button, released within [`HOLD`] with no chord.
    Tap { pad: u32 },
    /// The shell button held [`HOLD`] with no chord: the square menu opens.
    HoldStart { pad: u32 },
    /// Where it points now, while held.
    HoldMove { pad: u32, dir: Dir },
    /// The shell button released after a hold.
    HoldEnd { pad: u32 },
    /// A chord: the action bound to it in `gamepad.binds`.
    Chord { pad: u32, action: String },
}

/// Which button is the shell button (`gamepad.button`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Which {
    #[default]
    ViewMenu,
    Guide,
}

impl Which {
    pub fn parse(s: &str) -> Which {
        if s.trim().eq_ignore_ascii_case("guide") {
            Which::Guide
        } else {
            Which::ViewMenu
        }
    }

    fn part(self, b: Button) -> bool {
        match self {
            Which::ViewMenu => matches!(b, Button::View | Button::Menu),
            Which::Guide => b == Button::Guide,
        }
    }
}

/// `gamepad.binds`, keyed by the buttons pressed with the shell button ("View+Menu" alone is
/// the empty set: the tap's action over a game).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Binds {
    pub chords: BTreeMap<BTreeSet<Button>, String>,
    /// Keys that could not be read, for a warning.
    pub bad: Vec<String>,
}

impl Binds {
    /// A key names the shell button ("View+Menu", or "Guide") and any other buttons. A key
    /// without the shell button, or with a name nobody knows, goes to `bad`.
    pub fn parse(binds: &BTreeMap<String, String>) -> Binds {
        let mut out = Binds::default();
        for (key, action) in binds {
            match chord_of(key) {
                Some(extra) => {
                    out.chords.insert(extra, action.trim().to_owned());
                }
                None => out.bad.push(key.clone()),
            }
        }
        out
    }

    /// The action of the shell button alone ("menu" unless rebound).
    pub fn tap(&self) -> Option<&str> {
        self.chords.get(&BTreeSet::new()).map(String::as_str)
    }

    /// The chord in which `b` is the shell button's partner, as written in `binds`.
    pub fn key_of(extra: &BTreeSet<Button>) -> String {
        let mut s = String::from("View+Menu");
        for b in extra {
            s.push('+');
            s.push_str(b.name());
        }
        s
    }
}

/// The buttons pressed with the shell button, from a bind key. `None` when the key doesn't name
/// the shell button (View and Menu, or Guide) or names an unknown button.
pub fn chord_of(key: &str) -> Option<BTreeSet<Button>> {
    let mut set = BTreeSet::new();
    for part in key.split('+') {
        set.insert(Button::parse(part)?);
    }
    let pair = set.contains(&Button::View) && set.contains(&Button::Menu);
    let guide = set.contains(&Button::Guide);
    if !(pair || guide) {
        return None;
    }
    set.remove(&Button::View);
    set.remove(&Button::Menu);
    set.remove(&Button::Guide);
    Some(set)
}

#[derive(Debug, Clone, Default)]
struct Shell {
    since: Option<Instant>,
    held: bool,
    chorded: bool,
    /// The buttons pressed while it was down (not the shell button's own).
    extra: BTreeSet<Button>,
}

#[derive(Debug, Clone, Default)]
struct PadState {
    down: BTreeSet<Button>,
    /// A lone View or Menu press waiting [`PAIR`] for its partner.
    pending: Option<(Button, Instant)>,
    shell: Option<Shell>,
    /// Releases to swallow: the shell button's and its chords' buttons, after it ended.
    swallow: BTreeSet<Button>,
}

/// The recognizer, one state per pad.
#[derive(Debug, Default)]
pub struct ShellButton {
    pub which: Which,
    pub binds: Binds,
    pads: BTreeMap<u32, PadState>,
}

impl ShellButton {
    pub fn new(which: Which, binds: Binds) -> ShellButton {
        ShellButton {
            which,
            binds,
            pads: BTreeMap::new(),
        }
    }

    /// Whether the shell button is down on any pad now.
    pub fn active(&self) -> bool {
        self.pads.values().any(|p| p.shell.is_some())
    }

    /// Whether any button is down on any pad. The menu takes its grab only once this is false:
    /// the kernel doesn't resync other readers when a grab ends, so a button held across the
    /// grab would stay down for the game (the shell button's second release above all).
    pub fn any_down(&self) -> bool {
        self.pads.values().any(|p| !p.down.is_empty())
    }

    /// Forget a pad (unplugged): nothing it started fires later.
    pub fn forget(&mut self, pad: u32) {
        self.pads.remove(&pad);
    }

    /// Forget every pad's state: after the shell grabbed the pads (the presses made during the
    /// grab never reach here) or a config change.
    pub fn reset(&mut self) {
        self.pads.clear();
    }

    /// When [`ShellButton::tick`] next has something to do.
    pub fn deadline(&self) -> Option<Instant> {
        self.pads
            .values()
            .filter_map(|p| {
                let pend = p.pending.map(|(_, t)| t + PAIR);
                let hold = p
                    .shell
                    .as_ref()
                    .filter(|s| !s.held && !s.chorded)
                    .and_then(|s| s.since)
                    .map(|t| t + HOLD);
                match (pend, hold) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                }
            })
            .min()
    }

    /// What the passing time means: lone presses whose wait ran out, holds.
    pub fn tick(&mut self, now: Instant) -> Vec<Out> {
        let mut out = Vec::new();
        for (&pad, p) in &mut self.pads {
            if let Some((b, t)) = p.pending
                && now >= t + PAIR
            {
                p.pending = None;
                out.push(Out::Pass(PadEvent {
                    pad,
                    button: b,
                    pressed: true,
                }));
            }
            if let Some(s) = &mut p.shell
                && let Some(t) = s.since
                && !s.held
                && !s.chorded
                && now >= t + HOLD
            {
                s.held = true;
                out.push(Out::HoldStart { pad });
                let dir = Dir::of(&p.down);
                if dir != Dir::Centre {
                    out.push(Out::HoldMove { pad, dir });
                }
            }
        }
        out
    }

    /// One pad event at `now`.
    pub fn feed(&mut self, ev: PadEvent, now: Instant) -> Vec<Out> {
        let mut out = self.tick(now);
        let which = self.which;
        let p = self.pads.entry(ev.pad).or_default();
        // Repeats of a held button (or a release of one never seen) change nothing.
        if ev.pressed == p.down.contains(&ev.button) {
            return out;
        }
        if ev.pressed {
            p.down.insert(ev.button);
        } else {
            p.down.remove(&ev.button);
        }
        let pad = ev.pad;

        if !ev.pressed && p.swallow.remove(&ev.button) {
            return out;
        }

        // The shell button is down.
        if let Some(s) = &mut p.shell {
            if which.part(ev.button) {
                if !ev.pressed {
                    // The first of its buttons up ends it.
                    if s.held {
                        out.push(Out::HoldEnd { pad });
                    } else if !s.chorded {
                        out.push(Out::Tap { pad });
                    }
                    p.swallow
                        .extend(p.down.iter().copied().filter(|b| which.part(*b)));
                    p.swallow
                        .extend(s.extra.iter().copied().filter(|b| p.down.contains(b)));
                    p.shell = None;
                }
                return out;
            }
            if ev.pressed {
                s.extra.insert(ev.button);
                let now_extra: BTreeSet<Button> =
                    p.down.iter().copied().filter(|b| !which.part(*b)).collect();
                if s.held && ev.button.is_direction() {
                    out.push(Out::HoldMove {
                        pad,
                        dir: Dir::of(&p.down),
                    });
                } else if let Some(action) = self.binds.chords.get(&now_extra) {
                    s.chorded = true;
                    out.push(Out::Chord {
                        pad,
                        action: action.clone(),
                    });
                }
            } else if s.held && ev.button.is_direction() {
                out.push(Out::HoldMove {
                    pad,
                    dir: Dir::of(&p.down),
                });
            }
            return out;
        }

        // A lone View or Menu waits for its partner.
        if let Some((b, _)) = p.pending {
            if ev.pressed && which.part(ev.button) && ev.button != b {
                p.pending = None;
                p.shell = Some(Shell {
                    since: Some(now),
                    ..Shell::default()
                });
                return out;
            }
            p.pending = None;
            out.push(Out::Pass(PadEvent {
                pad,
                button: b,
                pressed: true,
            }));
            // then this event, as below
        }

        if ev.pressed && which.part(ev.button) {
            match which {
                Which::Guide => {
                    p.shell = Some(Shell {
                        since: Some(now),
                        ..Shell::default()
                    });
                    return out;
                }
                Which::ViewMenu => {
                    // Its partner was already down longer than the wait: not the shell button.
                    let partner_down = p.down.iter().any(|b| *b != ev.button && which.part(*b));
                    if !partner_down {
                        p.pending = Some((ev.button, now));
                        return out;
                    }
                }
            }
        }
        out.push(Out::Pass(ev));
        out
    }
}
