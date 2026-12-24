use std::path::Path;
use std::sync::Arc;

use super::super::defaults::entries::testing::{env, from_nix, program, write};
use super::super::source::Mark;
use super::*;
use crate::config::Config;

fn ctx() -> Ctx {
    Ctx::new(Arc::new(Config::default()))
}

fn page(env: Env) -> State {
    let mut state = State::default();
    let _ = state.update(&mut Settings::default(), Msg::Read(Data::read(env)), &ctx());
    state
}

fn system(root: &Path) -> Env {
    let env = env(root);
    from_nix(
        &env,
        &env.xdg.config_dirs[0].join("autostart/nm.desktop"),
        "[Desktop Entry]\nType=Application\nName=Network\nExec=nm-applet\n",
    );
    program(root, "nm-applet");
    program(root, "notes");
    write(
        &root.join("share/applications/notes.desktop"),
        "[Desktop Entry]\nType=Application\nName=Notes\nExec=notes\n",
    );
    env
}

fn rows(state: &State) -> Vec<Setting> {
    state
        .columns(&Settings::default())
        .into_iter()
        .flatten()
        .filter_map(|e| match e {
            Entry::Setting(s) => Some(*s),
            _ => None,
        })
        .collect()
}

fn row(state: &State, name: &str) -> Setting {
    rows(state).into_iter().find(|s| s.name == name).unwrap()
}

/// Uses a row, and says where the cursor is left.
fn use_row(state: &mut State, op: &Op, what: Use) -> String {
    let Op::Slot(key) = op else {
        panic!("not the page's row")
    };
    let mut settings = Settings::default();
    let _ = state.used(&mut settings, key, what, &ctx());
    settings.cursor
}

fn on(s: &Setting) -> bool {
    match s.ctl {
        Control::Toggle { on, .. } => on,
        _ => panic!("not a toggle: {:?}", s.ctl),
    }
}

#[test]
fn a_toggle_turns_a_system_entry_off_and_x_puts_it_back() {
    let t = tempfile::tempdir().unwrap();
    let mut state = page(system(t.path()));
    let before = row(&state, "Network");
    assert_eq!((on(&before), before.mark), (true, Some(Mark::Nix)));
    assert_eq!(before.desc, "nm-applet · system");
    assert_eq!(state.meta(&Settings::default()).as_deref(), Some("1 on"));

    use_row(&mut state, &before.op, Use::Toggle(false));
    let off = row(&state, "Network");
    assert_eq!((on(&off), off.mark), (false, Some(Mark::Yours)));
    assert_eq!(state.meta(&Settings::default()).as_deref(), Some("0 on"));

    use_row(&mut state, &off.reset.unwrap(), Use::Press(0));
    let back = row(&state, "Network");
    assert_eq!((on(&back), back.mark), (true, Some(Mark::Nix)));
}

#[test]
fn an_app_is_found_added_and_removed() {
    let t = tempfile::tempdir().unwrap();
    let mut state = page(system(t.path()));
    let before = rows(&state).len();
    let find = row(&state, "find an app");
    use_row(&mut state, &find.op, Use::Text("not".into()));
    let found = row(&state, "Notes");
    let cursor = use_row(&mut state, &found.op, Use::Press(0));
    assert_eq!(cursor, "own:startup:item:notes.desktop");

    let added = row(&state, "Notes");
    assert!(matches!(&added.ctl, Control::Buttons { buttons, .. } if buttons.len() == 2));
    assert_eq!(added.desc, "notes · added here");
    // it is listed now, so the search no longer offers it
    assert_eq!(rows(&state).len(), before + 1);
    assert!(row(&state, "find an app").desc.starts_with("No app matches"));

    use_row(&mut state, &added.op, Use::Press(0));
    let off = row(&state, "Notes");
    assert!(matches!(&off.ctl, Control::Buttons { lead: Some((w, _)), .. } if w == "off"));
    let cursor = use_row(&mut state, &off.op, Use::Press(1));
    assert_eq!(cursor, "own:startup:item:nm.desktop");
    assert!(
        rows(&state)
            .iter()
            .any(|s| s.name == "Notes" && s.desc == "notes.desktop")
    );
}

#[test]
fn a_change_that_cannot_be_written_says_why() {
    let t = tempfile::tempdir().unwrap();
    let env = system(t.path());
    // your autostart directory is a file
    write(&env.xdg.config_home.join("autostart"), "");
    let mut state = page(env);
    let before = row(&state, "Network");
    use_row(&mut state, &before.op, Use::Toggle(false));
    let after = row(&state, "Network");
    assert!(after.desc.starts_with("Not saved: "), "{}", after.desc);
    assert_eq!(after.desc_ink, Ink::Love);
    assert!(on(&after));
}

#[test]
fn leaving_the_page_forgets_the_search() {
    let t = tempfile::tempdir().unwrap();
    let mut state = page(system(t.path()));
    let find = row(&state, "find an app");
    use_row(&mut state, &find.op, Use::Text("not".into()));
    state.hidden(&mut Settings::default(), &ctx());
    assert!(state.query.is_empty());
}

#[test]
fn reopening_is_off_until_asked_for() {
    let t = tempfile::tempdir().unwrap();
    assert!(!Config::default().startup_apps.reopen);
    let state = page(system(t.path()));
    let s = row(&state, "reopen at login");
    assert!(!on(&s));
    assert!(matches!(&s.op, Op::Cfg(path) if path == REOPEN));
}

/// Reopening the last session's apps leaves these to the autostart.
#[test]
fn an_entry_turned_off_does_not_start_at_login() {
    let t = tempfile::tempdir().unwrap();
    let env = system(t.path());
    let ids = |env: &Env| {
        at_login(env)
            .into_iter()
            .map(|(id, argv)| (id, argv[0].clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&env), [("nm.desktop".to_owned(), "nm-applet".to_owned())]);
    let mut state = page(env.clone());
    let op = row(&state, "Network").op;
    use_row(&mut state, &op, Use::Toggle(false));
    assert!(ids(&env).is_empty());
}
