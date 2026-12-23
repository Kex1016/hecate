//! The page with its keys, messages and file; hecate's answers are given by hand.

use iced::advanced::subscription::into_recipes;

use super::*;
use crate::config::Config;
use crate::panels::keys::tests::{layers, row, shell_bind};

struct Page {
    s: State,
    settings: Settings,
    ctx: Ctx,
    dir: tempfile::TempDir,
}

/// The page with hecate's base binds, the small shell set and `nix` on top.
fn page_with(nix: &[(&str, Value)], apps: &[(&str, &str)]) -> Page {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::new(Arc::new(Config::default()));
    let mut p = Page {
        s: State {
            test_file: Some(dir.path().join(file::NAME)),
            ..State::default()
        },
        settings: Settings::new(ctx.config.clone()),
        ctx,
        dir,
    };
    let _ = p.s.shown(&mut p.settings, &p.ctx);
    p.tell(Msg::Loaded(Ok(Arc::new(layers(nix, apps)))));
    p
}

fn page() -> Page {
    page_with(&[], &[])
}

impl Page {
    fn tell(&mut self, msg: Msg) {
        let _ = self.s.update(&mut self.settings, msg, &self.ctx);
    }

    fn key(&mut self, key: Key) -> Keyed<Msg> {
        let none = keyboard::Modifiers::empty();
        self.s.key(&mut self.settings, &key, none, false, &self.ctx)
    }

    fn keys(&mut self, keys: &str) {
        for k in keys.split(' ') {
            let key = match k {
                "enter" => Key::Named(Named::Enter),
                "esc" => Key::Named(Named::Escape),
                "tab" => Key::Named(Named::Tab),
                "down" => Key::Named(Named::ArrowDown),
                "left" => Key::Named(Named::ArrowLeft),
                "right" => Key::Named(Named::ArrowRight),
                c => Key::Character(c.into()),
            };
            let _ = self.key(key);
        }
    }

    /// The keys go to the row with this name.
    fn on(&mut self, name: &str) -> &mut Page {
        self.s.at = Some(row(&self.s.rows, name).what.clone());
        self.s.set = 0;
        self
    }

    /// hecate read these keys.
    fn press(&mut self, keys: &str) {
        assert!(self.s.waiting(), "{:?}", self.s.editor);
        self.tell(Msg::Chord(self.s.waits, Ok(Chord::Keys(keys.into()))));
    }

    /// The keybinds.toml text without its comment.
    fn file(&self) -> String {
        let text = std::fs::read_to_string(self.dir.path().join(file::NAME)).unwrap_or_default();
        text.lines()
            .filter(|l| !l.starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn row(&self, name: &str) -> &Row {
        row(&self.s.rows, name)
    }

    fn listening(&self) -> bool {
        !into_recipes(self.s.subscription(&self.ctx)).is_empty()
    }

    fn said(&self) -> &str {
        self.s.said.as_ref().map_or("", |s| s.words.as_str())
    }
}

#[test]
fn new_keys_are_kept_written_and_undone() {
    let mut p = page();
    p.on("maximize").keys("right enter");
    assert!(p.listening(), "hecate is asked for the keys");
    p.press("Mod+F9");
    assert!(!p.listening(), "and gives them back at once");
    assert!(matches!(&p.s.editor, Some(Editor::Free(_, k)) if k == "Mod+F9"));
    assert_eq!(p.file(), "", "nothing is saved until keep");
    p.keys("enter");
    // the picked set (Mod+D) moved, the other one stayed
    assert_eq!(p.row("maximize").keys(), "Mod+Ctrl+Up , Mod+F9");
    assert_eq!(
        p.file(),
        "[binds]\nMod+D = \"none\"\nMod+F9 = \"toggle_maximize\""
            .replace("Mod+D", "\"Mod+D\"")
            .replace("Mod+F9 =", "\"Mod+F9\" =")
    );
    p.keys("u");
    assert_eq!(p.row("maximize").keys(), "Mod+Ctrl+Up , Mod+D");
    assert_eq!(p.file(), "[binds]");
    p.keys("u");
    assert_eq!(p.file(), "[binds]", "one step back, not a swap");
}

#[test]
fn enter_never_takes_keys_from_something_else() {
    let mut p = page();
    p.on("maximize").keys("enter");
    p.press("Mod+V");
    assert!(matches!(&p.s.editor, Some(Editor::Taken(_, _, by)) if by.name == "clipboard"));
    p.keys("enter");
    assert!(p.s.waiting(), "enter asks for other keys");
    p.press("Mod+V");
    p.keys("t");
    assert_eq!(p.row("clipboard").keys(), "no keys");
    assert_eq!(p.s.count(Show::Clashes), 1);
    // c finds it from anywhere
    p.s.show = Show::Yours;
    p.keys("c");
    assert_eq!(p.s.current().unwrap().name, "clipboard");
}

#[test]
fn the_last_keys_of_the_terminal_cannot_go() {
    let mut p = page();
    for kept in ["terminal", "settings", "session menu"] {
        p.on(kept).keys("d");
        assert!(matches!(p.s.editor, Some(Editor::Kept(..))), "{kept}");
        p.keys("esc");
    }
    // not by giving its keys away either
    p.on("close").keys("a");
    p.press("Mod+Return");
    assert!(matches!(&p.s.editor, Some(Editor::Refused(_, why)) if why.contains("the terminal")));
    p.keys("t");
    assert_eq!(p.file(), "");
    // it can move
    p.keys("esc");
    p.on("terminal").keys("d enter");
    p.press("Mod+Ctrl+Return");
    p.keys("enter");
    assert_eq!(p.row("terminal").keys(), "Mod+Ctrl+Return");
}

#[test]
fn what_hecate_ignores_is_said_once_it_has_answered() {
    let mut p = page();
    p.on("close").keys("a");
    p.press("Mod+F9");
    p.keys("enter");
    assert_eq!(view::overruled(&p.s), None, "hecate hasn't read it");
    p.tell(Msg::Applied(p.s.changes, Ok(())));
    assert_eq!(view::overruled(&p.s), None, "the binds shown are the ones before");
    p.tell(Msg::Loaded(Ok(Arc::new(layers(&[], &[])))));
    assert!(view::overruled(&p.s).is_some(), "asked since, and it isn't there");
}

#[test]
fn a_bind_only_the_nix_store_can_run_keeps_its_keys_but_can_lose_them() {
    let script = json!({ "spawn": ["/nix/store/0abc-missing-script"], "description": "script" });
    let mut p = page_with(&[("Mod+F9", script)], &[]);
    for key in ["enter", "a"] {
        p.on("script").keys(key);
        assert!(!p.s.waiting(), "{key}");
        assert!(p.said().contains("0abc-missing-script"), "{}", p.said());
    }
    assert_eq!(p.file(), "");
    p.on("script").keys("d");
    assert!(p.file().contains(r#""Mod+F9" = "none""#), "{}", p.file());
}

#[test]
fn hecate_refusing_a_change_puts_the_last_good_binds_back() {
    let mut p = page();
    p.on("close").keys("a");
    p.press("Mod+F9");
    p.keys("enter");
    p.tell(Msg::Applied(p.s.changes, Ok(())));
    let good = p.file();
    p.on("close").keys("a");
    p.press("Mod+F10");
    p.keys("enter");
    assert_ne!(p.file(), good);
    p.tell(Msg::Applied(p.s.changes - 1, Err("an older answer".into())));
    assert_ne!(p.file(), good, "an answer to an older change says nothing");
    p.tell(Msg::Applied(p.s.changes, Err("bad bind".into())));
    assert_eq!(p.file(), good);
    assert_eq!(p.row("close").keys(), "Alt+F4 , Mod+F9 , Mod+Q");
    assert!(p.said().contains("bad bind"));
    // and if it still can't, it says so and stops there
    let changes = p.s.changes;
    p.tell(Msg::Applied(changes, Err("bad file".into())));
    assert_eq!((p.s.changes, p.file()), (changes, good));
}

#[test]
fn keys_that_type_and_keys_it_has_are_refused() {
    let mut p = page();
    for (keys, why) in [("q", "typing"), ("Shift+Return", "typing"), ("Mod+Q", "already")] {
        p.on("close").keys("a");
        p.press(keys);
        assert!(
            matches!(&p.s.editor, Some(Editor::Refused(_, w)) if w.contains(why)),
            "{keys}: {:?}",
            p.s.editor
        );
        p.keys("esc");
    }
}

#[test]
fn a_wait_that_ends_without_keys_changes_nothing() {
    let mut p = page();
    p.on("close").keys("enter");
    let first = p.s.waits;
    p.tell(Msg::Chord(first, Ok(Chord::TimedOut)));
    assert!(matches!(p.s.editor, Some(Editor::Refused(..))));
    p.keys("enter");
    p.tell(Msg::Chord(first, Ok(Chord::Keys("Mod+F9".into()))));
    assert!(p.s.waiting(), "the first wait's answer is not the second's");
    p.tell(Msg::Chord(p.s.waits, Ok(Chord::Cancelled)));
    assert_eq!(p.s.editor, None);
    p.on("close").keys("enter");
    // leaving the page and coming back is not waiting any more
    let _ = p.s.shown(&mut p.settings, &p.ctx);
    assert!(!p.listening());
    assert_eq!(p.file(), "");
}

#[test]
fn find_by_key_says_what_is_there_and_changes_nothing() {
    let mut p = page_with(&[], &[("Mod+V", "Paste and go")]);
    p.keys("tab");
    p.press("Mod+V");
    let Some(Editor::Find(Some(Ok((_, on))))) = &p.s.editor else {
        panic!("{:?}", p.s.editor);
    };
    let on: Vec<_> = on.iter().map(|h| (h.name.as_str(), h.wins)).collect();
    assert_eq!(on, [("clipboard", true), ("discord: paste and go", false)]);
    p.keys("tab");
    p.press("Mod+F9");
    assert!(matches!(&p.s.editor, Some(Editor::Find(Some(Ok((_, on))))) if on.is_empty()));
    p.keys("esc");
    assert_eq!((p.s.editor.clone(), p.file()), (None, String::new()));
}

#[test]
fn a_new_bind_is_picked_then_pressed() {
    let mut p = page();
    p.keys("n");
    p.tell(Msg::PickQuery("reg".into()));
    let at = |p: &Page| match p.s.editor {
        Some(Editor::Pick { at, .. }) => p.s.choices()[at].name.clone(),
        _ => panic!("{:?}", p.s.editor),
    };
    assert_eq!(
        at(&p),
        "region screenshot",
        "a match comes before the two that ask further"
    );
    p.tell(Msg::PickEnter);
    p.press("Mod+F9");
    p.keys("enter");
    assert_eq!(p.row("region screenshot").keys(), "Mod+F9");
    // a command
    p.keys("n");
    p.tell(Msg::PickEnter);
    p.tell(Msg::PickQuery("notify-send Hi | cat".into()));
    p.tell(Msg::PickEnter);
    p.press("Mod+F8");
    p.keys("enter");
    assert!(
        p.file().contains("spawn_sh = \"notify-send Hi | cat\""),
        "{}",
        p.file()
    );
    let r = p.row("notify-send Hi | cat");
    assert_eq!((r.group, r.keys()), (names::Group::Yours, "Mod+F8".into()));
}

#[test]
fn an_apps_bind_goes_by_its_name() {
    let app = App {
        id: "htop.desktop".into(),
        name: "Htop".into(),
        generic_name: String::new(),
        keywords: vec![],
        categories: vec![],
        exec: "htop %U".into(),
        icon: String::new(),
        terminal: true,
        path: PathBuf::new(),
    };
    assert_eq!(
        app_bind(&app, "kitty -1"),
        json!({ "spawn": ["kitty", "-1", "-e", "htop"], "description": "Htop" })
    );
}

#[test]
fn back_to_the_default_asks_when_something_else_has_the_keys() {
    let mut p = page();
    p.on("maximize").keys("right enter");
    p.press("Mod+F9");
    p.keys("enter");
    p.on("close").keys("a");
    p.press("Mod+D");
    p.keys("enter");
    p.on("maximize").keys("x");
    assert!(matches!(&p.s.editor, Some(Editor::Back(_, k, by)) if k == "Mod+D" && by == "close"));
    p.keys("enter");
    assert_eq!(p.row("close").keys(), "Alt+F4 , Mod+D , Mod+Q", "enter leaves it");
    p.keys("x t");
    assert_eq!(p.row("maximize").keys(), "Mod+Ctrl+Up , Mod+D");
    assert_eq!(p.row("close").keys(), "Alt+F4 , Mod+Q");
}

#[test]
fn an_unreadable_file_is_left_alone() {
    let mut p = page();
    let path = p.dir.path().join(file::NAME);
    std::fs::write(&path, "[binds\nmine").unwrap();
    let _ = p.s.shown(&mut p.settings, &p.ctx);
    assert!(p.s.why.as_ref().unwrap().contains("keybinds.toml"));
    p.on("close").keys("d");
    p.keys("n");
    assert_eq!(p.s.editor, None);
    assert!(file::write(&path, &Edits::new()).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[binds\nmine");
}

#[test]
fn the_file_keeps_what_else_is_in_it_and_every_kind_of_bind() {
    let dir = tempfile::tempdir().unwrap();
    let (real, link) = (dir.path().join("real.toml"), dir.path().join(file::NAME));
    std::fs::write(&real, "[binds]\n\"Mod+Z\" = \"close\"\n[general]\ngaps = 4\n").unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let mut e = file::read(&link).unwrap();
    assert_eq!(e[&Combo::parse("Mod+Z")].1, json!("close"));
    for (keys, value) in [
        ("Mod+A", json!("none")),
        ("Mod+B", json!({ "workspace": 3 })),
        (
            "Mod+C",
            json!({ "spawn": ["a", "b \"c\" \\ é"], "allow_when_locked": true }),
        ),
        (
            "XF86Tools",
            json!({ "on_press": { "resize_relative": { "width": "10%" } } }),
        ),
    ] {
        e.insert(Combo::parse(keys), (keys.into(), value));
    }
    file::write(&link, &e).unwrap();
    assert_eq!(file::read(&link).unwrap(), e);
    assert!(link.is_symlink(), "the link still points at the file");
    assert!(std::fs::read_to_string(&real).unwrap().contains("gaps = 4"));
}

#[test]
fn a_run_opens_and_held_or_app_binds_are_only_explained() {
    let mut p = page_with(&[], &[("Mod+Shift+M", "Mute")]);
    p.on("go to workspace 1 to 10").keys("enter");
    assert_eq!(p.s.current().unwrap().name, "go to workspace 1");
    p.keys("enter");
    assert!(p.s.waiting(), "now it is a row like any other");
    p.keys("esc");
    for name in ["show the workspace numbers", "discord: mute"] {
        p.on(name).keys("enter");
        assert_eq!(p.s.editor, None, "{name}");
        assert!(!p.said().is_empty(), "{name}");
    }
}

#[test]
fn left_goes_back_to_the_rail_from_the_first_set_only() {
    let mut p = page();
    p.on("close").keys("right");
    assert_eq!(p.s.set, 1);
    assert!(matches!(p.key(Key::Named(Named::ArrowLeft)), Keyed::Done(_)));
    assert!(matches!(p.key(Key::Named(Named::ArrowLeft)), Keyed::Back));
    // esc first gives the whole list back
    p.tell(Msg::Query("clip".into()));
    p.tell(Msg::QueryDone);
    assert_eq!(p.s.current().unwrap().name, "clipboard");
    assert!(matches!(p.key(Key::Named(Named::Escape)), Keyed::Done(_)));
    assert!(matches!(p.key(Key::Named(Named::Escape)), Keyed::Back));
}

#[test]
fn the_rail_counts_yours() {
    let mut p = page_with(&[("Mod+B", json!({ "spawn": ["btop"] }))], &[]);
    assert_eq!(p.s.meta(&p.settings).as_deref(), Some("1 yours"));
    p.on("launcher").keys("enter");
    p.press("Mod+Space");
    p.keys("enter");
    assert_eq!(p.s.meta(&p.settings).as_deref(), Some("2 yours"));
    assert_eq!(p.s.edits[&Combo::parse("Mod+Space")].1, {
        let mut v = shell_bind("searchToggle");
        v["spawn"][0] = "hecate-shell".into();
        v
    });
}
