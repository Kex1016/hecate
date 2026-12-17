use std::sync::Arc;

use super::*;
use crate::config::Config;
use crate::core::panel::Panel;

fn ctx(mode: &str) -> Ctx {
    let mut c = Config::default();
    c.background.mode = mode.into();
    c.background.wallpaper_path = "/w/main.png".into();
    c.background.monitor_wallpapers = vec![serde_json::json!({ "monitor": "DP-2", "path": "/w/two.png" })];
    let mut ctx = Ctx::new(Arc::new(c));
    ctx.outputs = ["DP-1".to_owned(), "DP-2".to_owned()].into();
    ctx
}

#[test]
fn opens_only_in_wallpaper_mode() {
    let mut w = Wallpapers::default();
    let _ = w.shortcut("wallpaperSelectorToggle", true, &ctx("blobs"));
    assert!(!w.open);
    assert!(w.surfaces(&ctx("blobs")).is_empty());
    let _ = w.shortcut("wallpaperSelectorToggle", true, &ctx("wallpaper"));
    assert!(w.open);
    assert_eq!(w.surfaces(&ctx("wallpaper")).len(), 1);
    let _ = w.update(Message::Key(Key::Named(Named::Escape)), &ctx("wallpaper"));
    assert!(!w.open);
    // mapped until the pixelate is done
    assert_eq!(w.surfaces(&ctx("wallpaper")).len(), 1);
    let _ = w.update(Message::Closed, &ctx("wallpaper"));
    assert!(w.surfaces(&ctx("wallpaper")).is_empty());
}

#[test]
fn the_current_picture_follows_the_target() {
    let c = ctx("wallpaper");
    let mut w = Wallpapers::default();
    assert_eq!(w.current_path(&c), "/w/main.png");
    w.target = Target::Monitor("DP-2".into());
    assert_eq!(w.current_path(&c), "/w/two.png");
    w.target = Target::Monitor("DP-3".into());
    assert_eq!(w.current_path(&c), "/w/main.png");
}

#[test]
fn the_cursor_moves_on_the_grid() {
    let c = ctx("wallpaper");
    let mut w = Wallpapers::default();
    let items: Vec<Item> = (0..12)
        .map(|i| Item {
            name: format!("{i}.png"),
            path: format!("/w/{i}.png"),
            size: 0,
            modified: 0,
        })
        .collect();
    let _ = w.update(Message::Listed(items, vec![]), &c);
    let _ = w.update(Message::Key(Key::Named(Named::ArrowDown)), &c);
    assert_eq!(w.cursor, 5);
    let _ = w.update(Message::Key(Key::Named(Named::ArrowRight)), &c);
    assert_eq!(w.cursor, 6);
    let _ = w.update(Message::Key(Key::Named(Named::ArrowDown)), &c);
    let _ = w.update(Message::Key(Key::Named(Named::ArrowDown)), &c);
    assert_eq!(w.cursor, 11);
    let _ = w.update(Message::Key(Key::Named(Named::ArrowUp)), &c);
    assert_eq!(w.cursor, 6);
    // every picture is queued for a preview, three at a time
    assert_eq!(w.loading, AT_ONCE);
    assert_eq!(w.queue.len(), 12 - AT_ONCE);
}

#[test]
fn answers_its_targets_and_binds() {
    let w = Wallpapers::default();
    assert_eq!(w.targets(), ["wallpaperSelector", "wallpapers", "icloudPhotos"]);
    assert_eq!(
        w.shortcuts(),
        ["wallpaperSelectorToggle", "wallpaperSelectorRandom"]
    );
    for t in w.targets() {
        assert_eq!(crate::ipc::targets::target(t).unwrap().panel, Some("wallpapers"));
    }
}

#[test]
fn the_binds_call_these_shortcuts() {
    let binds = include_str!("../../../../../nix/shell-binds.nix");
    assert!(binds.contains(r#""Mod+Ctrl+T" = trigger "wallpaperSelectorToggle";"#));
    assert!(binds.contains(r#""Mod+Ctrl+Alt+T" = trigger "wallpaperSelectorRandom";"#));
}

/// R5 #11: an unknown sort mode is refused before it is written to the config.
#[test]
fn set_sort_mode_takes_only_the_known_modes() {
    let mut w = Wallpapers::default();
    let call = crate::ipc::Call::new("wallpapers", "setSortMode", &["sideways"])
        .check()
        .unwrap();
    match Panel::ipc(&mut w, &call, &ctx("wallpaper")) {
        Answer::Done(Err(e), _) => assert!(e.contains("sideways") && e.contains("time_rev"), "{e}"),
        _ => panic!("an unknown sort mode was taken"),
    }
}
