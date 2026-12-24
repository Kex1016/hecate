//! Settings › sound: what is on the page, where the cursor goes, and what the lists offer. What
//! reaches the audio server is tested with the service (`services/audio/tests.rs`).

use super::*;
use crate::config::Config;
use crate::services::audio::memory::{Known, Memory};
use crate::services::audio::{Profile, State as Audio_, tone::Test};

fn node(index: u32, name: &str, description: &str, bus: Bus) -> Node {
    Node {
        index,
        name: name.into(),
        description: description.into(),
        bus,
        volume: 0.64,
        card_name: format!("card.{name}"),
        channels: vec!["front-left".into(), "front-right".into()],
        ..Default::default()
    }
}

fn app(index: u32, name: &str, device: u32) -> Stream {
    Stream {
        index,
        app_name: name.into(),
        key: name.into(),
        device,
        volume: 0.8,
        ..Default::default()
    }
}

fn profile(name: &str, description: &str, sinks: u32) -> Profile {
    Profile {
        name: name.into(),
        description: description.into(),
        sinks,
        sources: 0,
    }
}

/// The board's machine.
fn desk() -> audio::State {
    Audio_ {
        status: crate::services::hub::Status::Ready,
        sinks: vec![
            node(1, "modi", "Schiit Modi", Bus::Usb),
            node(2, "lg", "LG UltraGear", Bus::Display),
        ],
        sources: vec![
            node(3, "mv7", "Shure MV7", Bus::Usb),
            node(4, "cam", "C920 webcam", Bus::Usb),
        ],
        default_sink: "modi".into(),
        configured_sink: "modi".into(),
        default_source: "mv7".into(),
        configured_source: "mv7".into(),
        cards: vec![Card {
            name: "card.modi".into(),
            description: "Schiit Modi".into(),
            active_profile: "analog".into(),
            offered: vec![
                profile("analog", "Analog Stereo Output", 1),
                profile("iec", "Digital Stereo (IEC958) Output", 1),
                profile("pro-audio", "Pro Audio", 1),
                profile("off", "Off", 0),
            ],
            ..Default::default()
        }],
        sink_inputs: vec![app(10, "cider", 1), app(11, "steam", 2)],
        source_outputs: vec![app(12, "discord", 3), app(13, "memento", 1)],
        memory: Memory {
            routes: [("steam".to_owned(), "lg".to_owned())].into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

struct Rig {
    page: State,
    settings: Settings,
    ctx: Ctx,
}

impl Rig {
    fn new(audio: audio::State) -> Rig {
        let config = Arc::new(Config::default());
        let mut settings = Settings::new(config.clone());
        settings.zone = Zone::Page;
        let mut page = State::default();
        page.follow(Arc::new(audio));
        Rig {
            page,
            settings,
            ctx: Ctx::new(config),
        }
    }

    fn key(&mut self, key: Key) -> Keyed<Msg> {
        self.page.key(
            &mut self.settings,
            &key,
            keyboard::Modifiers::empty(),
            false,
            &self.ctx,
        )
    }

    fn typed(&mut self, keys: &str) {
        for c in keys.chars() {
            let _ = self.key(Key::Character(c.to_string().into()));
        }
    }

    fn at(&self) -> Row {
        self.page.at(&self.settings)
    }

    fn change(&mut self, f: impl FnOnce(&mut audio::State)) {
        let mut a = (*self.page.audio).clone();
        f(&mut a);
        self.page.follow(Arc::new(a));
    }
}

fn sink(name: &str) -> Row {
    Row::Sink(name.into())
}

#[test]
fn the_keys_walk_every_row_and_stay_on_the_page() {
    let mut rig = Rig::new(desk());
    assert_eq!(rig.at(), sink("modi"), "starts on the default");
    rig.typed("kkkk");
    assert_eq!(rig.at(), sink("lg"), "by name, not by which is the default");
    let mut seen = vec![rig.at()];
    for _ in 0..30 {
        rig.typed("j");
        if seen.last() != Some(&rig.at()) {
            seen.push(rig.at());
        }
    }
    assert_eq!(seen, rig.page.rows(&rig.settings));
    assert_eq!(
        &seen[2..],
        [
            Row::Source("cam".into()),
            Row::Source("mv7".into()),
            Row::Step,
            Row::Louder,
            Row::Protection,
            Row::App(10),
            Row::App(11),
            Row::Listener(12),
            Row::Listener(13),
            Row::Own,
        ]
    );
}

#[test]
fn tab_search_and_shortcuts_are_the_windows() {
    let mut rig = Rig::new(desk());
    for key in [Key::Named(Named::Tab), Key::Character("/".into())] {
        assert!(matches!(rig.key(key), Keyed::Pass));
    }
    assert!(matches!(rig.key(Key::Named(Named::Escape)), Keyed::Back));
    let ctrl = rig.page.key(
        &mut rig.settings,
        &Key::Character("m".into()),
        keyboard::Modifiers::CTRL,
        false,
        &rig.ctx,
    );
    assert!(matches!(ctrl, Keyed::Pass));
}

#[test]
fn the_cursor_stays_on_its_device_while_others_come_and_go() {
    let mut rig = Rig::new(desk());
    rig.typed("jjj");
    assert_eq!(rig.at(), Row::Step);
    rig.change(|a| a.sinks.push(node(9, "aa", "A new one", Bus::Usb)));
    assert_eq!(rig.at(), Row::Step);
    // its own device goes: back to the default's row
    rig.page.cursor = Some(Row::App(10));
    rig.change(|a| {
        a.sink_inputs.remove(0);
    });
    assert_eq!(rig.at(), sink("modi"));
}

#[test]
fn an_unplugged_default_keeps_its_row() {
    let mut rig = Rig::new(desk());
    rig.change(|a| {
        a.sinks.remove(0);
        a.default_sink = "lg".into();
        a.memory.known.insert(
            "modi".into(),
            Known {
                description: "Schiit Modi".into(),
                bus: Bus::Usb,
                shape: Shape::Speaker,
            },
        );
    });
    let d = rig.page.devices(true, &bluetooth::State::default());
    let is: Vec<_> = d
        .iter()
        .map(|d| (d.name.as_str(), d.node.is_some(), d.place))
        .collect();
    assert_eq!(
        is,
        [
            ("LG UltraGear", true, Place::ForNow),
            ("Schiit Modi", false, Place::Default),
        ]
    );
    // nothing to turn up on a device that isn't there
    rig.page.cursor = Some(sink("modi"));
    rig.typed("l");
    assert!(rig.page.wishes.is_empty());
}

#[test]
fn headsets_and_cards_that_are_off_have_rows() {
    let mut rig = Rig::new(desk());
    rig.change(|a| {
        a.cards[0].active_profile = "off".into();
        a.sinks.remove(0);
        a.default_sink = "lg".into();
        a.configured_sink = "bluez_output.AA_BB_CC_00_11_22.1".into();
        a.memory.known.insert(a.configured_sink.clone(), Known::default());
    });
    let headset = |address: &str, connected| bluetooth::Device {
        address: address.into(),
        name: address.into(),
        icon: "audio-headset".into(),
        paired: true,
        connected,
        ..Default::default()
    };
    let bt = bluetooth::State {
        devices: vec![
            headset("aa:bb:cc:00:11:22", false),
            headset("DD:00", false),
            headset("EE:00", true),
        ],
        ..Default::default()
    };
    let rows: Vec<Row> = rig.page.devices(true, &bt).into_iter().map(|d| d.row).collect();
    // the headset that is the default has its row already, one that is connected is an output
    assert_eq!(
        rows,
        [
            sink("bluez_output.AA_BB_CC_00_11_22.1"),
            sink("lg"),
            Row::Card("card.modi".into()),
            Row::Headset("DD:00".into()),
        ]
    );
    assert!(
        rig.page
            .devices(false, &bt)
            .iter()
            .all(|d| matches!(d.row, Row::Source(_))),
        "a card that plays isn't listed twice"
    );
}

#[test]
fn a_slider_stands_where_it_was_put_until_the_server_answers() {
    let mut rig = Rig::new(desk());
    let modi = sink("modi");
    rig.page.wishes.insert(modi.clone(), (0.3, Instant::now()));
    // an older volume still on its way
    rig.change(|a| a.sinks[0].volume = 0.5);
    assert_eq!(rig.page.volume(&modi, &rig.settings), Some(0.3));
    rig.change(|a| a.sinks[0].volume = 0.3);
    assert!(rig.page.wishes.is_empty(), "it got there");
    // something else (the hearing protection) won't have it
    let late = Instant::now().checked_sub(WISH).unwrap();
    rig.page.wishes.insert(modi.clone(), (0.9, late));
    rig.change(|a| a.sinks[0].volume = 0.31);
    assert_eq!(rig.page.volume(&modi, &rig.settings), Some(0.31));
}

#[test]
fn a_cards_profiles() {
    let mut rig = Rig::new(desk());
    rig.typed("p");
    let (picker, at) = rig.page.picker.clone().unwrap();
    assert_eq!((&picker, at), (&Picker::Profile("card.modi".into()), 0));
    let words: Vec<_> = rig
        .page
        .picks(&picker)
        .into_iter()
        .map(|p| format!("{} · {}", p.name, p.note))
        .collect();
    assert_eq!(
        words,
        [
            "analog stereo · in use",
            "digital stereo · optical out",
            "pro audio · every channel, raw",
            "off · the card goes away",
        ]
    );
    // the list has the keys, and ends at its ends
    rig.typed("jjjjj");
    assert_eq!(rig.page.picker.as_ref().unwrap().1, 3);
    assert_eq!(rig.at(), sink("modi"));
    assert!(matches!(rig.key(Key::Named(Named::Escape)), Keyed::Done(_)));
    assert!(rig.page.picker.is_none());
    // a device with one way to be used has none to pick
    rig.page.cursor = Some(sink("lg"));
    rig.typed("p");
    assert!(rig.page.picker.is_none());
}

#[test]
fn a_headsets_profiles_in_plain_words() {
    let p = |name, description| profile_words(&profile(name, description, 1));
    assert_eq!(
        p("a2dp-sink", "High Fidelity Playback (A2DP Sink, codec AAC)"),
        ("music, aac".into(), "no microphone".into())
    );
    assert_eq!(
        p("headset-head-unit", "Headset Head Unit (HSP/HFP, codec mSBC)"),
        ("a call, msbc".into(), "microphone, worse sound".into())
    );
    assert_eq!(
        p("hdmi", "Digital Stereo (HDMI) Output"),
        ("digital stereo".into(), String::new())
    );
}

#[test]
fn where_an_app_plays() {
    let mut rig = Rig::new(desk());
    rig.page.cursor = Some(Row::App(11));
    rig.typed("o");
    let (picker, at) = rig.page.picker.clone().unwrap();
    let picks = rig.page.picks(&picker);
    let words: Vec<_> = picks
        .iter()
        .map(|p| (p.name.as_str(), p.note.as_str(), p.now))
        .collect();
    assert_eq!(
        words,
        [
            ("default", "Schiit Modi", false),
            ("LG UltraGear", "in a screen", true),
            ("Schiit Modi", "usb", false),
        ]
    );
    assert_eq!(at, 1);
    // its output goes while the list is open: named, but not one to pick
    rig.change(|a| {
        a.sinks.remove(1);
        a.sink_inputs[1].device = 1;
    });
    let picks = rig.page.picks(&picker);
    assert!(picks[2].away && picks[2].now);
    rig.page.picker = Some((picker.clone(), 1));
    rig.typed("j");
    assert_eq!(rig.page.picker.as_ref().unwrap().1, 1, "skipped");
    // the app goes: so does its list
    rig.change(|a| {
        a.sink_inputs.remove(1);
    });
    assert!(rig.page.picker.is_none());
}

/// Something else put cider on the screen: that is where the list says it is, and the default is
/// one to pick.
#[test]
fn an_app_that_another_program_moved() {
    let mut rig = Rig::new(desk());
    rig.change(|a| a.sink_inputs[0].device = 2);
    rig.page.cursor = Some(Row::App(10));
    rig.typed("o");
    let (picker, at) = rig.page.picker.clone().unwrap();
    let now: Vec<_> = rig.page.picks(&picker).iter().map(|p| p.now).collect();
    assert_eq!((now, at), (vec![false, true, false], 1));
}

#[test]
fn a_recorder_of_what_plays_has_no_microphone_to_pick() {
    let mut rig = Rig::new(desk());
    rig.page.cursor = Some(Row::Listener(13));
    rig.typed("o");
    assert!(rig.page.picker.is_none());
    rig.page.cursor = Some(Row::Listener(12));
    rig.typed("o");
    assert!(matches!(
        rig.page.picker,
        Some((Picker::Route { playing: false, .. }, 0))
    ));
}

#[test]
fn only_what_is_shown_and_not_muted_is_metered() {
    let mut rig = Rig::new(desk());
    assert_eq!(rig.page.metered(), ["mv7", "cam", "modi.monitor"]);
    rig.page.levels.insert("mv7".into(), Level { now: 9, peak: 9 });
    rig.change(|a| {
        a.sources[0].mute = true;
        a.source_outputs[1].mute = true;
    });
    assert_eq!(rig.page.metered(), ["cam"]);
    assert!(rig.page.levels.is_empty(), "a muted meter doesn't stand still");
}

#[test]
fn no_microphone_is_opened_under_the_lock() {
    let mut rig = Rig::new(desk());
    rig.ctx.locking = true;
    let count = |rig: &Rig| iced::advanced::subscription::into_recipes(rig.page.subscription(&rig.ctx)).len();
    assert_eq!(count(&rig), 1, "only the service's news");
    rig.ctx.locking = false;
    assert_eq!(count(&rig), 4);
}

#[test]
fn speakers_have_plain_names() {
    let words: Vec<String> = ["front-left", "lfe", "rear-right", "side-left", "mono", "aux0"]
        .iter()
        .map(|c| speaker_word(c))
        .collect();
    assert_eq!(
        words,
        ["left", "bass", "back right", "side left", "the speaker", "aux0"]
    );
}

/// Every state the boards draw builds a page.
#[test]
fn every_state_draws() {
    let mut states = vec![audio::State::default(), desk()];
    let mut testing = desk();
    testing.test = Some(Test {
        sink: "modi".into(),
        channel: 1,
    });
    testing.sources[0].mute = true;
    states.push(testing);
    let empty = audio::State {
        status: crate::services::hub::Status::Ready,
        ..Default::default()
    };
    states.push(empty);
    let down = audio::State {
        status: crate::services::hub::Status::Unavailable("no".into()),
        ..Default::default()
    };
    states.push(down);
    for a in states {
        let mut rig = Rig::new(a);
        for _ in rig.page.rows(&rig.settings) {
            drop(view::page(&rig.page, &rig.settings));
            rig.typed("j");
        }
    }
}

/// An output comes or goes while a line of the open list is held.
#[test]
fn a_held_line_of_the_open_list_stays_itself() {
    let open = |rig: &mut Rig| {
        rig.page.cursor = Some(Row::App(10));
        rig.typed("o");
        assert!(rig.page.picker.is_some());
    };
    let mut before = Rig::new(desk());
    open(&mut before);
    let mut after = Rig::new(desk());
    after.change(|a| a.sinks.insert(0, node(9, "aa", "A new one", Bus::Usb)));
    open(&mut after);
    fn list(r: &Rig) -> haiiro_iced::iced::Element<'_, Msg> {
        let (picker, at) = r.page.picker.as_ref().unwrap();
        view::list(&r.page, &Row::App(10), picker, *at)
    }
    let said = haiiro_iced::testing::held(
        haiiro_iced::iced::Size::new(400., 200.),
        || list(&before),
        || list(&after),
    );
    assert!(said.len() > 10);
    let id = |m: &[Msg]| match m {
        [] => None,
        [Msg::Pick(id)] => Some(id.clone()),
        m => panic!("{m:?}"),
    };
    for (was, got) in said {
        let (was, got) = (id(&was), id(&got));
        assert!(got.is_none() || got == was, "pressed {was:?}, picked {got:?}");
    }
}
