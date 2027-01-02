use super::*;

#[test]
fn uptime_reads_like_the_qml_panel() {
    assert_eq!(uptime_text(12 * 60 + 5), "12m");
    assert_eq!(uptime_text(3 * 3600 + 12 * 60), "3h 12m");
    assert_eq!(uptime_text(86_400 + 3 * 3600 + 12 * 60), "1d 3h 12m");
}

#[test]
fn lists_and_tabs_have_the_names_quick_panel_takes() {
    for (name, kind) in [
        ("wifi", ListKind::Wifi),
        ("bluetooth", ListKind::Bluetooth),
        ("vpn", ListKind::Vpn),
        ("nightLight", ListKind::NightLight),
        ("sink", ListKind::Sink),
        ("source", ListKind::Source),
    ] {
        assert_eq!(ListKind::parse(name), Some(kind));
    }
    assert_eq!(ListKind::parse("nope"), None);
    assert_eq!(Tab::parse("todo"), Some(Tab::Todo));
    assert_eq!(Tab::parse("clock"), None);
}

#[test]
fn night_schedule_follows_the_clock() {
    use super::toggles::{Schedule, in_between, minutes};
    assert_eq!(minutes("19:00"), Some(1140));
    assert_eq!(minutes("06:30"), Some(390));
    assert_eq!(minutes("25:00"), None);
    assert_eq!(minutes("7"), None);
    // across midnight
    assert!(in_between(23 * 60, 1140, 390));
    assert!(in_between(60, 1140, 390));
    assert!(!in_between(12 * 60, 1140, 390));
    // within a day
    assert!(in_between(12 * 60, 9 * 60, 17 * 60));
    assert!(!in_between(18 * 60, 9 * 60, 17 * 60));

    let mut s = Schedule::default();
    // evening: on; already on: nothing; morning: off
    assert_eq!(s.tick(1200, false, true, "19:00", "06:30"), Some(true));
    assert_eq!(s.tick(1201, true, true, "19:00", "06:30"), None);
    assert_eq!(s.tick(400, true, true, "19:00", "06:30"), Some(false));
    // not automatic, or a bad time: nothing
    assert_eq!(s.tick(1200, false, false, "19:00", "06:30"), None);
    assert_eq!(s.tick(1200, false, true, "7pm", "06:30"), None);
    // switched off by hand in the evening: stays off until "to" passes
    s.manual(1200);
    assert_eq!(s.tick(1200, false, true, "19:00", "06:30"), None);
    assert_eq!(s.tick(1300, false, true, "19:00", "06:30"), None);
    assert_eq!(s.tick(100, false, true, "19:00", "06:30"), None);
    // 06:30 passed: the schedule is back (daytime, off)
    assert_eq!(s.tick(391, false, true, "19:00", "06:30"), None);
    assert_eq!(s.tick(1140, false, true, "19:00", "06:30"), Some(true));
    // switched on by hand at noon: on until 19:00, then the schedule keeps it on
    let mut s = Schedule::default();
    s.manual(720);
    assert_eq!(s.tick(721, true, true, "19:00", "06:30"), None);
    assert_eq!(s.tick(1141, true, true, "19:00", "06:30"), None);
    assert_eq!(s.tick(391, true, true, "19:00", "06:30"), Some(false));
    // turning automatic on again forgets the hand
    s.manual(720);
    s.reset();
    assert_eq!(s.tick(721, true, true, "19:00", "06:30"), Some(false));
}

#[test]
fn a_choice_by_hand_holds_until_the_next_change_is_past() {
    use super::toggles::Schedule;
    // "to" still counts as night, so the change comes the minute after it
    let mut s = Schedule::default();
    s.manual(1380);
    assert_eq!(s.tick(390, false, true, "19:00", "06:30"), None);
    assert_eq!(s.tick(391, false, true, "19:00", "06:30"), None);
    assert_eq!(s.tick(1140, false, true, "19:00", "06:30"), Some(true));
    // flipped in the very minute of a change, that change is already made
    s.manual(391);
    assert_eq!(s.tick(500, true, true, "19:00", "06:30"), None);
    s.manual(1140);
    assert_eq!(s.tick(1200, false, true, "19:00", "06:30"), None);
}

#[test]
fn the_night_light_goes_by_the_hours_the_sunset_service_says() {
    use crate::services::sunset;
    let ctx = Ctx::new(std::sync::Arc::new(crate::config::Config::default()));
    let now = Now::local();
    let at = |ahead: u32| {
        let m = (now.hour * 60 + now.minute + ahead) % (24 * 60);
        format!("{:02}:{:02}", m / 60, m % 60)
    };
    // whatever the configured hours say about this moment, the service's decide
    for (from, to, on) in [(at(24 * 60 - 60), at(60), true), (at(60), at(120), false)] {
        let mut quick = Quick::default();
        let times = sunset::State {
            from,
            to,
            by_sun: true,
            turn: 0,
        };
        let _ = quick.update(Message::NightTimes(std::sync::Arc::new(times)), &ctx);
        let _ = quick.update(Message::NightCheck(!on), &ctx);
        assert_eq!(quick.night, on);
    }
}

/// A reminder's "open" asks for a day and then for the calendar tab, whether or not the panel
/// is up already.
#[test]
fn a_day_asked_for_is_shown_when_the_panel_is_open_already() {
    use crate::core::panel::{Ctx, Panel};

    let mut panel = Quick {
        open: true,
        ..Quick::default()
    };
    let ctx = Ctx::new(Default::default());
    crate::services::schedule::face::ask_for_day(crate::panels::widgets::time::Local::make(
        2027, 2, 14, 12, 0,
    ));
    let call = crate::ipc::Call::new("quickPanel", "tab", &["calendar"])
        .check()
        .unwrap();
    let _ = panel.ipc(&call, &ctx);
    assert_eq!(panel.asked_day, Some((2027, 2, 14)));
    assert_eq!(panel.cal, (2027, 2));
}

#[test]
fn closing_the_panel_gives_the_ringing_window_its_corner_back() {
    use crate::core::panel::{Ctx, Panel};
    use crate::services::schedule::face;

    let mut panel = Quick {
        open: true,
        ..Quick::default()
    };
    face::quick_panel(true);
    let call = crate::ipc::Call::new("sidebarRight", "close", &[])
        .check()
        .unwrap();
    let _ = panel.ipc(&call, &Ctx::new(Default::default()));
    assert!(!face::face().panel);
}

/// With larger text the panel scrolls at a fixed height: a ringing alarm on top must not take it
/// from the rest.
#[test]
fn a_ringing_alarm_has_room_of_its_own_in_a_panel_that_scrolls() {
    use crate::services::schedule::{Config, engine::Ring, ringing_window};
    use haiiro_iced::iced::advanced::{layout::Limits, renderer::Headless, widget::Tree};
    use haiiro_iced::iced::{self, Size};

    let new = <iced::Renderer as Headless>::new(Default::default(), 16.into(), Some("tiny-skia"));
    let renderer = futures::executor::block_on(new).unwrap();
    let ring = Ring {
        id: 1,
        label: "take the bread out".into(),
        hour: 7,
        minute: 0,
        sound: String::new(),
        at: 0,
    };
    let mut window = ringing_window(&ring, 2, 5000, &Config::default(), (), ());
    let mut tree = Tree::new(&window);
    let limits = Limits::new(Size::ZERO, Size::new(view::WIDTH - 40., f32::INFINITY));
    let node = window.as_widget_mut().layout(&mut tree, &renderer, &limits);
    let height = node.size().height;
    assert!(height + 14. <= view::RINGING, "{height}");
}

/// A resident note stays after its action, so "dismiss" takes it away itself.
#[test]
fn a_notes_own_dismiss_tells_the_app_and_takes_the_note_away() {
    use notifications::Command;
    assert!(matches!(
        dismissal(7, "dismiss".into()),
        [
            Command::Invoke { id: 7, ref action, activation_token: None },
            Command::Discard(ref ids),
        ] if action == "dismiss" && ids == &[7]
    ));
}

/// The engine sorts the alarms by time, so an alarm's row changes when another is saved.
#[test]
fn the_selected_alarm_stays_selected_when_the_rows_move() {
    use super::alarm::{Alarms, Message};
    use crate::services::schedule::{State, alarms::Alarm};
    let state = |ids: &[u64]| {
        let alarms = ids
            .iter()
            .map(|id| Alarm {
                id: *id,
                ..Alarm::default()
            })
            .collect();
        Message::State(std::sync::Arc::new(State {
            alarms,
            ..State::default()
        }))
    };
    let config = crate::config::Config::default();
    let mut list = Alarms::default();
    list.update(state(&[7, 9]), &config);
    list.update(Message::Select(1), &config);
    list.update(state(&[6, 7, 9]), &config);
    assert_eq!(list.state.alarms[list.at].id, 9);
    // deleted: the row that is there now
    list.update(state(&[6, 7]), &config);
    assert_eq!(list.at, 1);
}
