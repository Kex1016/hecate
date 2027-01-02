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

fn session(id: &str, state: &str, ended: bool) -> bridge::Session {
    bridge::Session {
        id: id.into(),
        dir: format!("~/{id}"),
        state: state.into(),
        ended,
        ..Default::default()
    }
}

#[test]
fn claude_counts_the_sessions_that_wait() {
    let b = bridge::State {
        sessions: vec![
            session("a", "waiting", false),
            session("b", "working", false),
            session("c", "waiting", false),
            session("d", "waiting", true),
            session("e", "done", true),
        ],
        ..Default::default()
    };
    assert_eq!(claude_waiting(&b), 2, "an ended session doesn't wait");
    let live: Vec<&str> = claude_live(&b).map(|s| s.id.as_str()).collect();
    assert_eq!(live, ["a", "b", "c"]);
}

#[test]
fn a_click_on_the_pods_moves_to_the_next_noise_mode() {
    assert_eq!(next_noise_mode("off"), "anc");
    assert_eq!(next_noise_mode("anc"), "transparency");
    assert_eq!(next_noise_mode("adaptive"), "off");
    assert_eq!(next_noise_mode(""), "off", "unknown starts at the first");
    assert_eq!(percent_or_dash(81, false), "81");
    assert_eq!(percent_or_dash(81, true), "81%");
    assert_eq!(percent_or_dash(-1, true), "—");
}

#[test]
fn updates_words_and_elided_dirs() {
    assert_eq!(updates_words(1, true), "1 commit to install");
    assert_eq!(updates_words(3, true), "3 commits to install");
    assert_eq!(updates_words(1, false), "1 package to install");
    assert_eq!(fmt::elide_left("~/src/hecate", 20), "~/src/hecate");
    assert_eq!(fmt::elide_left("~/src/hecate", 6), "…ecate");
}

/// The segments show by the QML's rules: updates while some wait, Claude while it is on,
/// AirPods while connected; each hover window has a size.
#[test]
fn the_three_segments_show_by_their_rules() {
    let mut cfg = crate::config::Config::default();
    let ctx = Ctx::new(Arc::new(cfg.clone()));
    let mut bar = Bar::default();
    assert!(!bar.pods.connected && bar.updates.count == 0);
    assert!(!bridge::wanted(&ctx.config), "Claude is off by default");
    cfg.claude.enable = true;
    assert!(bridge::wanted(&cfg));
    bar.updates = Arc::new(updates::State {
        available: true,
        count: 2,
        ..Default::default()
    });
    let _ = Panel::update(
        &mut bar,
        Message::Pods(Arc::new(airpods::State {
            connected: true,
            left: 80,
            right: 18,
            ..Default::default()
        })),
        &ctx,
    );
    assert_eq!(bar.pods.lower_bud(), 18);
    for seg in [Seg::Updates, Seg::Claude, Seg::Pods] {
        let open = Open {
            output: None,
            seg,
            x: 0.,
        };
        let (w, h) = bar.popup_size(&open, &ctx);
        assert!(w > 0. && h > 40., "{:?}", open.seg);
    }
    // AirPods gone: their window closes
    bar.popup = Some(Open {
        output: None,
        seg: Seg::Pods,
        x: 0.,
    });
    let _ = Panel::update(&mut bar, Message::Pods(Arc::new(airpods::State::default())), &ctx);
    assert!(bar.popup.is_none());
}

#[test]
fn power_profile_chips() {
    let p = Profiles {
        active: "balanced".into(),
        performance: false,
    };
    assert_eq!(
        profile_chips(&p),
        vec![("power-saver", "saver", false), ("balanced", "balanced", true)]
    );
    let p = Profiles {
        active: "performance".into(),
        performance: true,
    };
    let chips = profile_chips(&p);
    assert_eq!(chips.len(), 3);
    assert_eq!(chips[2], ("performance", "perf", true));
}

#[test]
fn the_media_hover_runs_cava_only_while_playing() {
    let mut bar = Bar::default();
    let ctx = Ctx::new(Default::default());
    let playing = |on: bool| {
        Arc::new(mpris::State {
            players: vec![mpris::Player {
                bus_name: "a".into(),
                playback: if on {
                    mpris::Playback::Playing
                } else {
                    mpris::Playback::Paused
                },
                ..Default::default()
            }],
            ..Default::default()
        })
    };
    bar.mpris = playing(true);
    assert!(!bar.cava_on(&ctx));
    let out = Some("DP-1".to_owned());
    let _ = bar.update(Message::Enter(out.clone(), Seg::Media), &ctx);
    let _ = bar.update(Message::OpenAfter(bar.hover_gen), &ctx);
    assert!(bar.cava_on(&ctx));
    bar.mpris = playing(false);
    assert!(!bar.cava_on(&ctx));
    bar.mpris = playing(true);
    // reduced motion: no bars
    let mut c = crate::config::Config::default();
    c.motion.reduced = true;
    assert!(!bar.cava_on(&Ctx::new(Arc::new(c))));
    // another hover: no bars
    let _ = bar.update(Message::Enter(out.clone(), Seg::Clock), &ctx);
    let _ = bar.update(Message::OpenAfter(bar.hover_gen), &ctx);
    assert!(!bar.cava_on(&ctx));
}

/// A hover window stays on the screen at both ends of the bar, and under the pointer elsewhere.
#[test]
fn hover_windows_keep_their_gap_at_both_ends() {
    let edge = GAP - NOTCH;
    let screen = Some(1920.);
    assert_eq!(popup_x(960., 324., screen), 798);
    assert_eq!(popup_x(20., 324., screen), edge as i32);
    assert_eq!(popup_x(1900., 324., screen), (1920. - 324. - edge) as i32);
    // a screen narrower than the window: its left end shows
    assert_eq!(popup_x(100., 324., Some(300.)), edge as i32);
}

fn listens(app: &str) -> privacy::Use {
    privacy::Use {
        sense: privacy::Sense::Microphone,
        app: app.into(),
        device: "Mic".into(),
        muted: false,
        since: 1,
        sources: vec!["mic".into()],
        silenced: vec![],
        streams: vec![1],
        holders: vec![],
    }
}

fn senses(uses: Vec<privacy::Use>) -> Message {
    Message::Senses(Arc::new(privacy::State {
        uses,
        ..Default::default()
    }))
}

/// Hidden or covered, the bar leaves the marks in the corner, in both of its shapes.
#[test]
fn the_marks_take_the_corner_when_the_bar_is_out_of_sight() {
    let corners = |bar: &Bar, ctx: &Ctx| -> Vec<On> {
        bar.surfaces(ctx)
            .into_iter()
            .filter(|s| s.key == CORNER)
            .map(|s| s.on)
            .collect()
    };
    let mut bar = Bar::default();
    let mut ctx = Ctx::new(Default::default());
    let mut c = state();
    c.windows[0].is_fullscreen = true;
    for o in ["DP-1", "HDMI-A-1"] {
        let out = json!({
            "name": o, "make": "", "model": "", "serial": null, "physical_size": null, "modes": [],
            "current_mode": null, "is_custom_mode": false, "vrr_supported": false,
            "vrr_enabled": false, "logical": null, "is_focused": false, "usable_area": null,
        });
        c.outputs.insert(o.into(), serde_json::from_value(out).unwrap());
    }
    ctx.compositor = c;
    assert!(corners(&bar, &ctx).is_empty(), "nothing senses you");
    let _ = bar.update(senses(vec![listens("discord")]), &ctx);
    assert_eq!(corners(&bar, &ctx), [On::Named("DP-1".into())]);
    bar.open = false;
    assert_eq!(corners(&bar, &ctx), [On::Each]);
    let s = &bar.surfaces(&ctx)[0];
    assert_eq!(
        s.namespace.as_deref(),
        Some("senses"),
        "nix/shell-layer-rules.nix"
    );
    let crate::core::surfaces::Kind::Layer(spec) = &s.kind else {
        panic!()
    };
    assert!(
        spec.events_transparent,
        "the game below keeps its corner's clicks"
    );
}

#[test]
fn quitting_a_program_takes_two_presses() {
    let mut bar = Bar::default();
    let ctx = Ctx::new(Default::default());
    let out = Some("DP-1".to_owned());
    let mut u = listens("arecord");
    // no process of ours: nothing is ever signalled here
    u.holders = vec![privacy::Process { pid: 0, started: 0 }];
    let _ = bar.update(senses(vec![u.clone()]), &ctx);
    let _ = bar.update(Message::Enter(out.clone(), Seg::Senses), &ctx);
    let _ = bar.update(Message::Click(Seg::Senses, mouse::Button::Left), &ctx);
    assert_eq!(
        bar.popup.as_ref().map(|p| p.seg.clone()),
        Some(Seg::Senses),
        "a click opens it at once"
    );
    let act = senses::Act::Privacy(u.end().unwrap());
    let _ = bar.update(Message::Sense(act.clone()), &ctx);
    let asked = bar.quitting.clone();
    assert_eq!(asked.as_ref().map(|(p, _)| p), Some(&u.holders));
    // the second half of a double click is no answer
    let _ = bar.update(Message::Sense(act), &ctx);
    assert_eq!(bar.quitting, asked);
    // another look later starts over
    bar.close_popup();
    assert!(bar.quitting.is_none());
    // the last use gone, the window goes
    let _ = bar.update(Message::Click(Seg::Senses, mouse::Button::Left), &ctx);
    let _ = bar.update(self::senses(vec![]), &ctx);
    assert!(bar.popup.is_none());
}

/// A program that starts to listen goes in where another one was.
#[test]
fn a_held_mute_stays_with_its_line_when_another_program_listens() {
    let ctx = Ctx::new(Default::default());
    let from = |app: &str| {
        let mut u = listens(app);
        u.sources = vec![format!("{app}'s")];
        u
    };
    let bar = |uses: Vec<privacy::Use>| {
        let mut bar = Bar::default();
        let _ = bar.update(senses(uses), &ctx);
        bar
    };
    let open = Open {
        seg: Seg::Senses,
        output: Some("DP-1".into()),
        x: 0.,
    };
    let (one, two) = (bar(vec![from("zen")]), bar(vec![from("obs"), from("zen")]));
    let view = |bar| -> Element<'_, Message> { Bar::popup_body(bar, &open, &ctx).2 };
    haiiro_iced::testing::press_stays(|| view(&one), || view(&two), |m| matches!(m, Message::Sense(_)));
    haiiro_iced::testing::press_stays(|| view(&two), || view(&one), |m| matches!(m, Message::Sense(_)));
}

/// A line more makes the senses window a new surface under a pointer that rests: it waits for the
/// next move. A line less leaves its size alone.
#[test]
fn the_senses_window_stays_while_its_lines_change() {
    let mut bar = Bar::default();
    let ctx = Ctx::new(Default::default());
    let main = SurfaceKey {
        panel: "bar",
        key: "main".into(),
        output: Some("DP-1".into()),
    };
    let one = vec![listens("discord")];
    let two = vec![listens("discord"), listens("zen")];
    let _ = bar.update(senses(one.clone()), &ctx);
    let _ = bar.update(Message::Click(Seg::Senses, mouse::Button::Left), &ctx);
    let _ = bar.update(Message::PopupEnter, &ctx);
    let small = bar.sense_height.get();
    assert_eq!(bar.linger(), 200);
    let _ = bar.update(senses(two), &ctx);
    let tall = bar.sense_height.get();
    assert!(tall > small);
    assert_eq!(bar.linger(), 5000);
    let _ = bar.update(senses(one), &ctx);
    let _ = bar.view(&main, &ctx);
    assert_eq!(bar.sense_height.get(), tall);
    bar.close_popup();
    let _ = bar.view(&main, &ctx);
    assert_eq!(bar.sense_height.get(), small);
}

/// The window list's hover window grows with the app's windows, stays put when one goes, and
/// closes with the app; a right click has the app's menu.
#[test]
fn the_window_lists_windows_follow_their_app() {
    let mut cfg = crate::config::Config::default();
    cfg.window_list.enable = true;
    let mut ctx = Ctx::new(Arc::new(cfg));
    ctx.compositor = state();
    let out = || Some("DP-1".to_owned());
    let kitty = || Seg::App("kitty".into());
    let changed = |bar: &mut Bar, ctx: &Ctx| {
        let e = hecate_ipc::Event::WindowsChanged {
            windows: ctx.compositor.windows.clone(),
        };
        let _ = Panel::event(bar, &Event::Compositor(Arc::new(e)), ctx);
    };
    let mut bar = Bar::default();
    let _ = Panel::update(&mut bar, Message::Enter(out(), kitty()), &ctx);
    let hover = bar.hover_gen;
    let _ = Panel::update(&mut bar, Message::OpenAfter(hover), &ctx);
    let size = |bar: &Bar, ctx: &Ctx| bar.popup_size(bar.popup.as_ref().unwrap(), ctx).1;
    let two = size(&bar, &ctx);

    ctx.compositor.windows.push(win(13, "kitty", 3, false, 10));
    changed(&mut bar, &ctx);
    let three = size(&bar, &ctx);
    assert!(three > two);
    assert_eq!(bar.linger(), 5000, "the pointer's next move finds the new window");
    ctx.compositor.windows.pop();
    changed(&mut bar, &ctx);
    assert_eq!(size(&bar, &ctx), three, "no new surface for a window that closed");

    // the menu has the same key and closes nothing by itself
    let _ = Panel::update(&mut bar, Message::Click(kitty(), mouse::Button::Right), &ctx);
    assert_eq!(
        bar.popup.as_ref().map(|p| &p.seg),
        Some(&Seg::AppMenu("kitty".into()))
    );
    let _ = Panel::update(&mut bar, Message::Enter(out(), Seg::Clock), &ctx);
    assert!(bar.popup.is_some(), "a menu stays until it is used or left");

    ctx.compositor
        .windows
        .retain(|w| w.app_id.as_deref() != Some("kitty"));
    changed(&mut bar, &ctx);
    assert!(bar.popup.is_none());
}

#[test]
fn empty_workspaces_make_room_for_the_window_list() {
    let cells = || workspace_cells(&state(), Some("DP-1"), 10, false);
    let left = |width: f32| {
        let mut c = cells();
        make_room(&mut c, width);
        c.iter().map(|c| c.1).collect::<Vec<_>>()
    };
    assert_eq!(left(72.), [1, 2, 3]);
    assert_eq!(left(71.), [1, 2], "3 is empty");
    assert_eq!(left(0.), [1, 2], "the others stay whatever the room");
}

fn entry(id: i32) -> tray_svc::menu::Entry {
    tray_svc::menu::Entry {
        id,
        label: format!("entry {id}"),
        enabled: true,
        visible: true,
        ..Default::default()
    }
}

/// A bar with the menu of a tray item open on a screen 1080 high.
fn with_menu(entries: Vec<tray_svc::menu::Entry>) -> (Bar, Ctx) {
    let mut ctx = Ctx::new(Default::default());
    let screen = serde_json::from_value(json!({
        "name": "DP-1", "make": "", "model": "", "serial": null, "physical_size": null,
        "modes": [], "current_mode": null, "is_custom_mode": false, "vrr_supported": false,
        "vrr_enabled": false, "is_focused": true,
        "logical": { "x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": "Normal" },
    }))
    .unwrap();
    ctx.compositor.outputs.insert("DP-1".into(), screen);
    let bar = Bar {
        tray: Arc::new(tray_svc::State {
            menus: [("app".to_owned(), tray_svc::menu::Menu { revision: 1, entries })].into(),
            ..Default::default()
        }),
        popup: Some(Open {
            output: Some("DP-1".into()),
            seg: Seg::Menu("app".into()),
            x: 100.,
        }),
        ..Default::default()
    };
    (bar, ctx)
}

#[test]
fn a_long_tray_menu_stays_on_the_screen() {
    let (bar, ctx) = with_menu((0..3).map(entry).collect());
    let (_, h) = bar.popup_size(bar.popup.as_ref().unwrap(), &ctx);
    assert_eq!(h, 3. * 26. + 40.);
    let (bar, ctx) = with_menu((0..5000).map(entry).collect());
    let (_, h) = bar.popup_size(bar.popup.as_ref().unwrap(), &ctx);
    assert!(h <= 1080. - HEIGHT as f32, "{h}");
}

#[test]
fn a_tray_submenu_opens_in_place() {
    let mut more = entry(7);
    more.submenu = true;
    more.children = (70..75).map(entry).collect();
    let (mut bar, ctx) = with_menu(vec![entry(1), more]);
    let shown = |bar: &Bar| -> Vec<i32> { bar.tray_menu("app").1.iter().map(|e| e.id).collect() };
    assert_eq!(shown(&bar), [1, 7]);
    bar.submenus.push(7);
    assert_eq!(shown(&bar), [70, 71, 72, 73, 74]);
    let (_, h) = bar.popup_size(bar.popup.as_ref().unwrap(), &ctx);
    assert_eq!(h, 6. * 26. + 40., "with a way back");
    let _ = bar.update(Message::MenuBack, &ctx);
    assert_eq!(shown(&bar), [1, 7]);
    // the app takes the entry away while its submenu is open
    bar.submenus.push(7);
    bar.tray = with_menu(vec![entry(1)]).0.tray;
    assert_eq!(shown(&bar), [1]);
}
