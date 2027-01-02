use serde_json::json;

use super::*;
use crate::panels::widgets::time::{DAY, Local};

#[test]
fn todo_round_trips_in_todo_qml_s_shape() {
    let list = parse_todo(r#"[{"content":"buy tea","done":false},{"content":"ship","done":true},{"bad":1}]"#);
    assert_eq!(list.len(), 2);
    assert!(list[1].done);
    assert_eq!(
        todo_text(&list),
        r#"[{"content":"buy tea","done":false},{"content":"ship","done":true}]"#
    );
    assert!(parse_todo("not json").is_empty());
}

const LAPS: Laps = Laps {
    focus: 1500,
    brk: 300,
    long: 900,
    cycles: 4,
};

#[test]
fn pomodoro_counts_down_and_switches_laps() {
    let mut p = Pomodoro::default();
    assert_eq!(p.mode(LAPS), "focus");
    assert_eq!(p.left(LAPS, 1000, None), 1500);
    p.toggle(LAPS, 1000, 1500);
    assert!(p.running);
    assert_eq!(p.start, 1000);
    assert_eq!(p.left(LAPS, 1100, None), 1400);
    assert_eq!(p.advance(LAPS, 1100), None);
    assert_eq!(p.advance(LAPS, 2500).as_deref(), Some("☕ Break: 5 minutes"));
    assert_eq!(p.mode(LAPS), "break");
    assert_eq!(p.advance(LAPS, 2800).as_deref(), Some("🔴 Focus: 25 minutes"));
    assert_eq!(p.cycle, 1);
    // the fourth break is the long one
    p.cycle = 3;
    assert_eq!(
        p.advance(LAPS, 4300).as_deref(),
        Some("🌿 Long break: 15 minutes")
    );
    assert_eq!(p.mode(LAPS), "long");
    assert_eq!(p.advance(LAPS, 5200).as_deref(), Some("🔴 Focus: 25 minutes"));
    assert_eq!(p.cycle, 0);
    // pausing keeps what is left; resuming moves the start so it carries on
    p.toggle(LAPS, 5300, 1400);
    assert!(!p.running);
    p.toggle(LAPS, 9000, 1400);
    assert_eq!(p.left(LAPS, 9000, None), 1400);
    p.reset(9100);
    assert_eq!((p.running, p.is_break, p.cycle, p.start), (false, false, 0, 9100));
}

#[test]
fn pomodoro_keeps_the_other_keys_of_states_json() {
    let mut states = json!({ "idle": { "inhibit": true }, "timer": { "stopwatch": { "running": true } } });
    let p = Pomodoro {
        running: true,
        start: 42,
        is_break: true,
        cycle: 2,
    };
    p.write_into(&mut states);
    assert_eq!(states["idle"]["inhibit"], json!(true));
    assert_eq!(states["timer"]["stopwatch"]["running"], json!(true));
    assert_eq!(Pomodoro::parse(&states), p);
}

#[test]
fn next_events() {
    let e = parse_next_event(r#"{"title":"Standup","start":1765190000000}"#).unwrap();
    assert_eq!(
        (e.title.as_str(), e.start, e.source.as_str()),
        ("Standup", 1765190000000, "calendar")
    );
    let utc = parse_next_event(r#"{"title":"x","start":"2026-12-08T10:00:00Z","source":"icloud"}"#).unwrap();
    assert_eq!(utc.start, days_ms(2026, 11, 8) + 10 * 3_600_000);
    assert_eq!(utc.source, "icloud");
    let off = parse_iso("2026-12-08T10:00:00.500+01:00").unwrap();
    assert_eq!(off, days_ms(2026, 11, 8) + 9 * 3_600_000 + 500);
    let local = parse_iso("2026-12-08T10:00").unwrap();
    assert_eq!(local, Local::make(2026, 11, 8, 10, 0));
    assert_eq!(parse_iso("2026-12-08"), Some(days_ms(2026, 11, 8)));
    assert_eq!(parse_next_event("{}"), None);
}

fn days_ms(y: i32, m: u32, d: u32) -> i64 {
    crate::panels::widgets::time::days_from_civil(y, m, d) * DAY
}

#[test]
fn os_release() {
    assert_eq!(os_version("NAME=NixOS\nVERSION_ID=\"26.05\"\n"), "26.05");
    assert_eq!(os_version("NAME=x"), "");
}

#[test]
fn df_like_resource_usage_qml() {
    let out = "Filesystem Type 1K-blocks Used Avail Mounted on
/dev/nvme0n1p2 btrfs 1000000 900000 50000 /
/dev/nvme0n1p2 btrfs 1000000 900000 50000 /home
/dev/nvme0n1p1 vfat 500000 1000 499000 /boot
tmpfs tmpfs 100 1 99 /run
/dev/loop0 squashfs 100 100 0 /snap/x
/dev/sda1 ext4 2000000000 100 1900000000 /mnt/big disk
";
    let d = parse_df(out);
    assert_eq!(d.len(), 2);
    assert_eq!(d[0].mount, "/");
    assert!((d[0].fraction - 900000. / 950000.).abs() < 1e-6);
    assert_eq!(d[1].mount, "/mnt/big disk");
    assert_eq!(disk_usage(&d[0]), "879 / 977M");
    assert_eq!(disk_usage(&d[1]), "0.0 / 1.9T");
}

#[test]
fn rates() {
    assert_eq!(format_rate(512.), "512 B/s");
    assert_eq!(format_rate(1_400_000.), "1.4 MB/s");
    assert_eq!(format_rate(123_456.), "123 KB/s");
}

#[test]
fn the_default_route_s_interface() {
    let route = "Iface\tDestination\tGateway\nwlan0\t00000000\t0101A8C0\nwlan0\t0001A8C0\t00000000\n";
    let dev = "Inter-|   Receive\n face |bytes\n    lo: 100 1 0 0 0 0 0 0 100 1 0 0 0 0 0 0\n wlan0: 5000 9 0 0 0 0 0 0 7000 9 0 0 0 0 0 0\n  eth0: 90000 9 0 0 0 0 0 0 1 9 0 0 0 0 0 0\n";
    assert_eq!(net_counters(route, dev), Some(("wlan0".into(), 5000, 7000)));
    // no default route: the busiest that isn't lo
    assert_eq!(net_counters("Iface\n", dev), Some(("eth0".into(), 90000, 1)));
}

#[test]
fn weather_parsing() {
    let w = parse_current(
        r#"{"coord":{"lat":47.5,"lon":19.04},"weather":[{"description":"Light Rain"}],"main":{"temp":3.6},"cod":200}"#,
    )
    .unwrap();
    assert_eq!(
        (w.temp, w.description.as_str(), w.lat),
        (4, "light rain", Some(47.5))
    );
    assert_eq!(parse_current(r#"{"cod":"404","message":"city not found"}"#), None);
    let h = parse_hourly(
        r#"{"hourly":{"time":["2026-12-08T22:00","2026-12-08T23:00"],"precipitation_probability":[40,120]}}"#,
        7,
    );
    assert_eq!(h, vec![("22".into(), 40), ("23".into(), 100)]);
}

#[test]
fn repos_need_you_first() {
    let out = "/h/src/b\tmain\t0\t0\t0\torigin/main\n/h/src/a\tdev\t2\t0\t0\t\n/h/src/x/c\t(detached)\t0\t3\t1\torigin/c\n";
    let r = parse_repos(out, "/h/src");
    let names: Vec<&str> = r.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["a", "x/c", "b"]);
    assert_eq!(r[1].branch, "detached");
    assert_eq!((r[1].ahead, r[1].behind), (3, 1));
}

#[test]
fn update_checks() {
    let u = parse_cakeos_check(
        r#"{"installed":"abc1234def","behind":2,"commits":[{"sha":"1111111aaa","subject":"fix(greetd): keep gpu on handover"}]}"#,
    );
    let Updates::CakeOs {
        installed,
        behind,
        commits,
    } = u
    else {
        panic!("{u:?}")
    };
    assert_eq!((installed.as_str(), behind), ("abc1234def", Some(2)));
    assert_eq!(subject(&commits[0].subject), "keep gpu on handover");
    assert_eq!(
        parse_cakeos_check(r#"{"error":"offline"}"#),
        Updates::Error("offline".into())
    );
    assert!(matches!(
        parse_cakeos_check(r#"{"behind":null}"#),
        Updates::CakeOs { behind: None, .. }
    ));
    assert!(matches!(parse_cakeos_check("garbage"), Updates::Error(_)));
}

#[test]
fn commit_subjects() {
    assert_eq!(subject("feat!: drop qml"), "drop qml");
    assert_eq!(
        subject("chore(flake): updated 2 inputs\n\nbody"),
        "updated 2 inputs"
    );
    assert_eq!(subject("Merge branch 'x'"), "Merge branch 'x'");
    assert_eq!(subject("fix(a(b)): c"), "fix(a(b)): c");
    assert_eq!(subject("no colon here"), "no colon here");
}

#[test]
fn a_time_with_an_odd_zone_is_no_time() {
    for odd in [
        "2026-01-05T10:00\u{2212}05:00",
        "2026-01-05T10:00+é",
        "2026-01-05T10:00+1é",
        "2026-00-05T10:00Z",
    ] {
        assert_eq!(parse_iso(odd), None, "{odd}");
    }
}
