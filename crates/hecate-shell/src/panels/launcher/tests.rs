use super::*;
use crate::config::Config;
use haiiro_iced::iced::Size;
use haiiro_iced::testing::held;

fn ctx() -> Ctx {
    Ctx::new(Arc::new(Config::default()))
}

fn launcher() -> Launcher {
    let mut l = Launcher::default();
    let _ = l.event(&Event::Enabled(true), &ctx());
    l
}

#[test]
fn toggles_and_modes() {
    let mut l = launcher();
    let _ = l.toggle();
    assert!(l.open && l.mapped);
    assert_eq!(l.mode(), Mode::Search);
    // the clipboard key from search switches the mode, again closes
    let _ = l.open_in(Mode::Clipboard);
    assert!(l.open);
    assert_eq!(l.query, "v ");
    let _ = l.open_in(Mode::Clipboard);
    assert!(!l.open);
    // still mapped until the close frames played
    assert!(l.mapped);
    let _ = l.update(Message::Closed, &ctx());
    assert!(!l.mapped);
    assert!(l.surfaces(&ctx()).is_empty());
}

#[test]
fn typing_keeps_the_prefix_and_backspace_leaves_the_mode() {
    let mut l = launcher();
    let _ = l.show("v ".into());
    let _ = l.update(Message::Input("abc".into()), &ctx());
    assert_eq!(l.query, "v abc");
    // the field just removed a character: not the mode
    let _ = l.update(Message::Input(String::new()), &ctx());
    let _ = l.update(
        Message::Key(Key::Named(Named::Backspace), Modifiers::empty(), true),
        &ctx(),
    );
    assert_eq!(l.query, "v ");
    // backspace on the empty field leaves it
    let _ = l.update(
        Message::Key(Key::Named(Named::Backspace), Modifiers::empty(), true),
        &ctx(),
    );
    assert_eq!(l.query, "");
}

#[test]
fn a_digit_picks_a_clipboard_entry_without_typing_it() {
    let mut l = launcher();
    let _ = l.show("v ".into());
    l.inputs.clips = vec!["2\tsecond".into(), "1\tfirst".into()];
    let _ = l.update(Message::Input("2".into()), &ctx());
    assert_eq!(l.query, "v ");
}

#[test]
fn arrows_move_and_clamp() {
    let mut l = launcher();
    let _ = l.show(":".into());
    let _ = l.update(
        Message::Key(Key::Named(Named::ArrowDown), Modifiers::empty(), false),
        &ctx(),
    );
    assert_eq!(l.selected, GRID_COLUMNS);
    let _ = l.update(
        Message::Key(Key::Named(Named::ArrowLeft), Modifiers::empty(), true),
        &ctx(),
    );
    assert_eq!(l.selected, GRID_COLUMNS - 1);
    let _ = l.update(
        Message::Key(Key::Named(Named::PageUp), Modifiers::empty(), false),
        &ctx(),
    );
    assert_eq!(l.selected, 1);
    let _ = l.update(
        Message::Key(Key::Named(Named::Escape), Modifiers::empty(), false),
        &ctx(),
    );
    assert!(!l.open);
}

/// A key the field left alone.
fn press_key(l: &mut Launcher, key: Named) {
    let _ = l.update(Message::Key(Key::Named(key), Modifiers::empty(), false), &ctx());
}

/// Two apps with actions that a query finds, one without.
fn with_apps(query: &str) -> Launcher {
    let mut l = launcher();
    let app = |name: &str, actions: &[&str]| App {
        id: format!("{name}.desktop"),
        name: name.into(),
        exec: name.into(),
        actions: actions
            .iter()
            .map(|a| apps::Action {
                id: (*a).into(),
                name: (*a).into(),
                exec: "true".into(),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let list = vec![
        app("zen", &["window", "private"]),
        app("zenity", &[]),
        app("zenscribe", &["draft"]),
    ];
    let _ = l.toggle();
    let _ = l.update(Message::Apps(Arc::new(list)), &ctx());
    let _ = l.update(Message::Input(query.into()), &ctx());
    l
}

fn rows(l: &Launcher) -> Vec<String> {
    let groups = l.groups();
    let flat = sources::flatten(&groups);
    flat.iter().map(|(_, r)| r.text.clone()).collect()
}

/// Press the keycap of the row at `index`.
fn unfold(l: &mut Launcher, index: usize) {
    let key = sources::flatten(&l.groups())[index].1.key.clone();
    let _ = l.update(Message::Unfold(key), &ctx());
}

/// The field took the arrow for its caret, in the middle of a word.
#[test]
fn an_arrow_that_moves_the_caret_leaves_the_actions_alone() {
    let mut l = with_apps("zen");
    let folded = rows(&l);
    let right = Message::Key(Key::Named(Named::ArrowRight), Modifiers::empty(), true);
    let _ = l.update(right, &ctx());
    assert_eq!((l.selected, rows(&l)), (0, folded));
}

#[test]
fn right_lists_an_apps_actions_and_left_goes_back() {
    let mut l = with_apps("zen");
    let folded = rows(&l);
    assert_eq!(folded[..3], ["zen", "zenity", "zenscribe"]);
    // nothing to go back from
    press_key(&mut l, Named::ArrowLeft);
    assert_eq!((l.selected, rows(&l)), (0, folded.clone()));
    press_key(&mut l, Named::ArrowRight);
    assert_eq!(rows(&l)[..4], ["zen", "window", "private", "zenity"]);
    assert_eq!(l.selected, 1);
    press_key(&mut l, Named::ArrowRight);
    assert_eq!(l.selected, 1, "an action has none of its own");
    l.selected = 2;
    press_key(&mut l, Named::ArrowLeft);
    assert_eq!((l.selected, rows(&l)), (0, folded.clone()));
    // no actions: nothing happens
    l.selected = 1;
    press_key(&mut l, Named::ArrowRight);
    assert_eq!((l.selected, rows(&l)), (1, folded.clone()));
    // another app's take their place, by the keycap too
    unfold(&mut l, 0);
    assert_eq!(l.selected, 1);
    unfold(&mut l, 4);
    assert_eq!(rows(&l)[..4], ["zen", "zenity", "zenscribe", "draft"]);
    assert_eq!(l.selected, 3);
    unfold(&mut l, 2);
    assert_eq!((l.selected, rows(&l)), (2, folded));
    // typing on starts over
    press_key(&mut l, Named::ArrowRight);
    let _ = l.update(Message::Input("zenb".into()), &ctx());
    assert_eq!(l.inputs.unfolded, None);
}

#[test]
fn row_boxes_follow_the_layout() {
    let mut l = launcher();
    let _ = l.show(">ls".into());
    let groups = l.groups();
    // one list, no heading
    assert_eq!(view::row_box(&l, &groups, 0), Some((0., 28.)));
    assert_eq!(view::row_box(&l, &groups, 1), Some((28., 28.)));
    assert_eq!(view::row_box(&l, &groups, 2), None);
}

#[test]
fn ipc() {
    let mut l = launcher();
    let call = crate::ipc::Call::new("search", "query", &["tr hello"])
        .check()
        .unwrap();
    assert!(matches!(l.ipc(&call, &ctx()), Answer::Done(Ok(None), _)));
    assert_eq!(l.mode(), Mode::Translate);
    let call = crate::ipc::Call::new("search", "close", &[]).check().unwrap();
    let _ = l.ipc(&call, &ctx());
    assert!(!l.open);
}

#[test]
fn keys_that_slip_past_the_field_are_typed() {
    // the field is not focused yet (its window still pixelates in): the panel takes the keys
    let mut l = launcher();
    let _ = l.toggle();
    let _ = l.update(
        Message::Key(Key::Character("k".into()), Modifiers::empty(), false),
        &ctx(),
    );
    let _ = l.update(
        Message::Key(Key::Named(Named::Space), Modifiers::empty(), false),
        &ctx(),
    );
    let _ = l.update(
        Message::Key(Key::Character("v".into()), Modifiers::empty(), false),
        &ctx(),
    );
    assert_eq!(l.query, "k v");
    // a shortcut is not text
    let _ = l.update(
        Message::Key(Key::Character("p".into()), Modifiers::CTRL, false),
        &ctx(),
    );
    assert_eq!(l.query, "k v");
}

/// R5 #4: text that reads like an option (`-i=<file>` reads a local file) is only ever text.
#[test]
fn translated_text_comes_after_the_end_of_options() {
    let argv = translate_argv(&ctx(), "-i=/home/kex/.ssh/id_ed25519");
    let n = argv.len();
    assert_eq!(argv[n - 2], "--");
    assert_eq!(argv[n - 1], "-i=/home/kex/.ssh/id_ed25519");
    assert_eq!(argv.iter().filter(|a| *a == "--").count(), 1);
}

/// R5 #16: after `--`, translate-shell still opens a text that starts with `file://` as a
/// file (and `http(s)://` in a browser); a leading space keeps it text.
#[test]
fn translated_text_that_starts_with_a_uri_is_only_text() {
    for uri in [
        "file:///home/kex/.ssh/id_ed25519",
        "https://example.org/x",
        "http://example.org/x",
        "svn+ssh://host/repo",
    ] {
        let argv = translate_argv(&ctx(), uri);
        assert_eq!(argv.last().unwrap(), &format!(" {uri}"));
    }
    for text in ["plain text", "see https://example.org", "://x", "1http://x", ""] {
        assert_eq!(translate_argv(&ctx(), text).last().unwrap(), text);
    }
}

#[test]
fn pad_b_leaves_the_field_then_closes() {
    // no results: nothing to leave the field for, B closes
    let mut l = launcher();
    let _ = l.toggle();
    let _ = l.update(Message::PadBack(true), &ctx());
    assert!(!l.open);

    // with results: B leaves the field for the first, the next B closes
    let _ = l.toggle();
    let _ = l.update(Message::Input("=1+1".into()), &ctx());
    assert!(l.open);
    let _ = l.update(Message::PadBack(true), &ctx());
    assert!(l.open && !pad::typing(&l), "{:?}", l.pad.focused());
    let _ = l.update(Message::PadBack(true), &ctx());
    assert!(!l.open);

    // the pad focus is on the field but the caret isn't (focus missed, mouse took it): closes
    let _ = l.toggle();
    assert!(pad::typing(&l));
    let _ = l.update(Message::PadBack(false), &ctx());
    assert!(!l.open);
}

/// The list changes while a row is held: the row that came to its place does nothing.
#[test]
fn a_held_row_stays_itself_when_the_list_moves() {
    let clips = |clips: &[&str]| {
        let mut l = launcher();
        let _ = l.show("v ".into());
        l.inputs.clips = clips.iter().map(|c| (*c).to_owned()).collect();
        l
    };
    let search = |files: bool, math: bool| {
        let mut l = launcher();
        let _ = l.show("2+2".into());
        let hit = sources::FileHit {
            path: "2+2.txt".into(),
            age: "1d".into(),
        };
        l.inputs.files = files.then(|| ("2+2".to_owned(), vec![hit]));
        l.inputs.math = math.then(|| ("2+2".to_owned(), "4".to_owned()));
        l
    };
    for (before, after) in [
        (clips(&["2\tb", "1\ta"]), clips(&["3\tc", "2\tb", "1\ta"])),
        (search(false, false), search(true, false)),
        (search(false, false), search(false, true)),
    ] {
        let said = held(
            Size::new(740., 420.),
            || view::window(&before, 400., 720.),
            || view::window(&after, 400., 720.),
        );
        assert!(
            said.iter()
                .any(|(was, _)| matches!(was[..], [Message::Activate(..)]))
        );
        for (was, got) in said {
            // the pointer may choose another row, only a press does something
            let did = got.iter().any(|m| !matches!(m, Message::Hover(_)));
            assert!(!did, "pressed {was:?}, did {got:?}");
        }
    }
}
