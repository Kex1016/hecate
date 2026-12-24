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

/// The widget as the software renderer draws it, one byte a pixel: 1 where it isn't the background.
fn drawn(t: &Tried, events: &[Heard], area: Area) -> Vec<u8> {
    use haiiro_iced::iced::advanced::widget::Tree;
    use haiiro_iced::iced::advanced::{Layout, Renderer as _, Shell, clipboard, layout, renderer};
    use haiiro_iced::iced::{Color, Element, Pixels, Rectangle, Renderer, Theme};
    use renderer::Headless;

    let new = Renderer::new(haiiro_iced::fonts::MONO, Pixels(16.), Some("tiny-skia"));
    let mut r = futures::executor::block_on(new).unwrap();
    let mut root: Element<'_, Input> = view(&t.term, |i| i).into();
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, &r, &layout::Limits::new(Area::ZERO, area));
    let whole = Rectangle::with_size(area);
    for event in events {
        root.as_widget_mut().update(
            &mut tree,
            event,
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &r,
            &mut clipboard::Null,
            &mut Shell::new(&mut Vec::new()),
            &whole,
        );
    }
    let style = renderer::Style::default();
    r.start_layer(whole);
    root.as_widget().draw(
        &tree,
        &mut r,
        &Theme::Dark,
        &style,
        Layout::new(&node),
        mouse::Cursor::Unavailable,
        &whole,
    );
    r.end_layer();
    let rgba = r.screenshot(Area::new(area.width as u32, area.height as u32), 1., Color::BLACK);
    let back = &rgba[..4];
    rgba.chunks(4).map(|p| u8::from(p != back)).collect()
}

/// Whether anything is drawn in the cells of a row.
fn inked(pixels: &[u8], row: usize, cols: std::ops::Range<usize>) -> usize {
    let wide = AREA.width as usize;
    (0..16)
        .flat_map(|y| {
            cols.clone()
                .flat_map(move |c| (0..8).map(move |x| (y, c * 8 + x)))
        })
        .filter(|(y, x)| pixels[(8 + row * 16 + y) * wide + 12 + x] == 1)
        .count()
}

/// Pixel for pixel, without a graphics card: the letters are where the cells are, and what an input
/// method has so far is drawn at the cursor, underlined, and gone again when it ends.
#[test]
fn the_grid_is_drawn_and_unsent_text_on_it() {
    let mut t = open(options("printf 'echo '; sleep 100"));
    t.frame("the text", |f| {
        f.lines[0].ink.is_some() && f.cursor.as_ref().is_some_and(|c| c.col == 5)
    });
    let still = drawn(&t, &[], AREA);
    assert!((0..4).all(|c| inked(&still, 0, c..c + 1) > 10));
    assert_eq!(inked(&still, 0, 4..5), 0);
    assert_eq!(
        inked(&still, 0, 5..6),
        44,
        "the cursor is hollow, without the keys"
    );
    assert_eq!(inked(&still, 0, 6..40), 0);

    let has = |text: &str| Heard::InputMethod(input_method::Event::Preedit(text.into(), None));
    let unsent = drawn(&t, &[has("にほんご")], AREA);
    for c in [5, 7, 9, 11] {
        let ink = inked(&unsent, 0, c..c + 2);
        assert!(
            (30..100).contains(&ink),
            "a letter over two cells, and its line: {ink}"
        );
    }
    assert_eq!(inked(&unsent, 0, 13..40), 0);
    let ended = [has("にほんご"), Heard::InputMethod(input_method::Event::Closed)];
    assert!(drawn(&t, &ended, AREA) == still);
}

/// How many cells a picture goes over is the program's word. What is outside of the window costs nothing.
#[test]
fn a_picture_over_any_number_of_cells_is_drawn_at_once() {
    let picture = |sent: &str, cols: u32, rows: u32| {
        let script = format!(
            "printf '\\033[?25l\\033_Ga=T,i=1,q=2,C=1,f=32,{sent},c={cols},r={rows};'
             head -c $(({})) /dev/zero | tr '\\0' /; printf '\\033\\\\'; sleep 100",
            if sent == "s=9000,v=1" { 48_000 } else { 16 },
        );
        let mut t = open(options(&script));
        t.frame("a picture", |f| !f.pictures.is_empty());
        let began = Instant::now();
        let drawn = drawn(&t, &[], AREA);
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "{sent} over {cols} by {rows}"
        );
        drawn
    };
    // over the limit, so a box is drawn, and one that is fine
    for sent in ["s=9000,v=1", "s=3,v=1"] {
        let some = picture(sent, 100, 100);
        for (cols, rows) in [(1_000_000, 100), (100, 1_000_000), (20_000_000, 20_000_000)] {
            assert!(picture(sent, cols, rows) == some, "{sent} over {cols} by {rows}");
        }
        for (cols, rows) in [(u32::MAX, 1), (1, u32::MAX), (u32::MAX, u32::MAX)] {
            picture(sent, cols, rows);
        }
    }
}
