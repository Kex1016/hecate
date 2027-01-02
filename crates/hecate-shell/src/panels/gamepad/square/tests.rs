use std::sync::Arc;

use super::*;
use crate::config::Config;

fn ctx_with(square: &[&str]) -> Ctx {
    let mut config = Config::default();
    config.gamepad.square = square.iter().map(|s| (*s).to_owned()).collect();
    Ctx::new(Arc::new(config))
}

fn ctx() -> Ctx {
    ctx_with(&[])
}

#[test]
fn cells_follow_reading_order() {
    assert_eq!(Dir::Centre.slot(), None);
    let slots: Vec<usize> = DIRS.iter().map(|d| d.slot().unwrap()).collect();
    assert_eq!(slots, (0..8).collect::<Vec<_>>());
    assert_eq!(Dir::Up.slot(), Some(0));
    assert_eq!(Dir::UpLeft.slot(), Some(7));
    assert_eq!(Dir::Up.cell(), 1);
    assert_eq!(Dir::DownRight.cell(), 8);
}

#[test]
fn stick_sectors() {
    assert_eq!(Dir::from_stick(0.1, 0.1, 0.35), Dir::Centre);
    assert_eq!(Dir::from_stick(1., 0., 0.35), Dir::Right);
    assert_eq!(Dir::from_stick(0., -1., 0.35), Dir::Up);
    assert_eq!(Dir::from_stick(0., 1., 0.35), Dir::Down);
    assert_eq!(Dir::from_stick(-1., 0., 0.35), Dir::Left);
    assert_eq!(Dir::from_stick(0.7, -0.7, 0.35), Dir::UpRight);
    assert_eq!(Dir::from_stick(-0.7, 0.7, 0.35), Dir::DownLeft);
    // 20° above right is still right, 25° is up-right
    let r = |deg: f32| Dir::from_stick(deg.to_radians().cos(), -deg.to_radians().sin(), 0.35);
    assert_eq!(r(20.), Dir::Right);
    assert_eq!(r(25.), Dir::UpRight);
    assert_eq!(r(-25.), Dir::DownRight);
}

#[test]
fn default_and_configured_cells() {
    assert_eq!(cells(&ctx()), DEFAULT.map(str::to_owned));
    let c = cells(&ctx_with(&["steam", "", "record"]));
    assert_eq!(c[0], "steam");
    assert_eq!(c[1], "quick");
    assert_eq!(c[2], "record");
    assert_eq!(c[7], "media");
    // the defaults sit where the board draws them
    let at = |d: Dir| DEFAULT[d.slot().unwrap()];
    assert_eq!(at(Dir::UpLeft), "media");
    assert_eq!(at(Dir::Left), "windows");
    assert_eq!(at(Dir::Right), "notifications");
    assert_eq!(at(Dir::DownLeft), "screenshot");
    assert_eq!(at(Dir::DownRight), "session");
}

#[test]
fn release_opens_the_pointed_cell() {
    let ctx = ctx();
    let mut s = PadSquare::dry();
    let _ = s.input(Input::Open, &ctx);
    assert!(s.open);
    assert!(!s.surfaces(&ctx).is_empty());
    let _ = s.input(Input::Point(Dir::UpRight), &ctx);
    let _ = s.input(Input::Release, &ctx);
    assert!(!s.open);
    assert_eq!(s.last_run.as_deref(), Some("quick"));
}

#[test]
fn centre_and_b_cancel() {
    let ctx = ctx();
    let mut s = PadSquare::dry();
    let _ = s.input(Input::Open, &ctx);
    let _ = s.input(Input::Point(Dir::Down), &ctx);
    let _ = s.input(Input::Point(Dir::Centre), &ctx);
    let _ = s.input(Input::Release, &ctx);
    assert_eq!(s.last_run, None);
    let _ = s.input(Input::Open, &ctx);
    let _ = s.input(Input::Point(Dir::Down), &ctx);
    let _ = s.input(Input::Cancel, &ctx);
    let _ = s.input(Input::Release, &ctx);
    assert_eq!(s.last_run, None);
    // a point or release with the square shut does nothing
    let _ = s.input(Input::Point(Dir::Left), &ctx);
    let _ = s.input(Input::Release, &ctx);
    assert_eq!(s.last_run, None);
}

#[test]
fn opening_points_at_the_centre() {
    let ctx = ctx();
    let mut s = PadSquare::dry();
    let _ = s.input(Input::Open, &ctx);
    let _ = s.input(Input::Point(Dir::Left), &ctx);
    let _ = s.input(Input::Cancel, &ctx);
    let _ = s.input(Input::Open, &ctx);
    assert_eq!(s.pointed, Dir::Centre);
}

#[test]
fn shortcuts_drive_it() {
    let ctx = ctx();
    let mut s = PadSquare::dry();
    let _ = s.shortcut("padSquareOpen", true, &ctx);
    let _ = s.shortcut("padSquareDown", true, &ctx);
    let _ = s.shortcut("padSquareRelease", true, &ctx);
    assert_eq!(s.last_run.as_deref(), Some("home"));
}

/// Every action Settings offers for a cell does something.
#[test]
fn every_offered_action_runs() {
    use crate::panels::gamepad::menu::actions::{self, Action};
    for &name in actions::NAMES.iter().filter(|n| **n != "menu") {
        let got = runs(name);
        assert!(got.is_some(), "{name}");
        // the two `actions::run` leaves to the shell menu
        assert!(
            !matches!(got, Some(Runs::Action(Action::Menu | Action::QuitGame))),
            "{name} does nothing in a cell"
        );
    }
    assert_eq!(runs("quit-game"), Some(Runs::QuitGame));
    assert_eq!(runs("record"), Some(Runs::Action(Action::Record)));
    assert_eq!(runs("volume +5"), Some(Runs::Action(Action::VolumeBy(5))));
    assert_eq!(runs("sh:true"), Some(Runs::Action(Action::Sh("true".into()))));
    assert_eq!(runs("home"), Some(Runs::Home));
    assert_eq!(runs("screenshot"), Some(Runs::Region));
    assert_eq!(runs("nonsense"), None);
}

#[test]
fn nothing_runs_under_the_lock() {
    let mut ctx = ctx();
    let mut s = PadSquare::dry();
    let _ = s.input(Input::Open, &ctx);
    let _ = s.input(Input::Point(Dir::Down), &ctx);
    ctx.locking = true;
    let _ = s.input(Input::Release, &ctx);
    assert_eq!(s.last_run, None);
    let _ = s.shortcut("padSquareOpen", true, &ctx);
    assert!(!s.open);
}
