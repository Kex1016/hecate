//! What N7's panels (launcher, session, polkit, share picker, region selector) share: the
//! full-screen layer they sit on, the veil under them, focusing a field once its surface is up,
//! writing a config key, and the clipboard.

use std::time::Duration;

use haiiro_iced::iced;
use iced::widget::{Id, container, mouse_area};
use iced::{Element, Length, Task};
use serde_json::Value;

use crate::core::surfaces::{Anchor, KeyboardInteractivity, Layer, LayerSize, LayerSpec, Margin};

/// A layer over the whole output (`exclusionMode: Ignore`), `top` pixels below its top edge.
pub fn fullscreen(layer: Layer, keyboard: KeyboardInteractivity, top: i32) -> LayerSpec {
    LayerSpec {
        layer,
        anchor: Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
        size: LayerSize::FILL,
        exclusive_zone: Some(-1),
        margin: (top != 0).then_some(Margin {
            top,
            ..Margin::default()
        }),
        keyboard,
        events_transparent: false,
    }
}

/// The checker veil over what is behind (`H.Veil`), sending `on_click` when clicked.
pub fn veil<'a, M: Clone + 'a>(heavy: bool, on_click: Option<M>) -> Element<'a, M> {
    let checker = container(haiiro_iced::veil(heavy))
        .width(Length::Fill)
        .height(Length::Fill);
    match on_click {
        Some(m) => mouse_area(checker).on_press(m).into(),
        None => mouse_area(checker).into(),
    }
}

/// Focus the field `id` now, and again until it is focused: a new layer surface has no widget
/// tree until its first configure, and haiiro's `Pixelate` passes operations to its content only
/// once it is sharp (500 ms after it starts coming in, later on a slow renderer or a loaded
/// machine), so one focus right away misses, and so did a fixed set of tries (N16 bug 2: under
/// TCG the Claude ask and polkit fields never got focus). It asks iced whether the field is
/// focused after each try and stops at the first yes, so a field the user leaves afterwards is
/// not taken back; it gives up after [`FOCUS_FOR`] (a panel closed before then has no field to
/// find, which only costs the tries).
pub fn focus<M: Send + 'static>(id: &'static str) -> Task<M> {
    focus_try(id, Duration::ZERO).discard()
}

/// How long [`focus`] keeps trying.
pub const FOCUS_FOR: Duration = Duration::from_secs(15);

/// The wait before the try after one at `elapsed`: quick while a surface usually comes up,
/// slower after.
pub fn focus_step(elapsed: Duration) -> Duration {
    if elapsed < Duration::from_secs(2) {
        Duration::from_millis(60)
    } else {
        Duration::from_millis(250)
    }
}

fn focus_try(id: &'static str, elapsed: Duration) -> Task<()> {
    let attempt: Task<bool> = Task::batch([
        iced::widget::operation::focus(Id::new(id)),
        iced::widget::operation::move_cursor_to_end(Id::new(id)),
    ])
    .chain(
        iced::widget::operation::is_focused(Id::new(id))
            .collect()
            .map(|found: Vec<bool>| found.contains(&true)),
    );
    attempt.then(move |focused| {
        if focused || elapsed >= FOCUS_FOR {
            return Task::none();
        }
        let step = focus_step(elapsed);
        Task::perform(sleep(step), |_| ()).then(move |_| focus_try(id, elapsed + step))
    })
}

/// A key that reached the panel past its text field (the field was not focused yet, or another
/// control of the panel was): the text it types, for the field to take with the focus, as the
/// launcher does. `None` for a key that types nothing, or one with Ctrl, Alt or the logo key.
pub fn stray_text(key: &iced::keyboard::Key, mods: iced::keyboard::Modifiers) -> Option<String> {
    use iced::keyboard::{Key, key::Named};
    if mods.control() || mods.alt() || mods.logo() {
        return None;
    }
    match key.as_ref() {
        Key::Character(c) => Some(c.to_owned()),
        Key::Named(Named::Space) => Some(" ".into()),
        _ => None,
    }
}

/// Waits on the services' runtime, so it works whatever executor polls it (and only starts
/// when polled).
pub async fn sleep(delay: Duration) {
    let _ = crate::services::hub::runtime()
        .spawn(tokio::time::sleep(delay))
        .await;
}

/// Set a dotted config key in the shell's file, as Config.qml's `setNestedValue` (both shells
/// see the change through their watch).
pub fn set_config(key: &str, value: Value) {
    let path = crate::config::path();
    match crate::config::Store::load(&path) {
        Ok(mut store) => {
            if let Err(e) = store.set(key, value) {
                tracing::warn!("config: {key}: {e}");
            }
        }
        Err(e) => tracing::warn!("config: {e}"),
    }
}

/// Put text on the Wayland clipboard (`Quickshell.clipboardText = ...`).
pub fn copy_text(text: &str) {
    crate::panels::launcher::apps::sh_args("printf '%s' \"$1\" | wl-copy", &[text]);
}

/// The login name.
pub fn user() -> String {
    std::env::var("USER").unwrap_or_else(|_| {
        // SAFETY: getuid never fails.
        let uid = unsafe { libc::getuid() };
        format!("{uid}")
    })
}

/// Whether to cut instead of pixelating.
pub fn reduced_motion(ctx: &crate::core::panel::Ctx) -> bool {
    ctx.config.motion.reduced
}
