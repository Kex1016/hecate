use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::button::*;
use super::evdev::{self, Decoder, Input, Node, Range};
use super::*;
use crate::config::Config;

fn ev(button: Button, pressed: bool) -> PadEvent {
    PadEvent {
        pad: 1,
        button,
        pressed,
    }
}

fn ms(t0: Instant, n: u64) -> Instant {
    t0 + Duration::from_millis(n)
}

fn sb() -> ShellButton {
    ShellButton::new(
        Which::ViewMenu,
        Binds::parse(&Config::default().gamepad.binds, Which::ViewMenu),
    )
}

// ── the shell button ──

#[test]
fn view_and_menu_together_tap() {
    let mut s = sb();
    let t = Instant::now();
    assert!(s.feed(ev(Button::View, true), t).is_empty());
    assert!(s.feed(ev(Button::Menu, true), ms(t, 40)).is_empty());
    assert_eq!(
        s.feed(ev(Button::Menu, false), ms(t, 120)),
        vec![Out::Tap { pad: 1 }]
    );
    // the other release is swallowed
    assert!(s.feed(ev(Button::View, false), ms(t, 130)).is_empty());
    assert!(!s.active());
    assert_eq!(s.deadline(), None);
}

#[test]
fn a_lone_press_passes_after_the_wait() {
    let mut s = sb();
    let t = Instant::now();
    assert!(s.feed(ev(Button::Menu, true), t).is_empty());
    assert_eq!(s.deadline(), Some(ms(t, 100)));
    assert!(s.tick(ms(t, 99)).is_empty());
    assert_eq!(s.tick(ms(t, 100)), vec![Out::Pass(ev(Button::Menu, true))]);
    assert_eq!(
        s.feed(ev(Button::Menu, false), ms(t, 300)),
        vec![Out::Pass(ev(Button::Menu, false))]
    );
    // the partner coming late is not the shell button
    let t = ms(t, 1000);
    s.feed(ev(Button::View, true), t);
    s.tick(ms(t, 150));
    assert_eq!(
        s.feed(ev(Button::Menu, true), ms(t, 200)),
        vec![Out::Pass(ev(Button::Menu, true))]
    );
}

#[test]
fn a_quick_lone_tap_is_not_eaten() {
    let mut s = sb();
    let t = Instant::now();
    s.feed(ev(Button::Menu, true), t);
    assert_eq!(
        s.feed(ev(Button::Menu, false), ms(t, 30)),
        vec![
            Out::Pass(ev(Button::Menu, true)),
            Out::Pass(ev(Button::Menu, false))
        ]
    );
}

#[test]
fn another_button_flushes_the_waiting_press_first() {
    let mut s = sb();
    let t = Instant::now();
    s.feed(ev(Button::View, true), t);
    assert_eq!(
        s.feed(ev(Button::A, true), ms(t, 20)),
        vec![Out::Pass(ev(Button::View, true)), Out::Pass(ev(Button::A, true))]
    );
}

#[test]
fn other_buttons_pass_at_once() {
    let mut s = sb();
    let t = Instant::now();
    assert_eq!(
        s.feed(ev(Button::A, true), t),
        vec![Out::Pass(ev(Button::A, true))]
    );
    assert_eq!(
        s.feed(ev(Button::A, false), t),
        vec![Out::Pass(ev(Button::A, false))]
    );
    // a repeat of a held button changes nothing
    s.feed(ev(Button::B, true), t);
    assert!(s.feed(ev(Button::B, true), t).is_empty());
}

/// A press that was passed on gets its release passed on too, even while the shell button is
/// down: the kit was left with A held, and a held-A "quit game" fired after A was let go.
#[test]
fn a_release_follows_its_press_through_the_shell_button() {
    let mut s = sb();
    let t = Instant::now();
    assert_eq!(
        s.feed(ev(Button::A, true), t),
        vec![Out::Pass(ev(Button::A, true))]
    );
    s.feed(ev(Button::View, true), ms(t, 10));
    s.feed(ev(Button::Menu, true), ms(t, 20));
    assert!(s.active());
    assert_eq!(
        s.feed(ev(Button::A, false), ms(t, 50)),
        vec![Out::Pass(ev(Button::A, false))]
    );
    // still a tap, and the shell button's own releases stay swallowed
    assert_eq!(
        s.feed(ev(Button::Menu, false), ms(t, 100)),
        vec![Out::Tap { pad: 1 }]
    );
    assert!(s.feed(ev(Button::View, false), ms(t, 110)).is_empty());
    assert!(!s.any_down());

    // let go after the shell button ended: passed as well
    let t = ms(t, 1000);
    s.feed(ev(Button::A, true), t);
    s.feed(ev(Button::View, true), ms(t, 10));
    s.feed(ev(Button::Menu, true), ms(t, 20));
    s.feed(ev(Button::Menu, false), ms(t, 60));
    s.feed(ev(Button::View, false), ms(t, 70));
    assert_eq!(
        s.feed(ev(Button::A, false), ms(t, 80)),
        vec![Out::Pass(ev(Button::A, false))]
    );

    // a lone View passed after the wait, let go while Guide is the shell button and down
    let mut s = ShellButton::new(Which::One(Button::Guide), Binds::default());
    s.feed(ev(Button::View, true), t);
    s.feed(ev(Button::Guide, true), ms(t, 10));
    assert_eq!(
        s.feed(ev(Button::View, false), ms(t, 20)),
        vec![Out::Pass(ev(Button::View, false))]
    );
}

/// A direction held from before the hold still points, and its release reaches both the square
/// menu and the kit.
#[test]
fn a_direction_held_into_a_hold_is_let_go_everywhere() {
    let mut s = sb();
    let t = Instant::now();
    s.feed(ev(Button::Up, true), t);
    s.feed(ev(Button::View, true), ms(t, 10));
    s.feed(ev(Button::Menu, true), ms(t, 20));
    assert_eq!(
        s.tick(ms(t, 280)),
        vec![Out::HoldStart { pad: 1 }, Out::HoldMove { pad: 1, dir: Dir::Up }]
    );
    assert_eq!(
        s.feed(ev(Button::Up, false), ms(t, 300)),
        vec![
            Out::HoldMove {
                pad: 1,
                dir: Dir::Centre
            },
            Out::Pass(ev(Button::Up, false))
        ]
    );
}

/// Letting go of another button doesn't end the wait for the shell button's second half.
#[test]
fn another_release_does_not_flush_the_waiting_press() {
    let mut s = sb();
    let t = Instant::now();
    s.feed(ev(Button::A, true), t);
    s.feed(ev(Button::View, true), ms(t, 10));
    assert_eq!(
        s.feed(ev(Button::A, false), ms(t, 20)),
        vec![Out::Pass(ev(Button::A, false))]
    );
    assert_eq!(s.pending(1), Some(Button::View));
    s.feed(ev(Button::Menu, true), ms(t, 40));
    assert!(s.active_on(1));
}

#[test]
fn hold_points_and_releases() {
    let mut s = sb();
    let t = Instant::now();
    s.feed(ev(Button::View, true), t);
    s.feed(ev(Button::Menu, true), ms(t, 10));
    assert_eq!(s.deadline(), Some(ms(t, 260)));
    assert_eq!(s.tick(ms(t, 260)), vec![Out::HoldStart { pad: 1 }]);
    assert_eq!(
        s.feed(ev(Button::Up, true), ms(t, 300)),
        vec![Out::HoldMove { pad: 1, dir: Dir::Up }]
    );
    assert_eq!(
        s.feed(ev(Button::Left, true), ms(t, 310)),
        vec![Out::HoldMove {
            pad: 1,
            dir: Dir::UpLeft
        }]
    );
    assert_eq!(
        s.feed(ev(Button::Up, false), ms(t, 320)),
        vec![Out::HoldMove {
            pad: 1,
            dir: Dir::Left
        }]
    );
    assert_eq!(
        s.feed(ev(Button::View, false), ms(t, 400)),
        vec![Out::HoldEnd { pad: 1 }]
    );
    // everything still down is swallowed on release
    assert!(s.feed(ev(Button::Left, false), ms(t, 410)).is_empty());
    assert!(s.feed(ev(Button::Menu, false), ms(t, 420)).is_empty());
}

#[test]
fn chords_fire_and_cancel_the_tap() {
    let mut s = sb();
    let t = Instant::now();
    s.feed(ev(Button::Menu, true), t);
    s.feed(ev(Button::View, true), ms(t, 50));
    assert_eq!(
        s.feed(ev(Button::RB, true), ms(t, 80)),
        vec![Out::Chord {
            pad: 1,
            action: "screenshot".into()
        }]
    );
    // the third button's release and the shell button's are swallowed, no tap, no hold
    assert!(s.feed(ev(Button::RB, false), ms(t, 100)).is_empty());
    assert!(s.tick(ms(t, 400)).is_empty());
    assert!(s.feed(ev(Button::View, false), ms(t, 500)).is_empty());
    assert!(s.feed(ev(Button::Menu, false), ms(t, 510)).is_empty());
}

#[test]
fn a_chord_repeats_while_the_shell_button_is_held() {
    let mut s = sb();
    let t = Instant::now();
    s.feed(ev(Button::View, true), t);
    s.feed(ev(Button::Menu, true), t);
    let up = Out::Chord {
        pad: 1,
        action: "volume +5".into(),
    };
    assert_eq!(s.feed(ev(Button::Up, true), ms(t, 30)), vec![up.clone()]);
    s.feed(ev(Button::Up, false), ms(t, 60));
    assert_eq!(s.feed(ev(Button::Up, true), ms(t, 90)), vec![up]);
}

#[test]
fn an_unbound_third_button_is_swallowed() {
    let mut s = sb();
    let t = Instant::now();
    s.feed(ev(Button::View, true), t);
    s.feed(ev(Button::Menu, true), t);
    // (X is the keyboard's chord since W2; A is free)
    assert!(s.feed(ev(Button::A, true), ms(t, 30)).is_empty());
    assert!(s.feed(ev(Button::A, false), ms(t, 40)).is_empty());
    // still a tap when released before the hold
    assert_eq!(
        s.feed(ev(Button::View, false), ms(t, 100)),
        vec![Out::Tap { pad: 1 }]
    );
}

#[test]
fn guide_mode() {
    let mut binds = BTreeMap::new();
    binds.insert("Guide".to_owned(), "menu".to_owned());
    binds.insert("Guide+RB".to_owned(), "screenshot".to_owned());
    let guide = Which::One(Button::Guide);
    let mut s = ShellButton::new(guide, Binds::parse(&binds, guide));
    let t = Instant::now();
    // View and Menu pass at once in guide mode
    assert_eq!(
        s.feed(ev(Button::Menu, true), t),
        vec![Out::Pass(ev(Button::Menu, true))]
    );
    s.feed(ev(Button::Menu, false), t);
    assert!(s.feed(ev(Button::Guide, true), t).is_empty());
    assert_eq!(
        s.feed(ev(Button::Guide, false), ms(t, 100)),
        vec![Out::Tap { pad: 1 }]
    );
    s.feed(ev(Button::Guide, true), ms(t, 1000));
    assert_eq!(
        s.feed(ev(Button::RB, true), ms(t, 1010)),
        vec![Out::Chord {
            pad: 1,
            action: "screenshot".into()
        }]
    );
    // "View+Menu+RB" means the same chord in guide mode
    let s = ShellButton::new(guide, Binds::parse(&Config::default().gamepad.binds, guide));
    assert_eq!(s.binds.tap(), Some("menu"));
}

#[test]
fn two_pads_are_kept_apart() {
    let mut s = sb();
    let t = Instant::now();
    s.feed(ev(Button::View, true), t);
    let other = PadEvent {
        pad: 2,
        button: Button::Menu,
        pressed: true,
    };
    // pad 1's View passes when pad 2 does something, and pad 2's Menu waits on its own
    let out = s.feed(other, ms(t, 10));
    assert!(out.is_empty(), "{out:?}");
    assert_eq!(s.tick(ms(t, 100)), vec![Out::Pass(ev(Button::View, true))]);
    s.forget(2);
    assert_eq!(s.deadline(), None);
}

#[test]
fn binds_parse() {
    let mut m = BTreeMap::new();
    m.insert("View+Menu+RB".into(), "screenshot".into());
    m.insert("back+start+lb".into(), "record".into());
    m.insert("LB+RB".into(), "nope".into());
    m.insert("View+Menu+Bogus".into(), "nope".into());
    let b = Binds::parse(&m, Which::ViewMenu);
    assert_eq!(b.chords.len(), 2);
    assert_eq!(b.chords[&BTreeSet::from([Button::LB])], "record");
    assert_eq!(b.bad.len(), 2);
    assert_eq!(
        Binds::key_of(&BTreeSet::from([Button::RB]), Which::ViewMenu),
        "View+Menu+RB"
    );
    assert_eq!(chord_of("Guide", Which::ViewMenu), Some(BTreeSet::new()));
    assert_eq!(chord_of("View", Which::ViewMenu), None);
    // a Nintendo pad's names, and a grip as the shell button
    assert_eq!(
        chord_of("Minus+Plus+R4", Which::ViewMenu),
        Some(BTreeSet::from([Button::R4]))
    );
    let l4 = Which::One(Button::L4);
    assert_eq!(chord_of("L4+RB", l4), Some(BTreeSet::from([Button::RB])));
    assert_eq!(chord_of("L4+RB", Which::ViewMenu), None);
    assert_eq!(chord_of("View+Menu+RB", l4), Some(BTreeSet::from([Button::RB])));
    assert_eq!(Binds::key_of(&BTreeSet::from([Button::RB]), l4), "L4+RB");
}

#[test]
fn shell_button_names() {
    assert_eq!(Which::parse("view+menu"), Which::ViewMenu);
    assert_eq!(Which::parse("minus+plus"), Which::ViewMenu);
    assert_eq!(Which::parse("Plus+Minus"), Which::ViewMenu);
    assert_eq!(Which::parse("guide"), Which::One(Button::Guide));
    assert_eq!(Which::parse("home"), Which::One(Button::Guide));
    assert_eq!(Which::parse("capture"), Which::One(Button::Capture));
    assert_eq!(Which::parse("paddle2"), Which::One(Button::L4));
    // a direction, half the pair or nonsense: the default
    assert_eq!(Which::parse("up"), Which::ViewMenu);
    assert_eq!(Which::parse("plus"), Which::ViewMenu);
    assert_eq!(Which::parse("bogus"), Which::ViewMenu);
    for b in Button::ALL {
        assert_eq!(Button::parse(b.name()), Some(b));
    }
}

#[test]
fn a_grip_is_the_shell_button() {
    let l4 = Which::One(Button::L4);
    let mut binds = BTreeMap::new();
    binds.insert("L4".to_owned(), "menu".to_owned());
    binds.insert("View+Menu+RB".to_owned(), "screenshot".to_owned());
    let mut s = ShellButton::new(l4, Binds::parse(&binds, l4));
    let t = Instant::now();
    assert!(s.feed(ev(Button::L4, true), t).is_empty());
    assert_eq!(
        s.feed(ev(Button::RB, true), ms(t, 20)),
        vec![Out::Chord {
            pad: 1,
            action: "screenshot".into()
        }]
    );
    s.feed(ev(Button::RB, false), ms(t, 40));
    s.feed(ev(Button::L4, false), ms(t, 60));
    assert!(s.feed(ev(Button::L4, true), ms(t, 1000)).is_empty());
    assert_eq!(
        s.feed(ev(Button::L4, false), ms(t, 1100)),
        vec![Out::Tap { pad: 1 }]
    );
    // - and + pass straight through to the game
    assert_eq!(
        s.feed(ev(Button::Menu, true), ms(t, 2000)),
        vec![Out::Pass(ev(Button::Menu, true))]
    );
}

// ── per-controller maps ──

fn node(vendor: u16, product: u16, name: &str) -> Node {
    Node {
        id: 9,
        path: "/dev/input/event9".into(),
        name: name.into(),
        vendor,
        product,
        virtual_: false,
    }
}

fn controller(
    layout: &str,
    labels: bool,
    buttons: &[(&str, &str)],
) -> crate::config::schema::GamepadController {
    crate::config::schema::GamepadController {
        layout: layout.into(),
        labels,
        buttons: buttons
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
        ..Default::default()
    }
}

#[test]
fn key_codes_parse() {
    use mapping::parse_code;
    assert_eq!(parse_code("BTN_START"), Some(0x13b));
    assert_eq!(parse_code("btn_z"), Some(0x135));
    assert_eq!(parse_code("BTN_TRIGGER_HAPPY1"), Some(0x2c0));
    assert_eq!(parse_code("BTN_TRIGGER_HAPPY40"), Some(0x2e7));
    assert_eq!(parse_code("BTN_TRIGGER_HAPPY41"), None);
    assert_eq!(parse_code("0x2c4"), Some(0x2c4));
    assert_eq!(parse_code("315"), Some(0x13b));
    assert_eq!(parse_code("KEY_NOPE"), None);
}

#[test]
fn nintendo_pads_by_default() {
    let pro = node(0x057e, 0x2009, "Nintendo Switch Pro Controller");
    let (m, bad) = mapping::resolve(&pro, &BTreeMap::new());
    assert!(bad.is_empty());
    assert_eq!(m.glyphs.layout, mapping::Layout::Nintendo);
    // hid-nintendo: + is BTN_START, - BTN_SELECT, Capture BTN_Z, faces by place
    let mut d = Decoder::new(BTreeMap::new(), 0.35);
    d.map = m;
    let press = |d: &mut Decoder, code| d.decode(1, 1, code, 1);
    assert_eq!(press(&mut d, 0x13b)[0].button, Button::Menu);
    assert_eq!(press(&mut d, 0x13a)[0].button, Button::View);
    assert_eq!(press(&mut d, 0x135)[0].button, Button::Capture);
    assert_eq!(press(&mut d, 0x130)[0].button, Button::A);
    assert_eq!(press(&mut d, 0x131)[0].button, Button::B);
    // top is Y and left is X by place (hid-nintendo sends BTN_NORTH and BTN_WEST)
    assert_eq!(press(&mut d, 0x133)[0].button, Button::Y);
    assert_eq!(press(&mut d, 0x134)[0].button, Button::X);
    // an Xbox pad keeps BTN_Z unmapped
    let (m, _) = mapping::resolve(
        &node(0x045e, 0x0b12, "Xbox Wireless Controller"),
        &BTreeMap::new(),
    );
    assert_eq!(m.glyphs.layout, mapping::Layout::Xbox);
    assert_eq!(m.key(0x135, evdev::key_button), None);
    // 8BitDo pads in Switch mode say they are a Pro Controller
    assert!(mapping::is_nintendo(&node(0x2dc8, 0x3106, "Pro Controller")));
}

#[test]
fn controller_maps_from_the_config() {
    let pad = node(0x2dc8, 0x6012, "8BitDo Ultimate 2 Wireless");
    let mut cfg = BTreeMap::new();
    cfg.insert(
        "2dc8:6012".to_owned(),
        controller(
            "nintendo",
            false,
            &[
                ("BTN_TRIGGER_HAPPY1", "L4"),
                ("BTN_TRIGGER_HAPPY2", "R4"),
                ("BTN_TRIGGER_HAPPY3", "paddle4"),
                ("BTN_TRIGGER_HAPPY4", "R5"),
                ("BTN_C", "Capture"),
                ("BTN_MODE", "none"),
                ("BTN_NOPE", "A"),
                ("BTN_SOUTH", "Bogus"),
            ],
        ),
    );
    // a name entry matches too, but the id entry is laid over it
    cfg.insert(
        "ultimate".to_owned(),
        controller("xbox", false, &[("BTN_TRIGGER_HAPPY1", "R5")]),
    );
    // another pad's entry doesn't apply
    cfg.insert(
        "057e:2009".to_owned(),
        controller("", true, &[("BTN_SOUTH", "Capture")]),
    );
    let (m, bad) = mapping::resolve(&pad, &cfg);
    assert_eq!(bad.len(), 2, "{bad:?}");
    assert_eq!(m.glyphs.layout, mapping::Layout::Nintendo);
    let mut d = Decoder::new(BTreeMap::new(), 0.35);
    d.map = m;
    // TRIGGER_HAPPY1..4 are grips here, not xpad's D-pad
    let mut got = Vec::new();
    for code in 0x2c0..=0x2c3 {
        got.extend(d.decode(1, 1, code, 1).into_iter().map(|e| e.button));
    }
    assert_eq!(got, vec![Button::L4, Button::R4, Button::L5, Button::R5]);
    assert_eq!(d.decode(1, 1, 0x132, 1)[0].button, Button::Capture);
    assert!(d.decode(1, 1, 0x13c, 1).is_empty(), "Home ignored");
    assert_eq!(
        d.decode(1, 1, 0x130, 1)[0].button,
        Button::A,
        "a bad entry is skipped"
    );
    // without a map they still are directions (xpad's wireless 360)
    let mut plain = Decoder::new(BTreeMap::new(), 0.35);
    assert_eq!(plain.decode(1, 1, 0x2c2, 1)[0].button, Button::Up);
}

/// The menu's reader and the kit's (gilrs) agree on every button of a pad SDL knows, and on
/// those the config names.
#[test]
fn both_readers_use_one_map() {
    use mapping::{Hw, Sdl, resolve_with};
    let sdl = |keys: &[(u16, Button)], other: &[Button]| Hw {
        sdl: Some(Sdl {
            keys: keys.iter().copied().collect(),
            named: keys
                .iter()
                .map(|(_, b)| *b)
                .chain(other.iter().copied())
                .collect(),
        }),
        hat: true,
    };
    let both = |m: &mapping::Map, code: u16, gilrs: Option<Button>| {
        let menu = m.key(code, evdev::key_button);
        assert_eq!(menu, m.gilrs(Some(code), gilrs), "{code:#x}");
        menu
    };
    let none = BTreeMap::new();

    // a PS4 pad with its line: cross at the bottom, triangle on top, L2 on an axis, so the
    // key it also sends at a light touch is no second LT
    let ds4 = node(0x054c, 0x09cc, "Wireless Controller");
    let line = sdl(
        &[
            (0x130, Button::A),
            (0x131, Button::B),
            (0x133, Button::Y),
            (0x134, Button::X),
        ],
        &[Button::LT, Button::Up],
    );
    let (m, _) = resolve_with(&ds4, line, &none);
    assert_eq!(both(&m, 0x130, Some(Button::A)), Some(Button::A));
    assert_eq!(both(&m, 0x133, Some(Button::Y)), Some(Button::Y));
    assert_eq!(both(&m, 0x134, Some(Button::X)), Some(Button::X));
    assert_eq!(both(&m, 0x138, None), None);
    // and without one, by Sony's drivers
    let (m, _) = mapping::resolve(&ds4, &none);
    assert_eq!(both(&m, 0x133, None), Some(Button::Y));
    assert_eq!(both(&m, 0x134, None), Some(Button::X));

    // a Switch pad whose line names the faces by label goes by place all the same
    let pro = node(0x057e, 0x2009, "Nintendo Switch Pro Controller");
    let by_label = || {
        sdl(
            &[
                (0x130, Button::B),
                (0x131, Button::A),
                (0x133, Button::X),
                (0x134, Button::Y),
            ],
            &[],
        )
    };
    let (m, _) = resolve_with(&pro, by_label(), &none);
    assert_eq!(both(&m, 0x130, Some(Button::B)), Some(Button::A));
    assert_eq!(both(&m, 0x133, Some(Button::X)), Some(Button::Y));
    assert_eq!(both(&m, 0x135, None), Some(Button::Capture));
    // `labels` turns the faces around for both
    let cfg = [(
        "057e:2009".to_owned(),
        controller("", true, &[("BTN_TRIGGER_HAPPY1", "L4"), ("BTN_SELECT", "none")]),
    )]
    .into();
    let (m, _) = resolve_with(&pro, by_label(), &cfg);
    assert_eq!(both(&m, 0x131, Some(Button::A)), Some(Button::A));
    assert_eq!(both(&m, 0x130, Some(Button::B)), Some(Button::B));
    // the config's own codes
    assert_eq!(both(&m, 0x2c0, None), Some(Button::L4));
    assert_eq!(both(&m, 0x13a, Some(Button::View)), None, "ignored");

    // a wireless 360's D-pad comes on BTN_TRIGGER_HAPPY*; with a hat those are extra buttons
    let x360 = node(0x045e, 0x0719, "Xbox 360 Wireless Receiver");
    let (m, _) = mapping::resolve(&x360, &none);
    assert_eq!(both(&m, 0x2c2, None), Some(Button::Up));
    let hat = Hw {
        hat: true,
        ..Hw::default()
    };
    let (m, _) = resolve_with(&x360, hat, &none);
    assert_eq!(both(&m, 0x2c2, None), None);
    // what gilrs makes of a hat or an analog trigger has no key: its name counts
    assert_eq!(m.gilrs(None, Some(Button::Up)), Some(Button::Up));
}

/// A map that changes while a key is down doesn't turn its release into another button's.
#[test]
fn a_release_is_the_button_that_was_pressed() {
    let mut d = Decoder::new(BTreeMap::new(), 0.35);
    assert_eq!(d.decode(1, 1, 0x133, 1), vec![ev(Button::X, true)]);
    d.map.keys.insert(0x133, Some(Button::Y));
    assert_eq!(d.decode(1, 1, 0x133, 0), vec![ev(Button::X, false)]);
    assert_eq!(d.decode(1, 1, 0x133, 1), vec![ev(Button::Y, true)]);
}

#[test]
fn labels_swap_the_faces_on_a_nintendo_pad() {
    let pro = node(0x057e, 0x2009, "Pro Controller");
    let mut cfg = BTreeMap::new();
    cfg.insert("057e:2009".to_owned(), controller("", true, &[]));
    let (m, _) = mapping::resolve(&pro, &cfg);
    let mut d = Decoder::new(BTreeMap::new(), 0.35);
    d.map = m;
    // the right button (BTN_EAST, labelled A) is A now
    assert_eq!(d.decode(1, 1, 0x131, 1)[0].button, Button::A);
    assert_eq!(d.decode(1, 1, 0x130, 1)[0].button, Button::B);
    assert_eq!(d.decode(1, 1, 0x133, 1)[0].button, Button::X);
    assert_eq!(d.decode(1, 1, 0x134, 1)[0].button, Button::Y);
    // a button set by hand is taken as written, not swapped
    let mut cfg = BTreeMap::new();
    cfg.insert(
        "057e:2009".to_owned(),
        controller("", true, &[("BTN_SOUTH", "A")]),
    );
    let (m, _) = mapping::resolve(&pro, &cfg);
    assert_eq!(m.key(0x130, evdev::key_button), Some(Button::A));
    assert_eq!(m.key(0x131, evdev::key_button), Some(Button::A));
    // an Xbox pad ignores `labels`
    let mut cfg = BTreeMap::new();
    cfg.insert("xbox".to_owned(), controller("", true, &[]));
    let (m, _) = mapping::resolve(&node(0x045e, 0x0b12, "Xbox Wireless Controller"), &cfg);
    assert_eq!(m.key(0x130, evdev::key_button), Some(Button::A));
}

// ── the reader's decoding ──

#[test]
fn keys_hat_stick_and_triggers() {
    let mut d = Decoder::new(BTreeMap::new(), 0.35);
    let p = |b, pr| PadEvent {
        pad: 7,
        button: b,
        pressed: pr,
    };
    assert_eq!(d.decode(7, 1, 0x130, 1), vec![p(Button::A, true)]);
    assert!(d.decode(7, 1, 0x130, 2).is_empty(), "autorepeat");
    assert_eq!(d.decode(7, 1, 0x13a, 1), vec![p(Button::View, true)]);
    assert_eq!(d.decode(7, 1, 0x133, 1), vec![p(Button::X, true)]);
    // hat
    assert_eq!(d.decode(7, 3, 0x11, -1), vec![p(Button::Up, true)]);
    assert_eq!(
        d.decode(7, 3, 0x11, 1),
        vec![p(Button::Up, false), p(Button::Down, true)]
    );
    assert_eq!(d.decode(7, 3, 0x11, 0), vec![p(Button::Down, false)]);
    // the stick: past 0.35 presses, it lets go only under 0.28
    assert!(d.decode(7, 3, 0x00, 10_000).is_empty());
    assert_eq!(d.decode(7, 3, 0x00, 13_000), vec![p(Button::Right, true)]);
    assert!(d.decode(7, 3, 0x00, 10_000).is_empty());
    assert_eq!(d.decode(7, 3, 0x00, 8_000), vec![p(Button::Right, false)]);
    // the stick and the D-pad pointing the same way are one press
    d.decode(7, 3, 0x10, 1);
    assert!(d.decode(7, 3, 0x00, 30_000).is_empty());
    assert!(d.decode(7, 3, 0x10, 0).is_empty());
    assert_eq!(d.decode(7, 3, 0x00, 0), vec![p(Button::Right, false)]);
    // analog triggers
    assert_eq!(d.decode(7, 3, 0x02, 200), vec![p(Button::LT, true)]);
    assert!(d.decode(7, 3, 0x02, 110).is_empty());
    assert_eq!(d.decode(7, 3, 0x02, 50), vec![p(Button::LT, false)]);
    // xpad's dpad_to_buttons
    assert_eq!(d.decode(7, 1, 0x2c0, 1), vec![p(Button::Left, true)]);
}

#[test]
fn ranges_from_the_device() {
    let mut ranges = BTreeMap::new();
    ranges.insert(0x05, Range { min: 0, max: 1023 });
    let mut d = Decoder::new(ranges, 0.35);
    assert!(d.decode(1, 3, 0x05, 400).is_empty());
    assert_eq!(d.decode(1, 3, 0x05, 600).len(), 1);
    assert!(
        (Range {
            min: -32768,
            max: 32767
        }
        .norm(0))
        .abs()
            < 0.001
    );
}

#[test]
fn capability_bitmaps() {
    // BTN_GAMEPAD (0x130 = 304) is bit 48 of the fifth 64-bit word from the right.
    let xpad = "7cdb000000000000 0 0 0 0";
    assert!(evdev::has_bit(xpad, 0x130));
    assert!(!evdev::has_bit("1 0 0 0 0", 0x130));
    assert!(!evdev::has_bit("", 0x130));
    // a keyboard: KEY_ESC and friends, no gamepad bit
    assert!(!evdev::has_bit("fffffffffffffffe", 0x130));
}

fn fake_node(sys: &std::path::Path, n: u32, key: &str, abs: &str, vendor: &str, name: &str) {
    let d = sys.join(format!("event{n}")).join("device");
    std::fs::create_dir_all(d.join("capabilities")).unwrap();
    std::fs::create_dir_all(d.join("id")).unwrap();
    std::fs::write(d.join("capabilities/key"), key).unwrap();
    std::fs::write(d.join("capabilities/abs"), abs).unwrap();
    std::fs::write(d.join("id/vendor"), vendor).unwrap();
    std::fs::write(d.join("id/product"), "028e").unwrap();
    std::fs::write(d.join("name"), name).unwrap();
}

#[test]
fn pad_nodes_from_sysfs() {
    let dir = tempfile::tempdir().unwrap();
    let sys = dir.path();
    fake_node(
        sys,
        4,
        "7cdb000000000000 0 0 0 0",
        "3003f",
        "045e",
        "Microsoft X-Box 360 pad",
    );
    // a dongle's keyboard node: keys, no gamepad bit
    fake_node(sys, 5, "fffffffffffffffe", "0", "045e", "keyboard");
    // gamepad keys but no axes
    fake_node(sys, 6, "7cdb000000000000 0 0 0 0", "0", "045e", "buttons only");
    let nodes = evdev::pad_nodes_in(sys, std::path::Path::new("/dev/input"), false);
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].id, 4);
    assert_eq!(nodes[0].path, std::path::Path::new("/dev/input/event4"));
    assert!(nodes[0].is_360());
    assert!(!nodes[0].virtual_);
}

#[test]
fn uinput_pads_count_only_for_steam_or_tests() {
    let dir = tempfile::tempdir().unwrap();
    let sys = dir.path().join("devices/virtual/input");
    std::fs::create_dir_all(&sys).unwrap();
    let key = "7cdb000000000000 0 0 0 0";
    fake_node(&sys, 7, key, "3003f", "045e", "hecate test pad");
    fake_node(&sys, 8, key, "3003f", "28de", "Steam virtual pad");
    let dev = std::path::Path::new("/dev/input");
    let ids = |any| {
        evdev::pad_nodes_in(&sys, dev, any)
            .iter()
            .map(|n| (n.id, n.virtual_))
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(false), vec![(8, true)]);
    assert_eq!(ids(true), vec![(7, true), (8, true)]);
}

#[test]
fn process_trees() {
    let parents = BTreeMap::from([(10, 1), (11, 10), (12, 11), (13, 1), (14, 12)]);
    let mut d = descendants(&parents, 10);
    d.sort();
    assert_eq!(d, vec![11, 12, 14]);
    assert!(descendants(&parents, 14).is_empty());
}

// ── actions ──

#[test]
fn actions_parse() {
    use actions::{Action, parse};
    assert_eq!(parse("volume +5"), Some(Action::VolumeBy(5)));
    assert_eq!(parse("volume -10%"), Some(Action::VolumeBy(-10)));
    assert_eq!(parse("volume"), Some(Action::Volume));
    assert_eq!(parse("volume 0"), None);
    assert_eq!(parse("mic-mute"), Some(Action::MicMute));
    assert_eq!(
        parse("hecate:toggle_overview"),
        Some(Action::Hecate("toggle_overview".into()))
    );
    assert_eq!(parse("sh:true"), Some(Action::Sh("true".into())));
    assert_eq!(
        parse("shell:search query foo"),
        Some(Action::Shell(crate::ipc::Call::new("search", "query", &["foo"])))
    );
    assert_eq!(parse("shell:search"), None);
    assert_eq!(parse("nope"), None);
    for n in actions::NAMES {
        assert!(parse(n).is_some(), "{n}");
    }
    // every default the config ships is known
    let c = Config::default();
    for a in c
        .gamepad
        .menu
        .iter()
        .chain(&c.gamepad.square)
        .chain(c.gamepad.binds.values())
    {
        assert!(parse(a).is_some(), "{a}");
    }
    assert_eq!(
        actions::volume_command(-5).last().map(String::as_str),
        Some("5%-")
    );
}

#[test]
fn chords_as_shown() {
    use mapping::Layout;
    let g = |layout, labels| Glyphs { layout, labels };
    let xbox = g(Layout::Xbox, false);
    assert_eq!(chord_text("View+Menu+RB", Which::ViewMenu, xbox), "View+Menu+RB");
    assert_eq!(
        chord_text("View+Menu+RB", Which::ViewMenu, g(Layout::X360, false)),
        "Back+Start+RB"
    );
    assert_eq!(
        chord_text("View+Menu+RB", Which::One(Button::Guide), xbox),
        "Guide+RB"
    );
    assert_eq!(chord_text("View+Menu", Which::ViewMenu, xbox), "View+Menu");
    let nin = g(Layout::Nintendo, false);
    assert_eq!(chord_text("View+Menu+RB", Which::ViewMenu, nin), "Minus+Plus+R");
    assert_eq!(chord_text("View+Menu+Y", Which::ViewMenu, nin), "Minus+Plus+X");
    assert_eq!(
        chord_text("View+Menu+Y", Which::ViewMenu, g(Layout::Nintendo, true)),
        "Minus+Plus+Y"
    );
    assert_eq!(
        chord_text("View+Menu+LB", Which::One(Button::Guide), nin),
        "Home+L"
    );
    assert_eq!(chord_text("View+Menu+Up", Which::One(Button::L4), nin), "L4+Up");
    let pm = g(Layout::PlusMinus, false);
    assert_eq!(chord_text("View+Menu+Y", Which::ViewMenu, pm), "Minus+Plus+Y");
    assert_eq!(mapping::Layout::parse("plusminus"), Some(Layout::PlusMinus));
}

// ── the panel ──

fn ctx_with(fullscreen: bool) -> Ctx {
    let mut ctx = Ctx::new(Arc::new(Config::default()));
    let w = hecate_ipc::Window {
        id: 42,
        title: Some("Hollow Knight".into()),
        app_id: Some("hollow_knight.x86_64".into()),
        pid: None,
        workspace_id: None,
        is_focused: true,
        is_floating: false,
        is_urgent: false,
        layout: hecate_ipc::WindowLayout {
            window_size: (1920, 1080),
            tile_size: (1920.0, 1080.0),
            pos_in_scrolling_layout: None,
            tile_pos_in_workspace_view: None,
            window_offset_in_tile: (0.0, 0.0),
        },
        output: Some("DP-1".into()),
        geometry: hecate_ipc::Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        },
        stacking: 0,
        is_maximized: false,
        is_fullscreen: fullscreen,
        is_minimized: false,
        always_on_top: false,
        always_on_bottom: false,
        omnipresent: false,
        is_x11: false,
        focus_serial: 1,
        border_tint: None,
        skip_taskbar: false,
    };
    ctx.compositor.windows = vec![w];
    ctx.compositor.focused_window = Some(42);
    ctx
}

fn feed(m: &mut ShellMenu, b: Button, pressed: bool, ctx: &Ctx) {
    let _ = m.update(Message::Pad(Input::Event(ev(b, pressed))), ctx);
}

fn pad_node() -> Node {
    Node {
        id: 1,
        path: "/dev/input/event1".into(),
        name: "pad".into(),
        vendor: 0x045e,
        product: 0x02ea,
        virtual_: false,
    }
}

#[test]
fn the_menu_grabs_and_always_gives_back() {
    let _pads = test_pads();
    let ctx = ctx_with(true);
    assert_eq!(focused_game(&ctx).map(|g| g.window), Some(42));
    let mut m = ShellMenu::default();
    let _ = m.event(&Event::Enabled(true), &ctx);
    let _ = m.update(Message::Pad(Input::Pads(vec![pad_node()])), &ctx);

    // View+Menu over a fullscreen game opens the menu and takes the pads
    feed(&mut m, Button::View, true, &ctx);
    feed(&mut m, Button::Menu, true, &ctx);
    feed(&mut m, Button::Menu, false, &ctx);
    assert!(m.open, "tap over a game opens the menu");
    assert_eq!(
        evdev::grab_until(),
        None,
        "no grab while View is still down: the game must see its release"
    );
    assert_eq!(m.game.as_ref().map(|g| g.title.as_str()), Some("Hollow Knight"));
    feed(&mut m, Button::View, false, &ctx);
    assert!(evdev::grab_until().is_some(), "the grab follows the last release");

    // moving and B
    feed(&mut m, Button::Down, true, &ctx);
    feed(&mut m, Button::Down, false, &ctx);
    assert_eq!(m.current, 1);
    feed(&mut m, Button::B, true, &ctx);
    assert!(!m.open);
    assert_eq!(evdev::grab_until(), None, "B gives the pads back");

    // opened while B is still down: the grab waits for B's release
    let _ = m.shortcut("padMenuOpen", true, &ctx);
    assert!(m.open);
    assert_eq!(evdev::grab_until(), None, "no grab while B is down");
    feed(&mut m, Button::B, false, &ctx);
    assert!(evdev::grab_until().is_some());

    // the shell button again closes it
    feed(&mut m, Button::View, true, &ctx);
    feed(&mut m, Button::Menu, true, &ctx);
    feed(&mut m, Button::View, false, &ctx);
    assert!(!m.open);
    assert_eq!(evdev::grab_until(), None);
    feed(&mut m, Button::Menu, false, &ctx);

    // the game losing focus
    let _ = m.shortcut("padMenuOpen", true, &ctx);
    // a layer taking the keyboard (no window focused) keeps it open
    let mut other = ctx.clone();
    other.compositor.focused_window = None;
    let _ = m.event(
        &Event::Compositor(Arc::new(hecate_ipc::Event::WindowFocusChanged { id: None })),
        &other,
    );
    assert!(m.open);
    // another window taking focus closes it
    other.compositor.focused_window = Some(7);
    let _ = m.event(
        &Event::Compositor(Arc::new(hecate_ipc::Event::WindowFocusChanged { id: Some(7) })),
        &other,
    );
    assert!(!m.open);
    assert_eq!(evdev::grab_until(), None, "focus change gives the pads back");

    // the game's window gone
    let _ = m.shortcut("padMenuOpen", true, &ctx);
    let mut gone = ctx.clone();
    gone.compositor.windows.clear();
    gone.compositor.focused_window = None;
    let _ = m.event(
        &Event::Compositor(Arc::new(hecate_ipc::Event::WindowFocusChanged { id: None })),
        &gone,
    );
    assert!(!m.open);
    assert_eq!(evdev::grab_until(), None, "the game exiting gives the pads back");

    // every pad unplugged
    let _ = m.shortcut("padMenuOpen", true, &ctx);
    let _ = m.update(Message::Pad(Input::Pads(vec![])), &ctx);
    assert!(!m.open);
    assert_eq!(evdev::grab_until(), None, "unplug gives the pads back");

    // the reader letting go on its own (deadline) closes the menu
    let _ = m.update(Message::Pad(Input::Pads(vec![pad_node()])), &ctx);
    let _ = m.shortcut("padMenuOpen", true, &ctx);
    let _ = m.update(Message::Pad(Input::Grabbed(true)), &ctx);
    let _ = m.update(Message::Pad(Input::Grabbed(false)), &ctx);
    assert!(!m.open);
    assert_eq!(evdev::grab_until(), None);

    // the panel switched off
    let _ = m.shortcut("padMenuOpen", true, &ctx);
    let _ = m.event(&Event::Enabled(false), &ctx);
    assert!(!m.open);
    assert_eq!(evdev::grab_until(), None, "switching off gives the pads back");

    // a held A on quit game: early release does nothing
    let _ = m.event(&Event::Enabled(true), &ctx);
    let _ = m.shortcut("padMenuOpen", true, &ctx);
    let quit = ShellMenu::items(&ctx)
        .iter()
        .position(|a| *a == actions::Action::QuitGame)
        .unwrap();
    m.current = quit;
    feed(&mut m, Button::A, true, &ctx);
    assert!(m.hold.is_some());
    feed(&mut m, Button::A, false, &ctx);
    assert!(m.hold.is_none());
    assert!(m.open);

    // the session page and back
    let session_row = ShellMenu::items(&ctx)
        .iter()
        .position(|a| *a == actions::Action::Session)
        .unwrap();
    m.current = session_row;
    feed(&mut m, Button::A, true, &ctx);
    feed(&mut m, Button::A, false, &ctx);
    assert_eq!(m.page, Page::Session);
    assert!(m.row_needs_hold(SESSION.len() - 1, &ctx));
    feed(&mut m, Button::B, true, &ctx);
    feed(&mut m, Button::B, false, &ctx);
    assert_eq!(m.page, Page::Main);
    assert!(m.open);
    let _ = m.update(Message::Close, &ctx);
    assert!(!m.open);
    assert_eq!(evdev::grab_until(), None);

    // a grab nobody gave back dies with its reader: the next one starts without it
    evdev::grab(Some(Instant::now() + evdev::GRAB_FOR));
    let rx = evdev::subscribe();
    assert_eq!(evdev::grab_until(), None);
    // and while one runs, a second listener leaves the grab alone
    let until = Instant::now() + evdev::GRAB_FOR;
    evdev::grab(Some(until));
    let second = evdev::subscribe();
    assert_eq!(evdev::grab_until(), Some(until));
    drop((rx, second));
    for _ in 0..100 {
        if evdev::grab_until().is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(evdev::grab_until(), None, "the reader stopping lets go");
}

/// The listeners hear what the grabs came to, not what was asked for.
#[test]
fn a_failed_grab_is_not_reported_as_held() {
    use evdev::Hold;
    let mut h = Hold::default();
    assert_eq!(h.turn(false, &[false]), None);
    // one of two pads could not be taken: not held, and not the menu's end either
    assert_eq!(h.turn(true, &[true, false]), None);
    assert_eq!(h.turn(true, &[true, false]), None);
    // taken after all
    assert_eq!(h.turn(true, &[true, true]), Some(true));
    assert_eq!(h.turn(true, &[true, true]), None);
    // a pad plugged in meanwhile that can't be taken doesn't close the menu
    assert_eq!(h.turn(true, &[true, true, false]), None);
    assert_eq!(h.turn(true, &[true, true, true]), None);
    assert_eq!(h.turn(false, &[false, false, false]), Some(false));
    assert_eq!(h.turn(false, &[false]), None);
    // never held: the menu still hears when its time is up
    let mut h = Hold::default();
    assert_eq!(h.turn(true, &[false]), None);
    assert_eq!(h.turn(true, &[]), None, "no pad is no grab");
    assert_eq!(h.turn(false, &[false]), Some(false));
}

/// A pad that goes lets go of all it held, so Settings › gamepad stops waiting for a release, and
/// the shell menu, which has forgotten the pad by then, doesn't take that for a tap.
#[test]
fn a_pad_that_goes_lets_go() {
    let mut d = Decoder::new(BTreeMap::new(), 0.35);
    for code in [0x13a, 0x13b, 0x138] {
        d.decode(1, 1, code, 1); // View, Menu, LT
    }
    d.decode(1, 3, 0x10, -1); // the hat, left
    let ups = evdev::ups(1, &[0x13a, 0x13b, 0x138].into(), &mut d);
    let keys = ups
        .iter()
        .filter(|i| matches!(i, Input::Key { pressed: false, .. }));
    assert_eq!(keys.count(), 3);
    let released: Vec<PadEvent> = ups
        .iter()
        .filter_map(|i| match i {
            Input::Event(e) => Some(*e),
            _ => None,
        })
        .collect();
    assert_eq!(
        released,
        [Button::LT, Button::View, Button::Menu, Button::Left].map(|b| ev(b, false))
    );
    assert!(d.let_go(1).is_empty());

    let mut s = sb();
    let t = Instant::now();
    s.feed(ev(Button::View, true), t);
    s.feed(ev(Button::Menu, true), t);
    s.forget(1);
    for e in released {
        assert!(s.feed(e, t).is_empty());
    }
}

#[test]
fn the_menu_says_who_still_sees_the_pad() {
    let holder = |pid, name: &str, node: &str| gamepad::Holder {
        pid,
        name: name.into(),
        node: node.into(),
        app_id: None,
    };
    let me = std::process::id() as i32;
    let holders = [
        holder(10, "steam", "/dev/hidraw9"),
        holder(11, "Game.x86_64", "/dev/input/event30"),
        holder(12, "sdl-game", "/dev/hidraw9"),
        holder(12, "sdl-game", "/dev/hidraw10"),
        holder(me, "hecate-shell", "/dev/hidraw9"),
    ];
    assert_eq!(hid_readers(&holders), ["sdl-game"]);
    assert!(hid_readers(&holders[..2]).is_empty());

    let mut m = ShellMenu {
        game: Some(Game {
            window: 1,
            pid: None,
            title: "Celeste".into(),
            app_id: "celeste".into(),
        }),
        ..ShellMenu::default()
    };
    // nothing claimed before the reader has the pads
    assert_eq!(m.pad_line(false), ("Celeste".into(), false));
    assert_eq!(
        m.pad_line(true),
        ("Celeste · the game still sees the pad".into(), true)
    );
    m.grabbed = true;
    assert_eq!(
        m.pad_line(false),
        ("Celeste · pad held by the shell".into(), false)
    );
    m.hid_readers = hid_readers(&holders);
    assert_eq!(
        m.pad_line(false),
        ("Celeste · sdl-game still sees the pad".into(), true)
    );
}

/// View+Menu from the desktop: its first press wakes gamepad mode, which opens the home, and
/// the tap must leave it open.
#[test]
fn the_tap_that_woke_gamepad_mode_keeps_the_home_open() {
    let ctx = ctx_with(false);
    let mut m = ShellMenu::default();
    let now = Instant::now();
    assert_eq!(m.home_shortcut(now), "padHome");
    let pad_mode = Arc::new(gamepad::State {
        mode: gamepad::Mode::Pad,
        ..Default::default()
    });
    let _ = m.update(Message::Gamepad(pad_mode.clone()), &ctx);
    let now = Instant::now();
    assert_eq!(m.home_shortcut(now), "padHomeOpen");
    // later taps open and close it as before
    assert_eq!(m.home_shortcut(ms(now, 600)), "padHome");
    let _ = m.update(Message::Gamepad(pad_mode), &ctx);
    assert_eq!(m.home_shortcut(ms(now, 600)), "padHome", "the mode didn't change");
}

#[test]
fn not_over_a_game_the_tap_is_the_home() {
    let ctx = ctx_with(false);
    assert!(focused_game(&ctx).is_none());
    let mut m = ShellMenu::default();
    let _ = m.event(&Event::Config, &ctx);
    // nothing opens here (the home is G5's, reached through a shortcut)
    let t = Instant::now();
    assert!(m.button.feed(ev(Button::View, true), t).is_empty());
    m.button.feed(ev(Button::Menu, true), t);
    assert_eq!(
        m.button.feed(ev(Button::Menu, false), t),
        vec![Out::Tap { pad: 1 }]
    );
    assert!(!m.open);
}

#[test]
fn games_and_ignore_lists() {
    let mut ctx = ctx_with(false);
    let mut c = Config::default();
    c.gamepad.games = vec!["hollow_knight.x86_64".into()];
    ctx.config = Arc::new(c);
    assert!(focused_game(&ctx).is_some(), "listed in games");
    let mut ctx = ctx_with(true);
    let mut c = Config::default();
    c.gamepad.ignore = vec!["hollow_knight.x86_64".into()];
    ctx.config = Arc::new(c);
    assert!(focused_game(&ctx).is_none(), "ignored even fullscreen");
}

#[test]
fn quitting_with_nothing_focused_says_so() {
    let ctx = Ctx::new(Arc::new(Config::default()));
    assert!(quit_game(None, &ctx).is_err());
    let g = Game {
        window: 1,
        pid: None,
        title: "Steam".into(),
        app_id: "gamescope".into(),
    };
    assert!(quit_game(Some(g), &ctx).is_err(), "gamescope with no game inside");
}

#[test]
fn the_config_block_reads() {
    let s = crate::config::Store::from_value(
        "/nonexistent/config.json".into(),
        serde_json::json!({ "gamepad": { "button": "guide", "binds": { "Guide+RB": "screenshot" }, "deadzone": 0.2 } }),
    );
    assert!(s.warnings().is_empty(), "{:?}", s.warnings());
    let g = &s.config().gamepad;
    assert_eq!(g.button, "guide");
    assert_eq!(g.binds.len(), 1);
    assert_eq!(g.deadzone, 0.2);
    assert!(g.art.dither);
    assert_eq!(g.square.len(), 8);
}

/// RG1 #3: holding the shell button off a game opens the square menu, a direction points at
/// its cell and letting go opens it, all posted in order to the square in-process.
#[test]
fn the_hold_points_the_square_menu() {
    use crate::panels::gamepad::square;
    let ctx = ctx_with(false);
    let mut ctx = ctx;
    ctx.compositor.windows.clear();
    ctx.compositor.focused_window = None;
    let mut m = ShellMenu::default();
    let _ = m.event(&Event::Enabled(true), &ctx);
    let mut rx = square::test_inbox();
    let _ = m.out(Out::HoldStart { pad: 1 }, &ctx);
    let _ = m.out(
        Out::HoldMove {
            pad: 1,
            dir: Dir::UpRight,
        },
        &ctx,
    );
    let _ = m.out(Out::HoldEnd { pad: 1 }, &ctx);
    let mut got = Vec::new();
    while let Ok(i) = rx.try_recv() {
        got.push(i);
    }
    // Other tests may post to the same static bus meanwhile: look for ours in order.
    let want = [
        square::Input::Open,
        square::Input::Point(square::Dir::UpRight),
        square::Input::Release,
    ];
    let mut it = got.iter();
    for w in &want {
        assert!(it.any(|g| g == w), "{w:?} missing or out of order in {got:?}");
    }

    // Over a game nothing reaches the square.
    let game = ctx_with(true);
    let mut rx = square::test_inbox();
    let _ = m.out(
        Out::HoldMove {
            pad: 1,
            dir: Dir::Left,
        },
        &game,
    );
    while let Ok(i) = rx.try_recv() {
        assert_ne!(i, square::Input::Point(square::Dir::Left), "pointing over a game");
    }
}

#[test]
fn wisp_is_a_page_the_pad_drives_and_gives_the_pads_back() {
    use hecate_sysinfo::{Process, Snapshot};
    let _pads = test_pads();
    let _t = crate::panels::wisp::TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let ctx = ctx_with(true);
    let mut m = ShellMenu::default();
    let _ = m.event(&Event::Enabled(true), &ctx);
    let _ = m.update(Message::Pad(Input::Pads(vec![pad_node()])), &ctx);

    // the shortcut (a bind, the menu's row, `shell:shortcut trigger padWisp`) opens the menu on it
    let _ = m.shortcut("padWisp", true, &ctx);
    assert!(m.open);
    assert_eq!(m.page, Page::Wisp);
    assert!(
        crate::panels::wisp::INTERACTIVE.load(Ordering::Relaxed),
        "the resting overlay steps aside"
    );
    let mut snap = Snapshot::default();
    for (pid, name, cpu) in [(10, "deepwell", 0.4), (11, "zen", 0.1)] {
        snap.processes.push(Process {
            pid,
            name: name.into(),
            cpu,
            uid: 1000,
            ..Default::default()
        });
    }
    m.wisp.as_mut().unwrap().feed(Arc::new(snap), Some(144.));
    feed(&mut m, Button::View, false, &ctx);

    // down picks the next app; X starts the hold and letting go stops it
    feed(&mut m, Button::Down, true, &ctx);
    feed(&mut m, Button::Down, false, &ctx);
    assert_eq!(m.wisp.as_ref().unwrap().overlay.selected().unwrap().name, "zen");
    feed(&mut m, Button::X, true, &ctx);
    assert!(m.wisp.as_ref().unwrap().overlay.ticking(), "X held asks to end");
    feed(&mut m, Button::X, false, &ctx);
    assert!(!m.wisp.as_ref().unwrap().overlay.ticking());
    // B answers no, B again goes back to the game and the pads go back too
    feed(&mut m, Button::B, true, &ctx);
    feed(&mut m, Button::B, false, &ctx);
    assert_eq!(m.page, Page::Wisp);
    assert!(m.open);
    feed(&mut m, Button::B, true, &ctx);
    assert!(!m.open);
    assert_eq!(evdev::grab_until(), None);
    assert!(m.wisp.is_none());
    assert!(!crate::panels::wisp::INTERACTIVE.load(Ordering::Relaxed));
}

#[test]
fn the_wisp_names_parse_and_have_labels() {
    for (name, want) in [
        ("wisp", Action::Wisp),
        ("game-overlay", Action::Wisp),
        ("wisp-toggle", Action::WispToggle),
    ] {
        assert_eq!(actions::parse(name), Some(want));
    }
    assert!(actions::NAMES.contains(&"wisp") && actions::NAMES.contains(&"wisp-toggle"));
    assert_eq!(actions::label(&Action::Wisp), "wisp");
}

// ── held A, chords and gates ──

/// The menu open over a game.
fn open_menu(ctx: &Ctx) -> ShellMenu {
    let mut m = ShellMenu::default();
    let _ = m.event(&Event::Enabled(true), ctx);
    let _ = m.update(Message::Pad(Input::Pads(vec![pad_node()])), ctx);
    let _ = m.shortcut("padMenuOpen", true, ctx);
    assert!(m.open);
    m
}

fn row_of(ctx: &Ctx, a: &actions::Action) -> usize {
    ShellMenu::items(ctx).iter().position(|x| x == a).expect("a row")
}

#[test]
fn a_stall_is_not_a_held_a_in_the_menu() {
    let _pads = test_pads();
    let ctx = ctx_with(true);
    let mut m = open_menu(&ctx);
    m.current = row_of(&ctx, &actions::Action::QuitGame);
    feed(&mut m, Button::A, true, &ctx);
    // the release is still queued while the tick that waited is handled
    std::thread::sleep(HOLD_A + Duration::from_millis(100));
    let _ = m.update(Message::Tick, &ctx);
    assert!(m.open, "a tap after a stall quit the game");
}

#[test]
fn b_ends_the_held_a_of_a_sub_page() {
    let _pads = test_pads();
    let mut ctx = ctx_with(true);
    let mut config = Config::default();
    config.gamepad.menu = ["volume", "mic-mute", "session", "quit-game"]
        .map(str::to_owned)
        .to_vec();
    ctx.config = Arc::new(config);
    let mut m = open_menu(&ctx);
    m.page = Page::Session;
    feed(&mut m, Button::A, false, &ctx);
    // log out: a held row, and row 2 of the main page is "session"
    m.current = 2;
    feed(&mut m, Button::A, true, &ctx);
    feed(&mut m, Button::B, true, &ctx);
    assert_eq!(m.page, Page::Main);
    for _ in 0..80 {
        std::thread::sleep(Duration::from_millis(20));
        let _ = m.update(Message::Tick, &ctx);
    }
    assert_eq!(m.page, Page::Main, "the hold went on and ran the main page's row");
}

#[test]
fn a_quit_game_chord_takes_the_focused_game_not_the_one_the_menu_saw() {
    let _pads = test_pads();
    let ctx = ctx_with(true);
    let mut m = open_menu(&ctx);
    let _ = m.shortcut("padMenuClose", true, &ctx);
    // nothing is focused now: there is no game to quit, whatever the menu was last over
    let mut gone = ctx.clone();
    gone.compositor.windows.clear();
    gone.compositor.focused_window = None;
    let _ = m.act(actions::Action::QuitGame, &gone);
    assert!(
        m.note.is_some(),
        "the chord quit the game the menu was last opened over"
    );
}

#[test]
fn the_shortcuts_do_not_open_the_menu_under_the_lock() {
    let _pads = test_pads();
    let mut ctx = ctx_with(true);
    ctx.locking = true;
    let mut m = ShellMenu::default();
    let _ = m.event(&Event::Enabled(true), &ctx);
    for name in ["padMenuOpen", "padMenu", "padWisp"] {
        let _ = m.shortcut(name, true, &ctx);
        assert!(!m.open, "{name} under the lock");
    }
}

/// X dismisses the notification the cursor was put on, also when a newer one pushed it down.
#[test]
fn the_notification_cursor_follows_its_notification() {
    let _pads = test_pads();
    let ctx = ctx_with(true);
    let mut m = open_menu(&ctx);
    m.page = Page::Notifications;
    let note = |id| notifications::Notification {
        id,
        ..Default::default()
    };
    let list = |ids: &[u32]| {
        Arc::new(notifications::State {
            list: ids.iter().map(|&i| note(i)).collect(),
            ..Default::default()
        })
    };
    let _ = m.update(Message::Notes(list(&[1, 2])), &ctx);
    assert_eq!(m.current, 0, "the newest, 2");
    let _ = m.update(Message::Notes(list(&[1, 2, 3])), &ctx);
    assert_eq!(m.current, 1, "still on 2");
}

#[test]
fn b_and_a_gone_pad_cancel_the_square_menu() {
    let _pads = test_pads();
    let ctx = ctx_with(false);
    let mut seen = square::test_inbox();
    let mut drain = move || {
        let mut got = Vec::new();
        while let Ok(i) = seen.try_recv() {
            got.push(i);
        }
        got
    };
    let mut m = ShellMenu::default();
    let _ = m.event(&Event::Enabled(true), &ctx);
    let _ = m.update(Message::Pad(Input::Pads(vec![pad_node()])), &ctx);
    let mut desktop = ctx.clone();
    desktop.compositor.focused_window = None;
    let hold = |m: &mut ShellMenu| {
        feed(m, Button::View, true, &desktop);
        feed(m, Button::Menu, true, &desktop);
        std::thread::sleep(button::HOLD + Duration::from_millis(20));
        let _ = m.update(Message::Tick, &desktop);
    };
    hold(&mut m);
    assert!(drain().contains(&square::Input::Open));
    feed(&mut m, Button::B, true, &desktop);
    assert!(drain().contains(&square::Input::Cancel), "B cancels");
    feed(&mut m, Button::B, false, &desktop);
    feed(&mut m, Button::Menu, false, &desktop);
    assert!(
        !drain().contains(&square::Input::Release),
        "a cancelled square runs nothing"
    );
    feed(&mut m, Button::View, false, &desktop);
    hold(&mut m);
    drain();
    let _ = m.update(Message::Pad(Input::Pads(vec![])), &desktop);
    assert!(drain().contains(&square::Input::Cancel), "the pad went away");
}

#[test]
fn switching_the_menu_off_leaves_wisp() {
    let _pads = test_pads();
    let ctx = ctx_with(true);
    let mut m = open_menu(&ctx);
    let _ = m.enter_wisp(&ctx);
    assert!(wisp::INTERACTIVE.load(Ordering::Relaxed));
    let _ = m.event(&Event::Enabled(false), &ctx);
    assert!(!wisp::INTERACTIVE.load(Ordering::Relaxed));
}

#[test]
fn a_device_with_absurd_ranges_does_not_panic() {
    let r = Range {
        min: -2,
        max: i32::MAX,
    };
    assert!(r.norm(i32::MAX).is_finite());
    let r = Range {
        min: i32::MIN,
        max: i32::MAX,
    };
    assert!(r.norm(5).is_finite());
}

/// A pad as `open_node` leaves it, with `ABS_Z` and `ABS_RZ` of this range and value.
fn z_pad(min: i32, max: i32, z: i32, rz: i32, more: &[u16]) -> Decoder {
    let range = Range { min, max };
    let codes = [0x02, 0x05].iter().chain(more);
    let mut d = Decoder::new(codes.map(|c| (*c, range)).collect(), 0.35);
    d.opened_at(Some(z), Some(rz));
    d
}

/// One report that sets these axes, and what it came to.
fn report(d: &mut Decoder, axes: &[(u16, i32)]) -> Vec<(Button, bool)> {
    let mut got = Vec::new();
    for &(code, value) in axes {
        got.extend(d.decode(1, 3, code, value));
    }
    got.extend(d.decode(1, 0, 0, 0));
    got.into_iter().map(|e| (e.button, e.pressed)).collect()
}

/// Many HID pads have their right stick on `ABS_Z` and `ABS_RZ`, resting in the middle: read
/// as triggers that is LT and RT held for ever, no grab and no chords. Until such a pad has
/// reported, the kernel says 0 for both.
#[test]
fn a_right_stick_on_z_and_rz_is_not_a_held_trigger() {
    // just plugged in, and already reporting
    for (z, rz) in [(0, 0), (128, 128)] {
        let mut d = z_pad(0, 255, z, rz, &[]);
        assert!(report(&mut d, &[(0x02, 128), (0x05, 128)]).is_empty(), "{z} {rz}");
        assert!(report(&mut d, &[(0x05, 255)]).is_empty());
        assert!(!d.any_down());
    }
    // with a signed range 0 is the middle
    let mut d = z_pad(-32768, 32767, 0, 0, &[]);
    assert!(report(&mut d, &[(0x02, 20000)]).is_empty());
    assert!(!d.any_down());
    // the triggers are the pedals: no need to wait
    let mut d = z_pad(0, 255, 0, 0, &[0x09, 0x0a]);
    assert!(report(&mut d, &[(0x02, 255)]).is_empty());
}

#[test]
fn triggers_on_z_and_rz_still_pull() {
    // untouched (xpad, or no second stick): the first pull is not lost
    let mut d = z_pad(0, 255, 0, 0, &[]);
    assert_eq!(report(&mut d, &[(0x05, 200)]), [(Button::RT, true)]);
    assert_eq!(
        report(&mut d, &[(0x02, 200), (0x05, 0)]),
        [(Button::LT, true), (Button::RT, false)]
    );
    // one that creeps in
    let mut d = z_pad(0, 255, 0, 0, &[]);
    assert!(report(&mut d, &[(0x02, 3)]).is_empty());
    assert_eq!(report(&mut d, &[(0x02, 200)]), [(Button::LT, true)]);
    // half pulled as it is opened
    for (z, rz) in [(128, 0), (0, 128)] {
        let mut d = z_pad(0, 255, z, rz, &[]);
        assert_eq!(report(&mut d, &[(0x05, 255)]), [(Button::RT, true)], "{z} {rz}");
    }
    // a signed range rests at its low end
    let mut d = z_pad(-32768, 32767, 0, 0, &[]);
    assert_eq!(
        report(&mut d, &[(0x02, -32768), (0x05, 32767)]),
        [(Button::RT, true)]
    );
}

/// A square cell runs as the shell button is let go, so it can't hold A itself: it asks for a
/// row that takes the held A, in any `gamepad.menu`.
#[test]
fn quit_game_from_the_square_takes_a_held_a() {
    let _pads = test_pads();
    let mut ctx = ctx_with(true);
    let mut config = Config::default();
    config.gamepad.menu = vec!["volume".to_owned()];
    ctx.config = Arc::new(config);
    let mut m = ShellMenu::default();
    let _ = m.event(&Event::Enabled(true), &ctx);
    let _ = m.update(Message::Pad(Input::Pads(vec![pad_node()])), &ctx);
    assert!(m.shortcuts().contains(&"padQuitGame"));
    let _ = m.shortcut("padQuitGame", true, &ctx);
    assert!(m.open && m.row_needs_hold(m.current, &ctx), "nothing to hold");
    // and from the Wisp page, which is put away
    let _ = m.shortcut("padWisp", true, &ctx);
    let _ = m.shortcut("padQuitGame", true, &ctx);
    assert!(m.wisp.is_none() && m.page == Page::Quit);
    feed(&mut m, Button::A, true, &ctx);
    assert!(m.open, "a tap quit the game");
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(30));
        let _ = m.update(Message::Tick, &ctx);
    }
    assert!(!m.open, "the held A did not quit");
}

#[test]
fn the_reader_sleeps_until_something_happens() {
    let now = Instant::now();
    assert_eq!(evdev::sleep_for(false, None, now), Duration::from_secs(30));
    assert_eq!(evdev::sleep_for(true, None, now), Duration::from_secs(2));
    assert_eq!(
        evdev::sleep_for(false, Some(ms(now, 700)), now),
        Duration::from_millis(700)
    );
    assert_eq!(
        evdev::sleep_for(false, Some(now), ms(now, 5)),
        Duration::from_secs(30)
    );

    let dir = tempfile::tempdir().unwrap();
    let watch = evdev::Watch::new(dir.path()).expect("inotify");
    assert!(!watch.changed());
    std::fs::write(dir.path().join("event3"), "").unwrap();
    assert!(watch.changed());
    assert!(!watch.changed());
    std::fs::remove_file(dir.path().join("event3")).unwrap();
    assert!(watch.changed());
}

#[test]
fn a_question_that_blocks_the_pad_shuts_the_menu() {
    use crate::panels::gamepad::TEST_BLOCKED;
    let _pads = test_pads();
    let ctx = ctx_with(true);
    let mut m = open_menu(&ctx);
    TEST_BLOCKED.set(true);
    let _ = m.update(Message::Tick, &ctx);
    assert!(!m.open);
    assert_eq!(evdev::grab_until(), None);
    let _ = m.shortcut("padMenuOpen", true, &ctx);
    feed(&mut m, Button::View, true, &ctx);
    feed(&mut m, Button::Menu, true, &ctx);
    feed(&mut m, Button::Menu, false, &ctx);
    assert!(!m.open, "neither the shortcut nor the shell button opens it");
    TEST_BLOCKED.set(false);
}

#[test]
fn missed_pad_events_end_the_held_a() {
    let _pads = test_pads();
    let ctx = ctx_with(true);
    let mut m = open_menu(&ctx);
    m.current = row_of(&ctx, &actions::Action::QuitGame);
    feed(&mut m, Button::A, true, &ctx);
    assert!(m.hold.is_some());
    let _ = m.update(Message::Lagged, &ctx);
    assert!(m.hold.is_none());
}
