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
