//! Pastes, and programs that want the clipboard.

use super::ask::About;
use super::*;

/// Shows what it was sent, a letter at a time.
const RAW: &str =
    "stty raw -echo; echo ready; while :; do dd bs=1 count=1 2>/dev/null | od -An -c | tr -d '\\n'; done";

fn read(primary: bool) -> &'static str {
    if primary {
        "\\033]52;p;?\\007"
    } else {
        "\\033]52;c;?\\007"
    }
}

/// Asks for the clipboard and shows the answer.
fn asks() -> String {
    format!(
        "stty raw -echo; printf '{}ready'; {}",
        read(false),
        RAW.replace("echo ready; ", "")
    )
}

#[test]
fn one_line_goes_straight_in() {
    let mut t = tab("cat");
    t.clipboard = Some("ls -l\x1b[201~\x07".into());
    t.run("paste");
    t.shows("ls -l");
    assert!(!t.hand.asks());
    let said = t.until("what was left out", |t| t.hand.said.clone());
    assert_eq!(said.text, "2 control characters left out of the paste");
    assert!(!t.text().contains("201"));
}

#[test]
fn an_empty_clipboard_says_so() {
    let mut t = tab("cat");
    t.run("paste");
    t.until("why", |t| {
        t.hand
            .said
            .clone()
            .filter(|s| s.text == "there is no text on the clipboard")
    });
}

#[test]
fn a_program_that_takes_pastes_is_not_in_danger() {
    let mut t = tab(&format!("printf '\\033[?2004h'; {RAW}"));
    t.shows("ready");
    t.clipboard = Some("one\ntwo\x1b[201~\nthree\n".into());
    t.run("paste");
    // marked at both ends, and its own end inside is gone
    t.shows("o   n   e");
    t.shows("2   0   1   ~");
    let text = t.text().replace([' ', '\n'], "");
    assert!(
        text.contains("[200~one") && text.ends_with("three\\n033[201~"),
        "{text}"
    );
    assert_eq!(text.matches("201~").count(), 1);
    assert!(!t.hand.asks());
}

#[test]
fn lines_that_would_run_are_asked_about() {
    let mut t = tab("cat");
    t.clipboard = Some("rm -r a\nrm -r b\nls".into());
    t.run("paste");
    t.until("a question", |t| t.hand.asks().then_some(()));
    let About::Paste { runs: true, .. } = t.hand.asks[0].about else {
        panic!()
    };
    // enter was on its way, and letters too
    t.press(Named::Enter);
    t.typed("1");
    t.settle();
    assert!(t.hand.asks());
    assert_eq!(t.text().trim(), "", "nothing has been sent");
    // an enter that is held from before doesn't count when the wait is over
    t.event(named(Named::Enter));
    t.wait();
    t.event(named(Named::Enter));
    assert!(t.hand.asks());
    t.event(release(Named::Enter));
    t.wait();
    t.press(Named::Enter);
    assert!(!t.hand.asks());
    t.shows("rm -r b\nls");
}

#[test]
fn no_and_only_the_first_line() {
    let mut t = tab("cat");
    t.clipboard = Some("first\nsecond\n".into());
    t.run("paste");
    t.until("a question", |t| t.hand.asks().then_some(()));
    t.press(Named::Escape);
    assert!(!t.hand.asks());
    t.run("paste");
    t.until("a question", |t| t.hand.asks().then_some(()));
    t.wait();
    t.typed("1");
    t.shows("first");
    t.typed("!");
    t.shows("first!");
    assert!(!t.text().contains("second"));
}

#[test]
fn a_long_paste_has_to_be_read_to_the_end() {
    let mut t = tab("cat");
    let mut lines: Vec<String> = (0..60).map(|n| format!("echo {n}")).collect();
    lines.push("evil".into());
    t.clipboard = Some(lines.join("\n") + "\n");
    t.run("paste");
    t.until("a question", |t| t.hand.asks().then_some(()));
    t.wait();
    t.press(Named::Enter);
    assert!(t.hand.asks(), "enter shows more of it first");
    let id = t.hand.asks[0].id;
    t.hear(Message::Own(Own::Answer(id, Answered::Yes)));
    let _ = t.hand.pad(&t.term, Answered::Other(0));
    assert!(t.hand.asks(), "neither a button nor a pad gets around that");
    // it waits for the keys to rest, and for each page to be on the screen
    let below = t.hand.asks[0].preview.below();
    t.step();
    for _ in 0..30 {
        for event in [named(Named::Enter), release(Named::Enter)] {
            let Heard::Keyboard(event) = event else {
                unreachable!()
            };
            let key = KeyPress::from_iced(&event).unwrap();
            t.hear(Message::Input(Input::Key(key)));
        }
    }
    let ask = &t.hand.asks[0];
    assert!(!ask.preview.read && ask.preview.below() > 0);
    assert!(ask.preview.below() < below, "one page further");
    t.press(Named::End);
    t.press(Named::Enter);
    assert!(t.hand.asks(), "keys go down one after the other");
    t.wait();
    t.press(Named::Enter);
    t.shows("evil");
}

#[test]
fn typing_on_answers_nothing() {
    for gap in [60, 240] {
        let mut t = tab(&format!(
            "stty raw -echo; echo ready; dd bs=1 count=3 of=/dev/null 2>/dev/null; printf '{}'; {}",
            read(false),
            RAW.replace("stty raw -echo; echo ready; ", "")
        ));
        t.hand.offered = Arc::new(|_| Offer::Text("hi".into()));
        t.shows("ready");
        let rest = |t: &mut Tab| {
            let end = Instant::now() + Duration::from_millis(gap);
            while Instant::now() < end {
                t.step();
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let mut last = Instant::now();
        for c in "git status -a1".chars() {
            last = Instant::now();
            t.typed(&c.to_string());
            rest(&mut t);
        }
        // a longer pause, as before a line is sent off
        while last.elapsed() < Duration::from_millis(600) {
            t.step();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(t.hand.asks());
        t.press(Named::Enter);
        // on a busy machine the pause may have got long enough for a yes
        let paused = last.elapsed();
        if paused > arm::TYPING {
            continue;
        }
        assert!(t.hand.asks(), "{gap} ms a key, then {paused:?}");
        t.press(Named::Escape);
        assert!(!t.hand.asks(), "a no doesn't wait");
    }
}

#[test]
fn a_program_gets_what_was_shown() {
    let mut t = tab(&asks());
    t.hand.offered = Arc::new(|_| Offer::Text("a\x1b[201~b".into()));
    t.until("with what it would get", |t| {
        matches!(&t.hand.asks.front()?.about, About::Read { offer: Some(_), .. }).then_some(())
    });
    assert_eq!(t.hand.asks[0].preview.text().left_out, 1);
    t.wait();
    t.press(Named::Enter);
    // ESC ] 52 ; c ; YWI= ST
    t.shows("Y   W   I   =");
}

#[test]
fn a_heavy_clipboard_is_no_question() {
    let mut t = tab("cat");
    for heavy in ["\x01", "\n", "\u{200b}"] {
        t.clipboard = Some(heavy.repeat((8 << 20) / heavy.len()) + "x\n\n");
        t.hand.said = None;
        let start = Instant::now();
        t.run("paste");
        let said = t.until("why not", |t| t.hand.said.clone());
        assert!(said.text.contains("more than can be shown"), "{}", said.text);
        assert!(start.elapsed() < Duration::from_secs(8), "{:?}", start.elapsed());
    }
    assert!(!t.hand.asks());
    assert_eq!(t.text().trim(), "");
}

#[test]
fn a_question_fits_in_a_small_window() {
    use haiiro_iced::iced::advanced::renderer::Headless;
    use haiiro_iced::iced::advanced::{layout, widget::Tree};
    use haiiro_iced::iced::{Pixels, Renderer};
    let new = Renderer::new(haiiro_iced::fonts::MONO, Pixels(16.), Some("tiny-skia"));
    let renderer = futures::executor::block_on(new).unwrap();
    for (cols, rows) in [
        (110, 20),
        (80, 24),
        (60, 14),
        (40, 10),
        (30, 9),
        (30, 8),
        (110, 8),
        (24, 6),
    ] {
        let mut t = tab("cat");
        let zoom = Zoom::One;
        t.area = Area::new(24. + f32::from(cols) * 8., 16. + f32::from(rows) * 16.);
        t.until("its size", |t| {
            (t.term.frame().size == widget::Size { cols, rows, zoom }).then_some(())
        });
        t.clipboard = Some("echo a rather long line \x01\n".repeat(30));
        t.run("paste");
        t.until("a question", |t| t.hand.asks().then_some(()));
        for read in [false, true] {
            if read && cols <= 30 && rows < 9 {
                t.press(Named::End);
                std::thread::sleep(Duration::from_secs(1));
                t.step();
                t.press(Named::Enter);
                assert!(t.hand.asks(), "what can't be shown can't be let");
            } else if read {
                t.press(Named::End);
                t.wait();
                t.step();
                assert!(t.hand.asks[0].preview.read);
            }
            let mut foot = t.hand.foot_of_question(&t.term, Look::default());
            let mut tree = Tree::new(&foot);
            let limits = layout::Limits::new(Area::ZERO, Area::new(t.area.width, 9999.));
            let high = foot
                .as_widget_mut()
                .layout(&mut tree, &renderer, &limits)
                .size()
                .height;
            assert!(
                high <= t.area.height,
                "{cols} by {rows}, {read}: {high} of {}",
                t.area.height
            );
        }
    }
}

/// The line about what is below counts from the first time the question is drawn.
#[test]
fn a_new_question_fits_before_anything_else_happens() {
    use haiiro_iced::iced::advanced::renderer::Headless;
    use haiiro_iced::iced::advanced::{layout, widget::Tree};
    use haiiro_iced::iced::{Pixels, Renderer};
    let mut t = tab("cat");
    let new = Renderer::new(haiiro_iced::fonts::MONO, Pixels(16.), Some("tiny-skia"));
    let renderer = futures::executor::block_on(new).unwrap();
    let text = "echo a rather long line \x01\n".repeat(30);
    for (cols, rows) in [(110, 20), (80, 24), (80, 20), (60, 24), (60, 14)] {
        let zoom = Zoom::One;
        t.area = Area::new(24. + f32::from(cols) * 8., 16. + f32::from(rows) * 16.);
        t.until("its size", |t| {
            (t.term.frame().size == widget::Size { cols, rows, zoom }).then_some(())
        });
        t.clipboard = Some(text.clone());
        t.run("paste");
        t.until("a question", |t| t.hand.asks().then_some(()));
        let ask = &mut t.hand.asks[0];
        ask.preview = Preview::new(Clean::new(&text));
        crate::input::view::fit(&t.term.frame(), ask);
        let mut foot = t.hand.foot_of_question(&t.term, Look::default());
        let mut tree = Tree::new(&foot);
        let limits = layout::Limits::new(Area::ZERO, Area::new(t.area.width, 9999.));
        let laid = foot.as_widget_mut().layout(&mut tree, &renderer, &limits);
        let (high, room) = (laid.size().height, t.area.height);
        assert!(high <= room, "{cols} by {rows}: {high} of {room}");
        drop(foot);
        t.press(Named::Escape);
        t.step();
    }
}

#[test]
fn an_answer_is_only_for_its_question() {
    let mut t = tab("cat");
    t.clipboard = Some("a\nb\n".into());
    t.run("paste");
    t.until("a question", |t| t.hand.asks().then_some(()));
    let old = t.hand.asks[0].id;
    t.press(Named::Escape);
    t.run("paste");
    t.until("a question", |t| t.hand.asks().then_some(()));
    t.wait();
    t.hear(Message::Own(Own::Answer(old, Answered::Yes)));
    assert!(t.hand.asks());
    assert_eq!(t.text().trim(), "");
}

#[test]
fn the_settings_say_when_lines_are_asked_about() {
    let paste = |lines| {
        let settings = Settings {
            lines,
            ..Settings::default()
        };
        let mut t = with(&format!("printf '\\033[?2004h'; {RAW}"), settings);
        t.shows("ready");
        t.clipboard = Some("a\nb".into());
        t.run("paste");
        t
    };
    let mut t = paste(Lines::Ask);
    t.until("asked, though it wouldn't run", |t| t.hand.asks().then_some(()));
    let mut t = with(
        "cat",
        Settings {
            lines: Lines::Paste,
            ..Settings::default()
        },
    );
    t.clipboard = Some("a\nb\n".into());
    t.run("paste");
    t.shows("a\nb");
    assert!(!t.hand.asks());
}

#[test]
fn reading_the_clipboard_is_asked_every_time() {
    let mut t = tab(&asks());
    t.hand.offered = Arc::new(|primary| Offer::Text(if primary { "no" } else { "hi" }.into()));
    t.until("a question", |t| t.hand.asks().then_some(()));
    t.until("with what it would get", |t| {
        matches!(&t.hand.asks[0].about, About::Read { offer: Some(Offer::Text(o)), .. } if o == "hi")
            .then_some(())
    });
    t.press(Named::Enter);
    assert!(t.hand.asks(), "not that fast");
    t.wait();
    // "while it runs" is for a program that is known, and this is the one the terminal began with
    t.typed("a");
    assert!(t.hand.asks());
    t.press(Named::Enter);
    // ESC ] 52 ; c ; aGk= ST
    t.shows("a   G   k   =");
    assert!(!t.hand.asks());
}

#[test]
fn no_answers_with_nothing() {
    let mut t = tab(&asks());
    t.hand.offered = Arc::new(|_| Offer::Text("hi".into()));
    t.until("a question", |t| t.hand.asks().then_some(()));
    t.press(Named::Escape);
    t.shows("ready");
    t.settle();
    std::thread::sleep(Duration::from_millis(100));
    assert!(!t.text().contains("G   k"), "{}", t.text());
}

#[test]
fn a_password_is_never_handed_over() {
    for (offer, why) in [
        (Offer::Secret, "password"),
        (Offer::Large, "more on the clipboard"),
        (Offer::Unknown, "can't tell"),
        (Offer::Empty, "no text"),
    ] {
        let mut t = tab(&asks());
        t.hand.offered = Arc::new(move |_| offer.clone());
        let said = t.until("why", |t| t.hand.said.clone());
        assert!(said.text.contains(why), "{}", said.text);
        assert!(!t.hand.asks());
    }
}

#[test]
fn never_means_never() {
    let mut t = with(
        &asks(),
        Settings {
            read: Read::Never,
            write: Write::Never,
            ..Settings::default()
        },
    );
    t.hand.offered = Arc::new(|_| panic!("nobody looks"));
    t.shows("ready");
    t.settle();
    assert!(!t.hand.asks());
}

#[test]
fn a_program_can_be_let_while_it_runs() {
    // An editor leads a group of its own, as a shell's program does. Only the name counts here.
    let folder = tempfile::tempdir().unwrap();
    let find = std::process::Command::new("sh")
        .args(["-c", "command -v bash"])
        .output();
    let bash = String::from_utf8(find.unwrap().stdout).unwrap();
    let nvim = folder.path().join(".nvim-wrapped");
    std::os::unix::fs::symlink(bash.trim(), &nvim).unwrap();
    let mut t = tab(&format!(
        "set -m; {1} -c 'stty raw -echo; printf \"{0}\"; dd bs=1 count=13 of=/dev/null 2>/dev/null; echo once; \
         printf \"{0}\"; dd bs=1 count=13 2>/dev/null | od -c; read a'; echo over; cat",
        read(false).replace('\\', "\\\\"),
        nvim.display()
    ));
    t.hand.offered = Arc::new(|_| Offer::Text("hi".into()));
    t.until("a question", |t| t.hand.asks().then_some(()));
    assert!(t.hand.asks[0].who.known, "{:?}", t.hand.asks[0].who);
    assert_eq!(t.hand.asks[0].who.name, "nvim");
    t.wait();
    t.until("with what it would get", |t| {
        matches!(&t.hand.asks[0].about, About::Read { offer: Some(_), .. }).then_some(())
    });
    t.wait();
    t.typed("a");
    t.shows("once");
    t.shows("a   G   k   =");
    assert!(!t.hand.asks());
}

#[test]
fn only_the_tab_in_front_copies() {
    let script = "printf '\\033]52;c;aGVsbG8=\\007'; echo done; cat";
    let mut t = tab(script);
    t.until("copied", |t| t.clipboard.clone().filter(|c| c == "hello"));
    let said = t.hand.said.clone().unwrap();
    assert!(said.text.ends_with("copied 5 characters"), "{}", said.text);

    let mut t = tab(script);
    t.in_front = false;
    t.shows("done");
    t.step();
    assert_eq!(t.clipboard, None);

    let mut t = with(
        script,
        Settings {
            write: Write::Ask,
            ..Settings::default()
        },
    );
    t.until("a question", |t| t.hand.asks().then_some(()));
    assert_eq!(t.clipboard, None);
    t.wait();
    t.press(Named::Enter);
    t.until("copied", |t| t.clipboard.clone().filter(|c| c == "hello"));
}

#[test]
fn a_question_in_a_tab_at_the_back_waits_for_it() {
    let mut t = tab(&asks());
    t.in_front = false;
    t.hand.offered = Arc::new(|_| Offer::Text("hi".into()));
    t.until("a question", |t| t.hand.asks().then_some(()));
    for _ in 0..20 {
        t.step();
    }
    assert!(
        matches!(t.hand.asks[0].about, About::Read { offer: None, .. }),
        "nobody looked yet"
    );
    assert_eq!(t.hand.arm.left(), None);
    t.in_front = true;
    t.wait();
}

#[test]
fn questions_end_with_the_program() {
    let mut t = tab(&format!("printf '{}'; sleep 0.3", read(false)));
    t.hand.offered = Arc::new(|_| Offer::Text("hi".into()));
    t.until("it ended", |t| t.exited.then_some(()));
    t.step();
    assert!(!t.hand.asks());
}

#[test]
fn the_key_of_an_answer_does_not_go_on_in_the_program() {
    let mut t = tab(RAW);
    t.shows("ready");
    t.clipboard = Some("a\nb".into());
    t.run("paste");
    t.until("a question", |t| t.hand.asks().then_some(()));
    t.wait();
    t.event(named(Named::Enter));
    assert!(!t.hand.asks());
    t.shows("b");
    // still held
    for _ in 0..3 {
        t.event(named(Named::Enter));
    }
    t.event(release(Named::Enter));
    t.typed("z");
    t.shows("z");
    let text = t.text().replace([' ', '\n'], "");
    assert_eq!(text, "readya\\rbz", "nothing but the paste and the letter");
}

#[test]
fn a_program_that_got_a_no_asks_in_vain() {
    let mut t = tab(&format!(
        "stty raw -echo; while :; do printf '{}'; dd bs=1 count=7 of=/dev/null 2>/dev/null; echo again; done",
        read(false)
    ));
    t.hand.offered = Arc::new(|_| Offer::Text("hi".into()));
    t.until("a question", |t| t.hand.asks().then_some(()));
    // the window's own shortcuts are free meanwhile
    let mut chord = KeyPress::from_iced(&match typed('t') {
        Heard::Keyboard(event) => event,
        _ => unreachable!(),
    })
    .unwrap();
    assert!(t.hand.takes(&chord));
    chord.mods = Modifiers::CTRL | Modifiers::SHIFT;
    assert!(!t.hand.takes(&chord));
    t.press(Named::Escape);
    let said = t.until("it was told no by itself", |t| {
        t.hand.said.clone().filter(|s| s.word == "CLIP")
    });
    assert!(
        said.text.ends_with("asked again and got nothing"),
        "{}",
        said.text
    );
    assert!(!t.hand.asks());
}
