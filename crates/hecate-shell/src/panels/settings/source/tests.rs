use serde_json::json;

use super::{Mark, Nix};

/// A home with `config.toml` in a pretend store, as Home Manager links it, and `shell.toml`
/// beside the link.
struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new(config: &str) -> Home {
        let dir = tempfile::tempdir().unwrap();
        let home = Home { dir };
        std::fs::create_dir_all(home.store()).unwrap();
        std::fs::create_dir_all(home.hecate()).unwrap();
        std::fs::write(home.store().join("config.toml"), config).unwrap();
        std::os::unix::fs::symlink(
            home.store().join("config.toml"),
            home.hecate().join("config.toml"),
        )
        .unwrap();
        home
    }

    fn store(&self) -> std::path::PathBuf {
        self.dir.path().canonicalize().unwrap().join("store")
    }

    fn hecate(&self) -> std::path::PathBuf {
        self.dir.path().canonicalize().unwrap().join("hecate")
    }

    fn read(&self) -> Nix {
        Nix::read_from(
            &self.hecate().join("config.toml"),
            &self.hecate().join("shell.toml"),
            &self.store(),
        )
    }
}

#[test]
fn what_nix_sets_is_marked_and_the_pages_own_file_is_not_read() {
    let home = Home::new("");
    let shell = home.hecate().join("shell.toml");
    std::fs::write(&shell, "[keyboard]\nrepeat_delay = 250\n").unwrap();
    std::fs::write(
        home.store().join("config.toml"),
        format!(
            "include = [{shell:?}]\n[keyboard]\nrepeat_rate = 30\n[input.\"type:pointer\"]\npointer_speed = 1.0\n"
        ),
    )
    .unwrap();
    let nix = home.read();

    assert_eq!(nix.value("keyboard.repeat_rate"), Some(&json!(30)));
    assert_eq!(nix.value("keyboard.repeat_delay"), None);
    assert_eq!(nix.mark("keyboard.repeat_delay", Some(&json!(250))), None);
    assert_eq!(nix.mark("keyboard.repeat_rate", None), Some(Mark::Nix));
    assert_eq!(
        nix.mark("keyboard.repeat_rate", Some(&json!(30))),
        Some(Mark::Nix)
    );
    assert_eq!(
        nix.mark("keyboard.repeat_rate", Some(&json!(40))),
        Some(Mark::Yours)
    );
    // 1 as a page writes it is the 1.0 of the file
    let speed = "input.type:pointer.pointer_speed";
    assert_eq!(nix.mark(speed, Some(&json!(1))), Some(Mark::Nix));
}

#[test]
fn a_hand_written_file_is_not_nix() {
    let home = Home::new("");
    let hand = home.hecate().join("mine.toml");
    std::fs::write(&hand, "[cursor]\nsize = 48\n").unwrap();
    std::fs::write(
        home.store().join("config.toml"),
        format!("include = [{hand:?}]\n[keyboard]\nnumlock = true\n"),
    )
    .unwrap();
    let nix = home.read();

    assert_eq!(nix.value("cursor.size"), None);
    assert_eq!(nix.mark("keyboard.numlock", None), Some(Mark::Nix));

    // and a main config that is no store link sets nothing for Nix
    std::fs::remove_file(home.hecate().join("config.toml")).unwrap();
    std::fs::write(home.hecate().join("config.toml"), "[cursor]\nsize = 48\n").unwrap();
    assert_eq!(home.read().value("cursor.size"), None);
}

#[test]
fn a_file_read_after_the_pages_own_can_only_be_changed_in_nix() {
    let home = Home::new("");
    let shell = home.hecate().join("shell.toml");
    let extra = home.store().join("extra.toml");
    std::fs::write(&extra, "[cursor]\nsize = 32\n").unwrap();
    std::fs::write(
        home.store().join("config.toml"),
        format!("include = [{shell:?}, {extra:?}]\n[cursor]\nsize = 24\n"),
    )
    .unwrap();
    let nix = home.read();

    assert_eq!(nix.value("cursor.size"), Some(&json!(32)));
    assert_eq!(nix.mark("cursor.size", Some(&json!(48))), Some(Mark::NixOnly));
}

#[test]
fn a_merged_value_takes_the_mark_of_the_first_key_nix_sets() {
    let home = Home::new("[input.\"*\"]\nnatural_scroll = true\n");
    let nix = home.read();
    let keys = ["input.type:touchpad.natural_scroll", "input.*.natural_scroll"];
    assert_eq!(nix.mark_first(&keys, None), Some(Mark::Nix));
    assert_eq!(nix.mark_first(&keys, Some(&json!(false))), Some(Mark::Yours));
}

#[test]
fn a_json_file_is_read_as_hecate_reads_it() {
    let home = Home::new("");
    let shell = home.hecate().join("shell.toml");
    let extra = home.store().join("extra.json");
    std::fs::write(&extra, r#"{ "cursor": { "size": 32 } }"#).unwrap();
    std::fs::write(
        home.store().join("config.toml"),
        format!("include = [{shell:?}, {extra:?}]\n"),
    )
    .unwrap();
    assert_eq!(home.read().mark("cursor.size", None), Some(Mark::NixOnly));
}

#[test]
fn a_bind_set_twice_is_the_later_one_whole() {
    // The tables hecate treats so: `BIND_TABLES` in its config/load.rs.
    for (table, key) in [
        ("binds", "Mod+V"),
        ("shell_binds", "Mod+V"),
        ("mouse_binds", "Mod+BTN_LEFT"),
        ("gesture_binds", "swipe:4:up"),
        ("hot_corners", "top_left"),
    ] {
        let home = Home::new("");
        let extra = home.store().join("extra.toml");
        std::fs::write(&extra, format!("[{table}]\n\"{key}\" = {{ workspace = 3 }}\n")).unwrap();
        std::fs::write(
            home.store().join("config.toml"),
            format!(
                "include = [{extra:?}]\n[{table}]\n\"{key}\" = {{ spawn = [\"kitty\"] }}\nother = \"close\"\n"
            ),
        )
        .unwrap();
        let nix = home.read();

        assert_eq!(
            nix.value(&format!("{table}.{key}")),
            Some(&json!({ "workspace": 3 }))
        );
        assert_eq!(nix.value(&format!("{table}.other")), Some(&json!("close")));
    }
}
