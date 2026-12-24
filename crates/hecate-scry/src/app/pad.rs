//! Scry by pad (the ScryPad board): the picture is the screen, a strip of hints along the
//! bottom hides after 3 s without input and comes back on any button.
//!
//! The pad reaches Scry through the shell's pad route (`haiiro_iced::pad::route`, portal plan
//! J1): in gamepad mode, with Scry's window focused, the shell forwards the kit's commands
//! (`Message::Route`) and the right stick's position for panning; the kit's commands become
//! Scry's own [`Command`]s here. Apps never open the pads (the shell's owner check would call
//! them games). Raw input (`Message::Pad`, through the kit's [`pad::Pad`] here) is what the
//! headless harness feeds (`--script pad:RB,...`).

use std::time::{Duration, Instant};

use haiiro_iced::pad::{self, Axis, Cmd, Dir, Input};

use super::keys::{Arrow, Command};

/// The hints hide after this long without pad input.
pub const HINTS_FOR: Duration = Duration::from_secs(3);
/// Right stick at full travel pans this many logical pixels a second.
pub const PAN_SPEED: f32 = 1400.;

/// What the screen shows, for the mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Context {
    /// A still (or an animation, a picture mpv draws).
    Picture,
    /// A video or audio file.
    Media,
    Grid,
    /// A font file.
    Font,
}

/// The pad's state beyond the kit's: the right stick (pan) and when input last came.
#[derive(Debug, Clone)]
pub struct PadState {
    pub pad: pad::Pad,
    pub right: (f32, f32),
    pub last: Option<Instant>,
    /// Since the last pan tick.
    pub panned_at: Option<Instant>,
}

impl Default for PadState {
    fn default() -> Self {
        PadState {
            pad: pad::Pad::new(pad::Kind::default()),
            right: (0., 0.),
            last: None,
            panned_at: None,
        }
    }
}

impl PadState {
    /// Whether the hint strip shows.
    pub fn hints_shown(&self, now: Instant) -> bool {
        self.last.is_some_and(|t| now.duration_since(t) < HINTS_FOR)
    }

    /// Feed one raw event; returns the kit's commands.
    pub fn input(&mut self, input: Input, now: Instant) -> Vec<Cmd> {
        self.last = Some(now);
        if let Input::Axis(a, v) = input {
            match a {
                Axis::RightX => self.right.0 = v,
                Axis::RightY => self.right.1 = v,
                _ => {}
            }
            if matches!(a, Axis::RightX | Axis::RightY) {
                self.panned_at.get_or_insert(now);
                // The right stick pans here, not the kit's scroll.
                return Vec::new();
            }
        }
        self.pad.input(input, now)
    }

    /// Whether something is held that needs ticks (repeat, pan).
    pub fn ticking(&self) -> bool {
        self.pad.ticking() || self.panning()
    }

    fn panning(&self) -> bool {
        self.right.0.abs() > pad::DEAD_ZONE || self.right.1.abs() > pad::DEAD_ZONE
    }

    /// A tick: the kit's repeats, and how far to pan since the last tick.
    pub fn tick(&mut self, now: Instant) -> (Vec<Cmd>, Option<(f32, f32)>) {
        let cmds = self.pad.tick(now);
        let pan = if self.panning() {
            let since = self.panned_at.replace(now).unwrap_or(now);
            let dt = now.duration_since(since).as_secs_f32().min(0.1);
            let f = |v: f32| {
                if v.abs() <= pad::DEAD_ZONE {
                    0.
                } else {
                    // Past the dead zone, scaled from 0 so small moves are fine.
                    v.signum() * (v.abs() - pad::DEAD_ZONE) / (1. - pad::DEAD_ZONE)
                }
            };
            // Moving the stick right shows more of the right: the picture moves left.
            Some((
                -f(self.right.0) * PAN_SPEED * dt,
                -f(self.right.1) * PAN_SPEED * dt,
            ))
        } else {
            self.panned_at = None;
            None
        };
        (cmds, pan)
    }
}

/// What a kit command does in this context. `None`: nothing.
pub fn command(ctx: Context, cmd: &Cmd) -> Vec<Command> {
    use Command as C;
    match (ctx, cmd) {
        (Context::Grid, Cmd::Move(d)) => vec![C::Arrow(match d {
            Dir::Left => Arrow::By(-1),
            Dir::Right => Arrow::By(1),
            Dir::Up => Arrow::Up,
            Dir::Down => Arrow::Down,
        })],
        (Context::Grid, Cmd::A) => vec![C::Open],
        (Context::Grid, Cmd::B) | (Context::Grid, Cmd::Y) => vec![C::Gallery],
        (Context::Grid, Cmd::X) => vec![C::Toggle],
        (Context::Grid, Cmd::Tab(t)) => vec![C::Arrow(if *t < 0 { Arrow::PageUp } else { Arrow::PageDown })],
        (Context::Grid, Cmd::Step(s)) => vec![C::Size(*s as i32)],
        (Context::Grid, Cmd::Menu) => vec![C::Slideshow],

        (_, Cmd::Tab(t)) => vec![C::Arrow(Arrow::By(*t as i64))],
        (_, Cmd::B) => vec![C::Quit],
        (_, Cmd::X) => vec![C::Info],
        (_, Cmd::Y) => vec![C::Gallery],
        (_, Cmd::Menu) => vec![C::Fullscreen],

        (Context::Picture, Cmd::A) => vec![C::Play],
        (Context::Picture, Cmd::Step(s)) => vec![C::Zoom(*s as i32)],
        (Context::Picture, Cmd::Move(Dir::Left)) => vec![C::Arrow(Arrow::By(-1))],
        (Context::Picture, Cmd::Move(Dir::Right)) => vec![C::Arrow(Arrow::By(1))],
        (Context::Picture, Cmd::Move(Dir::Up)) => vec![C::Rotate(-1)],
        (Context::Picture, Cmd::Move(Dir::Down)) => vec![C::Rotate(1)],

        (Context::Font, Cmd::A) => vec![C::Glyphs],
        (Context::Font, Cmd::Step(s)) => vec![C::Zoom(*s as i32)],
        (Context::Font, Cmd::Move(d)) => vec![C::Arrow(match d {
            Dir::Left => Arrow::By(-1),
            Dir::Right => Arrow::By(1),
            Dir::Up => Arrow::Up,
            Dir::Down => Arrow::Down,
        })],

        (Context::Media, Cmd::A) => vec![C::Pause],
        (Context::Media, Cmd::Step(s)) => vec![C::Seek {
            seconds: 10. * *s as f64,
            absolute: false,
        }],
        (Context::Media, Cmd::Move(Dir::Left)) => vec![C::Seek {
            seconds: -5.,
            absolute: false,
        }],
        (Context::Media, Cmd::Move(Dir::Right)) => vec![C::Seek {
            seconds: 5.,
            absolute: false,
        }],
        (Context::Media, Cmd::Move(Dir::Up)) => vec![C::Volume(5.)],
        (Context::Media, Cmd::Move(Dir::Down)) => vec![C::Volume(-5.)],
        _ => Vec::new(),
    }
}

/// The hint strip's words for this context (the ScryPad board's).
pub fn actions(ctx: Context, a_word: &str) -> pad::Actions {
    match ctx {
        Context::Grid => pad::Actions::new()
            .moves("move")
            .tabs("page")
            .triggers("size")
            .a("open")
            .x("select")
            .b("back"),
        Context::Picture => pad::Actions::new()
            .tabs("previous, next")
            .triggers("zoom")
            .a(a_word)
            .x("about it")
            .y("gallery")
            .b("close"),
        Context::Font => pad::Actions::new()
            .tabs("previous, next")
            .triggers("size")
            .moves("previous, next, page")
            .a("every glyph")
            .x("about it")
            .y("gallery")
            .b("close"),
        Context::Media => pad::Actions::new()
            .tabs("previous, next")
            .triggers("10 s")
            .moves("5 s, volume")
            .a(a_word)
            .x("about it")
            .y("gallery")
            .b("close"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haiiro_iced::pad::Button;

    #[test]
    fn bumpers_flip_through_the_folder_and_triggers_zoom() {
        let mut p = PadState::default();
        let t = Instant::now();
        let cmds = p.input(Input::Pressed(Button::RB), t);
        let ours: Vec<Command> = cmds.iter().flat_map(|c| command(Context::Picture, c)).collect();
        assert_eq!(ours, [Command::Arrow(Arrow::By(1))]);
        let cmds = p.input(Input::Axis(Axis::RT, 1.0), t);
        let ours: Vec<Command> = cmds.iter().flat_map(|c| command(Context::Picture, c)).collect();
        assert_eq!(ours, [Command::Zoom(1)]);
        assert!(p.hints_shown(t + Duration::from_secs(2)));
        assert!(!p.hints_shown(t + Duration::from_secs(4)));
    }

    #[test]
    fn a_plays_media_and_b_closes() {
        assert_eq!(command(Context::Media, &Cmd::A), [Command::Pause]);
        assert_eq!(command(Context::Picture, &Cmd::B), [Command::Quit]);
        assert_eq!(command(Context::Grid, &Cmd::B), [Command::Gallery]);
        assert_eq!(command(Context::Grid, &Cmd::A), [Command::Open]);
    }

    #[test]
    fn a_font_is_sized_paged_and_shown_whole() {
        assert_eq!(command(Context::Font, &Cmd::Step(1)), [Command::Zoom(1)]);
        assert_eq!(command(Context::Font, &Cmd::A), [Command::Glyphs]);
        assert_eq!(
            command(Context::Font, &Cmd::Move(Dir::Down)),
            [Command::Arrow(Arrow::Down)]
        );
        assert_eq!(
            command(Context::Font, &Cmd::Move(Dir::Left)),
            [Command::Arrow(Arrow::By(-1))]
        );
        assert_eq!(command(Context::Font, &Cmd::B), [Command::Quit]);
    }

    #[test]
    fn the_right_stick_pans() {
        let mut p = PadState::default();
        let t = Instant::now();
        assert!(p.input(Input::Axis(Axis::RightX, 1.0), t).is_empty());
        assert!(p.ticking());
        let (_, pan) = p.tick(t + Duration::from_millis(50));
        let (dx, dy) = pan.unwrap();
        assert!(dx < -60. && dx > -80., "{dx}");
        assert_eq!(dy, 0.);
        p.input(Input::Axis(Axis::RightX, 0.1), t);
        assert!(!p.ticking());
    }
}
