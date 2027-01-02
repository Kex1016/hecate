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

/// A key the field left alone.
fn press_key(l: &mut Launcher, key: Named) {
    let _ = l.update(Message::Key(Key::Named(key), Modifiers::empty(), false), &ctx());
}

#[test]
fn arrows_move_over_the_emoji_and_stop_at_the_ends() {
    let mut l = launcher();
    let _ = l.show(":".into());
    press_key(&mut l, Named::ArrowDown);
    assert_eq!(l.selected(), deck::COLUMNS);
    press_key(&mut l, Named::ArrowLeft);
    assert_eq!(l.selected(), deck::COLUMNS - 1);
    press_key(&mut l, Named::PageUp);
    assert_eq!(l.selected(), deck::COLUMNS - 1, "already in the first line");
    press_key(&mut l, Named::Tab);
    let groups = l.groups();
    let flat = sources::flatten(&groups);
    assert_eq!(groups[flat[l.selected()].0].name, "symbols");
    press_key(&mut l, Named::Escape);
    assert!(!l.open);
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

/// What is on the cards, left to right.
fn dealt(l: &Launcher) -> Vec<String> {
    let table = deck::table(l.mode(), &l.groups());
    let rows = rows(l);
    table.cards.iter().map(|i| rows[*i].clone()).collect()
}

/// The words of the row in hand.
fn hand(l: &Launcher) -> String {
    rows(l)[l.selected()].clone()
}

/// The field took the arrow for its caret.
#[test]
fn an_arrow_that_moves_the_caret_leaves_the_cards_alone() {
    let mut l = with_apps("zen");
    let before = (dealt(&l), hand(&l));
    for (key, mods) in [
        (Named::ArrowRight, Modifiers::empty()),
        (Named::ArrowLeft, Modifiers::CTRL),
    ] {
        let _ = l.update(Message::Key(Key::Named(key), mods, true), &ctx());
        assert_eq!((dealt(&l), hand(&l)), before);
    }
}

#[test]
fn left_and_right_go_along_the_cards() {
    let mut l = with_apps("zen");
    assert_eq!(rows(&l)[..3], ["zen", "zenity", "zenscribe"]);
    assert_eq!(
        dealt(&l),
        ["zenity", "zen", "zenscribe"],
        "the best in the middle"
    );
    assert_eq!(hand(&l), "zen");
    press_key(&mut l, Named::ArrowRight);
    assert_eq!(hand(&l), "zenscribe");
    press_key(&mut l, Named::ArrowRight);
    assert_eq!(hand(&l), "zenscribe");
    press_key(&mut l, Named::PageUp);
    assert_eq!(hand(&l), "zenity");
    // no actions: down goes to the line under the cards, and up comes back
    press_key(&mut l, Named::ArrowDown);
    assert_eq!(hand(&l), "for \"zen\"");
    press_key(&mut l, Named::ArrowRight);
    assert_eq!(hand(&l), "for \"zen\"");
    press_key(&mut l, Named::ArrowUp);
    assert_eq!(hand(&l), "zen");
    press_key(&mut l, Named::Tab);
    assert_eq!(hand(&l), "for \"zen\"");
    press_key(&mut l, Named::Tab);
    assert_eq!(hand(&l), "zen");
    // the wheel counts to a whole line
    let _ = l.update(Message::Wheel(0.6), &ctx());
    assert_eq!(hand(&l), "zen");
    let _ = l.update(Message::Wheel(0.6), &ctx());
    assert_eq!(hand(&l), "zenscribe");
}

#[test]
fn down_deals_an_apps_actions_and_up_goes_back() {
    let mut l = with_apps("zen");
    let all = dealt(&l);
    press_key(&mut l, Named::ArrowDown);
    assert_eq!(dealt(&l), ["zen", "window", "private"]);
    assert_eq!(hand(&l), "window");
    press_key(&mut l, Named::ArrowRight);
    press_key(&mut l, Named::ArrowRight);
    assert_eq!(hand(&l), "private");
    press_key(&mut l, Named::ArrowUp);
    assert_eq!((hand(&l), dealt(&l)), ("zen".into(), all.clone()));
    // left past the first one goes back too
    press_key(&mut l, Named::ArrowDown);
    press_key(&mut l, Named::ArrowLeft);
    assert_eq!((hand(&l), dealt(&l)), ("zen".into(), all.clone()));
    // the keycap under the card does the same
    for want in ["draft", "zenscribe"] {
        let _ = l.update(Message::Unfold("app:zenscribe.desktop".into()), &ctx());
        assert_eq!(hand(&l), want);
    }
    assert_eq!(dealt(&l), all);
    // typing on starts over
    press_key(&mut l, Named::ArrowDown);
    let _ = l.update(Message::Input("zenb".into()), &ctx());
    assert_eq!(l.inputs.unfolded, None);
}

#[test]
fn opens_on_the_last_apps_and_puts_an_opened_one_first() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("launcher-recent.json");
    let mut l = with_apps("");
    let _ = l.update(
        Message::Recent(file.clone(), vec!["zenity.desktop".into()]),
        &ctx(),
    );
    assert_eq!(hand(&l), "zenity");
    l.remember(2);
    assert_eq!(recent::load(&file), ["zenscribe.desktop", "zenity.desktop"]);
    assert_eq!(hand(&l), "zenscribe");
    // a second read is older than what was opened since
    let _ = l.update(Message::Recent(file, vec![]), &ctx());
    assert_eq!(hand(&l), "zenscribe");
}

#[test]
fn a_prefix_card_keeps_what_is_typed() {
    let mut l = with_apps("zen");
    let _ = l.update(Message::Mode(Mode::Files), &ctx());
    assert_eq!((l.mode(), l.text()), (Mode::Files, "zen"));
    let _ = l.update(Message::Mode(Mode::Clipboard), &ctx());
    assert_eq!((l.mode(), l.text()), (Mode::Clipboard, "zen"));
    let _ = l.update(Message::Mode(Mode::Clipboard), &ctx());
    assert_eq!((l.mode(), l.text()), (Mode::Search, "zen"));
}

/// The newest copy is in hand, and a copy that comes in doesn't take the place of a chosen one.
#[test]
fn the_card_in_hand_stays_when_a_copy_comes_in() {
    let mut l = launcher();
    let _ = l.show("v ".into());
    l.inputs.clips = vec!["3\tc".into(), "2\tb".into(), "1\ta".into()];
    l.inputs.pins = vec![("1".into(), "a".into())];
    assert_eq!(
        (dealt(&l), hand(&l)),
        (["a", "c", "b"].map(String::from).to_vec(), "c".into())
    );
    press_key(&mut l, Named::ArrowRight);
    assert_eq!(hand(&l), "b");
    l.inputs.clips.insert(0, "4\td".into());
    assert_eq!(hand(&l), "b");
    // forgotten: the one before it is next in hand, as there is none after it
    press_key(&mut l, Named::Delete);
    assert_eq!(hand(&l), "c");
}

/// The field sees a Delete first: one that took a character forgets no card.
#[test]
fn a_delete_in_what_was_typed_forgets_no_copy() {
    let mut l = launcher();
    let _ = l.show("v xy".into());
    l.inputs.clips = vec!["2\txc".into(), "1\txb".into()];
    let _ = l.update(Message::Input("x".into()), &ctx());
    assert_eq!((l.mode(), hand(&l)), (Mode::Clipboard, "xc".into()));
    press_key(&mut l, Named::Delete);
    assert_eq!(hand(&l), "xc");
    // with nothing left to take in the field it is the card's
    press_key(&mut l, Named::Delete);
    assert_eq!(hand(&l), "xb");
}

/// Every mode, on every screen, with nothing and with answers: it lays out and draws.
#[test]
fn every_mode_fits_every_screen() {
    use haiiro_iced::testing::Ui;
    // widths are the shell's own fonts': a build machine may have none of its own
    haiiro_iced::fonts::load();
    let app = with_apps("").inputs.apps;
    for (w, h) in [
        (1920., 1080.),
        (2560., 1080.),
        (1366., 768.),
        (960., 540.),
        (683., 384.),
    ] {
        for query in [
            "", "zen", ">ls", "=2+2", "2+2", "v ", ":", ":zzz", "tr hello", "/ zen", "? why",
        ] {
            for filled in [false, true] {
                let mut l = launcher();
                let _ = l.show(query.into());
                if filled {
                    let _ = l.update(Message::Apps(app.clone()), &ctx());
                    l.inputs.clips = (0..20).map(|i| format!("{i}\ta copy of {i}")).collect();
                    l.inputs.math = Some(("2+2".into(), "4".into()));
                    l.inputs.translation = Some(("hello".into(), "szia".into()));
                    let hit = |i| sources::FileHit {
                        path: format!("a/rather/long/way/down/zen-{i}.txt"),
                        age: "1d".into(),
                    };
                    l.inputs.files = Some(("zen".into(), (0..12).map(hit).collect()));
                }
                let ctx = ctx();
                let fit = deck::fit(w, h);
                let size = Ui::sized(view::table(&l, &fit, w, &ctx), Size::new(9999., 9999.)).taken();
                let foot = fit.suits.map_or(0., |((_, h), edge)| h + edge);
                assert!(size.width <= w, "{query:?} {filled} {w}x{h}: {size:?}");
                assert!(
                    fit.gaps.0 + size.height + foot <= h,
                    "{query:?} {filled} {w}x{h}: {size:?}"
                );
            }
        }
    }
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
    let (fit, ctx) = (deck::fit(1920., 1080.), ctx());
    for (before, after) in [
        (clips(&["2\tb", "1\ta"]), clips(&["3\tc", "2\tb", "1\ta"])),
        (search(false, false), search(true, false)),
        (search(false, false), search(false, true)),
    ] {
        let said = held(
            Size::new(1920., 1080.),
            || view::table(&before, &fit, 1920., &ctx),
            || view::table(&after, &fit, 1920., &ctx),
        );
        assert!(
            said.iter()
                .any(|(was, _)| matches!(was[..], [Message::Activate(..)]))
        );
        for (was, got) in said {
            // the pointer may choose another row, only a press does something
            let did = got
                .iter()
                .any(|m| !matches!(m, Message::Hover(_) | Message::Choose(_)));
            assert!(!did, "pressed {was:?}, did {got:?}");
        }
    }
}

#[test]
fn a_files_address_says_every_character_of_its_name() {
    assert_eq!(
        file_url("/home/a/50% #1?.txt"),
        "file:///home/a/50%25%20%231%3F.txt"
    );
    assert_eq!(file_url("/home/a/é-b_c.d~"), "file:///home/a/%C3%A9-b_c.d~");
}
