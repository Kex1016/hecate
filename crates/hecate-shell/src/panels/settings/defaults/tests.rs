use std::path::Path;
use std::sync::Arc;

use super::entries::testing::{app, env, from_nix};
use super::*;
use crate::config::Config;

fn ctx() -> Ctx {
    Ctx::new(Arc::new(Config::default()))
}

fn page(root: &Path) -> State {
    let env = env(root);
    app(root, "gwenview.desktop", "Gwenview", "image/png;image/jpeg;");
    app(root, "scry.desktop", "Scry", "image/png;image/jpeg;");
    app(root, "nvim.desktop", "Neovim", "text/plain;");
    app(root, SCRIBE, "Scribe", "text/plain;");
    from_nix(
        &env,
        &env.xdg.config_home.join("mimeapps.list"),
        "[Default Applications]\nimage/png=gwenview.desktop;\ntext/plain=nvim.desktop;\n",
    );
    let mut state = State::default();
    let _ = state.update(
        &mut Settings::default(),
        Msg::Read(Box::new(Table::load(env))),
        &ctx(),
    );
    state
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

fn spin(s: &Setting) -> &str {
    match &s.ctl {
        Control::Spin { text } => text,
        other => panic!("not a picker: {other:?}"),
    }
}

fn use_row(state: &mut State, key: &str, what: Use) {
    let _ = state.used(&mut Settings::default(), key, what, &ctx());
}

#[test]
fn every_role_has_a_row_and_is_found() {
    let root = tempfile::tempdir().unwrap();
    let state = page(root.path());
    let names: Vec<String> = rows(&state).into_iter().map(|s| s.name).collect();
    let found: Vec<&str> = State::ENTRIES.iter().map(|(_, name, _)| *name).collect();
    assert_eq!(names, found);
    assert_eq!(names.len(), roles::ROLES.len());
}

#[test]
fn a_step_picks_and_x_goes_back() {
    let root = tempfile::tempdir().unwrap();
    let mut state = page(root.path());
    let before = row(&state, "images");
    assert_eq!((spin(&before), before.mark), ("Gwenview", Some(Mark::Nix)));
    assert_eq!(before.reset, None);

    use_row(&mut state, "images", Use::Step(1, 0));
    let after = row(&state, "images");
    assert_eq!((spin(&after), after.mark), ("Scry", Some(Mark::Yours)));
    assert_eq!(after.desc, "your Nix config says Gwenview");

    let Some(Op::Slot(key)) = after.reset else {
        panic!("nothing to take back with");
    };
    use_row(&mut state, &key, Use::Press(0));
    let back = row(&state, "images");
    assert_eq!((spin(&back), back.mark), ("Gwenview", Some(Mark::Nix)));
}

#[test]
fn the_editor_row_says_what_satchel_does() {
    let root = tempfile::tempdir().unwrap();
    let mut state = page(root.path());
    let before = row(&state, "text editor");
    assert_eq!(spin(&before), "Neovim");
    assert!(
        before.desc.starts_with("Satchel opens text in Scribe"),
        "{}",
        before.desc
    );
    use_row(&mut state, "text", Use::Step(1, 0));
    let after = row(&state, "text editor");
    assert_eq!(spin(&after), "Scribe");
    assert_eq!(after.desc, "your Nix config says Neovim");
}

#[test]
fn a_file_of_nix_shows_without_pickers() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    app(root.path(), "scry.desktop", "Scry", "image/png;");
    let ours = env.xdg.config_home.join("hecate-mimeapps.list");
    from_nix(&env, &ours, "[Default Applications]\nimage/png=scry.desktop;\n");
    let mut state = State::default();
    let _ = state.update(
        &mut Settings::default(),
        Msg::Read(Box::new(Table::load(env))),
        &ctx(),
    );
    let images = row(&state, "images");
    assert_eq!(images.ctl, Control::Info { text: "Scry".into() });
    assert_eq!(images.mark, Some(Mark::NixOnly));
}

#[test]
fn a_pick_that_cannot_be_written_says_why() {
    let root = tempfile::tempdir().unwrap();
    let mut state = page(root.path());
    // the file's place is taken by a directory
    let path = state
        .table
        .as_ref()
        .unwrap()
        .env
        .xdg
        .config_home
        .join("hecate-mimeapps.list");
    std::fs::create_dir_all(path.join("x")).unwrap();
    use_row(&mut state, "images", Use::Step(1, 0));
    let images = row(&state, "images");
    assert!(images.desc.starts_with("Not saved: "), "{}", images.desc);
    assert_eq!(images.desc_ink, Ink::Love);
    assert_eq!(spin(&images), "Gwenview");
}
