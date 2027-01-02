use super::*;

fn window(app: &str, title: &str) -> Option<(String, String)> {
    Some((app.to_owned(), title.to_owned()))
}

fn keys_of(chips: &[Chip]) -> Vec<&str> {
    chips.iter().map(|c| c.id).collect()
}

#[test]
fn a_bare_question_sends_nothing_by_itself() {
    let c = Capture {
        selection: "one\ntwo".into(),
        clipboard: "x".into(),
        ..Capture::default()
    };
    let chips = chips(&Kind::Bare, &window("kitty", "vim"), &c);
    assert_eq!(keys_of(&chips), ["window", "selection", "clipboard"]);
    assert!(
        chips.iter().all(|c| !c.on),
        "only Mod+/ and the region tools switch anything on"
    );
}

#[test]
fn the_desktop_ask_sends_the_window_and_selection_but_never_the_clipboard_or_a_screenshot() {
    let c = Capture {
        selection: "a".into(),
        clipboard: "secret".into(),
        screenshot: Some("/tmp/s.png".into()),
        ..Capture::default()
    };
    let chips = chips(&Kind::Desktop, &window("kitty", ""), &c);
    assert_eq!(
        keys_of(&chips),
        ["window", "selection", "screenshot", "clipboard"]
    );
    let on: Vec<_> = chips.iter().filter(|c| c.on).map(|c| c.id).collect();
    assert_eq!(on, ["window", "selection"]);
}

#[test]
fn a_region_comes_first_and_is_on() {
    let chips = chips(
        &Kind::Region("/tmp/r.png".into(), 640, 480),
        &None,
        &Capture::default(),
    );
    assert_eq!(keys_of(&chips), ["region"]);
    assert!(chips[0].on);
    assert_eq!((chips[0].width, chips[0].height), (640, 480));
}

#[test]
fn long_window_titles_are_cut_and_one_line_is_singular() {
    let title = "t".repeat(60);
    let c = Capture {
        selection: "just one".into(),
        ..Capture::default()
    };
    let chips = chips(&Kind::Desktop, &window("zen", &title), &c);
    assert!(chips[0].label.ends_with('…'));
    assert!(chips[1].label.ends_with("1 line"));
}

#[test]
fn a_clipboard_image_wins_over_clipboard_text() {
    let c = Capture {
        clipboard: "text".into(),
        clipboard_image: Some("/tmp/c.png".into()),
        ..Capture::default()
    };
    let chips = chips(&Kind::Bare, &None, &c);
    assert_eq!(chips.len(), 1);
    assert!(chips[0].image);
}

#[test]
fn commands_run_in_the_terminal_that_had_focus() {
    assert_eq!(terminal_command("kitty", ""), "kitty");
    assert_eq!(terminal_command("kitty -1", "foot"), "foot");
    assert_eq!(terminal_command("/usr/bin/foot --x", "Foot"), "/usr/bin/foot --x");
    assert_eq!(terminal_command("kitty", "com.mitchellh.ghostty"), "ghostty");
    assert_eq!(terminal_command("kitty", "zen-beta"), "kitty");
}

#[test]
fn the_run_script_goes_home_or_to_the_directory_and_keeps_the_terminal_open() {
    let s = run_script("~/src/x", "/home/me", "ls");
    assert!(s.starts_with("cd "), "{s}");
    assert!(s.contains("/home/me/src/x"));
    assert!(s.contains("ls\n"));
    assert!(s.ends_with("exec \"${SHELL:-bash}\""));
    assert!(run_script("", "/home/me", "ls").starts_with("cd; ls"));
    assert!(!run_script("~other", "/home/me", "ls").contains("/home/me"));
}

#[test]
fn a_capture_reads_what_the_script_left_and_ignores_empty_files() {
    let dir = std::env::temp_dir().join(format!("hecate-ask-capture-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("selection.txt"), "picked").unwrap();
    std::fs::write(dir.join("clipboard.txt"), "  \n").unwrap();
    std::fs::write(dir.join("screenshot.png"), b"png").unwrap();
    std::fs::write(dir.join("clipboard.png"), b"").unwrap();
    let c = read_capture(&dir);
    assert_eq!(c.selection, "picked");
    assert_eq!(c.clipboard, "");
    assert_eq!(c.screenshot, Some(dir.join("screenshot.png")));
    assert_eq!(c.clipboard_image, None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_first_thing_typed_after_an_answer_replaces_the_old_question() {
    let mut ask = ClaudeAsk {
        prompt: "old question".into(),
        replace_on_type: true,
        ..ClaudeAsk::default()
    };
    ask.input("old questionn".into());
    assert_eq!(ask.prompt, "n");
    ask.input("new".into());
    assert_eq!(ask.prompt, "new");
    // deleting is not typing: it keeps the text
    let mut ask = ClaudeAsk {
        prompt: "abc".into(),
        replace_on_type: true,
        ..ClaudeAsk::default()
    };
    ask.input("ab".into());
    assert_eq!(ask.prompt, "ab");
}

/// Ctrl+Enter runs the command; the question field must not ask again on the way.
#[test]
fn only_a_plain_enter_asks() {
    use haiiro_iced::iced::keyboard::key::{Code, Physical};
    use haiiro_iced::testing::Ui;
    let mut p = ClaudeAsk {
        open: true,
        prompt: "why".into(),
        ..Default::default()
    };
    p.state = std::sync::Arc::new(ask::State {
        available: true,
        ..Default::default()
    });
    let mut ui = Ui::new(p.window(800.));
    ui.focus(FIELD);
    let enter = |modifiers| {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Enter),
            modified_key: Key::Named(Named::Enter),
            physical_key: Physical::Code(Code::Enter),
            location: keyboard::Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        })
    };
    // both reach the panel untaken; the panel tells them apart
    for mods in [Modifiers::CTRL, Modifiers::empty()] {
        let said = ui.send(&[enter(mods)]);
        assert!(said.is_empty(), "the field keeps out of it: {said:?}");
        let m = keys(enter(mods), event::Status::Ignored, iced::window::Id::unique());
        assert!(
            matches!(m, Some(Message::Key(_, m, false, ..)) if m == mods),
            "{m:?}"
        );
    }
}

/// A plain Enter asks once however long it is held, and ctrl+Enter asks nothing.
#[test]
fn enter_asks_once() {
    use haiiro_iced::iced::keyboard::key::{Code, Physical};
    let mut c = crate::config::Config::default();
    c.claude.enable = true;
    let ctx = Ctx::new(std::sync::Arc::new(c));
    let mut p = ClaudeAsk {
        open: true,
        ..Default::default()
    };
    let key = Physical::Code(Code::Enter);
    let press = |p: &mut ClaudeAsk, mods| {
        let _ = p.update(
            Message::Key(Key::Named(Named::Enter), mods, false, key, false),
            &ctx,
        );
        let fresh = p.held.press(&key, false);
        assert!(!fresh, "known to be down");
    };
    press(&mut p, Modifiers::CTRL);
    press(&mut p, Modifiers::empty());
    let _ = p.update(Message::KeyUp(key), &ctx);
    assert!(p.held.press(&key, false), "let go, it counts again");
}
