use super::super::entries::testing::{app, env, from_nix, write};
use super::*;

/// A system with two viewers and two editors, whose Nix config picks Gwenview and Neovim.
fn system(root: &Path) -> Table {
    let env = env(root);
    app(
        root,
        "gwenview.desktop",
        "Gwenview",
        "image/png;image/jpeg;image/gif;",
    );
    app(root, "scry.desktop", "Scry", "image/png;image/jpeg;");
    app(root, "nvim.desktop", "Neovim", "text/plain;");
    app(root, "scribe.desktop", "Scribe", "text/plain;");
    app(
        root,
        "zen.desktop",
        "Zen",
        "x-scheme-handler/https;x-scheme-handler/http;text/html;",
    );
    let nix = "[Default Applications]\nimage/png=gwenview.desktop;\nimage/jpeg=gwenview.desktop;\n\
               image/gif=gwenview.desktop;\ntext/plain=nvim.desktop;\ntext/x-rust=nvim.desktop;\n\
               application/x-nix=nvim.desktop;\n\
               x-scheme-handler/https=zen.desktop;\n";
    from_nix(&env, &env.xdg.config_home.join("mimeapps.list"), nix);
    Table::load(env)
}

fn ours(t: &Table) -> String {
    std::fs::read_to_string(t.env.xdg.config_home.join(WRITE_FILE)).unwrap_or_default()
}

#[test]
fn what_nix_says_is_marked_nix() {
    let root = tempfile::tempdir().unwrap();
    let t = system(root.path());
    let images = t.shown(&IMAGES);
    assert_eq!(images.current.as_deref(), Some("gwenview.desktop"));
    assert_eq!(images.candidates, ["gwenview.desktop", "scry.desktop"]);
    assert_eq!(images.mark, Some(Mark::Nix));
    assert_eq!(images.nix, None);
    // nothing sets it and nothing can
    let music = t.shown(&MUSIC);
    assert_eq!((music.current, music.mark), (None, None));
    assert!(music.candidates.is_empty());
}

#[test]
fn a_pick_writes_only_what_the_app_declares() {
    let root = tempfile::tempdir().unwrap();
    let mut t = system(root.path());
    t.choose(&IMAGES, "scry.desktop").unwrap();
    let text = ours(&t);
    assert!(text.contains("image/png=scry.desktop;"), "{text}");
    assert!(text.contains("image/jpeg=scry.desktop;"), "{text}");
    assert!(!text.contains("image/gif"), "Scry has no gif: {text}");
    assert_eq!(t.opens("image/gif"), Some("gwenview.desktop"));
    let shown = t.shown(&IMAGES);
    assert_eq!(shown.current.as_deref(), Some("scry.desktop"));
    assert_eq!(shown.mark, Some(Mark::Yours));
    assert_eq!(shown.nix.as_deref(), Some("gwenview.desktop"));
}

#[test]
fn picking_the_nix_app_again_keeps_nothing() {
    let root = tempfile::tempdir().unwrap();
    let mut t = system(root.path());
    t.choose(&IMAGES, "scry.desktop").unwrap();
    t.choose(&IMAGES, "gwenview.desktop").unwrap();
    assert!(!ours(&t).contains("image/"), "{}", ours(&t));
    assert_eq!(t.shown(&IMAGES).mark, Some(Mark::Nix));
}

#[test]
fn x_goes_back_and_leaves_other_choices() {
    let root = tempfile::tempdir().unwrap();
    let mut t = system(root.path());
    write(
        &t.env.xdg.config_home.join(WRITE_FILE),
        "# mine\n[Default Applications]\napplication/x-other=zen.desktop;\nimage/png=scry.desktop;\n",
    );
    t.reread();
    assert_eq!(t.shown(&IMAGES).mark, Some(Mark::Yours));
    t.reset(&IMAGES).unwrap();
    assert_eq!(t.opens("image/png"), Some("gwenview.desktop"));
    let text = ours(&t);
    assert!(text.starts_with("# mine\n"), "{text}");
    assert!(text.contains("application/x-other=zen.desktop;"), "{text}");
}

#[test]
fn an_editor_takes_every_text_type_and_a_pick_is_kept() {
    let root = tempfile::tempdir().unwrap();
    let mut t = system(root.path());
    assert!(t.shown(&EDITOR).unpicked);
    let types = t.types(&EDITOR);
    // an application type that Nix gives to the editor is text too
    assert!(types.iter().any(|x| x == "application/x-nix"), "{types:?}");
    assert!(types.iter().any(|x| x == "text/x-rust"), "{types:?}");
    t.choose(&EDITOR, "scribe.desktop").unwrap();
    for mime in ["text/plain", "text/x-rust", "application/x-nix"] {
        assert_eq!(t.opens(mime), Some("scribe.desktop"), "{mime}");
    }
    // the same app as Nix's is still a pick: Satchel reads it instead of Scribe
    t.choose(&EDITOR, "nvim.desktop").unwrap();
    assert!(ours(&t).contains("text/plain=nvim.desktop;"), "{}", ours(&t));
    let shown = t.shown(&EDITOR);
    assert_eq!(shown.mark, Some(Mark::Yours));
    assert!(!shown.unpicked);
}

#[test]
fn a_list_of_your_own_is_not_nix() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    app(root.path(), "scry.desktop", "Scry", "image/png;");
    app(root.path(), "gimp.desktop", "GIMP", "image/png;");
    write(
        &env.xdg.config_home.join("mimeapps.list"),
        "[Default Applications]\nimage/png=scry.desktop;\n",
    );
    let mut t = Table::load(env);
    assert_eq!(t.shown(&IMAGES).mark, None);
    t.choose(&IMAGES, "gimp.desktop").unwrap();
    assert_eq!(t.shown(&IMAGES).mark, None);
    assert_eq!(t.opens("image/png"), Some("gimp.desktop"));
}

#[test]
fn stepping_stops_at_the_ends() {
    let root = tempfile::tempdir().unwrap();
    let t = system(root.path());
    assert_eq!(t.neighbour(&IMAGES, 1).as_deref(), Some("scry.desktop"));
    assert_eq!(t.neighbour(&IMAGES, -1), None);
    assert_eq!(t.neighbour(&MUSIC, 1), None);
}

#[test]
fn stepping_from_nothing_picks_the_first() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    app(root.path(), "scry.desktop", "Scry", "image/png;");
    let t = Table::load(env);
    assert_eq!(t.shown(&IMAGES).current, None);
    assert_eq!(t.neighbour(&IMAGES, 1).as_deref(), Some("scry.desktop"));
    assert_eq!(t.neighbour(&IMAGES, -1), None);
}

#[test]
fn a_file_owned_by_nix_is_not_written() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    app(root.path(), "scry.desktop", "Scry", "image/png;");
    app(root.path(), "gimp.desktop", "GIMP", "image/png;");
    let nix = "[Default Applications]\nimage/png=scry.desktop;\n";
    from_nix(&env, &env.xdg.config_home.join(WRITE_FILE), nix);
    let mut t = Table::load(env);
    assert_eq!(t.shown(&IMAGES).mark, Some(Mark::NixOnly));
    assert!(matches!(
        t.choose(&IMAGES, "gimp.desktop"),
        Err(WriteError::Managed(_))
    ));
    assert_eq!(ours(&t), nix);
}

#[test]
fn removed_and_hidden_apps_are_not_offered() {
    let root = tempfile::tempdir().unwrap();
    let env = env(root.path());
    app(root.path(), "scry.desktop", "Scry", "image/png;");
    app(root.path(), "gimp.desktop", "GIMP", "image/png;");
    write(
        &root.path().join("share/applications/handler.desktop"),
        "[Desktop Entry]\nType=Application\nName=Handler\nExec=h\nNoDisplay=true\nMimeType=image/png;\n",
    );
    write(
        &env.xdg.config_home.join("mimeapps.list"),
        "[Removed Associations]\nimage/png=gimp.desktop;\n",
    );
    let t = Table::load(env);
    assert_eq!(t.shown(&IMAGES).candidates, ["scry.desktop"]);
}

#[test]
fn a_choice_made_for_one_type_stays() {
    let root = tempfile::tempdir().unwrap();
    let mut t = system(root.path());
    app(root.path(), "gimp.desktop", "GIMP", "image/gif;text/markdown;");
    write(
        &t.env.xdg.config_home.join(WRITE_FILE),
        "[Default Applications]\nimage/gif=gimp.desktop;\ntext/markdown=gimp.desktop;\n",
    );
    t = Table::load(t.env);
    // a type of its own is not a change of the role
    assert_eq!(t.shown(&IMAGES).mark, Some(Mark::Nix));
    assert!(t.shown(&EDITOR).unpicked);
    t.choose(&IMAGES, "scry.desktop").unwrap();
    t.choose(&IMAGES, "gwenview.desktop").unwrap();
    assert_eq!(t.opens("image/gif"), Some("gimp.desktop"));
    t.choose(&EDITOR, "scribe.desktop").unwrap();
    assert_eq!(t.opens("text/plain"), Some("scribe.desktop"));
    assert_eq!(t.opens("text/markdown"), Some("gimp.desktop"));
    t.reset(&EDITOR).unwrap();
    t.reset(&IMAGES).unwrap();
    assert_eq!(t.opens("text/markdown"), Some("gimp.desktop"));
    assert_eq!(t.opens("image/gif"), Some("gimp.desktop"));
    assert_eq!(t.opens("text/plain"), Some("nvim.desktop"));
}
