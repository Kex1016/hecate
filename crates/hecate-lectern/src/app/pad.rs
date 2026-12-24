//! Lectern by pad (the LecternPad boards): the page is the screen, a strip of hints along the
//! bottom hides after 3 s without input and comes back on any button. The pad reaches Lectern
//! through the shell (`haiiro_iced::pad::route`), as it does Satchel and Scry.

use std::time::{Duration, Instant};

use haiiro_iced::pad::{Cmd, DEAD_ZONE, Dir, Kind};

use super::keys::{Arrow, Command, Tab, To};

/// The hints hide after this long without input.
const HINTS_FOR: Duration = Duration::from_secs(3);
/// The right stick at full travel moves the page this many logical pixels a second.
const SPEED: f32 = 1400.;

/// What lies over the page.
#[derive(Debug, Clone, PartialEq)]
pub enum Pane {
    /// The contents, the pages, the notes and what was found.
    Contents,
    Actions(usize),
    /// Going to a page: its digits, and which one the pad is on.
    Digits(Vec<u8>, usize),
    /// The links on screen, and which one the pad is on.
    Links(usize),
}

#[derive(Debug, Default)]
pub struct PadState {
    /// The pad in use, in gamepad mode with Lectern's window in front.
    pub on: Option<Kind>,
    pub pane: Option<Pane>,
    stick: (f32, f32),
    last: Option<Instant>,
    moved: Option<Instant>,
}

impl PadState {
    pub fn touched(&mut self) {
        self.last = Some(Instant::now());
    }

    pub fn hints_shown(&self) -> bool {
        self.pane.is_some() || self.last.is_some_and(|t| t.elapsed() < HINTS_FOR)
    }

    /// Whether time changes anything: the stick is held, or the hints are to go.
    pub fn ticking(&self) -> Option<Duration> {
        self.on?;
        if self.is_moving() {
            return Some(Duration::from_millis(16));
        }
        (self.pane.is_none() && self.hints_shown()).then_some(Duration::from_millis(250))
    }

    pub fn stick(&mut self, x: f32, y: f32) {
        self.stick = (x, y);
        self.touched();
        if self.is_moving() {
            self.moved.get_or_insert_with(Instant::now);
        } else {
            self.moved = None;
        }
    }

    fn is_moving(&self) -> bool {
        self.on.is_some() && self.stick.0.hypot(self.stick.1) > DEAD_ZONE
    }

    /// How far the page goes since the last tick.
    pub fn tick(&mut self) -> Option<(f32, f32)> {
        if !self.is_moving() {
            return None;
        }
        self.touched();
        let now = Instant::now();
        let since = self.moved.replace(now).unwrap_or(now);
        let time = now.duration_since(since).as_secs_f32().min(0.1);
        // past the dead zone it begins at nothing, so that small moves are small
        let far = |v: f32| v.signum() * (v.abs() - DEAD_ZONE).max(0.) / (1. - DEAD_ZONE) * SPEED * time;
        Some((far(self.stick.0), far(self.stick.1)))
    }

    pub fn off(&mut self) {
        *self = PadState::default();
    }
}

/// What a button does on the page itself. The others open a pane.
pub fn on_page(cmd: &Cmd) -> Option<Command> {
    use Command as C;
    Some(match cmd {
        Cmd::Move(Dir::Up) => C::Scroll(-2.),
        Cmd::Move(Dir::Down) => C::Scroll(2.),
        Cmd::Move(Dir::Left) => C::Pan(-1.),
        Cmd::Move(Dir::Right) => C::Pan(1.),
        Cmd::Tab(way) => C::Turn(i32::from(*way)),
        Cmd::Step(way) => C::Zoom(i32::from(*way)),
        Cmd::B => C::Close,
        Cmd::Menu => C::Fullscreen,
        _ => return None,
    })
}

/// In the lists of the contents window.
pub fn in_contents(cmd: &Cmd) -> Option<Command> {
    use Command as C;
    Some(match cmd {
        Cmd::Move(Dir::Up) => C::Arrow(Arrow::By(-1)),
        Cmd::Move(Dir::Down) => C::Arrow(Arrow::By(1)),
        Cmd::Move(Dir::Left) => C::Unfold(false),
        Cmd::Move(Dir::Right) => C::Unfold(true),
        Cmd::A => C::Go { stay: false },
        _ => return None,
    })
}

/// In a form.
pub fn in_form(cmd: &Cmd) -> Option<Command> {
    use Command as C;
    Some(match cmd {
        Cmd::Move(Dir::Up | Dir::Left) => C::Field(-1),
        Cmd::Move(Dir::Down | Dir::Right) => C::Field(1),
        Cmd::A => C::Pick,
        Cmd::X => C::Save,
        Cmd::B => C::Escape,
        _ => return None,
    })
}

/// A line of the actions menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Page,
    Find,
    Pairs,
    Fit,
    Dark,
    Turn,
    Fill,
    Save,
    Print,
    Next,
    Facts,
}

impl Act {
    pub fn words(self) -> &'static str {
        match self {
            Act::Page => "go to a page",
            Act::Find => "find",
            Act::Pairs => "two pages side by side",
            Act::Fit => "fit",
            Act::Dark => "dark pages",
            Act::Turn => "turn the page a quarter",
            Act::Fill => "fill in the form",
            Act::Save => "save a copy",
            Act::Print => "print",
            Act::Next => "the next open file",
            Act::Facts => "everything about it",
        }
    }

    /// Whether it changes a setting, and the menu stays.
    pub fn stays(self) -> bool {
        matches!(self, Act::Pairs | Act::Fit | Act::Dark | Act::Turn)
    }

    pub fn command(self, fits_width: bool) -> Option<Command> {
        use Command as C;
        Some(match self {
            Act::Page => return None,
            Act::Find => C::Find,
            Act::Pairs => C::Pairs,
            Act::Fit => C::Fit(if fits_width { To::Page } else { To::Width }),
            Act::Dark => C::Dark,
            Act::Turn => C::Rotate(1),
            Act::Fill => C::Fill,
            Act::Save => C::Save,
            Act::Print => C::Print,
            Act::Next => C::File(1),
            Act::Facts => C::Facts,
        })
    }
}

/// The digits of a page number, as many as the last page has.
pub fn digits(page: u32, count: u32) -> Vec<u8> {
    let width = count.max(1).to_string().len();
    format!("{page:0width$}").bytes().map(|b| b - b'0').collect()
}

/// The page that the digits name, if there is one (counted from 1).
pub fn named(digits: &[u8], count: u32) -> Option<u32> {
    let page = digits
        .iter()
        .fold(0u32, |n, d| n.saturating_mul(10).saturating_add(u32::from(*d)));
    (1..=count).contains(&page).then_some(page)
}

/// The next list of the contents window.
pub fn next_tab(tab: Tab, way: i8, found: bool) -> Tab {
    let mut all = vec![Tab::Contents, Tab::Pages, Tab::Notes];
    all.extend(found.then_some(Tab::Found));
    let at = all.iter().position(|t| *t == tab).unwrap_or(0) as i32;
    all[(at + i32::from(way)).rem_euclid(all.len() as i32) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_name_a_page_that_is_there() {
        assert_eq!(digits(48, 312), [0, 4, 8]);
        assert_eq!(digits(1, 9), [1]);
        assert_eq!(named(&[1, 6, 9], 312), Some(169));
        assert_eq!(named(&[3, 1, 3], 312), None);
        assert_eq!(named(&[0, 0, 0], 312), None);
    }

    #[test]
    fn the_stick_moves_the_page_only_past_its_dead_zone_and_only_while_the_pad_is_ours() {
        let mut pad = PadState::default();
        pad.stick(1., 0.);
        assert_eq!((pad.tick(), pad.ticking()), (None, None));
        pad.on = Some(Kind::default());
        pad.stick(0.05, 0.05);
        assert_eq!(pad.tick(), None);
        pad.stick(1., 0.);
        std::thread::sleep(Duration::from_millis(5));
        let (x, y) = pad.tick().unwrap();
        assert!(x > 0. && y == 0.);
        pad.off();
        assert!(!pad.hints_shown());
    }

    #[test]
    fn lists_go_around() {
        assert_eq!(next_tab(Tab::Contents, -1, false), Tab::Notes);
        assert_eq!(next_tab(Tab::Notes, 1, true), Tab::Found);
        assert_eq!(next_tab(Tab::Found, 1, true), Tab::Contents);
    }
}
