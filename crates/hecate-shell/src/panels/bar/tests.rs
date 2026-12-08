use serde_json::json;

use super::*;

fn ws(id: u64, idx: u8, output: &str, active: bool, urgent: bool) -> hecate_ipc::Workspace {
    serde_json::from_value(json!({
        "id": id, "idx": idx, "name": null, "output": output, "is_urgent": urgent,
        "is_active": active, "is_focused": active, "active_window_id": null, "window_ids": [],
    }))
    .unwrap()
}

fn win(id: u64, app: &str, ws: u64, focused: bool, w: i32) -> hecate_ipc::Window {
    serde_json::from_value(json!({
        "id": id, "title": "t", "app_id": app, "pid": null, "workspace_id": ws,
        "is_focused": focused, "is_floating": false, "is_urgent": false,
        "layout": {
            "window_size": [w, w], "tile_size": [0.0, 0.0], "pos_in_scrolling_layout": null,
            "tile_pos_in_workspace_view": null, "window_offset_in_tile": [0.0, 0.0],
        },
        "output": "DP-1", "geometry": { "x": 0, "y": 0, "width": w, "height": w },
        "stacking": 0, "is_maximized": false, "is_fullscreen": false, "is_minimized": false,
        "always_on_top": false, "always_on_bottom": false, "omnipresent": false, "is_x11": false,
    }))
    .unwrap()
}

fn state() -> compositor::State {
    compositor::State {
        connected: true,
        workspaces: vec![
            ws(3, 3, "DP-1", false, false),
            ws(1, 1, "DP-1", true, false),
            ws(2, 2, "DP-1", false, true),
            ws(9, 1, "HDMI-A-1", true, false),
        ],
        windows: vec![
            win(10, "kitty", 1, false, 100),
            win(11, "kitty", 1, false, 50),
            win(12, "zen", 2, false, 10),
        ],
        ..Default::default()
    }
}

#[test]
fn workspaces_in_order_on_their_output() {
    let cells = workspace_cells(&state(), Some("DP-1"), 10, false);
    let got: Vec<(u64, String, kit::Ws)> = cells.into_iter().map(|(id, _, l, w)| (id, l, w)).collect();
    assert_eq!(
        got,
        vec![
            (1, "1".into(), kit::Ws::On),
            (2, "2".into(), kit::Ws::Urgent),
            (3, "3".into(), kit::Ws::Empty),
        ]
    );
    assert_eq!(workspace_cells(&state(), Some("DP-1"), 2, false).len(), 2);
}

#[test]
fn held_super_spells_the_top_app() {
    let cells = workspace_cells(&state(), Some("DP-1"), 10, true);
    let labels: Vec<String> = cells.into_iter().map(|(_, _, l, _)| l).collect();
    assert_eq!(labels, vec!["1 kitty ×2", "2 zen", "3 —"]);
}

#[test]
fn network_words() {
    let mut n = network::State::default();
    assert_eq!(net_words(&n), ("net", "—".into(), false));
    n.wifi_enabled = true;
    n.wifi_status = network::WifiStatus::Connected;
    n.strength = 72;
    assert_eq!(net_words(&n), ("wlan", "72".into(), true));
    n.ethernet = true;
    assert_eq!(net_words(&n), ("eth", "up".into(), true));
    let off = network::State {
        wifi_status: network::WifiStatus::Disabled,
        ..Default::default()
    };
    assert_eq!(net_words(&off), ("net", "off".into(), false));
}

#[test]
fn layout_codes() {
    assert_eq!(layout_code("English (US)"), "us");
    assert_eq!(layout_code("Japanese"), "ja");
    assert_eq!(layout_code("German (Switzerland, legacy)"), "ge");
}

#[test]
fn bar_ipc_and_shortcuts() {
    let mut bar = Bar::default();
    let ctx = Ctx::new(Default::default());
    let call = crate::ipc::Call::new("bar", "toggle", &[]).check().unwrap();
    assert!(matches!(bar.ipc(&call, &ctx), Answer::Done(Ok(None), _)));
    assert!(bar.surfaces(&ctx).is_empty());
    let _ = bar.shortcut("barOpen", true, &ctx);
    assert_eq!(bar.surfaces(&ctx).len(), 1);
    let _ = bar.shortcut("workspaceNumber", true, &ctx);
    let g = bar.spell_gen;
    let _ = bar.update(Message::Spell(g), &ctx);
    assert!(bar.spelled);
    let _ = bar.shortcut("workspaceNumber", false, &ctx);
    assert!(!bar.spelled);
}

#[test]
fn hover_opens_after_the_delay_and_swaps_at_once() {
    let mut bar = Bar::default();
    let ctx = Ctx::new(Default::default());
    let out = Some("DP-1".to_owned());
    let _ = bar.update(Message::Pointer(out.clone(), 900.), &ctx);
    let _ = bar.update(Message::Enter(out.clone(), Seg::Clock), &ctx);
    assert!(bar.popup.is_none());
    let g = bar.hover_gen;
    let _ = bar.update(Message::OpenAfter(g), &ctx);
    assert_eq!(bar.popup.as_ref().map(|p| p.seg.clone()), Some(Seg::Clock));
    assert_eq!(bar.surfaces(&ctx).len(), 2);
    // along the bar: swaps without waiting
    let _ = bar.update(Message::Exit(Seg::Clock), &ctx);
    let _ = bar.update(Message::Enter(out.clone(), Seg::Kbd), &ctx);
    let _ = bar.update(Message::Pointer(out.clone(), 1700.), &ctx);
    let _ = bar.update(Message::OpenAfter(bar.hover_gen), &ctx);
    assert_eq!(bar.popup.as_ref().map(|p| p.seg.clone()), Some(Seg::Kbd));
    assert_eq!(bar.popup.as_ref().map(|p| p.x), Some(1700.));
    // a jump: the next enter comes before the last exit, which then does nothing
    let _ = bar.update(Message::Enter(out.clone(), Seg::Logo), &ctx);
    let _ = bar.update(Message::Exit(Seg::Kbd), &ctx);
    let _ = bar.update(Message::OpenAfter(bar.hover_gen), &ctx);
    let g2 = bar.hover_gen;
    let _ = bar.update(Message::CloseAfter(g2), &ctx);
    assert_eq!(bar.popup.as_ref().map(|p| p.seg.clone()), Some(Seg::Logo));
    // a stale close timer does nothing
    let _ = bar.update(Message::CloseAfter(g), &ctx);
    assert!(bar.popup.is_some());
    // off the bar and the window: closes
    let _ = bar.update(Message::Exit(Seg::Logo), &ctx);
    let g = bar.hover_gen;
    let _ = bar.update(Message::CloseAfter(g), &ctx);
    assert!(bar.popup.is_none());
}

#[test]
fn no_unread_no_window() {
    let mut bar = Bar::default();
    let ctx = Ctx::new(Default::default());
    let _ = bar.update(Message::Enter(None, Seg::Notify), &ctx);
    assert!(bar.hovered.is_none());
}
