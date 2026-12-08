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
