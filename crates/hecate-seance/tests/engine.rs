//! The terminal library does what Seance builds on, in the build `nix/libghostty-vt.nix` makes.
//!
//! The bindings are generated from an older release's headers than the library has, so this runs
//! one thing from every part Seance uses. It is what to run after moving either of them.

use hecate_seance::vt::{
    Error, RenderState, Terminal, build_info, effect,
    fmt::{Format, Formatter},
    key, mode, mouse, paste,
    point::{Coordinate, Point},
    render::{CellIterator, Dirty, RowIterator},
    screen::CellWide,
    search::{Search, Status},
    style::Underline,
    terminal::ScrollViewport,
};

const COLS: u16 = 20;
const ROWS: u16 = 5;

/// What the terminal said to the program, and what the program asked for.
#[derive(Default)]
struct Heard {
    out: Vec<u8>,
    copied: Vec<Vec<u8>>,
    reads: usize,
    titles: usize,
    marks: Vec<(effect::SemanticPromptKind, Option<i32>)>,
}

impl effect::OnPtyWrite for Heard {
    fn on_pty_write<'t>(&mut self, _: &'t Terminal<'_>, data: &'t [u8]) {
        self.out.extend_from_slice(data);
    }
}

impl effect::OnTitleChanged for Heard {
    fn on_title_changed(&mut self, _: &Terminal<'_>) {
        self.titles += 1;
    }
}

impl effect::OnSemanticPrompt for Heard {
    fn on_semantic_prompt<'t>(&mut self, _: &'t Terminal<'_>, mark: effect::SemanticPrompt<'t>) {
        self.marks.push((mark.kind().unwrap(), mark.exit_code()));
    }
}

impl effect::OnClipboardWrite for Heard {
    fn on_clipboard_write<'t>(
        &mut self,
        _: &'t Terminal<'_>,
        write: effect::ClipboardWrite<'t>,
    ) -> effect::Replied {
        self.copied.extend(write.contents().map(|c| c.data.to_vec()));
        write.reply(Ok(())).finish()
    }
}

impl effect::OnClipboardRead for Heard {
    fn on_clipboard_read<'t>(
        &mut self,
        _: &'t Terminal<'_>,
        read: effect::ClipboardRead<'t>,
    ) -> effect::Replied {
        self.reads += 1;
        read.reply(Err(effect::ClipboardReadError::Denied)).finish()
    }
}

fn terminal() -> Terminal<'static> {
    let mut term = Terminal::new(COLS, ROWS).unwrap();
    term.resize(COLS, ROWS, 8, 16).unwrap();
    term.register_effects(Heard::default())
        .unwrap()
        .with_on_pty_write()
        .unwrap()
        .with_on_title_changed()
        .unwrap()
        .with_on_semantic_prompt()
        .unwrap()
        .with_on_clipboard_write()
        .unwrap()
        .with_on_clipboard_read()
        .unwrap();
    term
}

fn heard<'a>(term: &'a mut Terminal<'static>) -> &'a mut Heard {
    term.effect_handler_mut().unwrap()
}

/// What the terminal answers when a program prints `bytes`.
fn answer(term: &mut Terminal<'static>, bytes: &str) -> String {
    heard(term).out.clear();
    term.vt_write(bytes.as_bytes());
    String::from_utf8(std::mem::take(&mut heard(term).out)).unwrap()
}

fn text(term: &Terminal<'_>) -> String {
    let mut plain = Formatter::new(term).unwrap();
    plain.set_format(Format::Plain).unwrap();
    String::from_utf8(plain.format_alloc(None).unwrap().to_vec()).unwrap()
}

#[test]
fn the_library_is_the_one_that_was_packaged() {
    let version = build_info::version_string().to_str().unwrap();
    assert!(version.starts_with("1.1.1-dev"), "linked against {version}");
    assert_eq!(
        build_info::optimize_mode().unwrap(),
        build_info::OptimizeMode::ReleaseSafe
    );
    assert!(build_info::supports_simd().unwrap());
    assert!(build_info::Feature::KittyGraphics.is_supported().unwrap());
}

#[test]
fn a_frame_has_the_text_its_styles_and_the_cursor() {
    let mut term = terminal();
    term.vt_write("a\x1b[1;4;38;2;235;111;146mb\x1b[0m魔e\u{301}".as_bytes());

    let mut state = RenderState::new().unwrap();
    let (mut rows, mut cells) = (RowIterator::new().unwrap(), CellIterator::new().unwrap());
    let frame = state.update(&term).unwrap();
    let cursor = frame.cursor_viewport().unwrap().unwrap();
    assert_eq!((cursor.x, cursor.y), (5, 0));

    let mut rows = rows.update(&frame).unwrap();
    let row = rows.next().unwrap();
    let mut cells = cells.update(row).unwrap();

    let a = cells.next().unwrap();
    assert_eq!(a.graphemes().unwrap(), ['a']);
    assert!(!a.has_styling().unwrap());
    assert_eq!(a.fg_color().unwrap(), None);

    let b = cells.next().unwrap();
    let (style, ink) = (b.style().unwrap(), b.fg_color().unwrap().unwrap());
    assert!(style.bold && style.underline == Underline::Single);
    assert_eq!((ink.r, ink.g, ink.b), (235, 111, 146));

    let wide = cells.next().unwrap();
    assert_eq!(wide.graphemes().unwrap(), ['魔']);
    assert_eq!(wide.raw_cell().unwrap().wide().unwrap(), CellWide::Wide);
    let tail = cells.next().unwrap();
    assert_eq!(tail.raw_cell().unwrap().wide().unwrap(), CellWide::SpacerTail);

    // A letter and its accent are one cell.
    assert_eq!(cells.next().unwrap().graphemes().unwrap(), ['e', '\u{301}']);
}

/// Seance draws only what changed, and nothing at all while nothing does.
#[test]
fn only_what_changed_is_dirty() {
    let mut term = terminal();
    let mut state = RenderState::new().unwrap();
    let mut rows = RowIterator::new().unwrap();
    let mut changed = |term: &Terminal<'_>| {
        let frame = state.update(term).unwrap();
        let dirty = frame.dirty().unwrap();
        let mut lines = Vec::new();
        let mut rows = rows.update(&frame).unwrap();
        while let Some(row) = rows.next() {
            if row.dirty().unwrap() {
                lines.push(row.viewport_y().unwrap());
            }
        }
        frame.clean().unwrap();
        (dirty, lines)
    };

    term.vt_write(b"one\r\ntwo\r\nthree");
    assert_eq!(changed(&term).0, Dirty::Full);
    assert_eq!(changed(&term), (Dirty::Clean, vec![]));
    term.vt_write(b"!");
    assert_eq!(changed(&term), (Dirty::Partial, vec![2]));
}

#[test]
fn questions_are_answered_and_the_risky_ones_are_not() {
    let mut term = terminal();
    assert_eq!(answer(&mut term, "\x1b[3;4H\x1b[6n"), "\x1b[3;4R");
    assert_eq!(answer(&mut term, "\x1b[?u"), "\x1b[?0u");
    assert!(answer(&mut term, "\x1b]10;#e0def4\x1b\\\x1b]10;?\x1b\\").contains("rgb:e0e0/dede/f4f4"));

    // The title doesn't come back as typed text, nor does what is on the screen.
    assert_eq!(answer(&mut term, "\x1b]2;rm -rf ~\x1b\\\x1b[21t"), "");
    assert_eq!(answer(&mut term, "\x1b[1;1;1;1;1;1*y"), "");
    assert_eq!(term.title().unwrap(), b"rm -rf ~");
    assert_eq!(heard(&mut term).titles, 1);
}

#[test]
fn programs_get_the_clipboard_only_through_the_question() {
    let mut term = terminal();
    // "hello"
    term.vt_write(b"\x1b]52;c;aGVsbG8=\x1b\\");
    assert_eq!(heard(&mut term).copied, [b"hello"]);

    // Said no: the answer is an empty clipboard.
    assert_eq!(answer(&mut term, "\x1b]52;c;?\x1b\\"), "\x1b]52;c;\x1b\\");
    assert_eq!(heard(&mut term).reads, 1);
}

/// The rule from the boards: lines that would run as they land are held back for a question, and
/// nothing is written until then.
#[test]
fn a_paste_that_would_run_is_refused_first() {
    let mut term = terminal();
    let paste = |term: &mut Terminal<'static>, text: &'static str, allowed| {
        heard(term).out.clear();
        let kinds = [effect::ClipboardMime::new(b"text/plain")];
        let options = paste::Options::new().with_allow_unsafe(allowed);
        let sent = match term.paste(options, &kinds, |_, out| out.write_all(text.as_bytes())) {
            Ok(sent) => sent,
            Err(Error::Rejected) => false,
            Err(error) => panic!("{error}"),
        };
        let out = String::from_utf8(std::mem::take(&mut heard(term).out)).unwrap();
        assert_eq!(sent, !out.is_empty());
        out
    };

    assert_eq!(paste(&mut term, "ls\nrm x\n", false), "");
    assert_eq!(paste(&mut term, "ls\nrm x\n", true), "ls\rrm x\r");

    // The program asked for pastes to be marked: it goes straight in, without control characters.
    term.vt_write(b"\x1b[?2004h");
    assert_eq!(
        paste(&mut term, "ls\x1b[A\nrm x", false),
        "\x1b[200~ls [A\nrm x\x1b[201~"
    );
    // The end mark inside the text would let the rest out.
    assert_eq!(paste(&mut term, "a\x1b[201~\nrm x\n", false), "");
}

#[test]
fn keys_follow_what_the_program_asked_for() {
    let mut term = terminal();
    let mut encoder = key::Encoder::new().unwrap();
    let mut press = |term: &Terminal<'_>, key, mods, letter: char| {
        let mut event = key::Event::new().unwrap();
        event
            .set_action(key::Action::Press)
            .set_key(key)
            .set_mods(mods)
            .set_unshifted_codepoint(letter);
        let mut out = Vec::new();
        encoder
            .set_options_from_terminal(term)
            .encode_to_vec(&event, &mut out)
            .unwrap();
        String::from_utf8(out).unwrap()
    };

    assert_eq!(press(&term, key::Key::C, key::Mods::CTRL, 'c'), "\x03");
    assert_eq!(
        press(&term, key::Key::ArrowUp, key::Mods::empty(), '\0'),
        "\x1b[A"
    );
    // Application cursor keys, then the kitty keyboard protocol.
    term.vt_write(b"\x1b[?1h");
    assert_eq!(
        press(&term, key::Key::ArrowUp, key::Mods::empty(), '\0'),
        "\x1bOA"
    );
    term.vt_write(b"\x1b[>1u");
    assert_eq!(press(&term, key::Key::C, key::Mods::CTRL, 'c'), "\x1b[99;5u");
}

#[test]
fn the_mouse_is_sent_only_when_asked_for() {
    let mut term = terminal();
    let mut encoder = mouse::Encoder::new().unwrap();
    let mut click = |term: &Terminal<'_>| {
        let mut event = mouse::Event::new().unwrap();
        event
            .set_action(mouse::Action::Press)
            .set_button(Some(mouse::Button::Left))
            .set_position(mouse::Position { x: 20.0, y: 40.0 });
        let size = mouse::EncoderSize {
            screen_width: u32::from(COLS) * 8,
            screen_height: u32::from(ROWS) * 16,
            cell_width: 8,
            cell_height: 16,
            padding_top: 0,
            padding_bottom: 0,
            padding_left: 0,
            padding_right: 0,
        };
        let mut out = Vec::new();
        encoder.set_options_from_terminal(term).set_size(size).unwrap();
        encoder.encode_to_vec(&event, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    };

    assert!(!term.is_mouse_tracking().unwrap());
    assert_eq!(click(&term), "");
    term.vt_write(b"\x1b[?1000h\x1b[?1006h");
    assert!(term.is_mouse_tracking().unwrap());
    assert_eq!(click(&term), "\x1b[<0;3;3M");
}

#[test]
fn scrollback_is_kept_searched_and_selected() {
    let mut term = terminal();
    term.set_scrollback_max_lines(Some(1000)).unwrap();
    term.set_scrollback_max_bytes(Some(usize::MAX)).unwrap();
    for n in 0..500 {
        term.vt_write(format!("line {n}\r\n").as_bytes());
    }
    assert_eq!(term.scrollback_rows().unwrap(), 496);

    let mut search = Search::new(&term).unwrap();
    search.set_needle(&mut term, "LINE 7").unwrap();
    search.run(&term).unwrap();
    assert_eq!(search.status().unwrap(), Status::Complete);
    // 7, and 70 to 79
    assert_eq!(search.total_matches().unwrap(), 11);

    term.scroll_viewport(ScrollViewport::Top).unwrap();
    assert!(!term.viewport_active().unwrap());
    let at = term.grid_ref(Point::Viewport(Coordinate { x: 0, y: 3 })).unwrap();
    let word = term.select_word(at).finish().unwrap().unwrap();
    let mut picked = Formatter::new(&term).unwrap();
    picked.set_format(Format::Plain).unwrap();
    picked.set_selection(Some(word)).unwrap();
    assert_eq!(&*picked.format_alloc(None).unwrap(), b"line");
}

/// What nushell sends around a command, for marks and "it finished" notices.
#[test]
fn command_marks_come_through() {
    let mut term = terminal();
    term.vt_write(b"\x1b]133;A\x1b\\> \x1b]133;B\x1b\\ls\r\n\x1b]133;C\x1b\\out\r\n\x1b]133;D;2\x1b\\");
    let marks = &heard(&mut term).marks;
    assert_eq!(marks.first().unwrap().0, effect::SemanticPromptKind::PromptStart);
    assert_eq!(
        *marks.last().unwrap(),
        (effect::SemanticPromptKind::CommandEnd, Some(2))
    );

    term.vt_write(b"\x1b]7;file:///home/alice\x1b\\");
    assert_eq!(term.pwd().unwrap(), b"file:///home/alice");
}

/// Output nobody vouches for, and a window that changes size under it.
#[test]
fn noise_and_resizes_do_no_harm() {
    let mut term = terminal();
    term.set_scrollback_max_lines(Some(200)).unwrap();
    // xorshift, so a failure comes back on the next run
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let pieces: [&[u8]; 12] = [
        b"\x1b[",
        b"\x1b]",
        b"\x1b_G",
        b"\x1bP",
        b"\x1b\\",
        b"?1049h",
        b"?1049l",
        b";",
        b"m",
        "魔法".as_bytes(),
        b"\r\n",
        b"\x1b]8;;https://example.org\x1b\\",
    ];
    let mut state = RenderState::new().unwrap();
    for _ in 0..400 {
        let mut noise = Vec::new();
        for _ in 0..200 {
            match next() % 3 {
                0 => noise.extend_from_slice(pieces[next() as usize % pieces.len()]),
                1 => noise.extend_from_slice((next() % 3000).to_string().as_bytes()),
                _ => noise.push(next() as u8),
            }
        }
        term.vt_write(&noise);
        let (cols, rows) = (1 + (next() % 200) as u16, 1 + (next() % 60) as u16);
        term.resize(cols, rows, 8, 16).unwrap();
        let frame = state.update(&term).unwrap();
        assert_eq!((frame.cols().unwrap(), frame.rows().unwrap()), (cols, rows));
    }

    // A reset clears the screen and the modes but not a sequence left open: CAN ends that, and
    // without it the next words would be swallowed.
    term.vt_write(b"\x18");
    term.reset();
    term.resize(COLS, ROWS, 8, 16).unwrap();
    term.vt_write(b"still here");
    assert_eq!(text(&term), "still here");
    assert!(!term.mode(mode::Mode::BRACKETED_PASTE).unwrap());
}
