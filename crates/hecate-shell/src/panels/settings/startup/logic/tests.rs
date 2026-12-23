use super::*;
use crate::panels::settings::defaults::entries::apps;
use crate::panels::settings::defaults::entries::testing::{env, from_nix, write};

const NM: &str = "[Desktop Entry]\nType=Application\nName=Network\nExec=nm-applet --indicator %U\n";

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
    let env = env(t.path());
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
    let env = env(t.path());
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
    let env = env(t.path());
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
    let env = env(t.path());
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
    let env = env(t.path());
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

    let program = t.path().join("bin/there");
    write(&program, "");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    system(&env, "there.desktop", &entry("TryExec=there"));
    assert_eq!(one(&env).id, "there.desktop");
}

#[test]
fn a_file_masked_with_dev_null_is_off() {
    let t = tempfile::tempdir().unwrap();
    let env = env(t.path());
    system(&env, "nm.desktop", NM);
    std::fs::create_dir_all(mine(&env, "x").parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("/dev/null", mine(&env, "nm.desktop")).unwrap();
    assert!(!one(&env).on);
}

#[test]
fn an_added_app_can_be_turned_off_and_removed() {
    let t = tempfile::tempdir().unwrap();
    let env = env(t.path());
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
    let text = std::fs::read_to_string(mine(&env, "notes.desktop")).unwrap();
    assert!(text.contains("[Desktop Action new]"), "{text}");
    assert!(matches(&env, &installed, &list(&env), "note", 8).is_empty());

    set_on(&env, "notes.desktop", false).unwrap();
    assert!(!one(&env).on);
    set_on(&env, "notes.desktop", true).unwrap();
    assert!(one(&env).on);
    remove(&env, "notes.desktop").unwrap();
    assert_eq!(list(&env), []);
}
