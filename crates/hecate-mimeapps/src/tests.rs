use std::os::unix::fs::symlink;

use super::*;

fn env_of<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
    move |k| {
        pairs
            .iter()
            .find(|(key, _)| *key == k)
            .map(|(_, v)| OsString::from(v))
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn cascade_order() {
    let env = env_of(&[
        ("HOME", "/r/home"),
        ("XDG_CURRENT_DESKTOP", "GNOME:KDE"),
        ("XDG_CONFIG_DIRS", "/etc/xdg"),
        ("XDG_DATA_DIRS", "/usr/share"),
    ]);
    let names: Vec<String> = XdgDirs::from_env(&env)
        .cascade(&env)
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    assert_eq!(names[0], "/r/home/.config/hecate-mimeapps.list");
    assert_eq!(names[1], "/r/home/.config/gnome-mimeapps.list");
    assert_eq!(names[2], "/r/home/.config/kde-mimeapps.list");
    assert_eq!(names[3], "/r/home/.config/mimeapps.list");
    assert_eq!(names[4], "/etc/xdg/hecate-mimeapps.list");
    assert!(names.contains(&"/r/home/.local/share/applications/mimeapps.list".to_string()));
    assert_eq!(names.last().unwrap(), "/usr/share/applications/mimeapps.list");
}

#[test]
fn empty_and_relative_directories_are_ignored() {
    let env = env_of(&[
        ("HOME", "/h"),
        ("XDG_CONFIG_HOME", "rel"),
        ("XDG_DATA_HOME", ""),
        ("XDG_CONFIG_DIRS", ":also/rel:/abs"),
    ]);
    let dirs = XdgDirs::from_env(&env);
    assert_eq!(dirs.config_home, Path::new("/h/.config"));
    assert_eq!(dirs.data_home, Path::new("/h/.local/share"));
    assert_eq!(dirs.config_dirs, [Path::new("/abs")]);
    assert_eq!(
        dirs.data_dirs,
        [Path::new("/usr/local/share"), Path::new("/usr/share")]
    );
}

#[test]
fn configured_takes_defaults_first_and_leaves_removed_out() {
    let file = |text: &str| MimeAppsFile::parse(Path::new("f"), text);
    let files = [
        file("[Added Associations]\nimage/png=c.desktop;\n[Removed Associations]\nimage/png=b.desktop;\n"),
        file("[Default Applications]\nimage/png=a.desktop;b.desktop;\n"),
    ];
    assert_eq!(configured(&files, "image/png"), ["a.desktop", "c.desktop"]);
    assert!(configured(&files, "text/plain").is_empty());
}

#[test]
fn only_regular_files_are_read() {
    let t = tempfile::tempdir().unwrap();
    assert!(MimeAppsFile::read(t.path()).is_none(), "a folder");
    assert!(MimeAppsFile::read(&t.path().join("nothing")).is_none());
    let big = t.path().join("big");
    std::fs::write(&big, vec![b'#'; MAX_BYTES as usize + 1]).unwrap();
    assert!(MimeAppsFile::read(&big).is_none());
}

#[test]
fn writer_round_trip() {
    let t = tempfile::tempdir().unwrap();
    let w = Writer::new(t.path());
    assert_eq!(w.path(), t.path().join("hecate-mimeapps.list"));

    w.set_default("image/png", "scry.desktop").unwrap();
    w.set_default("image/png", "gimp.desktop").unwrap();
    w.set_default("image/png", "scry.desktop").unwrap();
    w.add_association("image/png", "mixer.desktop").unwrap();
    w.add_association("image/png", "mixer.desktop").unwrap();
    w.remove_association("image/png", "gwenview.desktop").unwrap();

    let text = read(w.path());
    assert!(
        text.contains("[Default Applications]\nimage/png=scry.desktop;gimp.desktop;\n"),
        "{text}"
    );
    assert!(
        text.contains("[Added Associations]\nimage/png=mixer.desktop;\n"),
        "{text}"
    );
    assert!(
        text.contains("[Removed Associations]\nimage/png=gwenview.desktop;\n"),
        "{text}"
    );

    // Making a removed app the default un-removes it.
    w.set_default("image/png", "gwenview.desktop").unwrap();
    let text = read(w.path());
    assert!(!text.contains("[Removed Associations]\nimage/png"), "{text}");
}

#[test]
fn one_edit_sets_and_clears_several_types() {
    let t = tempfile::tempdir().unwrap();
    let w = Writer::new(t.path());
    std::fs::write(
        w.path(),
        "# mine\n[Default Applications]\nx/y=z.desktop;\nimage/png=a.desktop;\n[Other]\na=b\n",
    )
    .unwrap();
    w.edit(|c| {
        c.clear_default("image/png");
        c.set_default("image/jpeg", "scry.desktop")
    })
    .unwrap();
    let text = read(w.path());
    assert!(text.starts_with("# mine\n"), "{text}");
    assert!(text.contains("x/y=z.desktop;"), "{text}");
    assert!(text.contains("[Other]\na=b"), "{text}");
    assert!(text.contains("image/jpeg=scry.desktop;"), "{text}");
    assert!(!text.contains("image/png"), "{text}");
}

#[test]
fn clearing_a_default_from_an_empty_file_adds_nothing() {
    let t = tempfile::tempdir().unwrap();
    let w = Writer::new(t.path());
    w.edit(|c| {
        c.clear_default("image/png");
        Ok(())
    })
    .unwrap();
    assert_eq!(read(w.path()), "");
}

#[test]
fn a_first_default_adds_only_its_group() {
    let t = tempfile::tempdir().unwrap();
    let w = Writer::new(t.path());
    w.set_default("application/pdf", "okular.desktop").unwrap();
    assert_eq!(
        read(w.path()),
        "[Default Applications]\napplication/pdf=okular.desktop;\n"
    );
}

#[test]
fn a_bad_type_or_id_writes_nothing() {
    let t = tempfile::tempdir().unwrap();
    let w = Writer::new(t.path());
    for (mime, id) in [
        ("", "a.desktop"),
        ("a\nb", "a.desktop"),
        ("a=b", "a.desktop"),
        ("[x]", "a.desktop"),
        ("image/png", ""),
        ("image/png", "x;y"),
        ("image/png", "x\ny"),
    ] {
        assert!(
            matches!(w.set_default(mime, id), Err(WriteError::Invalid)),
            "{mime:?} {id:?}"
        );
    }
    assert!(!w.path().exists());
}

#[test]
fn a_missing_config_dir_is_created_by_the_write() {
    let t = tempfile::tempdir().unwrap();
    let w = Writer::new(&t.path().join("a/b"));
    w.add_association("a/b", "c.desktop").unwrap();
    assert!(w.path().exists());
}

#[test]
fn a_link_is_written_through() {
    let t = tempfile::tempdir().unwrap();
    let dotfiles = t.path().join("dotfiles");
    let config = t.path().join("config");
    std::fs::create_dir_all(&dotfiles).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(dotfiles.join("list"), "").unwrap();
    symlink(dotfiles.join("list"), config.join(WRITE_FILE)).unwrap();
    let w = Writer::new(&config).store(&t.path().join("store"));
    w.set_default("image/png", "scry.desktop").unwrap();
    assert!(read(&dotfiles.join("list")).contains("image/png=scry.desktop;"));
    assert!(config.join(WRITE_FILE).is_symlink());
}

#[test]
fn a_link_into_the_store_is_left_alone() {
    let t = tempfile::tempdir().unwrap();
    let store = t.path().join("store");
    let config = t.path().join("config");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(store.join("list"), "# nix\n").unwrap();
    symlink(store.join("list"), config.join(WRITE_FILE)).unwrap();
    let w = Writer::new(&config).store(&store);
    assert!(w.managed());
    assert!(matches!(
        w.set_default("image/png", "scry.desktop"),
        Err(WriteError::Managed(_))
    ));
    assert_eq!(read(&store.join("list")), "# nix\n");
    assert!(config.join(WRITE_FILE).is_symlink());
}
