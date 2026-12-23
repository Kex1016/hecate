use haiiro_iced::iced::keyboard::{Key, key::Named};

use super::*;

const ENTER: Key = Key::Named(Named::Enter);

fn y() -> Key {
    Key::Character("y".into())
}

/// A CakeOS machine with these files in `/etc/cakeos/gen`.
fn machine(files: &[&str]) -> (Options, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path().join("etc/cakeos/gen");
    std::fs::create_dir_all(&at).unwrap();
    std::fs::write(dir.path().join("etc/os-release"), "ID=nixos\n").unwrap();
    for f in files {
        std::fs::write(at.join(f), "").unwrap();
    }
    let options = Options {
        root: dir.path().to_owned(),
        ..Options::default()
    };
    (options, dir)
}

#[test]
fn y_copies_the_option_and_the_row_says_so() {
    let (mut o, _d) = machine(&["universe.nix"]);
    assert_eq!(o.words("cakeos.timeZone", true), "cakeos.timeZone");
    assert!(o.key("cakeos.timeZone", &y()));
    assert_eq!(o.did, [["copy", "cakeos.timeZone"]]);
    assert_eq!(o.words("cakeos.timeZone", true), "cakeos.timeZone · copied");
    // another row with the same option, and one with another
    assert_eq!(o.words("cakeos.timeZone", false), "cakeos.timeZone");
    assert_eq!(o.words("cakeos.autoLogin", true), "cakeos.autoLogin");
    o.forget();
    assert_eq!(o.words("cakeos.timeZone", true), "cakeos.timeZone");
}

#[test]
fn enter_opens_the_machines_own_file() {
    let (mut o, d) = machine(&["universe-hardware.nix", "universe.nix"]);
    assert!(o.key("cakeos.timeZone", &ENTER));
    let file = d.path().join("etc/cakeos/gen/universe.nix");
    assert_eq!(
        o.did,
        [["hecate-scribe".to_owned(), file.to_string_lossy().into_owned()]]
    );
    assert_eq!(o.words("cakeos.timeZone", true), "cakeos.timeZone");
}

#[test]
fn a_held_enter_opens_one_window() {
    let (mut o, _d) = machine(&["universe.nix"]);
    o.key("cakeos.timeZone", &ENTER);
    o.held = true;
    assert!(o.key("cakeos.timeZone", &ENTER), "still the row's key");
    assert_eq!(o.did.len(), 1);
}

#[test]
fn a_file_that_is_not_there_is_said() {
    let (mut o, _d) = machine(&["universe-hardware.nix"]);
    assert!(o.key("cakeos.timeZone", &ENTER));
    assert!(o.did.is_empty());
    assert_eq!(
        o.words("cakeos.timeZone", true),
        "cakeos.timeZone · its file was not found"
    );
}

#[test]
fn plain_nixos_opens_the_file_nixos_generates() {
    let d = tempfile::tempdir().unwrap();
    assert_eq!(machine_file(d.path()), None);
    std::fs::create_dir_all(d.path().join("etc/nixos")).unwrap();
    let f = d.path().join("etc/nixos/configuration.nix");
    std::fs::write(&f, "").unwrap();
    assert_eq!(machine_file(d.path()), Some(f));
}

#[test]
fn other_keys_are_the_pages() {
    let (mut o, _d) = machine(&["universe.nix"]);
    for key in [Key::Character("x".into()), Key::Named(Named::Space)] {
        assert!(!o.key("cakeos.timeZone", &key));
    }
    assert!(o.did.is_empty());
}

#[test]
fn what_is_read_after_the_pages_names_its_option() {
    let (_, d) = machine(&[]);
    assert_eq!(
        extra_files(d.path(), "cakes"),
        "home-manager.users.cakes.wayland.windowManager.hecate.extraConfigFiles"
    );
    let elsewhere = tempfile::tempdir().unwrap();
    assert_eq!(
        extra_files(elsewhere.path(), "cakes"),
        "wayland.windowManager.hecate.extraConfigFiles"
    );
}

#[test]
fn a_user_name_nix_would_misread_is_quoted() {
    assert_eq!(nix_name("cakes"), "cakes");
    assert_eq!(nix_name("anna-maria"), "anna-maria");
    assert_eq!(nix_name("anna.maria"), "\"anna.maria\"");
    assert_eq!(nix_name("4cakes"), "\"4cakes\"");
}

#[test]
fn a_long_option_is_shown_short_and_copied_whole() {
    let (mut o, _d) = machine(&[]);
    for user in ["cakes", "\"anna.maria\""] {
        let whole = format!("home-manager.users.{user}.wayland.windowManager.hecate.extraConfigFiles");
        assert_eq!(
            o.words(&whole, false),
            "…wayland.windowManager.hecate.extraConfigFiles"
        );
        o.key(&whole, &y());
        assert_eq!(
            o.words(&whole, true),
            "…wayland.windowManager.hecate.extraConfigFiles · copied"
        );
        assert_eq!(o.did.last().unwrap()[1], whole);
    }
    let fits = "home-manager.users.cakes.cakeos.cursor.enable";
    assert_eq!(o.words(fits, false), fits);
}
