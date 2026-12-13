//! Scribe, the whole app, in scenes that match the Scribe boards, for the headless screenshots
//! (`haiiro-iced/harness/shot.sh` drives `--list-pages` / `--page`).
//!
//!   cargo run -p hecate-scribe --example app -- --page find
//!
//! Each scene writes its files under `$TMPDIR/scribe-shots/<page>/` (a fake home with
//! `.config/hecate-satchel/keymap.toml`, an `etc/cakeos/gen/cakeos.nix`, a Home Manager style
//! link into the Nix store when `nix-store --add` works), opens them like the real app and then
//! sends the keys the board shows. Nothing is saved anywhere else.

use std::path::PathBuf;
use std::process::Command;

use haiiro_iced::iced::{Task, keyboard};
use hecate_keys::{KeyCode, parse_sequence};
use hecate_scribe::app::tab::Access;
use hecate_scribe::app::{App, Message, Start, check, run_with};
use hecate_scribe::widget::Input;

const PAGES: [&str; 8] = [
    "normal", "insert", "find", "store", "root", "pad", "keys", "command",
];

const KEYMAP: &str = r#"# Satchel reads yazi's keymap format. Scribe reads [editor] from the same file.

[mgr]
prepend_keymap = [
    { on = "T", run = "shell --orphan kitty", desc = "terminal here" },
    { on = ["g", "w"], run = "cd ~/pictures/wallpapers", desc = "wallpapers" },
    { on = ["g", "c"], run = "cd /etc/cakeos", desc = "the CakeOS source" },
    { on = ["c", "d"], run = "copy dirname", desc = "copy the folder's path" },
    { on = "<C-n>", run = "shell 'dither.sh \"$@\"' --confirm", desc = "dither to haiiro" },
]

[input]
prepend_keymap = [
    { on = "<Esc>", run = "close", desc = "one Esc closes a prompt" },
]

[editor]
modal = true
wrap = false
whitespace = "trailing"
prepend_keymap = [
    { on = "<C-s>", run = "write", desc = "save" },
    { on = ["g", "l"], run = "goto-line", desc = "go to line" },
    { on = "<Space>", run = "find-next", desc = "next match" },
]

[viewer]
prepend_keymap = [
    { on = "D", run = "dither", desc = "the haiiro dither view" },
]
"#;

const CAKEOS_NIX: &str = r#"# Written by the installer. Yours to edit; update-cakeos never touches gen/.
{ lib, pkgs, ... }:
{
    cakeos.desktop = "hecate";
    cakeos.groups = [ "gaming" "creative" "development" "media" ];
    cakeos.hardware = [ "airpods" "vpn" ];
    cakeos.kernel = "cachyos";
    cakeos.primaryUser = "cakes";
    cakeos.autoLogin = false;
    cakeos.timeZone = "Europe/Budapest";
    cakeos.keyboardLayouts = [ "us" "hu" ];

    cakeos.hecate.defaultApps = {
        fileManager = "moe.haiiro.satchel.desktop";
        textEditor = "nvim.desktop";
        imageViewer = "moe.haiiro.scry.desktop";
        videoPlayer = "moe.haiiro.scry.desktop";
        mimeTypes."application/x-shellscript" = "moe.haiiro.scribe.desktop";
    };

    cakeos.affinity.enable = true;
    networking.hostName = "universe";
    boot.loader.grub.devices = [ "/dev/disk/by-id/nvme-WD_BLACK_SN850X_2TB" ];
}
"#;

const CONFIG_TOML: &str = r#"# hecate's config. Home Manager writes this file from the Nix options.
[idle]
lock = 300
screenOff = 420
suspend = 1800
lockedScreenOff = 30

[lock]
beforeSleep = true

[clipboard]
max = 200
days = 7
paste = false
ignore = ["org.keepassxc.KeePassXC", "com.bitwarden.desktop"]
"#;

const EDITORCONFIG: &str = "root = true\n\n[*]\nindent_style = space\nindent_size = 4\n";

struct Files {
    keymap: PathBuf,
    cakeos: PathBuf,
    config: PathBuf,
}

/// The fake home of one scene. `HOME` and `XDG_CONFIG_HOME` point into it.
fn files(page: &str) -> Files {
    let root = std::env::temp_dir().join("scribe-shots").join(page);
    let _ = std::fs::remove_dir_all(&root);
    let home = root.join("home/cakes");
    let config = home.join(".config");
    let satchel = config.join("hecate-satchel");
    std::fs::create_dir_all(&satchel).unwrap();
    std::fs::write(config.join(".editorconfig"), EDITORCONFIG).unwrap();
    let keymap = satchel.join("keymap.toml");
    std::fs::write(&keymap, KEYMAP).unwrap();
    let gen_dir = root.join("etc/cakeos/gen");
    std::fs::create_dir_all(&gen_dir).unwrap();
    let cakeos = gen_dir.join("cakeos.nix");
    std::fs::write(&cakeos, CAKEOS_NIX).unwrap();
    // The Nix store bar wants the file to be a link into the store through Home Manager's
    // files: `~/.config/hecate/config.toml` -> `<x>-home-manager-files/.config/hecate/config.toml`
    // -> `/nix/store/<hash>-hm_config.toml`. Without nix it is a plain file.
    let hecate = config.join("hecate");
    std::fs::create_dir_all(&hecate).unwrap();
    let cfg = hecate.join("config.toml");
    let plain = root.join("hm_config.toml");
    std::fs::write(&plain, CONFIG_TOML).unwrap();
    let stored = Command::new("nix-store")
        .arg("--add")
        .arg(&plain)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()));
    match stored {
        Some(s) => {
            let hm = root.join("abcd-home-manager-files/.config/hecate");
            std::fs::create_dir_all(&hm).unwrap();
            std::os::unix::fs::symlink(&s, hm.join("config.toml")).unwrap();
            std::os::unix::fs::symlink(hm.join("config.toml"), &cfg).unwrap();
        }
        None => {
            eprintln!("nix-store --add failed: config.toml is a plain file");
            std::fs::copy(&plain, &cfg).unwrap();
        }
    }
    // SAFETY: before any thread starts.
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::set_var("XDG_CONFIG_HOME", &config);
        std::env::set_var("SCRIBE_CAKEOS_SOURCE", root.join("etc/cakeos"));
    }
    let _ = std::env::set_current_dir(&home);
    Files {
        keymap,
        cakeos,
        config: cfg,
    }
}

/// Keys for the editor, in the keymap's notation (`"24G"`, `"<Esc>"`).
fn press(app: &mut App, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        let text = match k.code {
            KeyCode::Char(c) if !k.mods.ctrl && !k.mods.alt => Some(c.to_string()),
            _ => None,
        };
        let _ = app.update(Message::Scribe(Input::Key { key: k, text }));
    }
}

/// The cursor to a 1-based line and column (Scribe has no counts: digits switch tabs).
fn goto(app: &mut App, line: usize, col: usize) {
    app.tab_mut().editor.goto(line - 1, col - 1);
}

/// Text typed into the editor in insert mode.
fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        let _ = app.update(Message::Scribe(Input::Text(c.to_string())));
    }
}

/// Keys the editor leaves to the app (the prompt line), as iced sends them.
fn line_char(app: &mut App, c: char, mods: keyboard::Modifiers) {
    let s = c.to_string();
    let _ = app.update(Message::Key {
        key: keyboard::Key::Character(s.clone().into()),
        modified: keyboard::Key::Character(s.clone().into()),
        mods,
        text: (!mods.control() && !mods.alt()).then_some(s),
        repeat: false,
    });
}

fn line_text(app: &mut App, text: &str) {
    for c in text.chars() {
        line_char(app, c, keyboard::Modifiers::empty());
    }
}

fn line_named(app: &mut App, n: keyboard::key::Named) {
    let _ = app.update(Message::Key {
        key: keyboard::Key::Named(n),
        modified: keyboard::Key::Named(n),
        mods: keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    });
}

/// A save, and its check run here rather than on a thread so the shot has it.
fn save(app: &mut App) {
    let i = app.active;
    let _ = app.write(i, None, false);
    let t = &app.tabs[i];
    let status = t.editor.status();
    if let Some(kind) = check::kind_for(t.path.as_deref(), &status.syntax, &app.config) {
        let report = check::check(kind, &t.editor.text());
        let (id, rev) = (t.id, t.editor.document().rev());
        app.checked(id, rev, report);
    }
}

fn root_only(app: &mut App, i: usize) {
    app.tabs[i].access = Access::RootOnly {
        owner: "root".into(),
        mode: Some(0o644),
    };
}

fn scene(page: &str) -> (App, Task<Message>) {
    let f = files(page);
    let start = Start {
        files: vec![(f.keymap, None), (f.cakeos, None), (f.config, None)],
    };
    let (mut app, task) = App::new(start);
    root_only(&mut app, 1);
    match page {
        "insert" => {
            goto(&mut app, 24, 1);
            press(&mut app, "o");
            type_text(&mut app, "{ on = \"<C-f>\", run = \"find, desc = \"find\" },");
            press(&mut app, "<Esc>");
            save(&mut app);
            press(&mut app, "j");
            press(&mut app, "A");
            type_text(&mut app, " ");
            press(&mut app, "<BackSpace>");
        }
        "find" => {
            app.active = 1;
            press(&mut app, "/");
            line_text(&mut app, "moe\\.haiiro\\.(\\w+)");
            line_named(&mut app, keyboard::key::Named::Tab);
            line_text(&mut app, "hecate-$1");
            line_named(&mut app, keyboard::key::Named::Enter);
            // Undo that first replacement: the board shows the question before anything changed.
            line_char(&mut app, 'u', keyboard::Modifiers::empty());
        }
        "store" => {
            app.active = 2;
            goto(&mut app, 3, 1);
        }
        "root" => {
            goto(&mut app, 19, 8);
            press(&mut app, "xxxxi");
            type_text(&mut app, "tru");
            press(&mut app, "<Esc>");
            app.active = 1;
            goto(&mut app, 7, 22);
            press(&mut app, "xxxxxxxi");
            type_text(&mut app, "default");
            press(&mut app, "<Esc>");
            let _ = app.update(Message::CloseRequested);
        }
        "pad" => {
            // as the shell's pad route sends it
            use haiiro_iced::pad::{Cmd, Kind, route::Routed};
            let _ = app.update(Message::Route(Routed::On(Kind::One)));
            app.active = 2;
            app.tabs.remove(1);
            app.active = 1;
            let _ = app.update(Message::Route(Routed::Cmd(Cmd::Menu)));
            line_text(&mut app, "lock");
            line_named(&mut app, keyboard::key::Named::Enter);
            press(&mut app, "gg");
            let _ = app.update(Message::Route(Routed::Cmd(Cmd::X)));
        }
        "keys" => {
            press(&mut app, "<F1>");
        }
        "command" => {
            press(&mut app, ":");
            line_text(&mut app, "w ~/.config/hecate-satchel/keymap.toml.bak");
        }
        _ => goto(&mut app, 9, 5),
    }
    app.notice = None;
    (app, task)
}

fn main() -> haiiro_iced::iced::Result {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--list-pages") {
        for p in PAGES {
            println!("{p}");
        }
        return Ok(());
    }
    let page = args
        .iter()
        .position(|a| a == "--page")
        .and_then(|i| args.get(i + 1))
        .cloned()
        .unwrap_or_else(|| "normal".into());
    // The scene is built once (its files are written then); boot hands out that app.
    let built = std::cell::RefCell::new(Some(scene(&page)));
    run_with(move || built.borrow_mut().take().expect("booted once"))
}
