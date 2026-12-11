//! What N7's panels (launcher, session, polkit, share picker, region selector) share: the
//! full-screen layer they sit on, the veil under them, focusing a field once its surface is up,
//! writing a config key, and the clipboard.

use std::cell::Cell;
use std::sync::Mutex;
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
/// not taken back. It also stops when another `focus` starts (any panel's), when the panel that
/// asked has no surface left ([`focus_settle`]), and after [`FOCUS_FOR`]. Each try unfocuses
/// every other field in every shell window, so tries for a closed panel would keep taking the
/// focus from the panel opened next (R5 #6).
pub fn focus<M: Send + 'static>(id: &'static str) -> Task<M> {
    let generation = focus_state().begin(PANEL.with(Cell::get));
    focus_try(id, generation, Duration::ZERO).discard()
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

/// The [`focus`] that may still try: the latest one, and the panel it was asked from.
#[derive(Debug, Default)]
pub struct Focusing {
    generation: u64,
    panel: Option<&'static str>,
}

impl Focusing {
    /// A new [`focus`] from `panel`: every earlier one stops.
    pub fn begin(&mut self, panel: Option<&'static str>) -> u64 {
        self.generation += 1;
        self.panel = panel;
        self.generation
    }

    /// Whether the [`focus`] numbered `generation` may still try.
    pub fn live(&self, generation: u64) -> bool {
        self.generation == generation
    }

    /// Stop the current [`focus`] if `closed` says its panel has no surface left.
    pub fn settle(&mut self, closed: impl Fn(&str) -> bool) {
        if self.panel.is_some_and(closed) {
            self.generation += 1;
            self.panel = None;
        }
    }
}

fn focus_state() -> std::sync::MutexGuard<'static, Focusing> {
    static STATE: Mutex<Focusing> = Mutex::new(Focusing {
        generation: 0,
        panel: None,
    });
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

thread_local! {
    /// The panel the core is calling now ([`as_panel`]).
    static PANEL: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// Run `f` as panel `name`: a [`focus`] it asks for belongs to that panel. The core calls every
/// panel through this.
pub fn as_panel<R>(name: &'static str, f: impl FnOnce() -> R) -> R {
    let before = PANEL.with(|p| p.replace(Some(name)));
    let r = f();
    PANEL.with(|p| p.set(before));
    r
}

/// After the core has asked every panel for its surfaces: a [`focus`] whose panel has none
/// left stops (`closed(name)`).
pub fn focus_settle(closed: impl Fn(&str) -> bool) {
    focus_state().settle(closed);
}

fn focus_try(id: &'static str, generation: u64, elapsed: Duration) -> Task<()> {
    if !focus_state().live(generation) {
        return Task::none();
    }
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
        Task::perform(sleep(step), |_| ()).then(move |_| focus_try(id, generation, elapsed + step))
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
    ctx.config.motion.reduced || GAME_MODE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Game Mode is on: every transition is a cut, as with reduced motion (the QML
/// `Appearance.animation.cut`). The quick panel, which owns the toggle, sets it.
pub static GAME_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
mod tests {
    use super::*;

    /// R5 #6: a focus stops when another starts, or when its panel has no surface left.
    #[test]
    fn a_focus_stops_when_superseded_or_its_panel_closes() {
        let mut f = Focusing::default();
        let ask = f.begin(Some("claudeAsk"));
        assert!(f.live(ask));
        // still open: it keeps trying
        f.settle(|name| name == "launcher");
        assert!(f.live(ask));
        // the ask closed (Esc within the first second)
        f.settle(|name| name == "claudeAsk");
        assert!(!f.live(ask));

        let settings = f.begin(Some("settings"));
        let cards = f.begin(Some("appleCards"));
        assert!(!f.live(settings), "the cards took the focus");
        assert!(f.live(cards));
        // a focus asked outside any panel stops only when another starts
        let loose = f.begin(None);
        f.settle(|_| true);
        assert!(f.live(loose));
    }

    #[test]
    fn as_panel_names_the_caller_and_restores_it() {
        assert_eq!(PANEL.with(Cell::get), None);
        let inner = as_panel("launcher", || {
            as_panel("polkit", || PANEL.with(Cell::get)) == Some("polkit")
                && PANEL.with(Cell::get) == Some("launcher")
        });
        assert!(inner);
        assert_eq!(PANEL.with(Cell::get), None);
    }
}
