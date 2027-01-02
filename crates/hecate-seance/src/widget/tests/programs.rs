use super::*;
use crate::vt::terminal::ScrollViewport;
use haiiro_iced::iced::keyboard::key::{Code, Named, Physical};
use haiiro_iced::iced::keyboard::{Key, Location, Modifiers};

fn press(key: Key, code: Code, mods: Modifiers, text: Option<&str>) -> KeyPress {
    KeyPress {
        action: Action::Press,
        modified: key.clone(),
        key,
        mods,
        physical: Physical::Code(code),
        location: Location::Standard,
        text: text.map(Into::into),
    }
}

#[test]
fn a_program_prints_reads_and_ends() {
    let mut t = open(options("printf 'name? '; read a; echo \"hello $a\"; exit 3"));
    t.shows("name?");
    t.term.text("魔法 e\u{301}");
    t.term.key(press(
        Key::Named(Named::Enter),
        Code::Enter,
        Modifiers::empty(),
        None,
    ));
    t.shows("hello 魔法 e\u{301}");
    assert_eq!(t.exit(), Exit::Code(3));
    // what it printed stays, and can be looked at
    assert!(t.text().contains("hello"));
    assert_eq!(t.term.front(), None);
}

#[test]
fn a_program_that_isnt_there_is_told_by_name() {
    let mut options = options("");
    options.program = Program::Command {
        program: "no-such-program".into(),
        args: vec![],
    };
    let error = Term::open(options).unwrap_err();
    assert_eq!(error.program, "no-such-program");
    assert_eq!(error.error.kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn it_starts_where_it_should_and_knows_what_it_is_in() {
    let mut options =
        options("pwd; echo \"$TERM $TERM_PROGRAM $COLORTERM $EXTRA [$KITTY_PID]\"; tty; stty size");
    options.folder = Some("/dev".into());
    options.env = vec![("EXTRA".into(), "yes".into())];
    let mut t = open(options);
    let text = t.shows("6 40");
    assert!(text.starts_with("/dev\n"), "{text}");
    assert!(text.contains("xterm-256color seance truecolor yes []"), "{text}");
    assert!(text.contains("/dev/pts/"), "{text}");

    let mut gone = super::options("echo here");
    gone.folder = Some("/no/such/folder".into());
    open(gone).shows("here");
}

#[test]
fn the_program_hears_of_a_new_size() {
    let mut t = open(options(
        "trap 'stty size; exit' WINCH; echo ready; while :; do sleep 0.05; done",
    ));
    t.shows("ready");
    for cols in 41..60 {
        t.term.resize(Size {
            cols,
            rows: 9,
            zoom: Zoom::One,
        });
    }
    t.shows("9 ");
    let frame = t.frame("the size", |f| f.size.cols == 59);
    assert_eq!(frame.lines.len(), 9);
}

#[test]
fn a_shell_is_in_front_until_it_runs_something() {
    let mut t = open(options("echo up; read a; exec sleep 100"));
    t.shows("up");
    let front = t.term.front().unwrap();
    assert!(
        front.first && front.pid.unsigned_abs() == t.term.pid(),
        "{front:?}"
    );
    t.term.send("\r");
    t.until("sleep", |t| t.term.front().filter(|f| f.name == "sleep"));
}

/// Closing the terminal ends what runs in it, with what that started.
#[test]
fn closing_ends_the_program() {
    let mut t = open(options("sleep 1000 & echo \"[$!]\"; wait"));
    let text = t.shows("]");
    let child: i32 = text.split(['[', ']']).nth(1).unwrap().parse().unwrap();
    let shell = t.term.pid();
    let runs = |pid: i32| std::path::Path::new(&format!("/proc/{pid}")).exists();
    assert!(runs(child));
    drop(t.term);
    let end = Instant::now() + PATIENCE;
    while runs(child) || runs(shell as i32) {
        // the child isn't ours to wait for; whoever adopts it may leave it as a zombie
        let zombie =
            |pid: i32| std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| s.contains(") Z "));
        if zombie(child) && !runs(shell as i32) {
            break;
        }
        assert!(Instant::now() < end, "still there");
        std::thread::sleep(Duration::from_millis(5));
    }
    // and the stream with it
    let end = Instant::now() + PATIENCE;
    loop {
        match Pin::new(&mut t.events).poll_next(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(None) => break,
            Poll::Ready(Some(_)) => {}
            Poll::Pending => panic!("the stream should have ended"),
        }
        assert!(Instant::now() < end);
    }
}

/// A window that draws nothing gets no frames, and the program runs on.
#[test]
fn frames_wait_for_the_window() {
    let mut t = open(options("seq 1 20000; echo done; sleep 100"));
    let end = Instant::now() + PATIENCE;
    while !t.text().contains("done") {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(t.term.frame().seq <= 1);
    // on a slow machine the first can already be the last
    t.frame("the newest", |f| f.scroll.at_bottom() && f.scroll.total > 9_000);
    let limit = t.ask(|core| core.vt().total_rows().unwrap());
    assert!(limit <= 10_000 + 6 + 1_000, "{limit} rows kept");
}

#[test]
fn nothing_happens_while_nothing_happens() {
    let mut t = open(options("echo still; sleep 100"));
    t.shows("still");
    t.frame("drawn", |f| f.lines[0].ink.is_some());
    std::thread::sleep(Duration::from_millis(50));
    while t.step() {}
    let seq = t.term.frame().seq;
    std::thread::sleep(Duration::from_millis(300));
    assert!(!t.step(), "{:?}", t.seen.last());
    assert_eq!(t.term.frame().seq, seq);
}

#[test]
fn rows_that_only_moved_are_kept() {
    let mut t = open(options(
        "seq 1 6 | tr '\\n' '.' | sed 's/\\./\\n/g'; read a; echo more; sleep 100",
    ));
    t.shows("6");
    let before = t.frame("a frame", |f| {
        f.lines.len() == 6 && f.cursor.as_ref().is_some_and(|c| c.row == 5)
    });
    t.term.send("\r");
    t.shows("more");
    let after = t.frame("scrolled", |f| f.scroll.top > before.scroll.top);
    let moved = (after.scroll.top - before.scroll.top) as usize;
    assert!(
        std::sync::Arc::ptr_eq(&before.lines[moved], &after.lines[0]),
        "a row was drawn twice"
    );
}

#[test]
fn a_shell_that_marks_its_commands() {
    let script = r#"
        mark() { printf '\033]133;%s\033\\' "$1"; }
        run() { mark A; printf '> '; mark B; echo "$1"; mark C; echo out; mark "D;$2"; }
        run one 0; run two 7
        mark A; printf '> '; mark B; echo long; mark C
        read a; mark 'D;0'; read a
        printf '\033[H\033[2J'; mark A; printf '> '; read a
    "#;
    let mut t = open(options(script));
    let frame = t.frame("three marks", |f| f.marks.len() == 3);
    assert_eq!(
        frame.marks,
        [
            (0, CommandState::Ended(Some(0))),
            (2, CommandState::Ended(Some(7))),
            (4, CommandState::Running)
        ]
    );
    t.term.send("\r");
    t.frame("it ended", |f| {
        f.marks.last() == Some(&(4, CommandState::Ended(Some(0)))) || f.scroll.top > 0
    });
    let told: Vec<Command> = t
        .seen
        .iter()
        .filter_map(|e| match e {
            Event::Command(c) => Some(c.clone()),
            _ => None,
        })
        .collect();
    let states: Vec<_> = told.iter().map(|c| (c.id, c.state)).collect();
    use CommandState::{Ended, Running};
    assert_eq!(
        states[..5],
        [
            (1, Running),
            (1, Ended(Some(0))),
            (2, Running),
            (2, Ended(Some(7))),
            (3, Running)
        ]
    );
    // scrolled away, they are still known by their row of the whole screen
    let rows = t.ask(|core| core.commands().map(|(row, c)| (row, c.id)).collect::<Vec<_>>());
    assert_eq!(rows, [(0, 1), (2, 2), (4, 3)]);

    // a cleared screen has none
    t.term.send("\r");
    t.frame("cleared", |f| f.marks.is_empty());
}

/// nushell marks where the output starts, and Seance's setup says it first, with the command's words. A
/// program that goes on marking changes neither.
#[test]
fn an_output_marked_twice_is_one_command() {
    let script = r#"
        mark() { printf '\033]133;%s\033\\' "$1"; }
        mark A; printf '> '; mark B; echo ls; mark 'C;cmdline_url=ls%20-l'; mark C
        echo out; mark C; mark 'C;cmdline_url=something%20else'; i=0
        while [ $i -lt 2000 ]; do mark C; i=$((i+1)); done
        mark 'D;0'; mark A; printf '> '; sleep 100
    "#;
    let mut t = open(options(script));
    let frame = t.frame("it ended", |f| {
        f.marks
            .first()
            .is_some_and(|(_, s)| *s == CommandState::Ended(Some(0)))
    });
    assert_eq!(frame.marks, [(0, CommandState::Ended(Some(0)))]);
    let told: Vec<(u64, String)> = t
        .seen
        .iter()
        .filter_map(|e| match e {
            Event::Command(c) => Some((c.id, c.text.clone())),
            _ => None,
        })
        .collect();
    assert!(
        told.iter().all(|(id, text)| *id == 1 && text == "ls -l"),
        "{told:?}"
    );
}

#[test]
fn what_a_program_says_is_cleaned_and_told() {
    let mut t = open(options(
        r#"printf '\033]2;a\302\205b\342\200\256c\007\033]7;file:///tmp/a%%20b\007\a\033]777;notify;Done;it is\007\033]9;4;1;40\007'
           printf '\033]52;c;aGVsbG8=\007'; sleep 100"#,
    ));
    t.until("all", |t| {
        let has = |f: &dyn Fn(&Event) -> bool| t.seen.iter().any(f);
        (has(&|e| matches!(e, Event::Title(title) if title == "abc"))
            && has(&|e| matches!(e, Event::Folder(f) if f.path.to_str() == Some("/tmp/a b") && f.host.is_none()))
            && has(&|e| matches!(e, Event::Bell))
            && has(&|e| matches!(e, Event::Notice(n) if n.title == "Done" && n.body == "it is"))
            && has(&|e| matches!(e, Event::Progress(Progress::Part(40))))
            && has(&|e| matches!(e, Event::Clipboard(Clipboard::Write { text, primary: false }) if text == "hello")))
        .then_some(())
    });
}

#[test]
fn a_flood_of_titles_is_calm() {
    let mut t = open(options(
        "i=0; while [ $i -lt 20000 ]; do printf '\\033]2;%d\\007' $i; i=$((i+1)); done; echo end; sleep 100",
    ));
    let began = Instant::now();
    t.until("the last", |t| {
        t.seen
            .iter()
            .any(|e| matches!(e, Event::Title(n) if n == "19999"))
            .then_some(())
    });
    let told = t.seen.iter().filter(|e| matches!(e, Event::Title(_))).count();
    assert!(
        told as u128 <= began.elapsed().as_millis() / 50 + 2,
        "{told} titles"
    );
}

/// The clipboard is told only what the user allowed, however long that takes, and nothing until then.
#[test]
fn the_clipboard_is_a_question() {
    let ask = r"stty raw -echo; printf '\033]52;c;?\007'; ";
    let read = "dd bs=1 count=15 2>/dev/null | od -An -c; sleep 100";
    let mut t = open(options(&format!("{ask}{read}")));
    t.until("the question", |t| {
        t.seen
            .iter()
            .any(|e| matches!(e, Event::Clipboard(Clipboard::Read { primary: false })))
            .then_some(())
    });
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(t.text().trim(), "");
    t.term.answer_clipboard(Some("hey!".into()));
    // ESC ] 5 2 ; c ; aGV5IQ== : fifteen bytes of it
    let text = t.shows("=");
    let squeezed: String = text.split_whitespace().collect();
    assert_eq!(squeezed, r"033]52;c;aGV5IQ==");
}

/// Other terminals answer such questions with what is on the screen, and that has run commands.
#[test]
fn answers_dont_type() {
    let mut t = open(options(
        r"printf '\033]2;rm -rf\007\033[21t\033]52;p;?\007'; stty -icanon min 0 time 3; od -An -c; echo over; sleep 100",
    ));
    let text = t.shows("over");
    assert_eq!(text.trim(), "over");
}

#[test]
fn a_program_can_have_drawing_wait_but_not_forever() {
    let mut t = open(options(
        r"printf 'one\033[?2026h'; sleep 0.2; printf 'two'; sleep 100",
    ));
    let began = Instant::now();
    let glyphs = |f: &Frame| {
        f.lines
            .first()
            .map_or(0, |l| l.looks.iter().filter(|l| l.glyph != 0).count())
    };
    t.frame("both", |f| glyphs(f) == 6);
    assert!(
        began.elapsed() >= Duration::from_millis(900),
        "{:?}",
        began.elapsed()
    );
}

#[test]
fn typing_goes_back_to_the_newest_line() {
    let mut t = open(options("seq 1 100; cat"));
    t.shows("100");
    t.term.with(|core| core.scroll(ScrollViewport::Top));
    t.frame("the top", |f| f.scroll.top == 0 && f.scroll.total > 50);
    // a key that only changes others isn't typing
    t.term.key(press(
        Key::Named(Named::Shift),
        Code::ShiftLeft,
        Modifiers::SHIFT,
        None,
    ));
    let top = t.ask(|core| core.vt().viewport_active().unwrap());
    assert!(!top);
    t.term.key(press(
        Key::Character("a".into()),
        Code::KeyA,
        Modifiers::empty(),
        Some("a"),
    ));
    t.frame("the bottom", |f| f.scroll.at_bottom());
}

#[test]
fn a_password_is_known_for_one() {
    let mut t = open(options(
        "stty -echo; printf 'pass: '; read a; stty echo; echo ok; sleep 100",
    ));
    t.frame("secret", |f| f.secret);
    t.term.send("x\r");
    t.shows("ok");
    t.frame("open again", |f| !f.secret);
}

#[test]
fn a_reset_ends_what_was_left_open() {
    let mut t = open(options(
        r"printf 'junk\033[?25l\033[?1000h\033]2;never ended'; read a; echo back; sleep 100",
    ));
    t.shows("junk");
    t.frame("mouse", |f| f.mouse);
    t.term.reset();
    t.term.send("\r");
    t.shows("back");
    let frame = t.frame("clean", |f| {
        !f.mouse && f.cursor.as_ref().is_some_and(|c| !c.hidden)
    });
    assert_eq!(frame.background, Colors::default().background);
}

/// A guest sees output, does work in pieces, marks rows, and is reached from the window.
#[test]
fn a_guest_lives_beside_the_terminal() {
    struct Counts {
        outputs: usize,
        steps: usize,
    }
    impl Guest for Counts {
        fn output(&mut self, _: &mut Core) {
            self.outputs += 1;
        }
        fn paint(&mut self, _: &mut Core, paint: &mut Paint) {
            let row = paint.rows().start;
            paint.over(row, 0..2, Over::Back(0x123456));
            paint.over(
                row,
                2..4,
                Over::Text {
                    text: "zz".into(),
                    back: 1,
                    ink: 2,
                },
            );
            paint.over(row + 1000, 0..2, Over::Back(1));
            paint.attach(self.steps);
        }
        fn step(&mut self, core: &mut Core) -> bool {
            self.steps += 1;
            // when it is done the output is long drawn, and nothing else will happen
            std::thread::sleep(Duration::from_millis(20));
            if self.steps == 8 {
                core.say("done");
                core.redraw();
            }
            self.steps < 8
        }
    }
    let mut options = options("printf hello; sleep 100");
    options.guest = Some(Box::new(|| Box::new(Counts { outputs: 0, steps: 0 })));
    let mut t = open(options);
    t.shows("hello");
    t.until("a word from it", |t| {
        t.seen
            .iter()
            .any(|e| matches!(e, Event::Guest(what) if what.downcast_ref::<&str>() == Some(&"done")))
            .then_some(())
    });
    let frame = t.frame("its marks", |f| f.guest::<usize>().is_some_and(|n| *n >= 8));
    assert_eq!(frame.lines[0].backs, [(0, 2, 0x123456), (2, 4, 1)]);
    let (tell, told) = mpsc::channel();
    t.term
        .guest::<Counts>(move |counts, _| tell.send(counts.outputs).unwrap());
    assert!(told.recv_timeout(PATIENCE).unwrap() >= 1);
}

/// Bold and italic are other letters, and the colour stays the one the program asked for.
#[test]
fn bold_and_italic_change_the_letter_and_not_its_ink() {
    let mut t = open(options(
        r"printf 'a\033[1ma\033[0;3ma\033[1;3ma\033[0;31ma\033[1ma\033[7ma\033[0m|'; sleep 100",
    ));
    let frame = t.frame("the letters", |f| f.lines[0].looks[7].glyph != 0);
    let looks = &frame.lines[0].looks;
    let glyphs: Vec<u32> = looks[..4].iter().map(|l| l.glyph).collect();
    for (n, glyph) in glyphs.iter().enumerate() {
        assert!(*glyph != 0 && !glyphs[..n].contains(glyph), "{glyphs:?}");
    }
    let plain = looks[0].ink;
    assert!(looks[..4].iter().all(|l| l.ink == plain && l.deco.bits == 0));
    let red = looks[4].ink;
    assert!(red != plain && looks[5].ink == red);
    assert_eq!((looks[4].glyph, looks[5].glyph), (glyphs[0], glyphs[1]));
    assert_eq!((looks[6].back, looks[6].glyph), (Some(red), glyphs[1]));
}

#[test]
fn selected_cells_and_links_are_coloured() {
    let mut t = open(options(
        r"printf 'word \033]8;;https://example.org\033\\link\033]8;;\033\\ \033[41mred\033[0m'; sleep 100",
    ));
    t.shows("red");
    t.term.with(|core| {
        use crate::vt::point::{Coordinate, Point};
        let word = core
            .vt()
            .select_word(
                core.vt()
                    .grid_ref(Point::Viewport(Coordinate { x: 1, y: 0 }))
                    .unwrap(),
            )
            .finish()
            .unwrap();
        core.vt().set_selection(word).unwrap();
        core.redraw();
    });
    let colors = Colors::default();
    let selected = frame::mix(colors.selection, colors.background, 0.32);
    let frame = t.frame("selected", |f| f.lines[0].backs.len() == 2);
    assert_eq!(
        frame.lines[0].backs,
        [(0, 4, selected), (10, 13, colors.palette[1])]
    );
    let link = frame.lines[0].looks[6];
    assert_eq!(link.ink, colors.link);
    assert!(link.deco.has(frame::Deco::UNDER));
    let uri = t.ask(|core| {
        use crate::vt::point::{Coordinate, Point};
        [6, 0].map(|x| core.link(Point::Viewport(Coordinate { x, y: 0 })))
    });
    assert_eq!(uri, [Some("https://example.org".into()), None]);
}

/// A picture over the limit keeps its place and says why it is empty.
#[test]
fn pictures_are_placed_and_the_huge_ones_left_out() {
    const PIXEL: &str =
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
    // the first bytes of a PNG of 9200 by 6100
    const HUGE: &str = "iVBORw0KGgoAAAANSUhEUgAAI/AAABfUCAYAAAAAAAAA";
    let script = format!(
        r"printf '\033_Ga=T,f=100,i=7,c=4,r=2;{PIXEL}\033\\\033[4;1H\033_Ga=T,f=100,i=8,c=9,r=1;{HUGE}\033\\'; sleep 100"
    );
    let mut t = open(options(&script));
    let frame = t.frame("two pictures", |f| f.pictures.len() == 2);
    let small = &frame.pictures[0];
    assert!(small.image.is_some());
    assert_eq!((small.bounds.width, small.bounds.height), (32., 32.));
    let huge = &frame.pictures[1];
    assert!(huge.image.is_none());
    assert_eq!(huge.size, (9200, 6100));
}

/// A paste larger than what is kept of answers arrives whole, even when the program is slow to read.
#[test]
fn a_large_paste_arrives_whole() {
    let mut t = open(options(
        r"stty raw -echo; printf '\033[?2004hgo'; sleep 0.1; head -c 3000012 | wc -c; sleep 100",
    ));
    t.shows("go");
    let sent = t.ask(|core| core.paste(&"x".repeat(3_000_000), false));
    assert_eq!(sent, Paste::Sent);
    t.shows("3000012");
}

#[test]
fn a_paste_that_would_run_waits_for_a_yes() {
    let mut t = open(options("cat"));
    let asked = t.ask(|core| core.paste("ls\nrm x\n", false));
    assert_eq!(asked, Paste::WouldRun);
    assert_eq!(t.text(), "");
    assert_eq!(t.ask(|core| core.paste("ls\nrm x\n", true)), Paste::Sent);
    t.shows("rm x");
}

#[test]
fn a_window_from_elsewhere_has_only_its_own_environment() {
    let set = |k: &str, v: &str| (k.into(), v.into());
    let mut t = open(Options {
        env: vec![
            set("PATH", &std::env::var("PATH").unwrap()),
            set("THEIRS", "yes"),
            set("TERM", "dumb"),
            set("KITTY_PID", "1"),
        ],
        clean: true,
        ..options("env | cut -d= -f1 | sort | tr '\\n' ' '; echo; echo $TERM $THEIRS; echo done")
    });
    let text = t.shows("done").replace('\n', "");
    assert!(text.contains("xterm-256color yes"), "{text}");
    assert!(!text.contains("KITTY_PID") && !text.contains("HOME"), "{text}");
}

#[test]
fn the_cursor_is_the_settings_until_a_program_asks() {
    let shape = |f: &Frame| f.cursor.as_ref().map(|c| c.shape);
    let mut t = open(Options {
        cursor: CursorShape::Bar,
        ..options(r"read a; printf '\033[4 q'; read a; printf '\033[0 q'; sleep 100")
    });
    t.term.focus(true);
    t.frame("a bar", |f| shape(f) == Some(CursorShape::Bar));
    t.ask(|core| core.set_cursor(CursorShape::Block).unwrap());
    t.frame("a block at once", |f| shape(f) == Some(CursorShape::Block));
    t.term.send("\n");
    t.frame("the program's", |f| shape(f) == Some(CursorShape::Underline));
    t.ask(|core| core.set_cursor(CursorShape::Bar).unwrap());
    t.term.send("\n");
    t.frame("ours again", |f| shape(f) == Some(CursorShape::Bar));
    t.term.reset();
    t.ask(|core| core.set_cursor(CursorShape::Bar).unwrap());
    t.frame("after a reset", |f| {
        f.lines.iter().all(|l| l.ink.is_none()) && shape(f) == Some(CursorShape::Bar)
    });
}

#[test]
fn limits_can_change_while_it_runs() {
    let mut t = open(options(
        "seq 1 5000; read a; printf '\\033_Ga=T,f=24,s=1,v=1;////\\033\\\\'; echo end; sleep 100",
    ));
    t.shows("5000");
    let lines = |t: &Tried| t.ask(|core| core.vt().scrollback_rows().unwrap());
    let before = lines(&t);
    assert!(before > 4900);
    t.ask(|core| {
        core.set_limits(Limits {
            scrollback: 100,
            pictures: 0,
            ..Limits::default()
        })
        .unwrap();
    });
    let after = lines(&t);
    // the library lets go of whole pages
    assert!(after < 1000, "{after} of {before}");
    t.term.send("\n");
    t.shows("end");
    let frame = t.frame("end", |f| f.lines.iter().any(|l| l.ink.is_some()));
    assert!(frame.pictures.is_empty());
}

/// A virtual keyboard has a keymap of its own: its letters are wherever there was room, on the places of
/// Backspace, Tab, shift and the arrows too.
#[test]
fn letters_of_a_virtual_keyboard_arrive_from_any_place() {
    let mut t = open(options(
        "stty raw -echo; echo ready; dd bs=1 count=16 2>/dev/null | od -An -c; sleep 100",
    ));
    t.shows("ready");
    let plain = Modifiers::empty();
    let letter = |c: &str| Key::Character(c.into());
    for (c, code) in [
        (";", Code::Backspace),
        ("h", Code::Tab),
        ("é", Code::Enter),
        ("x", Code::ShiftLeft),
        ("y", Code::ArrowUp),
        ("z", Code::F5),
        ("4", Code::Numpad4),
    ] {
        t.term.key(press(letter(c), code, plain, Some(c)));
    }
    // ctrl c, once on a place that doesn't write and once on another letter's
    for code in [Code::Escape, Code::Digit4] {
        t.term.key(press(letter("c"), code, Modifiers::CTRL, None));
    }
    // ctrl c on a Dvorak keyboard, on a Russian one, and with alt; ctrl shift - is ctrl _
    t.term.key(press(letter("c"), Code::KeyI, Modifiers::CTRL, None));
    t.term.key(press(letter("с"), Code::KeyC, Modifiers::CTRL, None));
    t.term.key(press(
        letter("c"),
        Code::KeyI,
        Modifiers::CTRL | Modifiers::ALT,
        None,
    ));
    t.term.key(KeyPress {
        modified: letter("_"),
        ..press(letter("-"), Code::Minus, Modifiers::CTRL | Modifiers::SHIFT, None)
    });
    // and the other way round: a volume key on a letter's place types nothing
    t.term
        .key(press(Key::Named(Named::AudioVolumeUp), Code::KeyA, plain, None));
    t.term.key(press(letter("!"), Code::Home, plain, Some("!")));
    let text = t.shows("!");
    let squeezed: String = text.replace("ready", "").split_whitespace().collect();
    assert_eq!(squeezed, ";h303251xyz4003003003003033003037!");
}

/// The library swaps the colours itself.
#[test]
fn a_reversed_screen_is_reversed() {
    let colors = Colors::default();
    let mut t = open(options(
        r"printf 'a\033[?5h'; read a; printf '\033[?5l'; sleep 100",
    ));
    let frame = t.frame("light", |f| f.background == colors.foreground);
    assert_eq!(frame.foreground, colors.background);
    assert_eq!(frame.lines[0].looks[0].ink, colors.background);
    t.term.send("\n");
    t.frame("dark", |f| f.background == colors.background);
}

/// One small picture can be placed as often as a program likes; the window draws the front ones.
#[test]
fn a_picture_placed_without_end_doesnt_hold_the_window_up() {
    let script = "printf '\\033_Ga=t,f=24,s=1,v=1,i=1,q=2;////\\033\\\\'
        seq 1 10000 | sed 's/.*/\x1b_Ga=p,i=1,p=&,z=&,q=2,C=1\x1b\\\\/' | tr -d '\\n'; printf ready; sleep 100";
    let mut t = open(options(script));
    t.shows("ready");
    let frame = t.frame("the front ones", |f| {
        f.pictures.len() == Limits::PLACEMENTS && f.cursor.as_ref().is_some_and(|c| c.col == 5)
    });
    assert!(frame.pictures.iter().all(|p| p.image.is_some()));
    // and it is made in reasonable time
    let again = t.ask(|core| {
        let began = Instant::now();
        let mut painter = painter::Painter::new().unwrap();
        let (frame, _) = painter.frame(core, None, 0, began).unwrap();
        (frame.pictures.len(), began.elapsed())
    });
    assert_eq!(again.0, Limits::PLACEMENTS);
    assert!(again.1 < Duration::from_secs(2), "{again:?}");
}

/// What the window asked for is told however much a program says meanwhile.
#[test]
fn answers_arrive_while_a_program_floods() {
    let mut t = open(options(
        r"i=0; while [ $i -lt 3000 ]; do printf '\033]133;A\007$ \033]133;C\007\033]133;D\007\n'; i=$((i+1)); done; echo end; sleep 100",
    ));
    // the window is busy and takes no events
    for n in 0..400u32 {
        t.term.with(move |core| core.say(n));
    }
    let end = Instant::now() + PATIENCE;
    while !t.text().contains("end") {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
    while t.step() {}
    let told: Vec<u32> = t
        .seen
        .iter()
        .filter_map(|e| match e {
            Event::Guest(n) => n.downcast_ref().copied(),
            _ => None,
        })
        .collect();
    assert_eq!(told, (0..400).collect::<Vec<_>>());
    assert!(t.seen.len() < 400 + 300, "{} events", t.seen.len());
}

/// `seance &` in a script ignores ctrl c, `nohup` the hang-up, and a script can have files open. None of it is
/// the business of a program in the window.
#[test]
fn a_program_starts_without_what_seance_was_started_with() {
    use std::os::fd::AsRawFd;

    let file = std::fs::File::open("/dev/null").unwrap();
    // one that stays open in a program that is started
    // SAFETY: the number is a file that is open, and nobody else has the new one.
    let left = unsafe { libc::dup(file.as_raw_fd()) };
    assert!(left > 2);
    let odd = [
        libc::SIGINT,
        libc::SIGQUIT,
        libc::SIGHUP,
        libc::SIGTSTP,
        libc::SIGRTMAX(),
    ];
    // SAFETY: the actions are plain numbers, and each is put back below.
    let before = odd.map(|n| unsafe { libc::signal(n, libc::SIG_IGN) });
    let mut mask = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
    // SAFETY: the set is filled before it is used, and only this thread's mask changes.
    unsafe {
        libc::sigemptyset(mask.as_mut_ptr());
        libc::sigaddset(mask.as_mut_ptr(), libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_BLOCK, mask.as_ptr(), std::ptr::null_mut());
    }
    // grep and readlink themselves are what is looked at, so no shell can tidy up in between
    let program = |program: &str, args: &[&str]| {
        open(Options {
            program: Program::Command {
                program: program.into(),
                args: args.iter().map(Into::into).collect(),
            },
            ..options("")
        })
    };
    let mut signals = program("grep", &["-E", "Sig(Ign|Blk)", "/proc/self/status"]);
    let mut files = program("ls", &["/proc/self/fd"]);
    // SAFETY: as above.
    unsafe {
        for (n, action) in odd.into_iter().zip(before) {
            libc::signal(n, action);
        }
        libc::pthread_sigmask(libc::SIG_UNBLOCK, mask.as_ptr(), std::ptr::null_mut());
    }

    signals.until("the end", |t| {
        t.seen.iter().any(|e| matches!(e, Event::Exit(_))).then_some(())
    });
    let none = "0".repeat(16);
    let text = signals.text();
    let sets: Vec<_> = text.split_whitespace().filter(|w| w.len() == 16).collect();
    assert_eq!(sets, [&none, &none], "{text}");

    files.until("the end", |t| {
        t.seen.iter().any(|e| matches!(e, Event::Exit(_))).then_some(())
    });
    // the last is the folder that ls reads
    let text = files.text();
    assert_eq!(text.split_whitespace().collect::<Vec<_>>(), ["0", "1", "2", "3"]);
    // SAFETY: it was made above and is closed once.
    unsafe { libc::close(left) };
}

/// A shell's command that runs until Enter, and then ends with 3.
fn marked_command(prints: &str) -> Options {
    options(&format!(
        r#"mark() {{ printf '\033]133;%s\033\\' "$1"; }}
        mark A; printf '> '; mark B; echo run; mark 'C;cmdline_url=build'
        {prints}; echo waiting; read a; mark 'D;3'; mark A; printf '> '; sleep 100"#
    ))
}

/// Lets the command end, and waits for that to be told.
fn ends_with_3(mut t: Tried) {
    t.shows("waiting");
    let enter = Key::Named(Named::Enter);
    t.term.key(press(enter, Code::Enter, Modifiers::empty(), None));
    t.until("told that it ended", |t| {
        let ended = |e: &Event| {
            matches!(e, Event::Command(c) if c.id == 1 && c.state == CommandState::Ended(Some(3)))
        };
        t.seen.iter().any(ended).then_some(())
    });
}

#[test]
fn a_command_that_resets_the_terminal_still_ends() {
    ends_with_3(open(marked_command(r#"printf '\033c'"#)));
}

#[test]
fn a_command_that_prints_past_the_scrollback_still_ends() {
    let mut options = marked_command("seq 1 60000");
    options.limits.scrollback = 100;
    ends_with_3(open(options));
}

#[test]
fn a_prompt_after_a_cleared_screen_still_ends_the_command_before_it() {
    // a shell that marks its prompts and outputs, not its ends, and `clear` typed at it
    let script = r#"
        mark() { printf '\033]133;%s\033\\' "$1"; }
        printf '\n\n'; mark A; printf '> '; mark B; echo clear; mark 'C;cmdline_url=clear'
        printf '\033[H\033[2J\033[3J'; mark A; printf '> '; sleep 100
    "#;
    let mut t = open(options(script));
    t.until("told that it ended", |t| {
        let ended =
            |e: &Event| matches!(e, Event::Command(c) if c.id == 1 && c.state == CommandState::Ended(None));
        t.seen.iter().any(ended).then_some(())
    });
}
