use std::collections::BTreeMap;

use super::*;
use crate::panels::settings::shortcuts;

fn entry(table: &'static str, id: &str, apps: &[(&str, &[&str])]) -> Entry {
    Entry {
        table,
        id: id.into(),
        apps: apps
            .iter()
            .map(|(a, p)| (a.to_string(), p.iter().map(|s| s.to_string()).collect()))
            .collect::<BTreeMap<_, _>>(),
        token: None,
    }
}

fn token(mut e: Entry, t: &str) -> Entry {
    e.token = Some(t.into());
    e
}

fn remembered(token: &str, app: &str, persist_mode: u32, kind: Option<&str>) -> Remembered {
    Remembered {
        token: token.into(),
        app_id: app.into(),
        app_name: String::new(),
        sources: vec!["DP-1".into()],
        persist_mode,
        created: Some(1_764_700_000),
        grant: kind.map(|k| super::super::grants::Grant {
            kind: k.into(),
            keyboard: true,
            pointer: true,
            ..Default::default()
        }),
    }
}

fn made(known: &Known, live: &[(String, Sense)], autostart: &[&str]) -> Vec<App> {
    let autostart = autostart.iter().map(|s| s.to_string()).collect();
    list(&Around {
        known,
        live,
        autostart: &autostart,
        notify: &|name| {
            if name == "discord" {
                "popups and sound"
            } else {
                "no popups"
            }
        },
        startup_page: false,
    })
}

fn row<'a>(app: &'a App, may: &str) -> &'a Grant {
    app.rows
        .iter()
        .find(|r| r.may == may)
        .unwrap_or_else(|| panic!("no '{may}' row in {:?}", app.rows))
}

#[test]
fn a_remembered_share_says_what_and_since_when() {
    let known = Known {
        entries: vec![token(
            entry("screencast", "f-1", &[("com.discord.Discord", &["yes"])]),
            "t1",
        )],
        remembered: vec![remembered("t1", "com.discord.Discord", 2, None)],
        ..Known::default()
    };
    let apps = made(&known, &[], &[]);
    assert_eq!(apps.len(), 1);
    assert_eq!(apps[0].name, "discord");
    assert!(apps[0].holds.screen);
    let share = row(&apps[0], "share the screen");
    assert_eq!(share.how, "DP-1, without asking again");
    assert_eq!(share.since, Some(1_764_700_000));
    // one forget takes the token, which takes the store's entry with it
    assert_eq!(
        share.act,
        Act::Forget {
            targets: vec![Target::Token("t1".into())],
            ask: "forget that discord may share DP-1?".into(),
        }
    );
}

#[test]
fn a_share_kept_while_the_app_runs_says_so() {
    let known = Known {
        remembered: vec![remembered("t1", "obs", 1, None)],
        ..Known::default()
    };
    let apps = made(&known, &[], &[]);
    assert_eq!(row(&apps[0], "share the screen").how, "DP-1, while it runs");
}

#[test]
fn a_store_entry_crossroads_does_not_know_can_still_be_forgotten() {
    let known = Known {
        entries: vec![
            token(entry("screencast", "f-1", &[("obs", &["yes"])]), "lost"),
            entry("screencast", "f-2", &[("obs", &["yes"])]),
        ],
        ..Known::default()
    };
    let apps = made(&known, &[], &[]);
    let rows: Vec<_> = apps[0]
        .rows
        .iter()
        .filter(|r| r.may == "share the screen")
        .collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let targets = apps[0].everything();
    assert!(targets.contains(&Target::Token("lost".into())), "{targets:?}");
    assert!(targets.contains(&Target::Perm {
        table: "screencast",
        id: "f-2".into(),
        app: "obs".into()
    }));
}

#[test]
fn remote_control_and_input_capture_have_their_own_rows() {
    let known = Known {
        remembered: vec![
            remembered("d", "rustdesk", 2, Some("desktop")),
            remembered("c", "deskflow", 2, Some("capture")),
        ],
        ..Known::default()
    };
    let apps = made(&known, &[], &[]);
    let by = |n: &str| apps.iter().find(|a| a.name == n).unwrap();
    assert_eq!(
        row(by("rustdesk"), "control the desktop").how,
        "keyboard and pointer, without asking"
    );
    assert!(by("rustdesk").holds.remote);
    assert_eq!(
        row(by("deskflow"), "take over the input").how,
        "keyboard and pointer, without asking"
    );
    assert!(by("deskflow").holds.remote);
}

#[test]
fn the_camera_says_what_was_answered() {
    let known = Known {
        entries: vec![entry(
            "devices",
            "camera",
            &[("a", &["yes"]), ("b", &["no"]), ("c", &["ask"])],
        )],
        ..Known::default()
    };
    let apps = made(&known, &[("d".into(), Sense::Camera)], &[]);
    let how = |n: &str| row(apps.iter().find(|a| a.name == n).unwrap(), "use the camera").clone();
    assert_eq!(how("a").how, "allowed");
    assert_eq!(how("b").how, "refused");
    assert_eq!(how("c").how, "asks every time");
    assert_eq!(how("d").how, "never asked");
    // what was answered can be taken back, what wasn't can't
    assert!(matches!(how("a").act, Act::Forget { .. }));
    assert!(matches!(how("b").act, Act::Forget { .. }));
    assert_eq!(how("c").act, Act::None);
    assert_eq!(how("d").act, Act::None);
    let apps_b = apps.iter().find(|a| a.name == "b").unwrap();
    assert!(!apps_b.holds.camera, "a refusal is not a hold");
}

#[test]
fn a_program_that_listens_is_listed_with_the_app_of_its_name() {
    let known = Known {
        entries: vec![entry(
            "background",
            "background",
            &[("com.discord.Discord", &["yes"])],
        )],
        ..Known::default()
    };
    let live = [
        ("Discord".to_owned(), Sense::Microphone),
        ("arecord".to_owned(), Sense::Microphone),
    ];
    let apps = made(&known, &live, &[]);
    let names: Vec<_> = apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["arecord", "discord"]);
    assert_eq!(apps[1].now, Some("listens now"));
    assert!(apps[1].holds.mic && apps[1].holds.background);
    assert_eq!(row(&apps[1], "run in the background").how, "allowed");
}

#[test]
fn notifications_alone_do_not_list_an_app() {
    let known = Known {
        entries: vec![entry(
            "notifications",
            "notification",
            &[("chatty", &["yes"]), ("rude", &["no"])],
        )],
        ..Known::default()
    };
    let apps = made(&known, &[], &[]);
    let names: Vec<_> = apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["rude"]);
    let notify = row(&apps[0], "notify");
    assert_eq!(notify.how, "refused");
    assert!(matches!(notify.act, Act::Forget { .. }));
}

#[test]
fn every_app_has_the_same_first_questions() {
    let known = Known {
        entries: vec![entry(
            "background",
            "background",
            &[("com.discord.Discord", &["yes"])],
        )],
        shortcuts: vec![shortcuts::App {
            app_id: "com.discord.Discord".into(),
            shortcuts: vec![Default::default(), Default::default()],
            ..Default::default()
        }],
        ..Known::default()
    };
    let apps = made(&known, &[], &["com.discord.Discord"]);
    let got: Vec<_> = apps[0].rows.iter().map(|r| (r.may, r.how.as_str())).collect();
    assert_eq!(
        got,
        [
            ("share the screen", "asks every time"),
            ("use the camera", "never asked"),
            ("shortcuts", "2 sets of keys"),
            ("run in the background", "allowed"),
            ("start at login", "yes"),
            ("notify", "popups and sound"),
            ("know where you are", "never asked"),
        ]
    );
    assert_eq!(row(&apps[0], "shortcuts").act, Act::Open("shortcuts"));
    assert_eq!(row(&apps[0], "notify").act, Act::Open("notifications"));
    // the startup page isn't there yet: nothing to open
    assert_eq!(row(&apps[0], "start at login").act, Act::None);
    assert!(
        apps[0]
            .everything()
            .contains(&Target::Shortcuts("com.discord.Discord".into()))
    );
}

#[test]
fn what_only_some_apps_have_shows_only_for_them() {
    let known = Known {
        entries: vec![
            entry("screenshot", "screenshot", &[("shooter", &["yes"])]),
            entry("wallpaper", "wallpaper", &[("shooter", &["yes"])]),
            entry("location", "location", &[("maps", &["EXACT", "1764700000"])]),
            entry("usb", "usb:1", &[("flasher", &["yes"])]),
            entry("devices", "microphone", &[("flasher", &["yes"])]),
        ],
        ..Known::default()
    };
    let apps = made(&known, &[], &[]);
    let by = |n: &str| apps.iter().find(|a| a.name == n).unwrap();
    assert_eq!(row(by("shooter"), "take screenshots").how, "allowed");
    assert_eq!(row(by("shooter"), "set the wallpaper").how, "allowed");
    assert_eq!(row(by("maps"), "know where you are").how, "allowed, exactly");
    assert_eq!(row(by("flasher"), "use a usb device").how, "allowed");
    assert_eq!(row(by("flasher"), "use the microphone").how, "allowed");
    assert!(by("maps").rows.iter().all(|r| r.may != "take screenshots"));
}

#[test]
fn two_apps_of_one_name_show_their_ids() {
    let known = Known {
        entries: vec![entry(
            "background",
            "background",
            &[
                ("org.a.Player", &["yes"]),
                ("org.b.Player", &["yes"]),
                ("", &["yes"]),
            ],
        )],
        ..Known::default()
    };
    let apps = made(&known, &[], &[]);
    let mut names: Vec<_> = apps.iter().map(|a| a.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["org.a.player", "org.b.player", "programs without a name"]);
}

#[test]
fn starting_at_login_follows_the_first_entry_of_a_name() {
    let dir = tempfile::tempdir().unwrap();
    let (user, system) = (dir.path().join("user"), dir.path().join("system"));
    std::fs::create_dir_all(&user).unwrap();
    std::fs::create_dir_all(&system).unwrap();
    let write = |d: &std::path::Path, n: &str, body: &str| {
        std::fs::write(d.join(n), format!("[Desktop Entry]\nType=Application\n{body}")).unwrap();
    };
    write(&user, "off.desktop", "Hidden=true\n");
    write(&system, "off.desktop", "Exec=off\n");
    write(&system, "on.desktop", "Exec=on\n");
    write(&system, "elsewhere.desktop", "Exec=x\nOnlyShowIn=GNOME;\n");
    write(&system, "not-here.desktop", "Exec=x\nNotShowIn=hecate;\n");
    write(&system, "here.desktop", "Exec=x\nOnlyShowIn=hecate;GNOME;\n");
    let got = autostart(&[user, system], "hecate");
    assert_eq!(got.into_iter().collect::<Vec<_>>(), ["here", "on"]);
}

#[test]
fn remote_control_only_the_store_knows_of_can_be_forgotten() {
    for (table, may) in [
        ("remote-desktop", "control the desktop"),
        ("input-capture", "take over the input"),
    ] {
        let known = Known {
            entries: vec![
                token(entry(table, "f-1", &[("rustdesk", &["yes"])]), "lost"),
                entry(table, "f-2", &[("rustdesk", &["yes"])]),
            ],
            ..Known::default()
        };
        let apps = made(&known, &[], &[]);
        assert!(apps[0].holds.remote, "{table}");
        let rows: Vec<_> = apps[0].rows.iter().filter(|r| r.may == may).collect();
        assert_eq!(rows.len(), 2, "{table}: {rows:?}");
        let targets = apps[0].everything();
        assert!(targets.contains(&Target::Token("lost".into())), "{targets:?}");
        assert!(targets.contains(&Target::Perm {
            table,
            id: "f-2".into(),
            app: "rustdesk".into()
        }));
    }
}

#[test]
fn every_table_the_page_reads_offers_something_to_forget() {
    for &table in super::super::grants::TABLES {
        let (id, answer): (&str, &[&str]) = match table {
            "background" => ("background", &["yes"]),
            "devices" => ("camera", &["yes"]),
            "location" => ("location", &["EXACT", "0"]),
            // a yes to notifications alone does not list an app
            "notifications" => ("notification", &["no"]),
            _ => ("x", &["yes"]),
        };
        let known = Known {
            entries: vec![entry(table, id, &[("app", answer)])],
            ..Known::default()
        };
        let apps = made(&known, &[], &[]);
        assert!(!apps.is_empty() && !apps[0].everything().is_empty(), "{table}");
    }
}
