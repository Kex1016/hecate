//! The widget and events sent by hand, in batches as a window sends them.

use haiiro_iced::iced::advanced::input_method;
use haiiro_iced::iced::keyboard::key::Named;
use haiiro_iced::iced::{Event as Heard, Point, Size as Area, keyboard, mouse, touch, window};
use haiiro_iced::testing::{Ui, named, redraw, release, typed};

use super::*;

const AREA: Area = Area::new(24. + 40. * 8., 16. + 6. * 16.);

fn at(col: f32, row: f32) -> Point {
    Point::new(12. + col * 8. + 1., 8. + row * 16. + 1.)
}

fn moved(position: Point) -> Heard {
    Heard::Mouse(mouse::Event::CursorMoved { position })
}

fn down(button: mouse::Button) -> Heard {
    Heard::Mouse(mouse::Event::ButtonPressed(button))
}

fn up(button: mouse::Button) -> Heard {
    Heard::Mouse(mouse::Event::ButtonReleased(button))
}

fn mice(inputs: Vec<Input>) -> Vec<(MouseAct, u16, u16)> {
    inputs
        .into_iter()
        .filter_map(|i| match i {
            Input::Mouse(m) => Some((m.act, m.spot.col, m.spot.row)),
            _ => None,
        })
        .collect()
}

#[test]
fn the_grid_follows_the_window_and_the_zoom() {
    let mut t = open(options("sleep 100"));
    let _ = Ui::<Input>::sized(view(&t.term, |i| i), AREA);
    t.frame("as before", |f| (f.size.cols, f.size.rows) == (40, 6));
    let _ = Ui::<Input>::sized(view(&t.term, |i| i).zoom(Zoom::Two), Area::new(500., 200.));
    // 500 - 48 is 28 cells of 16, 200 - 32 five of 32
    t.frame("larger", |f| {
        f.size
            == Size {
                cols: 28,
                rows: 5,
                zoom: Zoom::Two,
            }
    });
    // no room at all is still one cell
    let _ = Ui::<Input>::sized(view(&t.term, |i| i), Area::new(3., 3.));
    t.frame("one cell", |f| (f.size.cols, f.size.rows) == (1, 1));
}

#[test]
fn keys_go_to_the_host_in_order() {
    let t = open(options("sleep 100"));
    let mut ui = Ui::sized(view(&t.term, |i| i), AREA);
    let heard = ui.send(&[
        typed('a'),
        named(Named::Enter),
        release(Named::Enter),
        Heard::InputMethod(input_method::Event::Preedit("ni".into(), Some(0..2))),
        Heard::InputMethod(input_method::Event::Commit("你".into())),
    ]);
    let short: Vec<_> = heard
        .iter()
        .map(|i| match i {
            Input::Key(k) => format!("{:?} {:?}", k.action, k.text.clone().unwrap_or_default()),
            Input::Text(t) => t.clone(),
            Input::Mouse(_) => "mouse".into(),
        })
        .collect();
    assert_eq!(short[0], "Press \"a\"");
    assert!(short[1].starts_with("Press"));
    assert!(short[2].starts_with("Release"));
    assert_eq!(short[3], "你");

    let mut ui = Ui::sized(view(&t.term, |i| i).focused(false), AREA);
    assert_eq!(ui.send(&[typed('a')]), []);
}

#[test]
fn the_mouse_says_cells_once_and_drags_reach_outside() {
    let mut t = open(options("echo up; sleep 100"));
    t.shows("up");
    let mut ui = Ui::sized(view(&t.term, |i| i), AREA);
    let left = mouse::Button::Left;
    let over = |p| mouse::Cursor::Available(p);
    let mut send = |p: Point, e: &[Heard]| ui.send_at(over(p), e);
    // moving with nothing held is nobody's business
    assert_eq!(send(at(3., 1.), &[moved(at(3., 1.))]), []);
    let got = send(at(3., 1.), &[down(left)]);
    assert_eq!(
        mice(got),
        [(
            MouseAct::Down {
                button: left,
                count: 1
            },
            3,
            1
        )]
    );
    // the same cell twice is one move
    let next = at(4., 1.);
    let got = send(
        next,
        &[moved(next), moved(Point::new(next.x + 2., next.y)), moved(next)],
    );
    assert_eq!(mice(got), [(MouseAct::Move, 4, 1)]);
    let below = Point::new(20., 400.);
    let got = send(below, &[moved(below), up(left), up(left)]);
    let Input::Mouse(first) = &got[0] else { panic!() };
    assert_eq!(
        (first.spot.row, first.spot.beyond > 0, first.held),
        (5, true, Some(left))
    );
    assert_eq!(got.len(), 2, "one release: {got:?}");
}

#[test]
fn a_program_that_asks_hears_of_every_move() {
    let mut t = open(options(r"printf '\033[?1003h'; sleep 100"));
    t.frame("it asked", |f| f.motion && f.mouse);
    let mut ui = Ui::sized(view(&t.term, |i| i), AREA);
    let p = at(7., 2.);
    let got = ui.send_at(mouse::Cursor::Available(p), &[moved(p)]);
    assert_eq!(mice(got), [(MouseAct::Move, 7, 2)]);
}

#[test]
fn small_wheel_steps_add_up() {
    let t = open(options("sleep 100"));
    let mut ui = Ui::sized(view(&t.term, |i| i), AREA);
    let p = at(1., 1.);
    let by = |delta| Heard::Mouse(mouse::Event::WheelScrolled { delta });
    let small = by(mouse::ScrollDelta::Pixels { x: 0., y: -6. });
    let got = ui.send_at(
        mouse::Cursor::Available(p),
        &[small.clone(), small.clone(), small],
    );
    assert_eq!(mice(got), [(MouseAct::Wheel { rows: 1, cols: 0 }, 1, 1)]);
    let notch = by(mouse::ScrollDelta::Lines { x: 0., y: 1. });
    let got = ui.send_at(mouse::Cursor::Available(p), &[notch]);
    assert!(matches!(mice(got)[0].0, MouseAct::Wheel { rows: -3 | -2, .. }));
}

#[test]
fn a_finger_taps_and_scrolls() {
    let t = open(options("sleep 100"));
    let mut ui = Ui::sized(view(&t.term, |i| i), AREA);
    let p = at(5., 3.);
    let got = mice(ui.touches(1, &[('d', p.x, p.y), ('u', p.x, p.y)]));
    let button = mouse::Button::Left;
    assert_eq!(
        got,
        [
            (MouseAct::Down { button, count: 1 }, 5, 3),
            (MouseAct::Up { button }, 5, 3)
        ]
    );
    let _ = touch::Finger(1);
    let got = mice(ui.touches(
        2,
        &[('d', p.x, p.y), ('m', p.x, p.y - 32.), ('u', p.x, p.y - 32.)],
    ));
    assert!(
        matches!(got[..], [(MouseAct::Wheel { rows: 2, cols: 0 }, ..)]),
        "{got:?}"
    );
}

/// The program hears that the window lost the keys, and the cursor goes hollow.
#[test]
fn losing_the_keys_is_told() {
    let mut t = open(options(
        r"stty raw -echo; printf '\033[?1004h'; dd bs=1 count=6 2>/dev/null | od -An -c; sleep 100",
    ));
    t.until("the mode", |t| {
        t.ask(|core| core.vt().mode(crate::vt::mode::Mode::FOCUS_EVENT).unwrap())
            .then_some(())
    });
    {
        let mut ui = Ui::<Input>::sized(view(&t.term, |i| i), AREA);
        ui.send(&[redraw(), redraw()]);
    }
    t.frame("solid", |f| {
        f.cursor.as_ref().is_some_and(|c| c.shape == CursorShape::Block)
    });
    {
        let mut ui = Ui::<Input>::sized(view(&t.term, |i| i), AREA);
        ui.send(&[Heard::Window(window::Event::Unfocused), redraw()]);
    }
    let text = t.shows("O");
    let squeezed: String = text.split_whitespace().collect();
    assert_eq!(squeezed, "033[I033[O");
    t.frame("hollow", |f| {
        f.cursor.as_ref().is_some_and(|c| c.shape == CursorShape::Hollow)
    });
}

#[test]
fn modifiers_go_with_the_mouse() {
    let t = open(options("sleep 100"));
    let mut ui = Ui::sized(view(&t.term, |i| i), AREA);
    let p = at(0., 0.);
    let ctrl = keyboard::Modifiers::CTRL;
    let got = ui.send_at(
        mouse::Cursor::Available(p),
        &[
            Heard::Keyboard(keyboard::Event::ModifiersChanged(ctrl)),
            down(mouse::Button::Left),
        ],
    );
    let Input::Mouse(mouse) = got[0] else {
        panic!("{got:?}")
    };
    assert_eq!(mouse.mods, ctrl);
}
