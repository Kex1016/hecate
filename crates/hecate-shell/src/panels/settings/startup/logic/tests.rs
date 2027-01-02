use super::*;
use crate::panels::settings::defaults::entries::apps;
use crate::panels::settings::defaults::entries::testing::{env, from_nix, program, write};

const NM: &str = "[Desktop Entry]\nType=Application\nName=Network\nExec=nm-applet --indicator %U\n";

/// The pretend system with the programs the tests' entries name.
fn pretend(root: &Path) -> Env {
    for name in ["nm-applet", "notes", "n", "l"] {
        program(root, name);
    }
    env(root)
}

fn system(env: &Env, id: &str, text: &str) {
    // /etc/xdg on NixOS is links into the store
    from_nix(env, &env.xdg.config_dirs[0].join("autostart").join(id), text);
}

fn mine(env: &Env, id: &str) -> PathBuf {
    env.xdg.config_home.join("autostart").join(id)
}

fn one(env: &Env) -> Item {
    let mut all = list(env);
    assert_eq!(all.len(), 1, "{all:?}");
    all.remove(0)
}

fn state(env: &Env) -> (bool, Option<Mark>, bool) {
    let i = one(env);
    (i.on, i.mark, i.resettable)
}

#[test]
fn a_system_entry_goes_off_on_and_back() {
    let t = tempfile::tempdir().unwrap();
    let env = pretend(t.path());
    system(&env, "nm.desktop", NM);
    assert_eq!(state(&env), (true, Some(Mark::Nix), false));
    assert_eq!(one(&env).command, "nm-applet --indicator");

    set_on(&env, "nm.desktop", false).unwrap();
    assert_eq!(state(&env), (false, Some(Mark::Yours), true));
    assert_eq!(one(&env).name, "Network");
    let text = std::fs::read_to_string(mine(&env, "nm.desktop")).unwrap();
    assert!(text.contains("Hidden=true"), "{text}");
    assert!(!text.contains("Exec"), "systemd needs none: {text}");

    set_on(&env, "nm.desktop", true).unwrap();
    assert_eq!(state(&env), (true, Some(Mark::Nix), false));
    assert!(!mine(&env, "nm.desktop").exists());

    set_on(&env, "nm.desktop", false).unwrap();
    reset(&env, "nm.desktop").unwrap();
    assert_eq!(state(&env), (true, Some(Mark::Nix), false));
}

#[test]
fn an_entry_the_system_ships_off_can_be_turned_on() {
    let t = tempfile::tempdir().unwrap();
    let env = pretend(t.path());
    system(&env, "nm.desktop", &format!("{NM}Hidden=true\n"));
    assert_eq!(state(&env), (false, Some(Mark::Nix), false));
    set_on(&env, "nm.desktop", true).unwrap();
    assert_eq!(state(&env), (true, Some(Mark::Yours), true));
    reset(&env, "nm.desktop").unwrap();
    assert_eq!(state(&env), (false, Some(Mark::Nix), false));
}

#[test]
fn your_own_file_keeps_its_lines_and_is_never_deleted_by_a_toggle() {
    let t = tempfile::tempdir().unwrap();
    let env = pretend(t.path());
    system(&env, "nm.desktop", NM);
    write(
        &mine(&env, "nm.desktop"),
        "# keep me\n[Desktop Entry]\nType=Application\nName=Mine\nExec=nm-applet --mine\n",
    );
    set_on(&env, "nm.desktop", false).unwrap();
    assert!(!one(&env).on);
    assert!(!one(&env).resettable);
    reset(&env, "nm.desktop").unwrap();
    remove(&env, "nm.desktop").unwrap();
    set_on(&env, "nm.desktop", true).unwrap();
    let text = std::fs::read_to_string(mine(&env, "nm.desktop")).unwrap();
    assert!(text.starts_with("# keep me\n"), "{text}");
    assert!(text.contains("nm-applet --mine"), "{text}");
    assert!(!text.contains("Hidden"), "{text}");
    assert_eq!(one(&env).origin, Origin::Own);
}

#[test]
fn home_managers_files_are_left_alone() {
    let t = tempfile::tempdir().unwrap();
    let env = pretend(t.path());
    system(&env, "nm.desktop", NM);
    let hidden = "[Desktop Entry]\nHidden=true\n";
    from_nix(&env, &mine(&env, "nm.desktop"), hidden);
    assert_eq!(state(&env), (false, Some(Mark::NixOnly), false));
    assert_eq!(one(&env).origin, Origin::Nix);
    assert!(matches!(
        set_on(&env, "nm.desktop", true),
        Err(WriteError::Managed(_))
    ));
    assert!(matches!(reset(&env, "nm.desktop"), Err(WriteError::Managed(_))));
    remove(&env, "nm.desktop").unwrap();
    assert_eq!(std::fs::read_to_string(mine(&env, "nm.desktop")).unwrap(), hidden);
}

#[test]
fn what_systemd_would_not_start_is_not_listed() {
    let t = tempfile::tempdir().unwrap();
    let env = pretend(t.path());
    let entry = |extra: &str| format!("{NM}{extra}\n");
    system(&env, "gnome.desktop", &entry("OnlyShowIn=GNOME;"));
    system(&env, "skip.desktop", &entry("X-systemd-skip=true"));
    system(&env, "missing.desktop", &entry("TryExec=not-installed"));
    system(
        &env,
        "link.desktop",
        "[Desktop Entry]\nType=Link\nName=L\nExec=l\n",
    );
    write(&mine(&env, "stray.desktop"), "[Desktop Entry]\nHidden=true\n");
    write(&mine(&env, "notes.txt"), NM);
    assert_eq!(list(&env), []);

    program(t.path(), "there");
    system(&env, "there.desktop", &entry("TryExec=there"));
    assert_eq!(one(&env).id, "there.desktop");
}

#[test]
fn only_a_file_systemd_reads_stands_in() {
    let t = tempfile::tempdir().unwrap();
    let env = pretend(t.path());
    system(&env, "nm.desktop", NM);
    std::fs::create_dir_all(mine(&env, "x").parent().unwrap()).unwrap();
    // skipped by systemd: the system's entry still starts
    for target in ["/dev/null", "/nowhere"] {
        std::os::unix::fs::symlink(target, mine(&env, "nm.desktop")).unwrap();
        assert!(one(&env).on, "{target}");
        set_on(&env, "nm.desktop", false).unwrap();
        assert!(!one(&env).on, "{target}");
        assert!(mine(&env, "nm.desktop").symlink_metadata().unwrap().is_file());
        std::fs::remove_file(mine(&env, "nm.desktop")).unwrap();
    }
    // an empty file does turn it off
    write(&mine(&env, "nm.desktop"), "");
    assert!(!one(&env).on);
}

/// An app as a profile holds it: a link into the store, under a data directory that isn't.
fn installed(t: &Path, env: &Env, version: &str) -> PathBuf {
    let real = env.store.join(version).join("notes.desktop");
    let bin = env.store.join(version).join("notes");
    write(&bin, "");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    write(
        &real,
        &format!(
            "[Desktop Entry]\nType=Application\nName=Notes\nExec={} %F\n",
            bin.display()
        ),
    );
    let profile = t.join("share/applications/notes.desktop");
    std::fs::create_dir_all(profile.parent().unwrap()).unwrap();
    let _ = std::fs::remove_file(&profile);
    std::os::unix::fs::symlink(real, &profile).unwrap();
    profile
}

#[test]
fn an_added_app_follows_updates_and_says_when_it_is_gone() {
    let t = tempfile::tempdir().unwrap();
    let env = pretend(t.path());
    let profile = installed(t.path(), &env, "v1");
    add(&env, &apps(&env)[0]).unwrap();
    assert_eq!(std::fs::read_link(mine(&env, "notes.desktop")).unwrap(), profile);
    assert_eq!((one(&env).on, one(&env).origin), (true, Origin::Added));

    // a rebuild, and the old version collected
    installed(t.path(), &env, "v2");
    std::fs::remove_dir_all(env.store.join("v1")).unwrap();
    assert!(one(&env).on);
    assert!(one(&env).command.contains("v2"), "{}", one(&env).command);

    set_on(&env, "notes.desktop", false).unwrap();
    assert_eq!((one(&env).on, one(&env).origin), (false, Origin::Added));
    set_on(&env, "notes.desktop", true).unwrap();
    assert!(one(&env).on);
    // the profile's own link was never touched
    assert!(profile.symlink_metadata().unwrap().is_symlink());

    std::fs::remove_file(&profile).unwrap();
    let gone = one(&env);
    assert_eq!((gone.on, gone.stuck), (false, Some(Stuck::Gone)));
    remove(&env, "notes.desktop").unwrap();
    assert_eq!(list(&env), []);
}

#[test]
fn an_entry_whose_program_is_gone_does_not_start() {
    let t = tempfile::tempdir().unwrap();
    let env = pretend(t.path());
    write(
        &mine(&env, "old.desktop"),
        "[Desktop Entry]\nType=Application\nName=Old\nExec=/nix/store/gone/bin/old\n",
    );
    assert_eq!((one(&env).on, one(&env).stuck), (false, Some(Stuck::NoProgram)));
}

#[test]
fn a_shipped_off_entry_naming_the_store_is_left_off() {
    let t = tempfile::tempdir().unwrap();
    let env = pretend(t.path());
    let bin = env.store.join("x/nm");
    write(&bin, "");
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    system(
        &env,
        "nm.desktop",
        &format!(
            "[Desktop Entry]\nType=Application\nName=N\nExec={}\nHidden=true\n",
            bin.display()
        ),
    );
    assert_eq!(one(&env).stuck, Some(Stuck::ShippedOff));
    assert!(set_on(&env, "nm.desktop", true).is_err());
    assert!(!mine(&env, "nm.desktop").exists());
}

#[test]
fn a_file_of_your_own_is_not_replaced_by_adding() {
    let t = tempfile::tempdir().unwrap();
    let env = pretend(t.path());
    write(
        &t.path().join("share/applications/notes.desktop"),
        "[Desktop Entry]\nType=Application\nName=Notes\nExec=notes\n",
    );
    let own = "[Desktop Entry]\nType=Application\nName=Mine\nExec=notes --mine\nOnlyShowIn=KDE;\n";
    write(&mine(&env, "notes.desktop"), own);
    assert_eq!(list(&env), []);
    let installed = apps(&env);
    assert!(matches(&env, &installed, &[], "notes", 8).is_empty());
    assert!(add(&env, &installed[0]).is_err());
    remove(&env, "notes.desktop").unwrap();
    assert_eq!(std::fs::read_to_string(mine(&env, "notes.desktop")).unwrap(), own);
}

#[test]
fn an_added_app_can_be_turned_off_and_removed() {
    let t = tempfile::tempdir().unwrap();
    let env = pretend(t.path());
    write(
        &t.path().join("share/applications/notes.desktop"),
        "[Desktop Entry]\nType=Application\nName=Notes\nExec=notes %F\n\n[Desktop Action new]\nName=New\n",
    );
    write(
        &t.path().join("share/applications/top.desktop"),
        "[Desktop Entry]\nType=Application\nName=Notes in a terminal\nExec=n\nTerminal=true\n",
    );
    let installed = apps(&env);
    let found = matches(&env, &installed, &list(&env), " note ", 8);
    let ids: Vec<&str> = found.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["notes.desktop"]);
    assert!(matches(&env, &installed, &[], "", 8).is_empty());

    add(&env, found[0]).unwrap();
    let item = one(&env);
    assert_eq!((item.on, item.origin, item.mark), (true, Origin::Added, None));
    let link = std::fs::read_link(mine(&env, "notes.desktop")).unwrap();
    assert_eq!(link, t.path().join("share/applications/notes.desktop"));
    assert!(matches(&env, &installed, &list(&env), "note", 8).is_empty());

    set_on(&env, "notes.desktop", false).unwrap();
    assert!(!one(&env).on);
    set_on(&env, "notes.desktop", true).unwrap();
    assert!(one(&env).on);
    remove(&env, "notes.desktop").unwrap();
    assert_eq!(list(&env), []);
}

/// A link to an app under another name isn't one the page made: off goes beside the app, not in it.
#[test]
fn turning_off_your_own_link_leaves_the_app_alone() {
    let t = tempfile::tempdir().unwrap();
    let env = pretend(t.path());
    let app = env.xdg.data_home.join("applications/org.notes.desktop");
    let text = "[Desktop Entry]\nType=Application\nName=Notes\nExec=notes\n";
    write(&app, text);
    let path = mine(&env, "notes.desktop");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&app, &path).unwrap();
    assert!(one(&env).on);

    set_on(&env, "notes.desktop", false).unwrap();
    assert!(!one(&env).on);
    assert_eq!(std::fs::read_to_string(&app).unwrap(), text, "the app's own file");

    set_on(&env, "notes.desktop", true).unwrap();
    assert!(one(&env).on);
    assert_eq!(std::fs::read_link(&path).unwrap(), app, "the link is back");
}
