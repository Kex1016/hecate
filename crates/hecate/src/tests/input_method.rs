//! input-method-v2 popups (an input method's candidate list): below the text cursor, above it
//! near the bottom edge, and never off the output.

use smithay::reexports::wayland_protocols::wp::text_input::zv3::client::zwp_text_input_manager_v3::ZwpTextInputManagerV3;
use smithay::reexports::wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::ZwpTextInputV3;
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{
    Anchor, KeyboardInteractivity,
};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_protocols_misc::zwp_input_method_v2::client::zwp_input_method_manager_v2::ZwpInputMethodManagerV2;

use super::client::{ClientId, LayerConfigureProps};
use super::fixture::{Fixture, Frame};

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
/// The candidate list's size.
const LIST: (i32, i32) = (60, 40);

/// A 400×300 output and an input method whose popup is a green box, 60×40.
fn setup() -> Option<(Fixture, ClientId, WlSurface)> {
    let mut f = Fixture::with_toml("[border]\nwidth = 0\n[animations]\nenable = false");
    if !f.enable_rendering() {
        return None;
    }
    f.add_output("headless-1", (400, 300));
    let im = f.add_client();
    f.double_roundtrip(im);
    let state = &mut f.client(im).state;
    let manager: ZwpInputMethodManagerV2 = state.bind();
    let seat = state.seats.keys().next().unwrap().clone();
    let method = manager.get_input_method(&seat, &state.qh, ());
    let popup = state.create_surface();
    method.get_input_popup_surface(&popup, &state.qh, ());
    state.fill_surface(&popup, LIST, GREEN);
    f.double_roundtrip(im);
    Some((f, im, popup))
}

/// `app` gets a text input, once the keyboard is on one of its surfaces.
fn text_input(f: &mut Fixture, app: ClientId) -> ZwpTextInputV3 {
    let state = &f.client(app).state;
    let manager: ZwpTextInputManagerV3 = state.bind();
    let seat = state.seats.keys().next().unwrap().clone();
    let ti = manager.get_text_input(&seat, &state.qh, ());
    f.double_roundtrip(app);
    ti
}

/// The text cursor moves to `rect` (x, y, w, h), relative to the focused surface.
fn cursor(f: &mut Fixture, app: ClientId, ti: &ZwpTextInputV3, (x, y, w, h): (i32, i32, i32, i32)) {
    ti.enable();
    ti.set_cursor_rectangle(x, y, w, h);
    ti.commit();
    f.double_roundtrip(app);
}

/// Where the green box is: x, y, w, h.
fn list_at(frame: &Frame) -> Option<(i32, i32, i32, i32)> {
    let green = |x, y| {
        let p = frame.pixel(x, y);
        p[0] < 10 && p[1] > 245 && p[2] < 10
    };
    let points: Vec<(i32, i32)> = (0..frame.h)
        .flat_map(|y| (0..frame.w).map(move |x| (x, y)))
        .filter(|(x, y)| green(*x, *y))
        .collect();
    let x0 = points.iter().map(|p| p.0).min()?;
    let y0 = points.iter().map(|p| p.1).min()?;
    let x1 = points.iter().map(|p| p.0).max()?;
    let y1 = points.iter().map(|p| p.1).max()?;
    Some((x0, y0, x1 - x0 + 1, y1 - y0 + 1))
}

/// A focused 200×200 window with its top left corner at `at`.
fn window_at(f: &mut Fixture, at: (i32, i32)) -> (ClientId, WlSurface) {
    let app = f.add_client();
    let surface = f.map_window(app, (200, 200), RED, Some("app"));
    let w = f.windows()[0].clone();
    use crate::wm::WindowExt as _;
    w.data().loc = at.into();
    f.double_roundtrip(app);
    (app, surface)
}

#[test]
fn the_candidates_are_below_the_text_cursor() {
    let Some((mut f, _im, _popup)) = setup() else {
        return;
    };
    let (app, _window) = window_at(&mut f, (100, 50));
    let ti = text_input(&mut f, app);
    cursor(&mut f, app, &ti, (20, 30, 2, 16));
    assert_eq!(
        list_at(&f.render("headless-1")),
        Some((120, 96, LIST.0, LIST.1)),
        "left edge on the cursor, top on its bottom"
    );
    // Typing on: the list follows.
    cursor(&mut f, app, &ti, (50, 30, 2, 16));
    assert_eq!(list_at(&f.render("headless-1")), Some((150, 96, LIST.0, LIST.1)));
}

#[test]
fn the_candidates_go_above_near_the_bottom_edge() {
    let Some((mut f, _im, _popup)) = setup() else {
        return;
    };
    let (app, _window) = window_at(&mut f, (100, 90));
    let ti = text_input(&mut f, app);
    // The cursor is at 260..276 of 300: 40 more don't fit below.
    cursor(&mut f, app, &ti, (20, 170, 2, 16));
    assert_eq!(
        list_at(&f.render("headless-1")),
        Some((120, 220, LIST.0, LIST.1)),
        "its bottom on the cursor's top"
    );
}

#[test]
fn the_candidates_stay_on_the_output() {
    let Some((mut f, _im, _popup)) = setup() else {
        return;
    };
    let (app, _window) = window_at(&mut f, (250, 50));
    let ti = text_input(&mut f, app);
    cursor(&mut f, app, &ti, (140, 30, 2, 16));
    assert_eq!(
        list_at(&f.render("headless-1")),
        Some((400 - LIST.0, 96, LIST.0, LIST.1)),
        "pushed in from the right edge"
    );
}

/// A list that grows (more candidates) is placed again for its new size.
#[test]
fn a_list_that_grows_past_the_edge_moves() {
    let Some((mut f, im, popup)) = setup() else { return };
    let (app, _window) = window_at(&mut f, (100, 50));
    let ti = text_input(&mut f, app);
    cursor(&mut f, app, &ti, (20, 150, 2, 16));
    assert_eq!(list_at(&f.render("headless-1")), Some((120, 216, LIST.0, LIST.1)));
    let (_, viewport) = &f.client(im).state.bare_viewports[0];
    viewport.set_destination(LIST.0, 100);
    popup.commit();
    f.double_roundtrip(im);
    assert_eq!(
        list_at(&f.render("headless-1")),
        Some((120, 100, LIST.0, 100)),
        "100 high doesn't fit below 216, so it is above 200"
    );
}

/// The launcher is a layer surface.
#[test]
fn the_candidates_follow_a_layer_surfaces_cursor() {
    let Some((mut f, _im, _popup)) = setup() else {
        return;
    };
    let app = f.add_client();
    let layer = f.client(app).create_layer(None, Layer::Overlay, "launcher");
    let surface = layer.surface.clone();
    layer.set_configure_props(LayerConfigureProps {
        size: Some((200, 100)),
        anchor: Some(Anchor::Bottom | Anchor::Left),
        kb_interactivity: Some(KeyboardInteractivity::Exclusive),
        ..Default::default()
    });
    layer.commit();
    f.double_roundtrip(app);
    let layer = f.client(app).layer(&surface);
    layer.attach_color(RED);
    layer.set_size(200, 100);
    layer.ack_last_and_commit();
    f.double_roundtrip(app);
    let ti = text_input(&mut f, app);
    // The layer is at (0, 200).
    cursor(&mut f, app, &ti, (30, 10, 2, 16));
    assert_eq!(
        list_at(&f.render("headless-1")),
        Some((30, 226, LIST.0, LIST.1)),
        "below"
    );
    cursor(&mut f, app, &ti, (30, 60, 2, 16));
    assert_eq!(
        list_at(&f.render("headless-1")),
        Some((30, 220, LIST.0, LIST.1)),
        "above"
    );
}
