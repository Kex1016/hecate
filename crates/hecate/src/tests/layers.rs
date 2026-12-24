use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{
    Anchor, KeyboardInteractivity,
};

use wayland_client::protocol::wl_surface::WlSurface;

use super::client::LayerConfigureProps;
use super::fixture::Fixture;
use crate::config::action::Action;
use crate::wm::{WindowExt, Wm};

const BLUE: [u8; 4] = [0, 0, 255, 255];
const RED: [u8; 4] = [255, 0, 0, 255];

fn bar(
    f: &mut Fixture,
    id: super::client::ClientId,
    height: u32,
    ns: &str,
) -> wayland_client::protocol::wl_surface::WlSurface {
    let layer = f.client(id).create_layer(None, Layer::Top, ns);
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        size: Some((0, height)),
        anchor: Some(Anchor::Top | Anchor::Left | Anchor::Right),
        exclusive_zone: Some(height as i32),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);
    let layer = f.client(id).layer(&surface);
    let (w, h) = layer.configures_received.last().unwrap().1.size;
    layer.attach_color(BLUE);
    layer.set_size(w as u16, h as u16);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);
    surface
}

#[test]
fn exclusive_zone_shrinks_usable_area() {
    let mut f = Fixture::new();
    let output = f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    let surface = bar(&mut f, id, 30, "quickshell:bar");
    let cfg = f.client(id).layer(&surface).configures_received.last().unwrap().1;
    assert_eq!(cfg.size, (1920, 30), "full-width bar");
    let area = Wm::usable_area(&output, &f.hecate().hecate.config);
    assert_eq!(area.loc, (0, 30).into());
    assert_eq!(area.size, (1920, 1050).into());
}

#[test]
fn maximized_window_avoids_the_bar_and_follows_changes() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    let win = f.map_window(id, (400, 300), RED, None);
    f.hecate().do_action(Action::Maximize, None);
    f.double_roundtrip(id);
    f.ack_and_resize(id, &win, RED);

    bar(&mut f, id, 40, "bar");
    let cfg = f
        .client(id)
        .window(&win)
        .configures_received
        .last()
        .unwrap()
        .1
        .clone();
    assert_eq!(cfg.size, (1920, 1040), "re-maximized under the bar");
    f.ack_and_resize(id, &win, RED);
    let w = f.windows()[0].clone();
    assert_eq!(f.hecate().hecate.wm.window_rect(&w).loc, (0, 40).into());
}

#[test]
fn exclusive_keyboard_layer_takes_focus() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, None);
    let layer = f.client(id).create_layer(None, Layer::Overlay, "launcher");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        size: Some((600, 400)),
        kb_interactivity: Some(KeyboardInteractivity::Exclusive),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);
    let layer = f.client(id).layer(&surface);
    layer.attach_color(BLUE);
    layer.set_size(600, 400);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);
    let focus = f.hecate().keyboard_focus();
    assert!(focus.is_some());
    assert!(
        f.focused().is_none(),
        "keyboard focus is on the layer, not the window"
    );
}

/// A mapped layer that asks for the whole keyboard.
pub(super) fn exclusive_layer(f: &mut Fixture, id: super::client::ClientId, namespace: &str) -> WlSurface {
    let layer = f.client(id).create_layer(None, Layer::Overlay, namespace);
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        size: Some((600, 400)),
        kb_interactivity: Some(KeyboardInteractivity::Exclusive),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);
    let layer = f.client(id).layer(&surface);
    layer.attach_color(BLUE);
    layer.set_size(600, 400);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);
    surface
}

/// It stays on the screen, done with the keyboard: a notification whose reply line closed.
fn let_go(f: &mut Fixture, id: super::client::ClientId, surface: &WlSurface) {
    let layer = f.client(id).layer(surface);
    layer.set_configure_props(LayerConfigureProps {
        kb_interactivity: Some(KeyboardInteractivity::None),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);
}

#[test]
fn a_layer_done_with_the_keyboard_gives_it_to_the_window_that_had_it() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, None);
    f.map_window(id, (400, 300), RED, None);
    // The one opened first has the keyboard, not the newest.
    let had = f.windows()[0].clone();
    f.hecate().focus_window(&had);
    let layer = exclusive_layer(&mut f, id, "notify");
    assert!(f.focused().is_none(), "the layer has the keyboard");
    let_go(&mut f, id, &layer);
    assert_eq!(f.focused(), Some(had));
}

#[test]
fn a_layer_done_with_the_keyboard_leaves_it_with_another_that_has_it() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, None);
    let notify = exclusive_layer(&mut f, id, "notify");
    let on_notify = f.hecate().keyboard_focus();
    let ask = exclusive_layer(&mut f, id, "polkit");
    let on_ask = f.hecate().keyboard_focus();
    assert_ne!(on_notify, on_ask, "the newest has it");
    let_go(&mut f, id, &notify);
    assert_eq!(f.hecate().keyboard_focus(), on_ask);

    // The other way round: the one that has it lets go, and the one still asking gets it.
    let_go(&mut f, id, &ask);
    assert!(f.focused().is_some(), "nobody else asks: the window");
    let ask = exclusive_layer(&mut f, id, "polkit");
    let on_ask = f.hecate().keyboard_focus();
    let later = exclusive_layer(&mut f, id, "session");
    let_go(&mut f, id, &later);
    assert_eq!(f.hecate().keyboard_focus(), on_ask);
    let_go(&mut f, id, &ask);
    assert!(f.focused().is_some());
}

#[test]
fn a_layer_done_with_the_keyboard_moves_nothing_under_the_lock() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, None);
    let layer = exclusive_layer(&mut f, id, "notify");
    let locker = f.add_client();
    f.client(locker).lock_session();
    f.double_roundtrip(locker);
    f.double_roundtrip(locker);
    assert!(f.hecate().hecate.wm.is_locked());
    let before = f.hecate().keyboard_focus();
    let_go(&mut f, id, &layer);
    assert_eq!(f.hecate().keyboard_focus(), before);
    assert!(f.focused().is_none(), "no window behind the lock gets the keys");
}

#[test]
fn exclusive_layers_keep_the_keyboard_where_it_is() {
    // The greeter's lock screen: one exclusive surface per output, each redrawing every frame.
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    f.add_output("headless-2", (1920, 1080));
    let id = f.add_client();
    f.double_roundtrip(id);
    let mut outputs: Vec<(String, wayland_client::protocol::wl_output::WlOutput)> = f
        .client(id)
        .state
        .outputs
        .iter()
        .map(|(o, name)| (name.clone(), o.clone()))
        .collect();
    outputs.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        outputs.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        ["headless-1", "headless-2"]
    );
    let mut surfaces = Vec::new();
    for (_, output) in &outputs {
        let layer = f
            .client(id)
            .create_layer(Some(output), Layer::Overlay, "quickshell:lockscreen");
        let surface = layer.surface.clone();
        layer.set_configure_props(LayerConfigureProps {
            size: Some((600, 400)),
            kb_interactivity: Some(KeyboardInteractivity::Exclusive),
            ..Default::default()
        });
        layer.commit();
        f.double_roundtrip(id);
        let layer = f.client(id).layer(&surface);
        layer.attach_color(BLUE);
        layer.set_size(600, 400);
        layer.ack_last_and_commit();
        f.double_roundtrip(id);
        surfaces.push(surface);
    }
    // The output whose exclusive layer surface has the keyboard.
    fn focused_output(f: &mut Fixture) -> Option<String> {
        let state = &f.hecate().hecate;
        let focus = state.seat.get_keyboard()?.current_focus()?;
        state
            .wm
            .outputs()
            .find(|o| {
                smithay::desktop::layer_map_for_output(o)
                    .layer_for_surface(&focus, smithay::desktop::WindowSurfaceType::TOPLEVEL)
                    .is_some()
            })
            .map(|o| o.name())
    }
    assert_eq!(
        focused_output(&mut f).as_deref(),
        Some("headless-2"),
        "the last mapped exclusive layer has the keyboard"
    );

    // The first one redraws: the keyboard stays where it is.
    for _ in 0..3 {
        let layer = f.client(id).layer(&surfaces[0]);
        layer.attach_new_buffer();
        layer.commit();
        f.double_roundtrip(id);
        assert_eq!(focused_output(&mut f).as_deref(), Some("headless-2"));
    }
}

#[test]
fn layer_rules_resolve_in_order() {
    let toml = r#"
[[layer_rules]]
match = { namespace = "quickshell:.*" }
blur = true
ignore_alpha = 0.79

[[layer_rules]]
match = { namespace = "quickshell:background" }
blur = false
"#;
    let config = crate::config::load::from_toml_str(toml).unwrap();
    let bar = crate::render::layer_rules_for(&config, "quickshell:bar");
    assert_eq!(bar.blur, Some(true));
    assert_eq!(bar.ignore_alpha, Some(0.79));
    let bg = crate::render::layer_rules_for(&config, "quickshell:background");
    assert_eq!(bg.blur, Some(false));
    let other = crate::render::layer_rules_for(&config, "waybar");
    assert_eq!(other.blur, None);
}

fn launcher(f: &mut Fixture, id: super::client::ClientId) -> wayland_client::protocol::wl_surface::WlSurface {
    let layer = f.client(id).create_layer(None, Layer::Overlay, "launcher");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        size: Some((600, 400)),
        kb_interactivity: Some(KeyboardInteractivity::Exclusive),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);
    let layer = f.client(id).layer(&surface);
    layer.attach_color(BLUE);
    layer.set_size(600, 400);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);
    surface
}

#[test]
fn exclusive_layer_keeps_focus_against_window_clicks_and_returns_it_on_unmap() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, None);
    let w = f.windows()[0].clone();
    let surface = launcher(&mut f, id);
    assert!(f.focused().is_none());

    // Clicking the window (focus_window) doesn't take the keyboard from the launcher.
    f.hecate().focus_window(&w);
    assert!(f.focused().is_none(), "exclusive layer keeps focus");

    // The launcher hides by attaching a null buffer: focus returns to the window.
    let layer = f.client(id).layer(&surface);
    layer.attach_null();
    layer.commit();
    f.double_roundtrip(id);
    assert_eq!(f.focused(), Some(w.clone()), "focus back on the window");

    // And an unmapped exclusive layer no longer captures focus.
    f.hecate().focus_window(&w);
    assert_eq!(f.focused(), Some(w));
}

#[test]
fn layers_close_when_their_output_goes_away() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    f.add_output("headless-2", (1920, 1080));
    let id = f.add_client();
    f.double_roundtrip(id);
    let o2 = f.client(id).output("headless-2");
    let layer = f.client(id).create_layer(Some(&o2), Layer::Top, "bar");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        size: Some((0, 30)),
        anchor: Some(Anchor::Top | Anchor::Left | Anchor::Right),
        exclusive_zone: Some(30),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);
    f.hecate()
        .set_override("outputs.headless-2.enable", serde_json::json!(false))
        .unwrap();
    f.double_roundtrip(id);
    assert!(
        f.client(id).layer(&surface).close_requested,
        "closed with its output"
    );
}

/// Map a layer surface that asks for keyboard focus; returns whether it took the keyboard.
fn layer_takes_focus(
    f: &mut Fixture,
    id: super::client::ClientId,
    layer_kind: Layer,
    ki: KeyboardInteractivity,
) -> bool {
    let layer = f.client(id).create_layer(None, layer_kind, "popup");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        size: Some((300, 200)),
        kb_interactivity: Some(ki),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(id);
    let layer = f.client(id).layer(&surface);
    layer.attach_color(BLUE);
    layer.set_size(300, 200);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);
    f.focused().is_none()
}

#[test]
fn layers_under_a_fullscreen_window_do_not_take_its_keyboard() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    let surface = f.map_window(id, (400, 300), RED, None);
    f.client(id).window(&surface).set_fullscreen(None);
    f.double_roundtrip(id);
    f.ack_and_resize(id, &surface, RED);
    assert!(f.windows()[0].data().fullscreen);

    for ki in [KeyboardInteractivity::OnDemand, KeyboardInteractivity::Exclusive] {
        assert!(
            !layer_takes_focus(&mut f, id, Layer::Top, ki),
            "a Top layer ({ki:?}) took the keyboard from the fullscreen window"
        );
        assert!(f.focused().is_some());
    }
    // Overlay draws above fullscreen (launchers, the lock screen): still focusable.
    assert!(layer_takes_focus(
        &mut f,
        id,
        Layer::Overlay,
        KeyboardInteractivity::Exclusive
    ));
}
