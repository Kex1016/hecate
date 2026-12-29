use std::sync::Arc;

use serde_json::json;

use super::model::{self, Apps, Entry, entries, fit};
use super::{List, Message};
use crate::ipc::compositor::State;
use crate::panels::launcher::apps::{Action, App};
use crate::services::notifications;

fn app(id: &str, exec: &str) -> App {
    App {
        id: format!("{id}.desktop"),
        name: id.rsplit('.').next().unwrap_or(id).to_owned(),
        exec: exec.to_owned(),
        ..Default::default()
    }
}

/// `(id, app id, title, workspace, last used)`; the last used one has the focus.
fn state(windows: &[(u64, &str, &str, u64, u64)]) -> State {
    let used = windows.iter().max_by_key(|w| w.4).map(|w| w.0);
    let win = |(id, app, title, ws, serial): &(u64, &str, &str, u64, u64)| {
        serde_json::from_value(json!({
            "id": id, "title": title, "app_id": app, "pid": null, "workspace_id": ws,
            "is_focused": Some(*id) == used, "is_floating": false, "is_urgent": false,
            "layout": {
                "window_size": [10, 10], "tile_size": [0.0, 0.0], "pos_in_scrolling_layout": null,
                "tile_pos_in_workspace_view": null, "window_offset_in_tile": [0.0, 0.0],
            },
            "output": "DP-1", "geometry": { "x": 0, "y": 0, "width": 10, "height": 10 },
            "stacking": 0, "is_maximized": false, "is_fullscreen": false, "is_minimized": false,
            "always_on_top": false, "always_on_bottom": false, "omnipresent": false,
            "is_x11": false, "focus_serial": serial,
        }))
        .unwrap()
    };
    let ws = |id: u64| {
        serde_json::from_value(json!({
            "id": id, "idx": id, "name": null, "output": "DP-1", "is_urgent": false,
            "is_active": id == 1, "is_focused": id == 1, "active_window_id": null, "window_ids": [],
        }))
        .unwrap()
    };
    State {
        connected: true,
        workspaces: (1..=3).map(ws).collect(),
        windows: windows.iter().map(win).collect(),
        focused_window: used,
        ..Default::default()
    }
}

fn installed() -> Vec<App> {
    let mut steam = app("steam", "/usr/bin/steam %U");
    steam.wm_class = "steamwebhelper".into();
    vec![
        app("org.mozilla.firefox", "firefox %u"),
        app("kitty", "kitty"),
        app("hecate-satchel", "hecate-satchel"),
        steam,
        app("org.gnome.Settings", "gnome-control-center"),
        app("code-url", "\"/opt/code/code\" --open-url"),
    ]
}

fn apps(c: &State) -> Apps {
    let mut apps = Apps::new(installed());
    apps.learn(c.windows.iter().filter_map(|w| w.app_id.as_deref()));
    apps
}

fn list(c: &State, pinned: &[&str], this_workspace: bool) -> Vec<Entry> {
    let pinned: Vec<String> = pinned.iter().map(|p| (*p).to_owned()).collect();
    entries(c, &apps(c), &pinned, this_workspace, Some("DP-1"))
}

fn keys(list: &[Entry]) -> Vec<&str> {
    list.iter().map(|e| e.key.as_str()).collect()
}

#[test]
fn a_window_finds_its_app() {
    let mut apps = Apps::new(installed());
    let ids = [
        "firefox",
        "KITTY",
        "steamwebhelper",
        "code",
        "com.maker.Settings",
        "",
    ];
    let strangers = apps.learn(ids.into_iter());
    let of = |id: &str| apps.of(id).map(|a| model::stem(a).to_owned());
    assert_eq!(of("firefox").as_deref(), Some("org.mozilla.firefox"));
    assert_eq!(of("KITTY").as_deref(), Some("kitty"));
    assert_eq!(of("steamwebhelper").as_deref(), Some("steam"));
    assert_eq!(of("code").as_deref(), Some("code-url"));
    assert_eq!(
        of("com.maker.Settings"),
        None,
        "another maker's app of the same name"
    );
    assert_eq!(strangers, ["com.maker.Settings"]);
    assert!(
        apps.learn(["com.maker.Settings"].into_iter()).is_empty(),
        "asked once"
    );
}

#[test]
fn an_app_in_menus_wins_over_a_hidden_entry_of_it() {
    let mut hidden = app("kitty-open", "kitty +open %U");
    hidden.hidden = true;
    let mut apps = Apps::new(vec![hidden, app("my-terminal", "/usr/bin/kitty")]);
    apps.learn(["kitty"].into_iter());
    assert_eq!(apps.of("kitty").map(|a| model::stem(a)), Some("my-terminal"));
}

#[test]
fn open_pins_then_the_others_then_closed_pins() {
    let c = state(&[
        (4, "kitty", "btop", 1, 1),
        (2, "odd.app", "x", 1, 2),
        (3, "firefox", "almanac", 2, 3),
        (7, "kitty", "nvim", 3, 4),
    ]);
    let got = list(
        &c,
        &["hecate-satchel", "org.mozilla.firefox", "gone", "steam"],
        false,
    );
    assert_eq!(
        keys(&got),
        [
            "org.mozilla.firefox",
            "odd.app",
            "kitty",
            "hecate-satchel",
            "steam"
        ]
    );
    assert_eq!(got[2].windows.iter().map(|w| w.id).collect::<Vec<_>>(), [4, 7]);
    assert_eq!(got[2].in_use().map(|w| w.id), Some(7));
    assert!(got[0].pinned && !got[2].pinned);
    assert!(!got[3].here && got[3].windows.is_empty());
}

#[test]
fn windows_that_name_no_app_stand_alone() {
    let c = state(&[(1, "", "One", 1, 1), (2, "", "Two", 1, 2)]);
    let got = list(&c, &[], false);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].name, "one");
    assert!(got[0].app.is_none());
}

#[test]
fn this_workspace_leaves_the_others_out() {
    let c = state(&[
        (1, "kitty", "here", 1, 3),
        (2, "kitty", "there", 2, 2),
        (3, "firefox", "there", 2, 1),
        (4, "steam", "there", 2, 0),
    ]);
    let got = list(&c, &["org.mozilla.firefox"], true);
    assert_eq!(keys(&got), ["kitty", "org.mozilla.firefox"]);
    assert_eq!(got[0].windows.len(), 1);
    // pinned and open elsewhere: looks closed, and a click goes to it rather than start another
    assert!(!got[1].here && got[1].lines().is_empty());
    assert_eq!(got[1].next().map(|w| w.id), Some(3));
}

#[test]
fn a_click_goes_to_the_last_window_then_on() {
    let mut c = state(&[
        (1, "kitty", "a", 1, 5),
        (2, "kitty", "b", 1, 9),
        (3, "kitty", "c", 1, 7),
        (9, "firefox", "f", 1, 10),
    ]);
    let kitty = |c: &State| {
        list(c, &[], false)
            .into_iter()
            .find(|e| e.key == "kitty")
            .unwrap()
    };
    assert_eq!(kitty(&c).next().map(|w| w.id), Some(2), "the last used");
    c.windows[1].is_minimized = true;
    assert_eq!(
        kitty(&c).next().map(|w| w.id),
        Some(3),
        "one that is up comes first"
    );
    c.focused_window = Some(3);
    assert_eq!(kitty(&c).next().map(|w| w.id), Some(1), "round again");
    assert_eq!(kitty(&c).step(false).map(|w| w.id), Some(2));
    assert_eq!(kitty(&c).current().map(|w| w.id), Some(3));
}

#[test]
fn only_minimised_windows_come_back() {
    let mut c = state(&[(1, "kitty", "a", 1, 5), (9, "firefox", "f", 1, 10)]);
    c.windows[0].is_minimized = true;
    assert_eq!(list(&c, &[], false)[0].next().map(|w| w.id), Some(1));
}

#[test]
fn at_most_four_lines_with_the_one_in_use() {
    let many: Vec<(u64, &str, &str, u64, u64)> = (1..=7).map(|i| (i, "kitty", "t", 1, i)).collect();
    let mut c = state(&many);
    let lines = |c: &State| {
        list(c, &[], false)[0]
            .lines()
            .iter()
            .map(|w| w.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(lines(&c), [4, 5, 6, 7]);
    c.focused_window = Some(2);
    assert_eq!(lines(&c), [1, 2, 3, 4]);
    c.focused_window = Some(5);
    assert_eq!(lines(&c), [2, 3, 4, 5]);
}

#[test]
fn a_title_without_its_apps_name() {
    let c = state(&[
        (1, "firefox", "Almanac — Mozilla Firefox", 1, 1),
        (2, "kitty", "", 1, 0),
    ]);
    let got = list(&c, &[], false);
    assert_eq!(got[0].windows[0].title, "Almanac");
    assert_eq!(
        got[1].windows[0].title, "kitty",
        "one without a title has its app's name"
    );
}

#[test]
fn what_gives_way_first() {
    let title = "a title of thirty characters!!";
    let c = state(&[
        (1, "kitty", title, 1, 9),
        (2, "firefox", "f", 1, 1),
        (3, "steam", "s", 1, 2),
    ]);
    let all = list(&c, &["hecate-satchel"], false);
    assert_eq!(
        keys(&all),
        ["kitty", "org.mozilla.firefox", "steam", "hecate-satchel"]
    );
    let none = [0; 4];
    let icons = 4. * 36.;
    let at = |width: f32| fit(&all, &none, true, width);
    assert_eq!(at(icons + 8. + 240.).title, 30, "all of it fits");
    let cut = at(icons + 8. + 100.);
    assert_eq!((cut.title, cut.hidden.len()), (12, 0));
    let no_pin = at(icons + 8. + 47.);
    assert_eq!(
        no_pin.hidden,
        [3],
        "a pin that is not open goes before an open app"
    );
    assert!(no_pin.title >= 6);
    let folded = at(36. + 28. + 56.);
    assert_eq!((folded.shown, folded.hidden), (vec![0], vec![1, 2, 3]));
    let bare = at(36. + 28.);
    assert_eq!((bare.shown, bare.title), (vec![0], 0), "the app in use stays");
    assert_eq!(fit(&all, &none, false, icons).hidden, Vec::<usize>::new());
    assert_eq!(
        fit(&all, &[0, 3, 0, 0], false, icons).hidden,
        [2, 3],
        "a count takes room"
    );
}

/// Whatever the width, nothing is drawn past it once more than the app in use shows.
#[test]
fn what_is_shown_fits() {
    let c = state(&[
        (1, "kitty", "some title", 1, 9),
        (2, "firefox", "f", 1, 1),
        (3, "steam", "s", 1, 2),
    ]);
    let all = list(&c, &["hecate-satchel"], false);
    let unread = [0, 120, 0, 0];
    for width in 0..500 {
        let f = fit(&all, &unread, true, width as f32);
        assert_eq!(f.shown.len() + f.hidden.len(), all.len());
        let icons: f32 = f
            .shown
            .iter()
            .map(|i| if *i == 1 { 36. + 40. } else { 36. })
            .sum();
        let title = if f.title > 0 { 8. + 8. * f.title as f32 } else { 0. };
        let more = if f.hidden.is_empty() { 0. } else { 28. };
        assert!(
            f.shown.len() == 1 || icons + title + more <= width as f32,
            "{width}: {f:?}"
        );
    }
}

#[test]
fn cut_titles_say_so() {
    assert_eq!(model::cut("configuration.nix", 17), "configuration.nix");
    assert_eq!(model::cut("nvim: configuration.nix", 9), "nvim:...");
    // a letter of these scripts is two cells wide
    assert_eq!(model::cut("日本語の題名", 12), "日本語の題名");
    assert_eq!(model::cut("日本語の題名", 11), "日本語の...");
    assert_eq!(model::cut("日本語の題名", 10), "日本語...");
}

#[test]
fn pin_and_unpin() {
    let pinned = model::pin(&["a".into()], "b");
    assert_eq!(pinned, ["a", "b"]);
    assert_eq!(model::pin(&pinned, "a"), ["b"]);
}

#[test]
fn unread_counts_find_their_app() {
    let c = state(&[(1, "firefox", "f", 1, 1), (2, "kitty", "k", 1, 2)]);
    let all = list(&c, &[], false);
    let note = |app_name: &str, desktop_entry: &str, unread: bool| notifications::Notification {
        app_name: app_name.into(),
        desktop_entry: desktop_entry.into(),
        unread,
        ..Default::default()
    };
    let notes = notifications::State {
        list: vec![
            note("Kitty", "", true),
            note("", "org.mozilla.firefox", true),
            note("web", "firefox", true),
            note("web", "firefox", false),
            note("", "", true),
        ],
        ..Default::default()
    };
    assert_eq!(List::unread(&all, &notes), [2, 1]);
    assert_eq!(model::count(120), "99+");
}

#[test]
fn scrolling_takes_a_whole_step() {
    let c = state(&[
        (1, "kitty", "a", 1, 1),
        (2, "kitty", "b", 1, 5),
        (3, "kitty", "c", 1, 2),
    ]);
    let e = &list(&c, &[], false)[0];
    let mut l = List::default();
    let went = |m: Option<Message>| match m {
        Some(Message::Focus(id)) => Some(id),
        _ => None,
    };
    assert_eq!(went(l.turn(e, -1.)), Some(3));
    assert_eq!(went(l.turn(e, 1.)), Some(1));
    // a touchpad's small moves add up, and turning round starts over
    assert_eq!(went(l.turn(e, -0.6)), None);
    assert_eq!(went(l.turn(e, 0.6)), None);
    assert_eq!(went(l.turn(e, 0.6)), Some(1));
}

#[test]
fn the_menus_first_rows() {
    let c = state(&[(1, "kitty", "a", 1, 1), (2, "firefox", "f", 1, 2)]);
    let mut all = list(&c, &["hecate-satchel"], false);
    let rows =
        |e: &Entry| -> Vec<String> { super::view::menu_actions(e).into_iter().map(|(l, _)| l).collect() };
    assert_eq!(
        rows(&all[0]),
        ["new window"],
        "an app without actions still opens another"
    );
    let mut firefox = (*all[1].app.clone().unwrap()).clone();
    firefox.actions = ["new-window", "new-private-window"]
        .map(|id| Action {
            id: id.into(),
            name: id.replace('-', " "),
            ..Default::default()
        })
        .into();
    all[1].app = Some(Arc::new(firefox));
    assert_eq!(rows(&all[1]), ["new window", "new private window"]);
    assert_eq!(rows(&all[2]), ["open"]);
}

#[test]
fn a_wide_title_takes_the_room_it_needs() {
    let c = state(&[(1, "kitty", "日本語の題名です", 1, 9)]);
    let all = list(&c, &[], false);
    assert_eq!(fit(&all, &[0], true, 500.).title, 16);
    assert_eq!(fit(&all, &[0], true, 36. + 8. + 80.).title, 10);
}

/// The rule keeps a window out of every list of windows.
#[test]
fn windows_with_skip_taskbar_are_left_out() {
    let mut c = state(&[
        (1, "kitty", "a", 1, 1),
        (2, "kitty", "b", 1, 2),
        (3, "steam", "s", 1, 3),
    ]);
    for w in &mut c.windows[1..] {
        w.skip_taskbar = true;
    }
    let all = list(&c, &["steam"], false);
    assert_eq!(keys(&all), ["kitty", "steam"]);
    assert_eq!(all[0].windows.len(), 1);
    assert!(all[1].windows.is_empty(), "a pin looks closed");
}

/// A window that is only open on another workspace isn't seen, so a middle click on its dimmed
/// pin leaves it alone.
#[test]
fn a_middle_click_closes_only_what_is_shown() {
    let c = state(&[(1, "kitty", "a", 2, 1), (2, "steam", "s", 1, 2)]);
    let all = list(&c, &["kitty"], true);
    assert_eq!(keys(&all), ["steam", "kitty"]);
    let closes = |e: &Entry| match List::middle_clicked(e) {
        Some(Message::Close(id)) => Some(id),
        _ => None,
    };
    assert_eq!(closes(&all[0]), Some(2));
    assert_eq!(closes(&all[1]), None);
}

/// However many actions an app has, its menu fits, with the pin and "close" in it.
#[test]
fn a_long_menu_fits_the_screen() {
    let c = state(&[(1, "kitty", "a", 1, 1)]);
    let mut e = list(&c, &[], false).remove(0);
    let mut app = (*e.app.clone().unwrap()).clone();
    app.actions = vec![Action::default(); 40];
    e.app = Some(Arc::new(app));
    let height = |room| super::view::menu_height(&e, room);
    assert_eq!(height(9000.), 41. * 28. + 13. + 2. * 28. + 8.);
    for room in [344., 500., 1040.] {
        assert!(height(room) <= room, "{room}: {}", height(room));
        assert!(height(room) > room - 28., "{room}: no row more would fit");
    }
}

/// Any window can call itself what it likes: only an installed app's entry names a file.
#[test]
fn an_app_id_is_never_a_path() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("icon.png");
    image::RgbaImage::from_pixel(16, 16, image::Rgba([255, 0, 0, 255]))
        .save(&file)
        .unwrap();
    let path = file.to_str().unwrap();
    let mut entry = app("one", "one");
    entry.icon = path.to_owned();
    assert!(super::icons::load(Some(&entry), "one", &[], true).is_some());
    assert!(super::icons::load(None, path, &[], true).is_none());
    // nor a way out of the theme
    let dirs = [dir.path().join("share")];
    assert!(super::icons::load(None, "../../icon", &dirs, true).is_none());
    assert!(super::icons::load(None, "steam_app_/../../../icon", &dirs, true).is_none());
}

/// Whatever an icon's colours are, a card shows the palette, and a flat colour between two inks
/// comes out as both.
#[test]
fn a_cards_icon_is_dithered_to_the_palette() {
    use haiiro_iced::Ink;
    let steam = image::RgbaImage::from_fn(64, 64, |x, y| {
        let inside = (8..56).contains(&x) && (8..56).contains(&y);
        image::Rgba(if inside { [102, 60, 140, 255] } else { [0; 4] })
    });
    let out = super::icons::dithered(&steam, 32);
    assert_eq!((out.side, out.rgba.len()), (32, 32 * 32 * 4));
    let palette = [
        Ink::Text,
        Ink::Subtle,
        Ink::Muted,
        Ink::HighlightHigh,
        Ink::HighlightMed,
        Ink::Love,
        Ink::Gold,
        Ink::Rose,
        Ink::Pine,
        Ink::Foam,
        Ink::Iris,
    ]
    .map(|i| i.color().into_rgba8());
    let used: std::collections::BTreeSet<&[u8]> = out.rgba.chunks(4).filter(|p| p[3] > 0).collect();
    assert_eq!(used.len(), 2, "{used:?}");
    assert!(used.iter().all(|p| palette.iter().any(|i| i == p)), "{used:?}");
    assert_eq!(out.rgba[..4], [0; 4], "the corner stays empty");
}
