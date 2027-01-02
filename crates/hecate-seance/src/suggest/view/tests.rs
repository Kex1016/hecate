use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use haiiro_iced::iced::mouse::{self, Cursor};
use haiiro_iced::iced::{Event, Point, Rectangle, Size, Vector};
use haiiro_iced::testing::Ui;

use super::place::{Look, Plan};
use super::*;
use crate::suggest::{Arguments, Kind, Parameter, ParameterKind, Ran, Signature, Suggestion, Told, Words};

const WINDOW: Size = Size::new(1100., 420.);

fn words(text: &str) -> Words {
    Words::new(text, 400)
}

/// A list for `line`, for the word after its last blank.
fn list(line: &str, rows: &[(Kind, &str)]) -> Popover {
    let from = line.rfind(' ').map_or(0, |at| at + 1);
    let row = |(kind, name): &(Kind, &str)| Row {
        suggestion: Suggestion::new(name, *kind, from..line.len()),
        lit: vec![],
    };
    Popover {
        list: 1,
        told: Told::new(line, line.len(), "/home/cakes/src").unwrap(),
        under: from,
        rows: rows.iter().map(row).collect(),
        details: true,
        ..Popover::default()
    }
}

fn many(n: usize) -> Popover {
    let names: Vec<String> = (0..n).map(|n| format!("lines {n}")).collect();
    let rows: Vec<_> = names.iter().map(|name| (Kind::Command, &**name)).collect();
    list("ls | li", &rows)
}

fn sort_by() -> Signature {
    let flag = |name, short| Parameter {
        name: words(name),
        kind: ParameterKind::Switch,
        short: Some(short),
        shape: None,
        optional: false,
        about: Words::default(),
    };
    Signature {
        name: words("sort-by"),
        about: words("Sort by the given cell path or closure."),
        parameters: vec![
            Parameter {
                kind: ParameterKind::Rest,
                shape: Some(words("oneof<cell-path, closure(any, any)>")),
                short: None,
                ..flag("comparator", ' ')
            },
            flag("reverse", 'r'),
            flag("natural", 'n'),
        ],
        types: vec![
            (words("list<any>"), words("list<any>")),
            (words("record"), words("record")),
        ],
    }
}

fn look(cursor: (u16, u16)) -> Look<'static> {
    Look {
        zoom: Zoom::One,
        cursor,
        lift: 0.,
        covered: 0.,
        no_foot: false,
        touch: false,
        enter: Enter::Chosen,
        home: Path::new("/home/cakes"),
        now: now(),
    }
}

fn now() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn plan(list: &Popover, cursor: (u16, u16), area: Size) -> Plan {
    Plan::new(list, &look(cursor), area)
}

type Shown<'a> = View<'a, Act>;

fn shown(list: &Popover) -> Shown<'static> {
    view(Some(Arc::new(list.clone())), |act| act).cursor(29, 2)
}

fn ui(list: &Popover) -> Ui<'static, Act> {
    Ui::sized(shown(list), WINDOW)
}

/// Where a row is in [`ui`], and the same by touch.
fn at_row(list: &Popover, place: usize) -> Point {
    plan(list, (29, 2), WINDOW).row_at(place).center()
}

fn mouse(event: mouse::Event) -> Event {
    Event::Mouse(event)
}

fn down() -> Event {
    mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
}

fn up() -> Event {
    mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
}

fn wheel(notches: f32) -> Event {
    let delta = mouse::ScrollDelta::Lines { x: 0., y: notches };
    mouse(mouse::Event::WheelScrolled { delta })
}

fn click(ui: &mut Ui<'_, Act>, at: Point) -> Vec<Act> {
    ui.send_at(Cursor::Available(at), &[down(), up()])
}

fn said(block: &say::Block) -> Vec<String> {
    let line = |line: &Vec<(usize, Piece)>| {
        line.iter().fold(String::new(), |mut out, (col, piece)| {
            out.extend(std::iter::repeat_n(' ', col.saturating_sub(cells(&out))));
            out + &piece.text
        })
    };
    block.iter().map(line).collect()
}

/// The details of the chosen row, one block after the other.
fn details(list: &Popover) -> Vec<String> {
    say::details(list, Path::new("/home/cakes"), now(), 46, false)
        .iter()
        .flat_map(said)
        .collect()
}

// ---- what a press takes

#[test]
fn a_click_takes_the_row_under_it() {
    let list = many(5);
    let mut ui = ui(&list);
    assert_eq!(click(&mut ui, at_row(&list, 2)), [Act::Take(list.id(2))]);
}

#[test]
fn a_press_is_for_the_row_it_went_down_on() {
    let list = many(5);
    let mut ui = ui(&list);
    let at = |row| Cursor::Available(at_row(&list, row));
    ui.send_at(at(2), &[down()]);
    assert_eq!(ui.send_at(at(3), &[up()]), []);
    // and back on it
    ui.send_at(at(2), &[down()]);
    ui.send_at(at(3), &[]);
    assert_eq!(ui.send_at(at(2), &[up()]), [Act::Take(list.id(2))]);
}

#[test]
fn a_press_takes_nothing_from_a_list_that_changed() {
    let old = many(5);
    let mut new = old.clone();
    new.list = 2;
    new.rows.remove(0);
    let at = at_row(&old, 2);

    let mut mouse = ui(&old);
    mouse.send_at(Cursor::Available(at), &[down()]);
    mouse.view(shown(&new));
    assert_eq!(mouse.send_at(Cursor::Available(at), &[up()]), []);

    let mut finger = ui(&old);
    finger.touches(1, &[('d', at.x, at.y)]);
    finger.view(shown(&new));
    assert_eq!(finger.touches(1, &[('u', at.x, at.y)]), []);
}

#[test]
fn a_list_that_went_takes_the_press_with_it() {
    let list = many(5);
    let mut ui = ui(&list);
    let at = Cursor::Available(at_row(&list, 2));
    ui.send_at(at, &[down()]);
    ui.view(view(None, |act| act).cursor(29, 2));
    ui.view(shown(&list));
    assert_eq!(ui.send_at(at, &[up()]), []);
}

#[test]
fn a_press_beside_the_list_closes_it() {
    let list = many(5);
    let mut ui = ui(&list);
    assert_eq!(click(&mut ui, Point::new(4., 4.)), [Act::Close]);
    assert_eq!(ui.touches(1, &[('d', 4., 4.), ('u', 4., 4.)]), [Act::Close]);
    // the details and the edge are the list's own
    let plan = plan(&list, (29, 2), WINDOW);
    let info = plan.info.unwrap().0;
    assert_eq!(click(&mut ui, info.center()), []);
    assert_eq!(click(&mut ui, plan.frame.position()), []);
}

#[test]
fn without_a_list_nothing_is_heard() {
    let mut ui = Ui::sized(view(None, |act: Act| act), WINDOW);
    assert_eq!(click(&mut ui, Point::new(300., 100.)), []);
    assert_eq!(ui.touches(1, &[('d', 300., 100.), ('u', 300., 100.)]), []);
}

#[test]
fn the_words_of_the_foot_can_be_pressed() {
    let hint = |list: &Popover, n: usize| {
        let (_, hints) = plan(list, (29, 2), WINDOW).foot.unwrap();
        hints[n].at.center()
    };
    let rows = many(3);
    let mut all = ui(&rows);
    assert_eq!(click(&mut all, hint(&rows, 0)), [Act::Take(rows.id(0))]);
    assert_eq!(click(&mut all, hint(&rows, 1)), []);
    assert_eq!(click(&mut all, hint(&rows, 2)), [Act::Details]);

    let mut only = list("make ", &[]);
    only.only = Some(words("make"));
    let mut all = ui(&only);
    assert_eq!(click(&mut all, hint(&only, 0)), [Act::Ask]);
    assert_eq!(click(&mut all, hint(&only, 1)), [Act::Close]);
}

// ---- moving

#[test]
fn the_wheel_moves_the_rows_and_not_the_choice() {
    let list = many(40);
    let mut ui = ui(&list);
    let at = at_row(&list, 0);
    assert_eq!(ui.send_at(Cursor::Available(at), &[wheel(-1.)]), []);
    assert_eq!(click(&mut ui, at), [Act::Take(list.id(3))]);
    // the same list drawn again stays there
    ui.view(shown(&list));
    assert_eq!(click(&mut ui, at), [Act::Take(list.id(3))]);
    ui.send_at(Cursor::Available(at), &[wheel(-100.)]);
    assert_eq!(click(&mut ui, at), [Act::Take(list.id(32))]);
    ui.send_at(Cursor::Available(at), &[wheel(100.)]);
    assert_eq!(click(&mut ui, at), [Act::Take(list.id(0))]);
    // beside the list it is the terminal's
    ui.send_at(Cursor::Available(Point::new(4., 4.)), &[wheel(-1.)]);
    assert_eq!(click(&mut ui, at), [Act::Take(list.id(0))]);
}

#[test]
fn the_chosen_row_stays_in_sight() {
    let mut list = many(40);
    let mut ui = ui(&list);
    let at = at_row(&list, 0);
    let mut first = |list: &Popover| {
        ui.view(shown(list));
        click(&mut ui, at)
    };
    (list.chosen, list.moved) = (7, true);
    assert_eq!(first(&list), [Act::Take(list.id(0))]);
    list.chosen = 12;
    assert_eq!(first(&list), [Act::Take(list.id(5))]);
    list.chosen = 6;
    assert_eq!(first(&list), [Act::Take(list.id(5))]);
    list.chosen = 2;
    assert_eq!(first(&list), [Act::Take(list.id(2))]);
    // other letters were typed
    (list.list, list.chosen, list.moved) = (2, 0, false);
    assert_eq!(first(&list), [Act::Take(list.id(0))]);
}

#[test]
fn the_last_row_brings_the_word_that_there_are_more() {
    let list = Popover {
        more: true,
        ..many(200)
    };
    let plan = plan(&list, (29, 2), WINDOW);
    assert_eq!((plan.total, plan.shown), (201, 8));
    assert_eq!(plan.scrolled(0, Some(198)), 191);
    assert_eq!(plan.scrolled(0, Some(199)), 193);
    let mut ui = ui(&list);
    ui.send_at(Cursor::Available(at_row(&list, 0)), &[wheel(-100.)]);
    // the word is nothing to take
    assert_eq!(click(&mut ui, at_row(&list, 7)), []);
    assert_eq!(click(&mut ui, at_row(&list, 6)), [Act::Take(list.id(199))]);
}

#[test]
fn by_touch_the_rows_are_twice_as_high() {
    let list = many(40);
    let mut ui = ui(&list);
    let small = at_row(&list, 0);
    // the first touch is still on the small rows
    let taken = ui.touches(1, &[('d', small.x, small.y), ('u', small.x, small.y)]);
    assert_eq!(taken, [Act::Take(list.id(0))]);
    ui.view(shown(&list));

    let touched = Look {
        touch: true,
        ..look((29, 2))
    };
    let big = Plan::new(&list, &touched, WINDOW);
    assert_eq!(big.row, 2. * plan(&list, (29, 2), WINDOW).row);
    assert_eq!(big.foot, None);
    let at = big.row_at(1).center();
    assert_eq!(
        ui.touches(2, &[('d', at.x, at.y), ('u', at.x, at.y)]),
        [Act::Take(list.id(1))]
    );

    // a drag moves the rows and takes none
    let to = at.y - 2. * big.row;
    let dragged = ui.touches(
        3,
        &[
            ('d', at.x, at.y),
            ('m', at.x, at.y - 20.),
            ('m', at.x, to),
            ('u', at.x, to),
        ],
    );
    assert_eq!(dragged, []);
    let after = ui.touches(4, &[('d', at.x, at.y), ('u', at.x, at.y)]);
    assert_eq!(after, [Act::Take(list.id(3))]);

    // the mouse is back
    let moved = mouse(mouse::Event::CursorMoved { position: small });
    ui.send_at(Cursor::Available(small), &[moved]);
    ui.view(shown(&list));
    let third = plan(&list, (29, 2), WINDOW).row_at(2).center();
    let Act::Take(_) = click(&mut ui, third)[0] else {
        panic!()
    };
}

// ---- where it stands

/// Whether nothing lies over the line that is typed.
fn clear(plan: &Plan, line: u16) -> bool {
    let top = 8. + 16. * f32::from(line);
    plan.frame.y >= top + 16. || plan.frame.y + plan.frame.height <= top
}

#[test]
fn it_stands_under_the_word() {
    let plan = plan(&many(5), (29, 2), WINDOW);
    // the names begin where the word does: `li` is two cells
    let name = plan.rows.x + place::NAME * plan.u;
    assert_eq!(name, 12. + 27. * 8.);
    assert_eq!(plan.frame.y, 8. + 3. * 16.);
    assert!(!plan.up);
    assert_eq!(plan.frame.width, 97. * 8. + 2.);
}

#[test]
fn without_room_it_opens_upwards() {
    let plan = plan(&many(5), (29, 22), WINDOW);
    assert!(plan.up);
    assert_eq!(plan.frame.y + plan.frame.height, 8. + 22. * 16.);
    // while fewer rows match it stays on that side
    let short = self::plan(&many(1), (29, 22), WINDOW);
    assert!(short.up && clear(&short, 22));
}

#[test]
fn what_is_over_the_bottom_counts() {
    let under = Look {
        covered: 300.,
        ..look((29, 12))
    };
    assert!(!plan(&many(5), (29, 4), WINDOW).up);
    let plan = Plan::new(&many(5), &under, WINDOW);
    assert!(plan.up && clear(&plan, 12));
    // the grid was moved up by five rows
    let lifted = Look {
        lift: 80.,
        ..look((29, 12))
    };
    let plan = Plan::new(&many(5), &lifted, WINDOW);
    assert!(clear(&plan, 7));
    assert_eq!(plan.frame.y, 8. + 8. * 16.);
}

#[test]
fn it_never_leaves_the_window() {
    let mut all = vec![many(1), many(40), list("make ", &[])];
    all[2].only = Some(words("make"));
    let mut with = many(40);
    with.arguments = Some(Arguments {
        signature: sort_by(),
        at: Some(1),
    });
    (with.more, with.only) = (true, Some(words("make")));
    all.push(with);
    for list in &all {
        for zoom in [Zoom::One, Zoom::Two, Zoom::Three] {
            for (wide, high) in [
                (1920., 1080.),
                (1100., 420.),
                (600., 400.),
                (320., 240.),
                (160., 90.),
            ] {
                let area = Size::new(wide, high);
                let u = f32::from(zoom.text()) / 2.;
                for touch in [false, true] {
                    for (x, y) in [(0., 0.), (0.5, 0.5), (1., 1.), (0., 1.), (1., 0.)] {
                        let most = |room: f32, cell: f32| ((room - 3. * u) / cell - 1.).max(0.);
                        let cursor = ((most(wide, u) * x) as u16, (most(high, 2. * u) * y) as u16);
                        let look = Look {
                            zoom,
                            touch,
                            ..look(cursor)
                        };
                        let plan = Plan::new(list, &look, area);
                        let all = Rectangle::with_size(area);
                        let of = format!("{:?} in {area:?} at {cursor:?}, {zoom:?}", plan.frame);
                        assert!(plan.frame.x >= 0. && plan.frame.y >= 0., "{of}");
                        assert!(plan.frame.x + plan.frame.width <= all.width + 0.01, "{of}");
                        assert!(plan.shown > 0 || list.rows.is_empty(), "{of}");
                        if high >= 400. && zoom == Zoom::One {
                            assert!(plan.frame.y + plan.frame.height <= high, "{of}");
                            assert!(clear(&plan, cursor.1), "{of}");
                        }
                        // the parts don't lie over each other, and end where the frame does
                        let parts = [
                            plan.arguments.as_ref().map(|a| a.0),
                            Some(plan.rows),
                            plan.only,
                            plan.foot.as_ref().map(|f| f.0),
                            plan.info.as_ref().map(|i| i.0),
                        ];
                        let parts: Vec<_> = parts.into_iter().flatten().collect();
                        for (n, part) in parts.iter().enumerate() {
                            assert!(part.is_within(&plan.frame), "{part:?} of {of}");
                            for other in &parts[n + 1..] {
                                let over = part.intersection(other);
                                assert!(over.is_none_or(|o| o.width < 0.1 || o.height < 0.1), "{of}");
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn in_a_narrow_window_the_details_go_under_the_rows() {
    let list = many(6);
    let plan = plan(&list, (29, 0), Size::new(520., 400.));
    let info = plan.info.as_ref().unwrap();
    assert_eq!(plan.frame.width, 47. * 8. + 2.);
    assert!(info.0.y >= plan.rows.y + plan.rows.height && plan.kinds);
    // in a low one the rows are worth more
    let low = self::plan(&list, (29, 0), Size::new(520., 170.));
    assert_eq!(low.info, None);
    assert!(low.shown >= 4);
}

#[test]
fn in_a_window_narrower_than_the_list_there_are_only_names() {
    let plan = plan(&many(6), (20, 0), Size::new(320., 300.));
    assert_eq!((plan.frame.x, plan.frame.width), (0., 320.));
    assert!(!plan.kinds && plan.info.is_none());
    let keys: Vec<_> = plan.foot.unwrap().1.iter().map(|hint| hint.key).collect();
    assert_eq!(keys, ["tab", "↓"]);
}

#[test]
fn it_shows_eight_rows_at_most() {
    assert_eq!(plan(&many(40), (29, 2), WINDOW).shown, 8);
    assert_eq!(plan(&many(3), (29, 2), WINDOW).shown, 3);
    let one = plan(&many(40), (29, 2), WINDOW);
    let (all, part) = one.bar(32).unwrap();
    assert!((part.y + part.height - all.y - all.height).abs() < 0.01);
    assert_eq!(one.scrolled(0, Some(39)), 32);
}

#[test]
fn the_sizes_are_the_same_but_larger() {
    let small = plan(&many(5), (9, 2), Size::new(4000., 2000.));
    let large = Look {
        zoom: Zoom::Three,
        ..look((9, 2))
    };
    let large = Plan::new(&many(5), &large, Size::new(4000., 2000.));
    assert_eq!(large.row, 3. * small.row);
    assert_eq!(large.rows.width, 3. * small.rows.width);
    assert_eq!(large.shown, small.shown);
}

// ---- what it says

fn keys(list: &Popover) -> Vec<String> {
    let foot = plan(list, (29, 2), WINDOW).foot;
    let hints = foot.map(|foot| foot.1).unwrap_or_default();
    hints
        .iter()
        .map(|hint| format!("{} {}", hint.key, hint.does))
        .collect()
}

#[test]
fn the_foot_says_what_the_keys_do_now() {
    let mut list = many(3);
    assert_eq!(keys(&list), ["tab take", "↓ choose", "ctrl space less"]);
    list.moved = true;
    list.details = false;
    assert_eq!(keys(&list), ["enter take", "↑↓ choose", "ctrl space more"]);
    let runs = Look {
        enter: Enter::Run,
        ..look((29, 2))
    };
    let foot = Plan::new(&list, &runs, WINDOW).foot.unwrap();
    assert_eq!(foot.1[0].key, "tab");

    list.only = Some(words("make"));
    assert_eq!(keys(&list), ["enter take", "↑↓ choose", "ctrl space ask make"]);
    list.moved = false;
    assert_eq!(keys(&list), ["tab ask make", "↓ choose", "esc close"]);
    list.asking = true;
    assert_eq!(keys(&list), ["esc stop asking"]);
}

#[test]
fn by_gamepad_the_strip_says_it() {
    let pad = Look {
        no_foot: true,
        ..look((29, 2))
    };
    assert_eq!(Plan::new(&many(3), &pad, WINDOW).foot, None);
    let says = |list: &Popover| {
        let actions = actions(list, Enter::Chosen);
        let all = actions.list(haiiro_iced::pad::Kind::One);
        all.iter().map(|(_, does)| (*does).to_owned()).collect::<Vec<_>>()
    };
    let mut list = many(3);
    assert!(says(&list).contains(&"enter".to_owned()));
    list.moved = true;
    assert!(says(&list).contains(&"take".to_owned()));
}

#[test]
fn the_arguments_light_the_one_you_are_at() {
    let of = Arguments {
        signature: sort_by(),
        at: Some(1),
    };
    let block = say::arguments(&of, 44);
    assert_eq!(
        said(&block),
        ["sort-by ...comparator --reverse -r", "--natural -n"]
    );
    let now: Vec<_> = block.iter().flatten().filter(|(_, p)| p.now).collect();
    assert_eq!(now.len(), 1);
    assert_eq!(now[0].1.text, "--reverse -r");
}

#[test]
fn a_long_signature_keeps_the_one_you_are_at() {
    let mut of = Arguments {
        signature: sort_by(),
        at: Some(39),
    };
    let flag = of.signature.parameters[2].clone();
    of.signature.parameters.resize(60, flag);
    of.signature.parameters[39].name = words("here");
    let block = say::arguments(&of, 44);
    assert_eq!(block.len(), 3);
    assert!(said(&block).concat().contains("--here"));
    for line in said(&block) {
        assert!(cells(&line) <= 44, "{line}");
    }
}

#[test]
fn a_command_says_what_it_takes_and_gives() {
    let mut list = list("ls | so", &[(Kind::Command, "sort-by")]);
    let row = &mut list.rows[0].suggestion;
    *row = row.clone().about("Sort by the given cell path or closure.");
    row.signature = Some(Box::new(sort_by()));
    let said = details(&list);
    assert_eq!(said[0], "sort-by ...comparator --reverse -r");
    let text = said.join("\n");
    assert!(text.contains("Sort by the given cell path or closure."), "{text}");
    assert!(
        text.contains("comparator  cell path or closure, any number"),
        "{text}"
    );
    assert!(text.contains("takes       list, record"), "{text}");
    assert!(text.contains("gives       the same type"), "{text}");
}

#[test]
fn an_earlier_line_says_when_where_and_how_it_ran() {
    let mut list = list("cargo te", &[(Kind::History, "test -p hecate-seance --lib")]);
    let says = |ran: Ran, list: &mut Popover| {
        list.rows[0].suggestion.ran = Some(Box::new(ran));
        details(list)
    };
    let all = Ran {
        when: now().checked_sub(Duration::from_secs(7300)),
        folder: Some(words("/home/cakes/src/hecate")),
        took: Some(Duration::from_secs(15)),
        status: Some(0),
    };
    assert_eq!(
        says(all.clone(), &mut list),
        [
            "cargo test -p hecate-seance --lib",
            "A line you ran before.",
            "ran    2 hours ago",
            "in     ~/src/hecate",
            "ended  well, after 15 s",
        ]
    );
    let failed = Ran {
        status: Some(101),
        took: Some(Duration::from_secs(61)),
        ..all
    };
    assert_eq!(says(failed, &mut list)[4], "ended  with 101, after 1 min 1 s");
    // what nobody knows isn't made up, and a clock that was put back is not a reason to
    let little = Ran {
        when: now().checked_add(Duration::from_secs(60)),
        ..Ran::default()
    };
    assert_eq!(says(little, &mut list).len(), 2);
}

#[test]
fn a_field_says_its_type_and_a_file_its_path() {
    let fields = list("$env.xd", &[]);
    let row = Suggestion::new("XDG_RUNTIME_DIR", Kind::Field, 5..7).about("string");
    let fields = Popover {
        rows: vec![Row {
            suggestion: row,
            lit: vec![],
        }],
        ..fields
    };
    assert_eq!(details(&fields)[0], "$env.XDG_RUNTIME_DIR");
    assert!(details(&fields).contains(&"type   string".to_owned()));

    let files = list("open ../c", &[(Kind::File, "../Cargo.toml")]);
    assert_eq!(details(&files)[0], "~/Cargo.toml");
}

#[test]
fn a_flag_shows_its_short_form() {
    let mut list = list("ls | sort-by -", &[(Kind::Flag, "--reverse"), (Kind::Flag, "-n")]);
    assert_eq!(say::behind(&list, &list.rows[0]), "");
    list.arguments = Some(Arguments {
        signature: sort_by(),
        at: None,
    });
    assert_eq!(say::behind(&list, &list.rows[0]), " -r");
    assert_eq!(say::behind(&list, &list.rows[1]), "");
    let said = details(&list);
    assert_eq!(said[0], "--reverse -r");
    assert!(
        said.contains(&"takes  nothing: it is a switch".to_owned()),
        "{said:?}"
    );
}

#[test]
fn lit_letters_survive_a_cut_name() {
    assert_eq!(
        parts("sort", &[0..1, 2..3]),
        [("s", true), ("o", false), ("r", true), ("t", false)]
    );
    assert_eq!(
        parts("日本…", &[3..6, 6..9]),
        [("日", false), ("本", true), ("…", false)]
    );
    assert_eq!(parts("ab", &[]), [("ab", false)]);
    // a range that is inside a letter
    assert_eq!(parts("éa", &[0..1, 2..3]), [("é", false), ("a", true)]);
}

// ---- how it is drawn

/// The colour at a place of what [`Ui::draw`] gives.
fn colour(pixels: &[u8], size: Size, at: Point) -> [u8; 3] {
    let n = 4 * (at.y as usize * size.width as usize + at.x as usize);
    [pixels[n], pixels[n + 1], pixels[n + 2]]
}

/// Where the picture with the list isn't the one without it.
fn changed(pixels: &[u8], size: Size) -> Option<Rectangle> {
    let without = Ui::sized(view(None, |act: Act| act), size).draw();
    let (mut from, mut to) = (Point::new(f32::MAX, f32::MAX), Point::ORIGIN);
    for (n, (a, b)) in pixels.chunks(4).zip(without.chunks(4)).enumerate() {
        if a != b {
            let (x, y) = ((n % size.width as usize) as f32, (n / size.width as usize) as f32);
            from = Point::new(from.x.min(x), from.y.min(y));
            to = Point::new(to.x.max(x + 1.), to.y.max(y + 1.));
        }
    }
    (to.x > 0.).then(|| Rectangle::new(from, Size::new(to.x - from.x, to.y - from.y)))
}

#[test]
fn it_is_drawn_where_it_is_pressed() {
    let mut list = many(5);
    (list.chosen, list.moved) = (1, true);
    let pixels = ui(&list).draw();
    let plan = plan(&list, (29, 2), WINDOW);
    let drawn = changed(&pixels, WINDOW).unwrap();
    // with its shadow
    let shadow = Size::new(plan.frame.width + plan.u, plan.frame.height + plan.u);
    assert_eq!(drawn, Rectangle::new(plan.frame.position(), shadow));
    let in_row = |n| colour(&pixels, WINDOW, plan.row_at(n).position() + Vector::new(3., 3.));
    assert_ne!(in_row(1), in_row(0));
    assert_eq!(in_row(2), in_row(0));
}

#[test]
fn it_opens_upwards_without_a_shadow() {
    let list = many(5);
    let pixels = Ui::sized(shown(&list).cursor(29, 22), WINDOW).draw();
    let plan = plan(&list, (29, 22), WINDOW);
    assert_eq!(changed(&pixels, WINDOW), Some(plan.frame));
}
