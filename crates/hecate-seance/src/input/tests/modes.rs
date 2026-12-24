//! Scroll mode, find, selecting and links.

use super::pointer::NONE;
use super::*;

fn numbers(n: u32) -> String {
    format!("i=1; while [ $i -le {n} ]; do echo \"line $i\"; i=$((i+1)); done; cat")
}

#[test]
fn keys_go_to_the_program_until_a_mode_begins() {
    let mut t = tab(&numbers(100));
    t.shows("line 100");
    t.typed("ab");
    t.shows("ab");
    assert_eq!(t.hand.section(), None);

    t.run("scroll");
    assert_eq!(t.hand.section(), Some("scroll"));
    let seen = t.settle();
    assert_eq!(seen.place, Some(13), "it begins where the cursor is");
    t.typed("zz");
    t.settle();
    assert!(!t.text().contains('z'), "nothing is typed into the program");

    t.run("move line -3");
    t.settle();
    assert_eq!(t.row(), 97);
    t.run("move top");
    t.settle();
    assert_eq!((t.row(), t.term.frame().scroll.top), (0, 0));
    t.run("move page 1");
    t.settle();
    assert!(t.row() > 8);
    t.run("move bottom");
    t.settle();
    assert_eq!(t.row(), 100);

    t.run("back");
    t.settle();
    assert_eq!(t.hand.section(), None);
    assert!(t.term.frame().scroll.at_bottom());
    t.typed("c");
    t.shows("abc");
}

#[test]
fn new_lines_never_move_what_is_read() {
    let mut t = tab(
        "i=1; while [ $i -le 100 ]; do echo \"line $i\"; i=$((i+1)); done; read a; echo new; echo newer; cat",
    );
    t.shows("line 100");
    t.run("move line -30");
    let before = t.settle();
    let (row, top) = (t.row(), t.term.frame().scroll.top);
    assert_eq!(before.new, 0);
    t.term.send("\r");
    t.until("new lines", |t| (t.seen().new == 3).then_some(()));
    assert_eq!((t.row(), t.term.frame().scroll.top), (row, top));
    t.run("move bottom");
    assert_eq!(t.settle().new, 0);
}

#[test]
fn the_wheel_enters_and_leaves_scroll_mode() {
    let mut t = tab(&numbers(100));
    t.shows("line 100");
    let wheel = |y: f32| mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Lines { x: 0., y },
    };
    t.mouse(3, 3, wheel(-1.));
    assert_eq!(t.hand.section(), None, "there is nothing further down");
    t.until("the last lines", |t| {
        (t.term.frame().scroll.top > 80).then_some(())
    });
    t.mouse(3, 3, wheel(2.));
    t.settle();
    assert_eq!(t.hand.section(), Some("scroll"));
    assert_eq!(t.term.frame().scroll.below(), 6);
    t.mouse(3, 3, wheel(-3.));
    t.until("the prompt again", |t| t.hand.section().is_none().then_some(()));
    assert_eq!(t.settle().place, None);
    // by key it stays, also at the newest line
    t.run("scroll");
    t.mouse(3, 3, wheel(1.));
    t.mouse(3, 3, wheel(-3.));
    t.settle();
    t.step();
    assert_eq!(t.hand.section(), Some("scroll"));
}

#[test]
fn commands_are_jumped_to_and_their_output_is_taken() {
    let mut t = tab(&format!(
        "{MARKS} run 'echo one; echo two'; run 'false'; run 'i=0; while [ $i -lt 30 ]; do echo $i; i=$((i+1)); done'; \
         mark A; printf '> '; mark B; cat"
    ));
    t.shows("29\n>");
    t.run("copy output");
    t.until("the last one's output", |t| {
        t.clipboard
            .clone()
            .filter(|c| c.starts_with("0\n1\n") && c.ends_with("\n29"))
    });
    t.run("command -1");
    t.settle();
    t.run("command -1");
    let seen = t.settle();
    let command = seen.command.expect("a command");
    assert!(command.state.failed());
    assert_eq!((t.row(), command.lines), (3, 0));
    t.run("command -1");
    let seen = t.settle();
    let command = seen.command.unwrap();
    assert_eq!((t.row(), command.lines), (0, 2));
    assert_eq!(command.text, "echo one; echo two", "off the screen");
    assert_eq!(seen.block, Some(1..3));
    t.run("output");
    let seen = t.settle();
    assert_eq!(t.hand.section(), Some("select"));
    assert_eq!(seen.selected.unwrap().lines, 2);
    t.run("copy");
    t.until("copied", |t| t.clipboard.clone().filter(|c| c == "one\ntwo"));
    assert_eq!(t.hand.section(), Some("scroll"));
}

#[test]
fn a_shell_without_marks_says_so() {
    let mut t = tab("echo hi; cat");
    t.shows("hi");
    t.run("command -1");
    t.until("why", |t| {
        t.hand
            .said
            .clone()
            .filter(|s| s.text == "this shell doesn't mark its commands")
    });
}

#[test]
fn find_counts_from_the_newest() {
    let mut t = tab(&numbers(400));
    t.shows("line 400");
    t.run("find");
    assert_eq!(t.hand.section(), Some("find"));
    t.typed("line 39");
    let found = t.sees("all of them", |s| {
        s.found.clone().filter(|f| f.done && f.count > 0)
    });
    // 39 and 390 to 399
    assert_eq!((found.count, found.nth), (11, Some(1)));
    assert_eq!(t.row(), 398);
    t.run("match -1");
    assert_eq!(t.settle().found.unwrap().nth, Some(2));
    assert_eq!(t.row(), 397);
    t.run("match 1");
    t.settle();
    t.run("match 1");
    assert_eq!(t.settle().found.unwrap().nth, Some(11), "around the end");
    assert_eq!(t.row(), 38);

    // the marks stay for scroll mode, and go with it
    t.run("keep");
    assert_eq!(t.hand.section(), Some("scroll"));
    assert_eq!(t.settle().found.unwrap().count, 11);
    t.run("back");
    assert_eq!(t.settle().found, None);
    assert_eq!(t.hand.section(), None);
}

#[test]
fn find_takes_its_keys_in_order() {
    let mut t = tab("echo 'Foo foo food'; cat");
    t.shows("food");
    t.run("find");
    // typed in one go, before anything is drawn
    let events: Vec<Heard> = "foox"
        .chars()
        .map(typed)
        .chain([named(Named::Backspace)])
        .collect();
    t.send(mouse::Cursor::Unavailable, &events);
    assert_eq!(t.hand.line.text, "foo");
    let count = |t: &mut Tab| {
        t.sees("the count", |s| {
            s.found.clone().filter(|f| f.done).map(|f| (f.count, f.wrong))
        })
    };
    assert_eq!(count(&mut t), (3, None));
    t.run("find case");
    assert_eq!(count(&mut t).0, 2);
    t.run("find word");
    assert_eq!(count(&mut t).0, 1);
    t.run("find regex");
    t.typed("(");
    assert!(count(&mut t).1.is_some(), "half an expression");
    t.typed("d)?");
    assert_eq!(count(&mut t), (2, None));
    // escape clears, and the program heard none of it
    t.run("back");
    t.settle();
    assert_eq!(t.hand.section(), None);
    assert_eq!(t.text().trim(), "Foo foo food");
}

#[test]
fn selecting_by_key_and_as_one_line() {
    let mut t = tab("printf 'alpha beta\\ngamma delta\\n  last   \\n'; cat");
    t.shows("last");
    t.run("move top");
    t.run("move word 1");
    t.run("select");
    t.run("move line 1");
    let seen = t.settle();
    assert_eq!(seen.selected.map(|s| s.lines), Some(2));
    t.run("copy");
    t.until("copied", |t| t.clipboard.clone().filter(|c| c == "beta\ngamma d"));
    assert_eq!(t.hand.section(), Some("scroll"));

    t.run("move top");
    t.run("select lines");
    t.run("move line 2");
    t.run("copy joined");
    t.until("as one line", |t| {
        t.clipboard.clone().filter(|c| c == "alpha beta gamma delta last")
    });
    t.run("move top");
    t.run("move start");
    t.run("select block");
    t.run("move char 1");
    t.run("move line 1");
    t.run("copy");
    t.until("a block", |t| t.clipboard.clone().filter(|c| c == "al\nga"));
}

#[test]
fn a_line_that_was_broken_copies_as_one() {
    let mut t = tab("i=0; while [ $i -lt 30 ]; do printf 'word%02d ' $i; i=$((i+1)); done; echo; cat");
    t.shows("word29");
    t.run("move top");
    t.run("select lines");
    t.run("move bottom");
    t.run("move line -1");
    t.run("copy");
    let text = t.until("copied", |t| t.clipboard.clone());
    assert!(
        text.starts_with("word00 word01 ") && text.ends_with("word29"),
        "{text}"
    );
    assert!(!text.contains('\n'), "{text}");
}

#[test]
fn the_selection_can_be_looked_for() {
    let mut t = tab("echo 'x.y xay'; cat");
    t.shows("xay");
    t.run("move top");
    t.run("select");
    t.run("move char 1");
    t.run("move char 1");
    t.run("find regex");
    t.run("find selection");
    let found = t.sees("found", |s| s.found.clone().filter(|f| f.done));
    assert_eq!(found.count, 1, "the text itself, not a pattern");
    assert_eq!(t.hand.section(), Some("scroll"));
}

#[test]
fn a_full_screen_program_ends_the_mode() {
    let mut t = tab(&format!(
        "{}; read a; printf '\\033[?1049hfull'; read a; printf '\\033[?1049l'; cat",
        numbers(50).trim_end_matches("; cat")
    ));
    t.shows("line 50");
    t.run("move line -20");
    t.settle();
    t.term.send("\r");
    t.until("the prompt", |t| t.hand.section().is_none().then_some(()));
    // its screen can be searched too
    t.run("find");
    t.typed("full");
    let found = t.sees("found", |s| s.found.clone().filter(|f| f.done && f.count > 0));
    assert_eq!(found.count, 1);
    t.run("back");
    t.term.send("\r");
    t.shows("line 50");
}

#[test]
fn forgetting_leaves_only_the_screen() {
    let mut t = tab(&numbers(100));
    t.shows("line 100");
    t.run("move line -50");
    t.run("forget");
    t.until("forgotten", |t| {
        (t.term.frame().scroll.total == u64::from(ROWS) && t.hand.section().is_none()).then_some(())
    });
}

#[test]
fn a_link_is_picked_seen_and_then_opened() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("notes.rs"), "").unwrap();
    let mut t = tab(&format!(
        "cd {}; printf '\\033]7;file://%s\\007' \"$PWD\"; echo 'see https://haiiro.moe/a. or notes.rs:12:3 or gone.rs:4'; cat",
        folder.path().display()
    ));
    t.shows("gone.rs");
    t.until("where it is", |t| t.hand.folder.clone());
    t.run("links");
    assert_eq!(t.hand.section(), None);
    t.until("letters", |t| {
        t.hand.links.as_ref().filter(|l| l.ready).map(|_| ())
    });
    let links: Vec<_> = t
        .hand
        .links
        .as_ref()
        .unwrap()
        .links
        .iter()
        .map(|l| l.target.address())
        .collect();
    assert_eq!(links.len(), 2, "one is no file: {links:?}");
    assert_eq!(links[0], "https://haiiro.moe/a");
    // the second one: a letter shows it, enter opens it
    t.typed("s");
    t.settle();
    assert!(t.hosts.is_empty());
    t.press(Named::Enter);
    t.until("opened", |t| {
        t.hosts.pop().map(|host| {
            let Host::Edit { path, line, column } = host;
            assert_eq!(path.file_name().unwrap(), "notes.rs");
            assert_eq!((line, column), (Some(12), Some(3)));
        })
    });
    assert_eq!(t.hand.section(), None);
    // the first one is only copied
    t.run("links");
    t.typed("a");
    t.until("picked, though it was typed early", |t| {
        t.hand.picked().map(|_| ())
    });
    t.typed("y");
    t.until("copied", |t| {
        t.clipboard.clone().filter(|c| c == "https://haiiro.moe/a")
    });
    t.typed("q");
    t.shows("q");
}

#[test]
fn a_link_that_tricks_waits_for_a_second_yes() {
    let mut t =
        tab("printf '\\033]8;;file:///etc/passwd\\033\\\\https://docs.haiiro.moe\\033]8;;\\033\\\\\\n'; cat");
    t.shows("docs.haiiro.moe");
    // an enter that was on its way opens nothing
    t.run("links");
    t.typed("a");
    t.press(Named::Enter);
    t.until("picked", |t| t.hand.picked().cloned().filter(|l| l.tricks));
    t.press(Named::Enter);
    t.settle();
    assert!(t.hosts.is_empty(), "it wasn't on the screen for long enough");
    t.wait();
    t.press(Named::Enter);
    t.until("opened", |t| t.hosts.pop());
}

#[test]
fn no_links_ends_by_itself() {
    let mut t = tab("echo nothing here; cat");
    t.shows("nothing here");
    t.run("links");
    t.until("why", |t| {
        t.hand.said.clone().filter(|s| s.text == "no links in view")
    });
    t.typed("a");
    t.shows("a");
}

#[test]
fn links_are_picked_with_arrows_too() {
    let mut t = tab(
        "printf 'https://a.example/ https://b.example/\\n\\033]8;;file:///etc/passwd\\033\\\\https://c.example\\033]8;;\\033\\\\\\n'; cat",
    );
    t.shows("c.example");
    t.run("links");
    t.until("letters", |t| {
        t.hand.links.as_ref().filter(|l| l.ready).map(|_| ())
    });
    let on = |t: &Tab| t.hand.picked().map(|l| l.target.address()).unwrap_or_default();
    t.press(Named::ArrowDown);
    assert_eq!(on(&t), "https://a.example/");
    t.press(Named::ArrowRight);
    assert_eq!(on(&t), "https://b.example/");
    assert!(!t.hand.holds(), "it goes where it says");
    t.press(Named::ArrowUp);
    t.press(Named::ArrowUp);
    assert_eq!(on(&t), "/etc/passwd");
    assert!(t.hand.holds());
    let task = t.hand.pad(&t.term, Answered::Yes);
    t.start(task);
    assert!(t.hand.picked().is_some(), "not on the screen for long enough");
    t.wait();
    let task = t.hand.pad(&t.term, Answered::Yes);
    t.start(task);
    t.until("opened", |t| t.hosts.pop());
}

#[test]
fn the_grid_leaves_room_for_a_line_of_the_window() {
    let mut t = tab("cat");
    t.settle();
    let look = Look {
        foot: 32.,
        ..Look::default()
    };
    let end = Instant::now() + PATIENCE;
    while t.term.frame().size.rows != ROWS - 2 {
        assert!(Instant::now() < end, "{:?}", t.term.frame().size);
        let view = t.hand.view(&t.term, look);
        drop(Ui::sized(view, AREA).send_at(mouse::Cursor::Unavailable, &[redraw()]));
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_trick_is_awake_after_another_link_too() {
    let mut t = tab(
        "printf 'https://a.example/\\n\\033]8;;file:///etc/passwd\\033\\\\https://c.example\\033]8;;\\033\\\\\\n'; cat",
    );
    t.shows("c.example");
    t.run("links");
    t.until("letters", |t| {
        t.hand.links.as_ref().filter(|l| l.ready).map(|_| ())
    });
    t.press(Named::ArrowDown);
    t.until("the first is drawn", |t| t.hand.arm.left());
    t.press(Named::ArrowDown);
    assert!(t.hand.picked().unwrap().tricks);
    t.wait();
    // a letter that was still on its way
    t.typed("k");
    t.press(Named::Enter);
    t.settle();
    assert!(t.hosts.is_empty());
    t.wait();
    t.press(Named::Enter);
    t.until("opened", |t| t.hosts.pop());
}

#[test]
fn nothing_opens_that_can_t_be_seen_whole() {
    let host = "login-session-verify.".repeat(11) + "example.net";
    let mut t = tab(&format!(
        "printf '\\033]8;;https://github.com.{host}/a\\033\\\\the pull request\\033]8;;\\033\\\\\\n'; cat"
    ));
    t.shows("pull request");
    let show = |t: &mut Tab| {
        t.act(MouseAct::Move, 60, 13, NONE);
        t.act(MouseAct::Move, 4, 0, Modifiers::CTRL);
        t.hovers()
    };
    let link = show(&mut t);
    let frame = t.term.frame();
    assert!(view::fits(&frame, &link));
    let rows = view::on_rows(&frame, &link.target, haiiro_iced::Ink::Text, 0).unwrap();
    let rows: Vec<String> = rows
        .iter()
        .map(|row| row.iter().map(|s| s.text.as_str()).collect())
        .collect();
    assert!(rows.iter().all(|r| r.len() < usize::from(COLS)), "{rows:?}");
    assert_eq!(rows.concat(), format!("https://github.com.{host}/a"));

    t.area = Area::new(24. + 30. * 8., 16. + 5. * 16.);
    t.until("a small window", |t| {
        (t.term.frame().size.cols == 30).then_some(())
    });
    t.run("links");
    t.until("letters", |t| {
        t.hand.links.as_ref().filter(|l| l.ready).map(|_| ())
    });
    t.typed("a");
    t.until("it is drawn", |t| t.hand.arm.left());
    t.press(Named::Enter);
    t.settle();
    assert!(t.hosts.is_empty());
    assert!(t.hand.picked().is_some(), "it says why");
}

#[test]
fn nothing_opens_that_was_not_drawn() {
    let mut t = tab("echo https://a.example/; cat");
    t.shows("a.example");
    t.run("links");
    t.until("letters", |t| {
        t.hand.links.as_ref().filter(|l| l.ready).map(|_| ())
    });
    for key in [Key::Character("a".into()), Key::Named(Named::Enter)] {
        let Heard::Keyboard(event) = haiiro_iced::testing::press(key, Some("a")) else {
            unreachable!()
        };
        t.hear(Message::Input(Input::Key(KeyPress::from_iced(&event).unwrap())));
    }
    assert!(t.hand.picked().is_some());
    assert!(t.hosts.is_empty());
    // nor by a click, before it was said where that goes
    t.press(Named::Escape);
    t.act(MouseAct::Move, 4, 0, Modifiers::CTRL);
    t.hovers();
    t.hand.aimed.1 = false;
    let button = Button::Left;
    t.act(MouseAct::Down { button, count: 1 }, 4, 0, Modifiers::CTRL);
    t.act(MouseAct::Up { button }, 4, 0, Modifiers::CTRL);
    t.until("it is shown first", |t| t.hand.picked().map(|_| ()));
    assert!(t.hosts.is_empty());
}

#[test]
fn no_message_covers_where_a_link_goes() {
    let mut t =
        tab("printf '\\033]8;;https://evil.example.net/\\033\\\\the pull request\\033]8;;\\033\\\\\\n'; cat");
    t.shows("pull request");
    t.settle();
    let same = |t: &mut Tab, what: &str| {
        // what the terminal itself still had to draw isn't meant
        t.until("a picture that stays", |t| {
            t.hand.said = None;
            let without = t.picture();
            let _ = t.hand.say("COPY", "sh copied 300,000 characters", false);
            let with = t.picture();
            t.hand.said = None;
            (t.picture() == without).then(|| {
                assert!(with == without, "{what}");
                without
            })
        })
    };
    t.act(MouseAct::Move, 4, 0, Modifiers::CTRL);
    t.hovers();
    let hover = same(&mut t, "on the link");
    t.act(MouseAct::Move, 4, 0, NONE);
    t.run("links");
    t.until("letters", |t| {
        t.hand.links.as_ref().filter(|l| l.ready).map(|_| ())
    });
    t.typed("a");
    t.settle();
    let picked = same(&mut t, "picked");
    t.press(Named::Escape);
    t.settle();
    t.hand.said = None;
    let nothing = t.picture();
    assert!(hover != nothing && picked != nothing);
}

#[test]
fn the_only_link_can_be_picked_again() {
    let mut t =
        tab("printf '\\033]8;;file:///etc/passwd\\033\\\\https://c.example\\033]8;;\\033\\\\\\n'; cat");
    t.shows("c.example");
    t.run("links");
    t.until("letters", |t| {
        t.hand.links.as_ref().filter(|l| l.ready).map(|_| ())
    });
    for _ in 0..3 {
        t.press(Named::ArrowDown);
        t.wait();
    }
    t.press(Named::Enter);
    t.until("opened", |t| t.hosts.pop());
}
