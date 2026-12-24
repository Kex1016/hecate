//! The editor driven by keys the way a user drives it, and the read-only guarantees.

use std::io::Write as _;
use std::path::Path;
use std::time::Duration;

use hecate_keys::{Key, KeyCode, Mods, parse_sequence};

use super::document::{HARD_LIMIT, LARGE_FILE};
use super::keys::{APP_COMMANDS, INSERT, NORMAL};
use super::*;

fn all_host() -> Keys {
    Keys::load(&[], APP_COMMANDS)
}

fn ed(text: &str) -> Editor {
    Editor::new(Document::from_text(text), &all_host())
}

/// Presses keys written as in a keymap (`"dd"`, `"ihello<Esc>"`), resolving pending chords at
/// once (as the timeout would) when the next key can't continue them.
fn press(e: &mut Editor, keys: &str) -> Vec<Event> {
    let mut events = Vec::new();
    for k in parse_sequence(keys).unwrap() {
        let text = match k.code {
            KeyCode::Char(c) if !k.mods.ctrl && !k.mods.alt && !k.mods.logo => Some(c.to_string()),
            _ => None,
        };
        events.extend(e.update(Input::Key { key: k, text }).events);
    }
    events
}

/// Times out a pending chord now.
fn settle_chord(e: &mut Editor) -> Vec<Event> {
    if e.pending().is_empty() {
        return Vec::new();
    }
    std::thread::sleep(editor::CHORD_TIMEOUT + Duration::from_millis(20));
    e.update(Input::Tick).events
}

fn paste(e: &mut Editor, before: bool) -> Vec<Event> {
    e.update(Input::Pasted { text: None, before }).events
}

#[test]
fn insert_mode_types_and_escape_steps_back() {
    let mut e = ed("");
    assert_eq!(e.mode(), Mode::Normal);
    let ev = press(&mut e, "ihello world<Esc>");
    assert!(ev.contains(&Event::Changed));
    assert_eq!(e.text(), "hello world");
    assert_eq!(e.mode(), Mode::Normal);
    assert_eq!(e.cursor(), 10, "Esc leaves the cursor on the last typed char");
    // One stay in insert mode is one undo step.
    press(&mut e, "u");
    assert_eq!(e.text(), "");
    press(&mut e, "<C-r>");
    assert_eq!(e.text(), "hello world");
}

#[test]
fn motions() {
    let mut e = ed("alpha beta\n  gamma\n\ndelta");
    press(&mut e, "w");
    assert_eq!(e.position(), (0, 6));
    press(&mut e, "j");
    assert_eq!(e.position(), (1, 6), "the column is kept");
    press(&mut e, "^");
    assert_eq!(e.position(), (1, 2));
    press(&mut e, "$");
    assert_eq!(e.position(), (1, 6));
    press(&mut e, "G");
    assert_eq!(e.position(), (3, 0));
    press(&mut e, "gg");
    assert_eq!(e.position(), (0, 0));
    press(&mut e, "e");
    assert_eq!(e.position(), (0, 4));
    // `l` stops at the last char in normal mode.
    press(&mut e, "llllllllllllllllll");
    assert_eq!(e.position(), (0, 9));
    // `$` then `j` keeps to the end of each line.
    press(&mut e, "$jj");
    assert_eq!(e.position(), (2, 0));
    press(&mut e, "j");
    assert_eq!(e.position(), (3, 4));
}

#[test]
fn delete_yank_paste_lines() {
    let mut e = ed("one\ntwo\nthree\n");
    press(&mut e, "dd");
    assert_eq!(e.text(), "two\nthree\n");
    press(&mut e, "p");
    paste(&mut e, false);
    assert_eq!(e.text(), "two\none\nthree\n");
    assert_eq!(e.position(), (1, 0));
    press(&mut e, "yy");
    press(&mut e, "G");
    paste(&mut e, false);
    assert_eq!(e.text(), "two\none\nthree\none\n");
    press(&mut e, "u");
    assert_eq!(e.text(), "two\none\nthree\n");
    // The last line without a break still cuts and pastes as a line.
    let mut e = ed("a\nb");
    press(&mut e, "jdd");
    assert_eq!(e.text(), "a");
    paste(&mut e, true);
    assert_eq!(e.text(), "b\na");
}

#[test]
fn x_visual_and_change() {
    let mut e = ed("hello world");
    press(&mut e, "x");
    assert_eq!(e.text(), "ello world");
    press(&mut e, "wvly");
    assert_eq!(e.mode(), Mode::Normal);
    press(&mut e, "0");
    paste(&mut e, true);
    assert_eq!(e.text(), "woello world");
    press(&mut e, "0vlc");
    assert_eq!(e.mode(), Mode::Insert);
    press(&mut e, "W<Esc>");
    assert_eq!(e.text(), "Wello world");
    // `d` acts at once on a selection (no wait for `dd`).
    press(&mut e, "0vld");
    assert!(e.pending().is_empty());
    assert_eq!(e.text(), "llo world");
    // Visual line.
    let mut e = ed("a\nb\nc\n");
    press(&mut e, "Vjd");
    assert_eq!(e.text(), "c\n");
}

#[test]
fn open_lines_keep_the_indent_and_join() {
    let mut e = ed("{\n    a = 1;\n}");
    press(&mut e, "jo");
    press(&mut e, "b = 2;<Esc>");
    assert_eq!(e.text(), "{\n    a = 1;\n    b = 2;\n}");
    press(&mut e, "kJ");
    assert_eq!(e.text(), "{\n    a = 1; b = 2;\n}");
    press(&mut e, "A<Enter>c<Esc>");
    assert_eq!(e.text(), "{\n    a = 1; b = 2;\n    c\n}");
    press(&mut e, "<lt>");
    assert_eq!(e.text(), "{\n    a = 1; b = 2;\nc\n}");
    press(&mut e, "<gt>");
    assert_eq!(e.text(), "{\n    a = 1; b = 2;\n    c\n}");
}

#[test]
fn insert_mode_keys() {
    let mut e = ed("    x");
    press(&mut e, "A<BS>");
    assert_eq!(e.text(), "    ");
    press(&mut e, "<BS>");
    assert_eq!(e.text(), "", "backspace in the indent removes a level");
    // Four spaces a level, guessed from the text.
    let mut e = ed("    a\n        y");
    assert_eq!(e.indent().width, 4);
    press(&mut e, "jI<BS>");
    assert_eq!(e.text(), "    a\n    y");
    press(&mut e, "<Tab>");
    assert_eq!(e.text(), "    a\n        y");
    press(&mut e, "<C-u>");
    assert_eq!(e.text(), "    a\ny");
    press(&mut e, "<End> two words<C-w>");
    assert_eq!(e.text(), "    a\ny two ");
}

#[test]
fn chords_wait_then_time_out() {
    let mut e = ed("one\ntwo\n");
    press(&mut e, "j");
    press(&mut e, "g");
    assert_eq!(e.pending().len(), 1);
    assert!(e.pending_deadline().is_some());
    let hints = e.hints();
    assert!(hints.iter().any(|(k, _, _)| k == "g"), "{hints:?}");
    // `g` alone is not bound: the timeout drops it.
    settle_chord(&mut e);
    assert!(e.pending().is_empty());
    assert_eq!(e.position(), (1, 0));
    // `y` waits for `yy`; alone, without a selection, it does nothing.
    press(&mut e, "y");
    settle_chord(&mut e);
    assert_eq!(e.text(), "one\ntwo\n");
}

#[test]
fn find_lights_matches_and_moves() {
    let mut e =
        ed("fileManager = \"moe.haiiro.satchel.desktop\";\nimageViewer = \"moe.haiiro.scry.desktop\";\n");
    let ev = press(&mut e, "/");
    assert_eq!(ev, vec![Event::Find { backwards: false }]);
    e.set_find(Query {
        pattern: r"moe\.haiiro\.(\w+)".into(),
        regex: true,
        ..Query::default()
    });
    e.find_accept();
    assert_eq!(e.cursor(), 15);
    assert_eq!(e.status().find, Some((Some(1), "2".into())));
    let p = e.replace_preview("hecate-$1").unwrap();
    assert_eq!(p.text, "fileManager = \"hecate-satchel.desktop\";");
    press(&mut e, "n");
    assert_eq!(e.position().0, 1);
    press(&mut e, "n");
    assert_eq!(e.position(), (0, 15));
    assert!(e.status().notice.unwrap().contains("from the top"));
    assert!(e.replace_current("hecate-$1").unwrap());
    assert!(e.text().starts_with("fileManager = \"hecate-satchel.desktop\""));
    assert_eq!(e.position().0, 1, "moved on to the next match");
    assert_eq!(e.replace_all("x").unwrap(), 1);
    press(&mut e, "u");
    assert!(e.text().contains("moe.haiiro.scry"));
    press(&mut e, "<Esc>");
    assert!(e.find().is_none(), "Esc puts the matches out");
    // Cancelling goes back to where the search started.
    press(&mut e, "gg/");
    e.set_find(Query::literal("scry"));
    assert_eq!(e.position().0, 1);
    e.find_cancel();
    assert_eq!(e.position(), (0, 0));
    // `*` finds the word under the cursor.
    let mut e = ed("foo bar foo foobar");
    press(&mut e, "*");
    assert_eq!(e.cursor(), 8);
}

#[test]
fn app_commands_go_to_the_host() {
    let mut e = ed("x");
    let ev = press(&mut e, ":");
    assert!(matches!(&ev[..], [Event::Command(a)] if a.name == "command"));
    let ev = press(&mut e, "<C-s>");
    assert!(matches!(&ev[..], [Event::Command(a)] if a.name == "write"));
    // A host without them: the keys do nothing and say so.
    let mut e = Editor::new(Document::from_text("x"), &Keys::load(&[], &[]));
    assert!(press(&mut e, ":").is_empty());
    assert!(e.status().notice.unwrap().contains("not in this view"));
}

#[test]
fn non_modal_mode() {
    let keys = Keys::load(&[("keymap.toml", "[editor]\nmodal = false\n")], APP_COMMANDS);
    let mut e = Editor::new(Document::from_text(""), &keys);
    assert_eq!(e.mode(), Mode::Insert);
    press(&mut e, "dd<Esc>x");
    assert_eq!(e.text(), "ddx");
    assert_eq!(e.mode(), Mode::Insert);
    // A run of typing is one undo step.
    press(&mut e, "<C-z>");
    assert_eq!(e.text(), "dd");
    press(&mut e, "<C-z>");
    assert_eq!(e.text(), "");
    press(&mut e, "abc<C-a>z");
    assert_eq!(e.text(), "z", "typing replaces the selection");
}

#[test]
fn mouse_selects() {
    let mut e = ed("alpha beta\ngamma");
    let _ = e.update(Input::Click {
        line: 0,
        ch: 7,
        count: 2,
        extend: false,
    });
    assert_eq!(e.selection(), Some((6..10, false)));
    let _ = e.update(Input::Click {
        line: 0,
        ch: 1,
        count: 1,
        extend: false,
    });
    let _ = e.update(Input::Drag { line: 1, ch: 2 });
    assert_eq!(e.mode(), Mode::Visual);
    assert_eq!(e.selection(), Some((1..14, false)));
    let _ = e.update(Input::Click {
        line: 1,
        ch: 0,
        count: 3,
        extend: false,
    });
    assert_eq!(e.selection(), Some((11..16, true)));
}

#[test]
fn the_view_follows_the_cursor() {
    let text: String = (0..200).map(|i| format!("line {i}\n")).collect();
    let mut e = ed(&text);
    e.set_view(10, 40);
    press(&mut e, "G");
    let s = e.scroll();
    assert!(s.top <= 199 && s.top + 10 > 199, "{s:?}");
    press(&mut e, "gg");
    assert_eq!(e.scroll().top, 0);
    // The wheel scrolls; the cursor stays on a visible line.
    let _ = e.update(Input::Scroll { rows: 50, cols: 0 });
    let rows = e.visible_rows();
    let (l, _) = e.position();
    assert!(rows.iter().any(|r| r.line == l));
    assert_eq!(rows.first().unwrap().line, 50);
    e.goto(120, 0);
    assert!(e.visible_rows().iter().any(|r| r.line == 120));
}

#[test]
fn wrap_rows() {
    let mut e = ed(&format!("{}\nshort\n", "x".repeat(95)));
    e.set_view(5, 40);
    e.set_wrap(true);
    let rows = e.visible_rows();
    assert_eq!(rows.iter().filter(|r| r.line == 0).count(), 3);
    assert_eq!(rows[3].line, 1);
    press(&mut e, "$");
    assert_eq!(e.position(), (0, 94));
}

#[test]
fn status_line_facts() {
    let mut e = ed("a = 1\n");
    assert!(e.set_syntax("toml"));
    press(&mut e, "ix<Esc>");
    let s = e.status();
    assert_eq!((s.mode, s.line, s.col), (Mode::Normal, 1, 1));
    assert!(s.modified);
    assert_eq!(s.changes_since_save, Some(1));
    assert_eq!(s.syntax, "toml");
    assert_eq!(s.encoding, "utf-8");
    e.mark_saved();
    assert!(!e.status().modified);
    press(&mut e, "u");
    assert_eq!(e.status().changes_since_save, Some(1));
}

// ---- read-only -------------------------------------------------------------------------

/// Every chord of the editable keymap, every typed character, pastes, clicks, drags and the
/// replace calls: a read-only editor's text never changes and nothing asks to save.
#[test]
fn read_only_never_changes_and_never_asks_to_write() {
    let text = "{ pkgs, ... }:\n{\n  x = \"moe.haiiro.satchel\";\n  y = [ 1 2 3 ];\n}\n";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.nix");
    std::fs::write(&path, text).unwrap();
    let before = std::fs::read(&path).unwrap();
    let mut e = Editor::preview(&path).unwrap();
    assert!(e.document().is_read_only());
    let rev = e.document().rev();

    let editable = all_host();
    let mut sequences: Vec<Vec<Key>> = Vec::new();
    for section in [NORMAL, INSERT] {
        for c in editable.edit.chords(section) {
            sequences.push(c.keys.clone());
        }
    }
    // Typing, in case some sequence reached insert mode.
    for c in "iao xyz!\n".chars() {
        sequences.push(vec![Key::new(KeyCode::Char(c), Mods::NONE)]);
    }
    let mut events = Vec::new();
    for round in 0..3 {
        for seq in &sequences {
            for k in seq {
                events.extend(
                    e.update(Input::Key {
                        key: *k,
                        text: Some("q".into()),
                    })
                    .events,
                );
            }
            events.extend(
                e.update(Input::Pasted {
                    text: Some("pasted".into()),
                    before: round == 1,
                })
                .events,
            );
            events.extend(e.update(Input::Text("ime".into())).events);
            events.extend(
                e.update(Input::Click {
                    line: 2,
                    ch: 3,
                    count: 1 + round as u8,
                    extend: round == 2,
                })
                .events,
            );
            events.extend(e.update(Input::Drag { line: 3, ch: 1 }).events);
        }
        e.set_find(Query::literal("x"));
        assert!(e.replace_current("y").is_err());
        assert!(e.replace_all("y").is_err());
        for cmd in [
            "insert", "delete", "paste", "undo", "redo", "newline", "kill eol", "join", "indent", "write",
        ] {
            events.extend(e.run_text(cmd).events);
        }
        settle_chord(&mut e);
    }
    assert_eq!(e.text(), text);
    assert_eq!(e.document().rev(), rev);
    assert!(!e.document().is_modified());
    assert_ne!(e.mode(), Mode::Insert);
    for ev in &events {
        match ev {
            Event::Changed => panic!("a read-only document changed"),
            Event::Command(a) => panic!("a read-only preview sent `{a}` to the host"),
            Event::Find { .. } | Event::Refused(_) => {}
        }
    }
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Refused(ReadOnly::Preview)))
    );
    assert_eq!(std::fs::read(&path).unwrap(), before, "the file is untouched");
}

#[test]
fn read_only_still_scrolls_finds_selects_and_copies() {
    let text: String = (0..100).map(|i| format!("row {i}\n")).collect();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rows.txt");
    std::fs::write(&path, &text).unwrap();
    let mut e = Editor::preview(&path).unwrap();
    e.set_view(10, 40);
    press(&mut e, "G");
    assert_eq!(e.position().0, 99);
    e.scroll_by(-50);
    assert!(e.visible_rows().iter().any(|r| r.line == e.position().0));
    press(&mut e, "gg");
    e.set_find(Query::literal("row 42"));
    e.find_accept();
    assert_eq!(e.position().0, 42);
    press(&mut e, "Vjy");
    assert_eq!(e.mode(), Mode::Normal);
    assert!(e.selection().is_none());
}

#[test]
fn no_file_is_written_from_the_widget() {
    // A guard against a save path creeping into the widget: nothing here may open a file for
    // writing, create, rename or remove one. The app (E2) saves.
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/widget");
    let banned = [
        "fs::write",
        "File::create",
        ".write(true)",
        ".append(true)",
        ".create(true)",
        "fs::rename",
        "remove_file",
        "set_permissions",
        "O_WRONLY",
        "O_RDWR",
        "O_CREAT",
        "O_TRUNC",
    ];
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name().unwrap() == "tests.rs" {
            continue; // tests write their fixtures
        }
        let src = std::fs::read_to_string(&path).unwrap();
        let code: String = src
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let code = code.split("#[cfg(test)]").next().unwrap();
        for b in banned {
            assert!(!code.contains(b), "{} uses {b}", path.display());
        }
    }
}

// ---- opening files -----------------------------------------------------------------------

#[test]
fn special_files_are_refused_without_blocking() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("fifo");
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    assert!(matches!(
        Document::open(&fifo, OpenMode::preview()),
        Err(OpenError::NotAFile("a pipe"))
    ));
    assert!(matches!(
        Document::open(dir.path(), OpenMode::Edit),
        Err(OpenError::NotAFile("a folder"))
    ));
    assert!(matches!(
        Document::open(Path::new("/dev/null"), OpenMode::preview()),
        Err(OpenError::NotAFile("a device"))
    ));
    // A link to a FIFO is followed and still refused.
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&fifo, &link).unwrap();
    assert!(matches!(
        Document::open(&link, OpenMode::preview()),
        Err(OpenError::NotAFile(_))
    ));
}

#[test]
fn binary_files_are_refused_with_a_hex_hint() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a.out");
    std::fs::write(&p, b"\x7fELF\x02\x01\x01\0\0\0\0\0").unwrap();
    match Document::open(&p, OpenMode::Edit) {
        Err(OpenError::Binary { hex, size }) => {
            assert_eq!(size, 12);
            assert!(hex.starts_with("00000000  7f 45 4c 46"), "{hex}");
            assert!(hex.contains("|.ELF"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn large_truncated_and_invalid_files_open_read_only() {
    let dir = tempfile::tempdir().unwrap();
    // A preview reads only its limit; a cut UTF-8 sequence at the end is dropped, not lossy.
    let p = dir.path().join("long.txt");
    let body = "ő".repeat(1000);
    std::fs::write(&p, &body).unwrap();
    let d = Document::open(&p, OpenMode::Preview { max_bytes: 1001 }).unwrap();
    assert_eq!(d.rope().len_chars(), 500);
    assert_eq!(d.encoding(), Encoding::Utf8);
    assert_eq!(d.read_only(), Some(&ReadOnly::Preview));
    // Over 20 MiB: read-only.
    let big = dir.path().join("big.log");
    let mut f = std::fs::File::create(&big).unwrap();
    let line = "x".repeat(1023) + "\n";
    for _ in 0..(LARGE_FILE / 1024 + 1) {
        f.write_all(line.as_bytes()).unwrap();
    }
    drop(f);
    let d = Document::open(&big, OpenMode::Edit).unwrap();
    assert!(matches!(d.read_only(), Some(ReadOnly::Large { .. })));
    const { assert!(HARD_LIMIT > LARGE_FILE) };
    // Not UTF-8: shown with replacement characters, never saved.
    let latin = dir.path().join("latin1.txt");
    std::fs::write(&latin, b"caf\xe9\n").unwrap();
    let d = Document::open(&latin, OpenMode::Edit).unwrap();
    assert_eq!(d.encoding(), Encoding::Lossy);
    assert_eq!(d.read_only(), Some(&ReadOnly::InvalidUtf8));
    assert!(d.to_bytes().is_err());
}

#[test]
fn line_breaks_and_bom_survive_a_round_trip() {
    let crlf = b"\xef\xbb\xbfa = 1\r\nb = 2\r\n".to_vec();
    let mut d = Document::from_bytes(crlf.clone(), false).unwrap();
    assert_eq!(d.line_ending(), LineEnding::CrLf);
    assert_eq!(d.encoding(), Encoding::Utf8Bom);
    assert_eq!(d.rope().to_string(), "a = 1\nb = 2\n");
    assert_eq!(d.lines(), 2);
    assert_eq!(d.to_bytes().unwrap(), crlf);
    d.apply(&[document::Change::insert(0, "# x\n")], 0, 0).unwrap();
    assert_eq!(
        d.to_bytes().unwrap(),
        b"\xef\xbb\xbf# x\r\na = 1\r\nb = 2\r\n".to_vec()
    );
    let mixed = b"a\r\nb\nc".to_vec();
    let d = Document::from_bytes(mixed.clone(), false).unwrap();
    assert_eq!(d.line_ending(), LineEnding::Mixed);
    assert_eq!(d.to_bytes().unwrap(), mixed);
}

#[test]
fn host_read_only_comes_and_goes_but_a_preview_stays() {
    let mut e = ed("x");
    e.set_read_only(Some("a link into the Nix store".into()));
    assert!(
        press(&mut e, "x")
            .iter()
            .any(|ev| matches!(ev, Event::Refused(ReadOnly::Host(_))))
    );
    e.set_read_only(None);
    press(&mut e, "x");
    assert_eq!(e.text(), "");
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("f");
    std::fs::write(&p, "y").unwrap();
    let mut pv = Editor::preview(&p).unwrap();
    pv.set_read_only(None);
    assert!(pv.document().is_read_only());
}

#[test]
fn a_tap_puts_the_cursor_and_a_swipe_scrolls() {
    use haiiro_iced::testing::Ui;

    let lines: String = (0..60).map(|i| format!("line {i} with words\n")).collect();
    let e = ed(&lines);
    let x = |ch: f32| 7. * CELL + ch * CELL + 1.;
    let click = |line, ch, count| Input::Click {
        line,
        ch,
        count,
        extend: false,
    };
    let same = |got: Vec<Input>, want: &[Input]| assert_eq!(format!("{got:?}"), format!("{want:?}"));
    let mut ui = Ui::new(view(&e, |i| i));
    same(ui.touches(0, &[('d', x(3.), 25.)]), &[]);
    same(ui.touches(0, &[('u', x(3.), 25.)]), &[click(1, 3, 1)]);
    let again = [('d', x(4.), 25.), ('u', x(4.), 25.)];
    same(ui.touches(0, &again), &[click(1, 4, 2)]);
    let up = [
        ('d', x(3.), 150.),
        ('m', x(3.), 109.),
        ('m', x(4.), 50.),
        ('u', x(4.), 50.),
    ];
    same(
        ui.touches(0, &up),
        &[
            Input::Scroll { rows: 2, cols: 0 },
            Input::Scroll { rows: 3, cols: 0 },
        ],
    );
    let left = [('d', 200., 50.), ('m', 160., 55.), ('u', 160., 55.)];
    same(ui.touches(0, &left), &[Input::Scroll { rows: 0, cols: 5 }]);
    same(
        ui.touches(0, &[('d', x(3.), 25.), ('l', x(3.), 25.), ('u', x(3.), 25.)]),
        &[],
    );
}
