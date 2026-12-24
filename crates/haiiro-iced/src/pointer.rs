//! The mouse's left button and a finger, told by the same words, so that a widget has one rule for
//! both: what a click does, a tap does.
//!
//! The toolkit moves its cursor to where the last finger was, so `cursor.is_over` is right for a
//! finger too. It stays there after the finger is gone, which is why [`hovers`] exists.

use std::cell::Cell;
use std::time::{Duration, Instant};

use iced::{Event, Point, Rectangle, mouse, touch};

/// Who presses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Mouse,
    Finger(touch::Finger),
}

/// What happened.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    Down(By),
    Moved(By, Point),
    Up(By),
    /// The finger is gone without being lifted: the compositor took it, or the list under it
    /// started to scroll. Whatever it held is off.
    Lost(By),
}

thread_local! {
    /// The last one to move or press was a finger.
    static TOUCH: Cell<bool> = const { Cell::new(false) };
}

/// The left button or a finger in `event`.
pub fn act(event: &Event) -> Option<Act> {
    let act = match event {
        Event::Mouse(e) => match e {
            mouse::Event::ButtonPressed(mouse::Button::Left) => Act::Down(By::Mouse),
            mouse::Event::ButtonReleased(mouse::Button::Left) => Act::Up(By::Mouse),
            mouse::Event::CursorMoved { position } => Act::Moved(By::Mouse, *position),
            _ => return None,
        },
        Event::Touch(e) => match *e {
            touch::Event::FingerPressed { id, .. } => Act::Down(By::Finger(id)),
            touch::Event::FingerLifted { id, .. } => Act::Up(By::Finger(id)),
            touch::Event::FingerMoved { id, position } => Act::Moved(By::Finger(id), position),
            touch::Event::FingerLost { id, .. } => Act::Lost(By::Finger(id)),
        },
        _ => return None,
    };
    TOUCH.set(matches!(event, Event::Touch(_)));
    Some(act)
}

/// How soon after one another two presses are a double one (the toolkit's own time).
const DOUBLE: Duration = Duration::from_millis(300);

/// Counts presses made one after the other in the same place. Fingers land further apart than a
/// mouse clicks.
#[derive(Debug, Default, Clone, Copy)]
pub struct Taps(Option<(By, Point, Instant, u8)>);

impl Taps {
    /// A press `by` at `at`: 1, 2 for the second in a row, 3, then 1 again.
    pub fn count(&mut self, by: By, at: Point) -> u8 {
        let reach = match by {
            By::Mouse => 6.,
            By::Finger(_) => 24.,
        };
        let count = match self.0 {
            Some((b, p, then, n))
                if n < 3
                    && matches!(b, By::Mouse) == matches!(by, By::Mouse)
                    && p.distance(at) < reach
                    && then.elapsed() <= DOUBLE =>
            {
                n + 1
            }
            _ => 1,
        };
        self.0 = Some((by, at, Instant::now(), count));
        count
    }
}

/// Is the pointer over `bounds`? A finger only is while it is down on the part (`pressed`).
pub fn hovers(cursor: mouse::Cursor, bounds: Rectangle, pressed: bool) -> bool {
    cursor.is_over(bounds) && (pressed || !TOUCH.get())
}

#[cfg(test)]
mod tests {
    use iced::Element;
    use iced::widget::{column, mouse_area};

    use super::*;
    use crate::testing::{Ui, finger};
    use crate::{InkButton, ListRow, Select, Slider, TextInput, Toggle, card, scroll};

    #[derive(Debug, Clone, PartialEq)]
    enum Msg {
        A,
        B,
        On(bool),
        Row(usize),
        Value(f32),
        Around,
        Typed(String),
    }

    fn at(x: f32, y: f32) -> (mouse::Cursor, Point) {
        let p = Point::new(x, y);
        (mouse::Cursor::Available(p), p)
    }

    fn touches(ui: &mut Ui<'_, Msg>, steps: &[(char, f32, f32)]) -> Vec<Msg> {
        ui.touches(0, steps)
    }

    #[test]
    fn a_tap_is_a_click() {
        let parts: Vec<(Element<'_, Msg>, Msg)> = vec![
            (InkButton::new("save").on_press(Msg::A).into(), Msg::A),
            (ListRow::new("row").on_press(Msg::A).into(), Msg::A),
            (Toggle::new(false).on_toggle(Msg::On).into(), Msg::On(true)),
        ];
        for (part, says) in parts {
            let mut ui = Ui::new(part);
            assert_eq!(
                touches(&mut ui, &[('d', 6., 6.)]),
                vec![],
                "not before it is lifted"
            );
            assert_eq!(touches(&mut ui, &[('u', 7., 6.)]), vec![says.clone()]);
            let slid = [('d', 6., 6.), ('m', 390., 190.), ('u', 390., 190.)];
            assert_eq!(touches(&mut ui, &slid), vec![], "it slid off");
            assert_eq!(
                touches(&mut ui, &[('d', 6., 6.), ('l', 6., 6.), ('u', 6., 6.)]),
                vec![]
            );
            assert_eq!(touches(&mut ui, &[('u', 6., 6.)]), vec![], "never put down here");
            // the lift that never came doesn't spoil the next tap
            assert_eq!(
                touches(&mut ui, &[('d', 6., 6.), ('d', 390., 190.), ('u', 6., 6.)]),
                vec![]
            );
            assert_eq!(touches(&mut ui, &[('d', 6., 6.), ('u', 6., 6.)]), vec![says]);
        }
        let mut ui = Ui::new(InkButton::new("save").on_press(Msg::A).disabled(true));
        assert_eq!(touches(&mut ui, &[('d', 6., 6.), ('u', 6., 6.)]), vec![]);
    }

    #[test]
    fn a_finger_lifts_only_what_it_holds() {
        let mut ui = Ui::new(InkButton::new("save").on_press(Msg::A));
        let (cursor, p) = at(6., 6.);
        assert_eq!(
            ui.send_at(cursor, &[finger(1, 'd', p), finger(2, 'u', p)]),
            vec![]
        );
        let released = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
        assert_eq!(ui.send_at(cursor, &[released]), vec![]);
        assert_eq!(ui.send_at(cursor, &[finger(1, 'u', p)]), vec![Msg::A]);
    }

    /// A card that opens on a tap, with a button on it: the button's tap is the button's.
    #[test]
    fn a_tap_on_a_button_stays_there() {
        let mut ui = Ui::new(mouse_area(InkButton::new("save").on_press(Msg::A)).on_press(Msg::Around));
        assert_eq!(touches(&mut ui, &[('d', 6., 6.), ('u', 6., 6.)]), vec![Msg::A]);
    }

    #[test]
    fn nothing_stays_lit_after_the_finger() {
        let (cursor, p) = at(6., 6.);
        let bounds = Rectangle::with_size(iced::Size::new(20., 20.));
        act(&Event::Mouse(mouse::Event::CursorMoved { position: p }));
        assert!(hovers(cursor, bounds, false));
        act(&finger(0, 'd', p));
        assert!(hovers(cursor, bounds, true));
        assert!(!hovers(cursor, bounds, false));
    }

    fn rows<'a>() -> Element<'a, Msg> {
        column((0..40).map(|i| ListRow::new(format!("row {i}")).on_press(Msg::Row(i)).into())).into()
    }

    #[test]
    fn a_swipe_scrolls_the_list_and_presses_nothing() {
        let first = |ui: &mut Ui<'_, Msg>| {
            let said = touches(ui, &[('d', 20., 10.), ('m', 20., 14.), ('u', 20., 14.)]);
            match said.as_slice() {
                [Msg::Row(i)] => *i,
                other => panic!("{other:?}"),
            }
        };
        let mut ui = Ui::new(scroll(rows()).height(200));
        assert_eq!(first(&mut ui), 0);
        let up = [
            ('d', 20., 180.),
            ('m', 20., 120.),
            ('m', 20., 40.),
            ('u', 20., 40.),
        ];
        assert_eq!(touches(&mut ui, &up), vec![]);
        let there = first(&mut ui);
        assert!((3..9).contains(&there), "140px further: row {there}");
        let down = [('d', 20., 20.), ('m', 20., 190.), ('u', 20., 190.)];
        assert_eq!(touches(&mut ui, &down), vec![]);
        assert_eq!(first(&mut ui), 0);
        // back where it started, but it was a swipe
        let back = [
            ('d', 20., 100.),
            ('m', 20., 60.),
            ('m', 20., 100.),
            ('u', 20., 100.),
        ];
        assert_eq!(touches(&mut ui, &back), vec![]);

        let mut ui = Ui::new(scroll(rows()).height(200).anchor_bottom());
        let end = first(&mut ui);
        assert!(end > 25);
        assert_eq!(touches(&mut ui, &down), vec![]);
        assert!(first(&mut ui) < end, "towards the start");
    }

    #[test]
    fn a_finger_drags_a_slider() {
        let mut ui = Ui::new(scroll(
            Slider::new(0f32..=100., 0., Msg::Value).on_release(Msg::B),
        ));
        let said = touches(
            &mut ui,
            &[
                ('d', 100., 8.),
                ('m', 200., 40.),
                ('u', 200., 40.),
                ('m', 300., 8.),
            ],
        );
        let [Msg::Value(a), Msg::B] = said.as_slice() else {
            panic!("{said:?}")
        };
        assert!(40. < *a && *a < 60., "{said:?}");
        let said = touches(&mut ui, &[('d', 100., 8.), ('u', 100., 8.)]);
        assert!(
            matches!(said.as_slice(), [Msg::Value(v), Msg::B] if *v > 15. && *v < 35.),
            "a tap: {said:?}"
        );
    }

    #[test]
    fn a_swipe_over_a_slider_scrolls() {
        let slider = Slider::new(0f32..=100., 0., Msg::Value).on_release(Msg::B);
        let mut ui = Ui::new(scroll(column![slider, rows()]).height(200));
        let row = |ui: &mut Ui<'_, Msg>| touches(ui, &[('d', 20., 60.), ('u', 20., 60.)]);
        let before = row(&mut ui);
        let up = [
            ('d', 200., 8.),
            ('m', 201., 2.),
            ('m', 203., -60.),
            ('u', 203., -60.),
        ];
        assert_eq!(touches(&mut ui, &up), vec![]);
        assert_ne!(row(&mut ui), before);
    }

    /// The lift went missing; the next finger has the same number.
    #[test]
    fn a_lift_that_never_came_holds_nothing() {
        let parts: [Element<'_, Msg>; 2] = [
            Slider::new(0f32..=100., 0., Msg::Value).into(),
            TextInput::new("abcdefghijkl").on_input(Msg::Typed).into(),
        ];
        for part in parts {
            let mut ui = Ui::new(scroll(column![part, rows()]).height(200));
            let _ = touches(&mut ui, &[('d', 100., 8.), ('m', 120., 8.)]);
            let row = |ui: &mut Ui<'_, Msg>| touches(ui, &[('d', 20., 60.), ('u', 20., 60.)]);
            let before = row(&mut ui);
            let _ = touches(&mut ui, &[('d', 100., 8.), ('m', 120., 8.)]);
            let swipe = [
                ('d', 20., 180.),
                ('m', 60., 100.),
                ('m', 90., 60.),
                ('u', 90., 60.),
            ];
            assert_eq!(touches(&mut ui, &swipe), vec![]);
            assert_ne!(row(&mut ui), before);
        }
    }

    #[test]
    fn a_list_with_nothing_left_lets_the_one_around_it_scroll() {
        let inner = |n: usize| -> Element<'_, Msg> {
            scroll(column((100..100 + n).map(|i| {
                ListRow::new(format!("in {i}")).on_press(Msg::Row(i)).into()
            })))
            .height(100)
            .into()
        };
        let tap = |ui: &mut Ui<'_, Msg>, y| touches(ui, &[('d', 20., y), ('u', 20., y)]);
        let swipe = [('d', 20., 90.), ('m', 20., 50.), ('m', 20., 10.), ('u', 20., 10.)];
        // it fits
        let mut ui = Ui::new(scroll(column![inner(3), rows()]).height(200));
        assert_eq!(tap(&mut ui, 20.), vec![Msg::Row(100)]);
        let short = [
            ('d', 20., 70.),
            ('m', 20., 40.),
            ('m', 20., -10.),
            ('u', 20., -10.),
        ];
        assert_eq!(touches(&mut ui, &short), vec![]);
        assert_ne!(tap(&mut ui, 20.), vec![Msg::Row(100)]);
        // it scrolls first, then the page does
        let mut ui = Ui::new(scroll(column![inner(8), rows()]).height(200));
        let below = tap(&mut ui, 150.);
        assert_eq!(touches(&mut ui, &swipe), vec![]);
        assert_eq!(tap(&mut ui, 150.), below);
        for _ in 0..4 {
            let _ = touches(&mut ui, &swipe);
        }
        assert_ne!(tap(&mut ui, 150.), below);
    }

    #[test]
    fn a_tap_opens_a_select_and_a_swipe_scrolls_it() {
        let select = || Select::new((0..30).map(|i| format!("choice {i}")), Some(0), Msg::Row);
        let mut ui = Ui::new(select());
        let _ = touches(&mut ui, &[('d', 6., 6.), ('m', 390., 190.), ('u', 390., 190.)]);
        assert!(
            !ui.tree
                .state
                .downcast_ref::<crate::choice::SelectState>()
                .is_open()
        );
        let _ = touches(&mut ui, &[('d', 6., 6.), ('u', 6., 6.)]);
        assert!(
            ui.tree
                .state
                .downcast_ref::<crate::choice::SelectState>()
                .is_open()
        );

        let list = |ui: &mut Ui<'_, Msg>, steps: &[(char, f32, f32)]| {
            let mut out = vec![];
            for (kind, x, y) in steps {
                let (cursor, p) = at(*x, *y);
                out.extend(ui.send_overlay_at(cursor, &[finger(0, *kind, p)]));
            }
            out
        };
        assert_eq!(
            list(&mut ui, &[('d', 40., 150.), ('m', 40., 90.), ('u', 40., 90.)]),
            vec![]
        );
        let said = list(&mut ui, &[('d', 40., 90.), ('u', 40., 90.)]);
        let [Msg::Row(i)] = said.as_slice() else {
            panic!("{said:?}")
        };
        assert!((3..7).contains(i), "two rows further: {i}");
        assert!(
            !ui.tree
                .state
                .downcast_ref::<crate::choice::SelectState>()
                .is_open()
        );
    }

    #[test]
    fn a_tap_puts_the_caret_in_a_field() {
        let mut ui = Ui::new(TextInput::new("abc").on_input(Msg::Typed));
        let _ = touches(&mut ui, &[('d', 380., 10.), ('u', 380., 10.)]);
        assert_eq!(
            ui.send(&[crate::testing::typed('d')]),
            vec![Msg::Typed("abcd".into())]
        );
    }
    fn rows_of_text<'a>() -> Element<'a, Msg> {
        column((0..40).map(|i| crate::body(format!("line {i}")).into()))
            .width(iced::Length::Fill)
            .into()
    }

    /// A card in a list: another click or tap on it soon after is a double one.
    #[test]
    fn a_card_tells_a_double_press_and_leaves_a_swipe_to_the_list() {
        let mut ui = Ui::new(
            scroll(mouse_area(card(0, rows_of_text()).on_press(Msg::A)).on_right_press(Msg::B)).height(200),
        );
        let swipe = [('d', 20., 180.), ('m', 20., 100.), ('u', 20., 100.)];
        assert_eq!(ui.touches(0, &swipe), vec![]);
        assert_eq!(
            ui.touches(0, &[('d', 390., 50.), ('u', 390., 50.)]),
            vec![Msg::A],
            "all of its width"
        );
        let right = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right));
        assert_eq!(
            ui.send_at(at(20., 50.).0, &[right]),
            vec![Msg::B],
            "what is around it still hears"
        );

        let mut ui = Ui::new(card(0, crate::body("card")).on_press(Msg::A).on_double(Msg::B));
        // fingers don't land twice on the same spot
        let tap = |x, y| [('d', x, y), ('u', x, y)];
        assert_eq!(ui.touches(0, &tap(4., 4.)), vec![Msg::A]);
        assert_eq!(ui.touches(0, &tap(16., 10.)), vec![Msg::A, Msg::B]);
        assert_eq!(ui.touches(0, &tap(4., 4.)), vec![Msg::A], "a third is a new one");
        let click = |x| {
            let (cursor, _) = at(x, 4.);
            let button = mouse::Button::Left;
            (
                cursor,
                [
                    Event::Mouse(mouse::Event::ButtonPressed(button)),
                    Event::Mouse(mouse::Event::ButtonReleased(button)),
                ],
            )
        };
        let mut ui = Ui::new(card(0, crate::body("card")).on_press(Msg::A).on_double(Msg::B));
        let mut clicks = |x| {
            let (cursor, events) = click(x);
            ui.send_at(cursor, &events)
        };
        assert_eq!(clicks(2.), vec![Msg::A]);
        assert_eq!(clicks(20.), vec![Msg::A], "a mouse does");
        assert_eq!(clicks(20.), vec![Msg::A, Msg::B]);
    }
    fn left(down: bool) -> Event {
        Event::Mouse(if down {
            mouse::Event::ButtonPressed(mouse::Button::Left)
        } else {
            mouse::Event::ButtonReleased(mouse::Button::Left)
        })
    }

    /// Something comes in over the card or the button while it is held down.
    #[test]
    fn a_press_stays_with_what_it_was_made_on() {
        let (cursor, p) = at(6., 6.);
        let cards = |ids: &[usize]| -> Element<'_, Msg> {
            column(ids.iter().map(|i| {
                card(i, crate::body(format!("card {i}")))
                    .on_press(Msg::Row(*i))
                    .into()
            }))
            .into()
        };
        let mut ui = Ui::new(cards(&[1]));
        assert_eq!(ui.send_at(cursor, &[finger(0, 'd', p)]), vec![]);
        ui.view(cards(&[2, 1]));
        assert_eq!(
            ui.send_at(cursor, &[finger(0, 'u', p)]),
            vec![],
            "it isn't there any more"
        );
        // a mouse presses a card at once
        let mut ui = Ui::new(cards(&[1]));
        assert_eq!(ui.send_at(cursor, &[left(true)]), vec![Msg::Row(1)]);
        ui.view(cards(&[2, 1]));
        assert_eq!(ui.send_at(cursor, &[left(false)]), vec![]);

        let toasts = |ids: &[usize]| {
            crate::toast_stack(
                ids.iter()
                    .map(|i| (*i, InkButton::new("allow").on_press(Msg::Row(*i)).into())),
            )
        };
        let (cursor, p) = at(6., 10.);
        for (down, up) in [(left(true), left(false)), (finger(0, 'd', p), finger(0, 'u', p))] {
            let mut ui = Ui::new(toasts(&[1]));
            assert_eq!(ui.send_at(cursor, std::slice::from_ref(&down)), vec![]);
            ui.view(toasts(&[2, 1]));
            assert_eq!(ui.send_at(cursor, std::slice::from_ref(&up)), vec![]);
            let mut ui = Ui::new(toasts(&[1, 2]));
            assert_eq!(ui.send_at(cursor, &[down]), vec![]);
            ui.view(toasts(&[1]));
            assert_eq!(ui.send_at(cursor, &[up]), vec![Msg::Row(1)], "it is still there");
        }
    }

    /// A plain column gives a held button's state to whatever comes to its place.
    #[test]
    fn a_press_in_a_plain_column_answers_only_for_itself() {
        let rows = |ids: &'static [usize]| -> Element<'static, Msg> {
            column(ids.iter().map(|i| {
                iced::widget::row![
                    crate::ListRow::new(format!("row {i}")).on_press(Msg::Row(*i)),
                    InkButton::new("stop").on_press(Msg::Row(10 + i)),
                ]
                .into()
            }))
            .into()
        };
        for next in [&[2, 1][..], &[2], &[1, 2], &[3, 1, 2], &[1, 3]] {
            crate::testing::press_stays(|| rows(&[1, 2]), || rows(next), |_| true);
        }
        // the same part under the pointer still answers, whatever happens around it
        let (cursor, p) = at(6., 6.);
        for (down, up) in [(left(true), left(false)), (finger(0, 'd', p), finger(0, 'u', p))] {
            let mut ui = Ui::new(rows(&[1, 2]));
            ui.send_at(cursor, &[down]);
            ui.view(rows(&[1, 3, 4]));
            assert_eq!(ui.send_at(cursor, &[up]), vec![Msg::Row(1)]);
        }
    }

    /// The same for a slider that is being dragged.
    #[test]
    fn a_drag_moves_only_the_slider_it_began_on() {
        let sliders = |ids: &'static [usize]| -> Element<'static, Msg> {
            column(ids.iter().map(|i| {
                Slider::new(0f32..=100., 0., |_| Msg::Row(*i))
                    .on_release(Msg::B)
                    .into()
            }))
            .into()
        };
        let moved = |x| {
            Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(x, 6.),
            })
        };
        let drag = |next| {
            let mut ui = Ui::new(sliders(&[1, 2]));
            let mut said = ui.send_at(at(40., 6.).0, &[left(true)]);
            ui.view(sliders(next));
            said.extend(ui.send_at(at(80., 6.).0, &[moved(80.)]));
            said.extend(ui.send_at(at(80., 6.).0, &[left(false)]));
            said
        };
        assert_eq!(drag(&[1, 2]), vec![Msg::Row(1), Msg::Row(1), Msg::B]);
        assert_eq!(
            drag(&[3, 1, 2]),
            vec![Msg::Row(1), Msg::B],
            "it ends where it was"
        );
        // a finger that has not begun to drag
        let (cursor, p) = at(40., 6.);
        let mut ui = Ui::new(sliders(&[1, 2]));
        assert_eq!(ui.send_at(cursor, &[finger(0, 'd', p)]), vec![]);
        ui.view(sliders(&[2, 1]));
        assert_eq!(ui.send_at(cursor, &[finger(0, 'u', p)]), vec![]);
    }

    /// A new order, one out and one in between two frames, a list cut to three.
    #[test]
    fn a_press_never_answers_for_another_part() {
        let toasts = |ids: &[usize]| {
            crate::toast_stack(
                ids.iter()
                    .map(|i| (*i, InkButton::new("allow").on_press(Msg::Row(*i)).into())),
            )
        };
        let mut wrong = vec![];
        for y in (0..200).step_by(4) {
            let (cursor, p) = at(6., y as f32);
            for (down, up) in [(left(true), left(false)), (finger(0, 'd', p), finger(0, 'u', p))] {
                let click = [down.clone(), up.clone()];
                let on = |ids: &[usize]| Ui::new(toasts(ids)).send_at(cursor, &click);
                let was = on(&[1, 2, 3]);
                for next in [
                    &[2, 1, 3][..],
                    &[3, 1, 2],
                    &[1, 3, 2],
                    &[4, 1, 2],
                    &[2, 3, 4],
                    &[4, 2, 3],
                    &[1, 4, 3],
                    &[4, 5, 1],
                    &[1, 4, 2, 5, 3],
                    &[2, 3],
                    &[4, 2],
                    &[3],
                    &[],
                ] {
                    let mut ui = Ui::new(toasts(&[1, 2, 3]));
                    ui.send_at(cursor, std::slice::from_ref(&down));
                    ui.view(toasts(next));
                    let got = ui.send_at(cursor, std::slice::from_ref(&up));
                    // what is still under the pointer is pressed, anything else isn't
                    let due = if on(next) == was { was.clone() } else { vec![] };
                    if got != due {
                        wrong.push(format!("{next:?} at {y}: pressed {was:?}, answered {got:?}"));
                    }
                }
            }
        }
        assert_eq!(wrong, Vec::<String>::new());
    }
}
