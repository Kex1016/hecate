//! The Alt+Tab switcher, drawn by the compositor (like the Mod+W overview): every window in
//! most recently used order, one card each with a live preview, on the focused output.
//!
//! `alt_tab_next` / `alt_tab_prev` open it (the first press selects the window used before
//! the focused one) and move the selection. Releasing the modifiers held when it opened
//! switches to the selected window, as do Return, `alt_tab_commit` and a click on a card;
//! Escape and `alt_tab_cancel` close it and leave focus alone. A quick Alt+Tab switches
//! without showing it at all. The keyboard stays with the focused window: only the keys
//! that drive the switcher are kept from it while it is open.

pub mod layout;
pub mod render;

use std::time::Duration;

use smithay::desktop::Window;
use smithay::input::keyboard::Keysym;
use smithay::output::Output;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::utils::{Logical, Point};

use crate::anim::Animation;
use crate::config::keys::Modifiers;
use crate::render::look::{self, Look};
use crate::state::State;
use crate::wm::{WindowExt, Wm};
use layout::{Geometry, Row};

/// How long Alt+Tab is held before the switcher shows: a quick tap switches without it.
pub const SHOW_DELAY: Duration = Duration::from_millis(120);

#[derive(Default)]
pub struct AltTab {
    pub open: bool,
    /// The windows when it opened, most recently used first. Windows that close drop out.
    pub entries: Vec<Window>,
    pub index: usize,
    /// The first card in view, when there are more than fit.
    pub first: usize,
    /// Modifiers held when it opened: releasing all of them switches. Empty when opened
    /// from IPC or a bind without modifiers; then it stays until a key or click decides.
    pub hold: Modifiers,
    /// When it opened, for the show delay.
    pub opened_at: Duration,
    /// Past the show delay: drawn.
    pub shown: bool,
    /// Larger text and stronger contrast, as set when it opened.
    pub look: Look,
    /// The opening or closing transition, while it runs.
    pub anim: Option<Animation>,
    /// Where it is drawn, at the last layout. Kept through the closing transition.
    pub geometry: Option<Geometry>,
    /// Buttons it took the press of, whose releases it swallows too.
    pub(crate) pressed: Vec<u32>,
    /// What drawing keeps between frames (stable buffers and ids, for damage).
    pub(crate) cache: render::Cache,
}

/// What a key does while the switcher is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Next,
    Prev,
    Commit,
    Cancel,
}

/// The switcher's key for a press, if it is one: Tab and Shift+Tab, the arrows, Return and
/// Escape. Everything else goes where it would anyway.
pub fn key_for(sym: Keysym, mods: Modifiers) -> Option<Key> {
    Some(match sym {
        Keysym::Tab if mods.contains(Modifiers::SHIFT) => Key::Prev,
        Keysym::Tab | Keysym::Right | Keysym::Down => Key::Next,
        Keysym::ISO_Left_Tab | Keysym::Left | Keysym::Up => Key::Prev,
        Keysym::Return | Keysym::KP_Enter => Key::Commit,
        Keysym::Escape => Key::Cancel,
        _ => return None,
    })
}

impl AltTab {
    /// Open, or still showing its closing transition.
    pub fn is_visible(&self, now: Duration) -> bool {
        (self.open && self.shown) || self.anim.as_ref().is_some_and(|a| !a.is_done(now))
    }

    /// Something changes on screen without input: a transition is running. Waiting out the
    /// show delay is a timer's job (`wait_to_show_alt_tab`), not a redraw per frame.
    pub fn animating(&self, now: Duration) -> bool {
        self.anim.as_ref().is_some_and(|a| !a.is_done(now))
    }

    /// How far it is shown: 0 → 1 while opening, 1 → 0 while closing.
    pub fn progress(&self, now: Duration) -> f64 {
        match &self.anim {
            Some(a) => a.presence(now, !self.open),
            None if self.open && self.shown => 1.0,
            None => 0.0,
        }
    }

    /// The window that would be switched to.
    pub fn selected(&self) -> Option<&Window> {
        self.entries.get(self.index)
    }

    fn step(&mut self, step: isize) {
        let n = self.entries.len() as isize;
        if n == 0 {
            return;
        }
        self.index = ((self.index as isize + step).rem_euclid(n)) as usize;
    }
}

impl State {
    /// Every window, most recently used first (minimized ones and other workspaces' too).
    fn alt_tab_windows(&self) -> Vec<Window> {
        let mut windows: Vec<Window> = Vec::new();
        for w in self.hecate.wm.all_windows() {
            // An omnipresent window is listed by every workspace.
            if !windows.contains(w) {
                windows.push(w.clone());
            }
        }
        windows.sort_by_key(|w| std::cmp::Reverse(w.data().focus_serial));
        windows
    }

    /// `alt_tab_next` (`step` 1) and `alt_tab_prev` (-1): open the switcher, or move its
    /// selection.
    pub fn alt_tab(&mut self, step: isize) {
        if self.hecate.alt_tab.open {
            self.hecate.alt_tab.step(step);
            self.relayout_alt_tab();
            return;
        }
        if self.hecate.wm.is_locked() || self.hecate.overview.open || self.keyboard_on_exclusive_layer() {
            return;
        }
        let entries = self.alt_tab_windows();
        if entries.is_empty() {
            return;
        }
        let n = entries.len();
        // Forward starts on the window used before the focused one; with nothing focused
        // (a layer surface has the keyboard), on the last used one.
        let focused_first = self.focused_window().as_ref() == entries.first();
        let index = match step {
            s if s >= 0 && focused_first => 1.min(n - 1),
            s if s >= 0 => 0,
            _ => n - 1,
        };
        let now = self.hecate.wm.clock.now();
        let hold = self.modifiers_now();
        let t = &mut self.hecate.alt_tab;
        t.open = true;
        t.entries = entries;
        t.index = index;
        t.first = 0;
        t.hold = hold;
        t.opened_at = now;
        t.shown = false;
        t.look = look::read();
        // A transition still closing from last time is cut.
        t.anim = None;
        t.pressed.clear();
        self.relayout_alt_tab();
        self.hecate.queue_redraw_all();
        self.wait_to_show_alt_tab();
    }

    /// Wake up when the show delay is over: `refresh_alt_tab`, which runs on every turn of the
    /// event loop, then shows the switcher.
    fn wait_to_show_alt_tab(&mut self) {
        let opened_at = self.hecate.alt_tab.opened_at;
        let timer = Timer::from_duration(SHOW_DELAY);
        let armed = self.hecate.event_loop.insert_source(timer, move |_, _, state| {
            let t = &state.hecate.alt_tab;
            if !t.open || t.shown || t.opened_at != opened_at {
                return TimeoutAction::Drop;
            }
            // The timer's clock and the animations' are read apart: not early.
            let left = (opened_at + SHOW_DELAY).saturating_sub(state.hecate.wm.clock.now());
            if left.is_zero() {
                TimeoutAction::Drop
            } else {
                TimeoutAction::ToDuration(left.max(Duration::from_millis(1)))
            }
        });
        if let Err(err) = armed {
            tracing::warn!("no timer for the Alt+Tab delay: {err}");
        }
    }

    /// Switch to the selected window and close.
    pub fn alt_tab_commit(&mut self) {
        if !self.hecate.alt_tab.open {
            return;
        }
        let window = self.hecate.alt_tab.selected().cloned();
        self.close_alt_tab();
        if let Some(w) = window {
            // A picked window is shown, whatever hid the desktop, and comes to the front.
            self.hecate.wm.show_desktop = false;
            self.activate_window(&w);
            self.hecate.wm.raise(&w);
        }
    }

    /// Close and leave focus where it is.
    pub fn alt_tab_cancel(&mut self) {
        self.close_alt_tab();
    }

    fn close_alt_tab(&mut self) {
        let t = &self.hecate.alt_tab;
        if !t.open {
            return;
        }
        // Shown: it goes the way it came. A quick tap never showed anything.
        let anim = if t.shown {
            self.alt_tab_transition(true)
        } else {
            None
        };
        let t = &mut self.hecate.alt_tab;
        t.open = false;
        t.anim = anim;
        t.hold = Modifiers::empty();
        if t.anim.is_none() {
            t.clear();
        }
        self.hecate.queue_redraw_all();
    }

    /// The layer surfaces' open or close transition (the switcher appears the way the
    /// shell's panels do), carrying on from how far it is shown.
    fn alt_tab_transition(&self, closing: bool) -> Option<Animation> {
        let config = &self.hecate.config.animations;
        let anim = if closing {
            &config.layer_close
        } else {
            &config.layer_open
        };
        let clock = &self.hecate.wm.clock;
        let shown = self.hecate.alt_tab.progress(clock.now());
        Animation::start_from(clock, config, anim, shown, closing)
    }

    /// Lay the switcher out on the focused output, scrolled so the selection is in view.
    pub(crate) fn relayout_alt_tab(&mut self) {
        let output = self
            .hecate
            .wm
            .focused_output
            .clone()
            .or_else(|| self.hecate.wm.outputs().next().cloned());
        let Some(output) = output else {
            self.hecate.alt_tab.geometry = None;
            return;
        };
        let geo = Wm::output_geometry(&output);
        let t = &mut self.hecate.alt_tab;
        let row = Row::new(geo.size.w, t.look);
        t.first = layout::scroll(t.first, t.index, row.fit, t.entries.len());
        let footer_w = t.look.px(render::footer_width());
        let new = Geometry::new(output.name(), geo, row, t.entries.len(), t.first, footer_w);
        if let Some(old) = t.geometry.replace(new)
            && old.output != output.name()
        {
            self.hecate.queue_redraw_all();
        }
        self.hecate.queue_redraw(&output);
    }

    /// A key press while the switcher is open.
    pub(crate) fn alt_tab_key(&mut self, key: Key) {
        match key {
            Key::Next => self.alt_tab(1),
            Key::Prev => self.alt_tab(-1),
            Key::Commit => self.alt_tab_commit(),
            Key::Cancel => self.alt_tab_cancel(),
        }
    }

    /// After a key release: the modifiers it opened with are all up, so switch.
    pub(crate) fn alt_tab_check_hold(&mut self) {
        let t = &self.hecate.alt_tab;
        if t.open && !t.hold.is_empty() && !self.modifiers_now().intersects(t.hold) {
            self.alt_tab_commit();
        }
    }

    /// A button press or release. True when the switcher took it: a press on its panel
    /// (a card switches to its window) and that button's release.
    pub(crate) fn alt_tab_button(&mut self, pos: Point<f64, Logical>, button: u32, pressed: bool) -> bool {
        if !pressed {
            let t = &mut self.hecate.alt_tab;
            if let Some(i) = t.pressed.iter().position(|b| *b == button) {
                t.pressed.remove(i);
                self.hecate.suppressed_buttons.retain(|b| *b != button);
                return true;
            }
            return false;
        }
        let now = self.hecate.wm.clock.now();
        let t = &self.hecate.alt_tab;
        if !t.open || !t.shown || !t.is_visible(now) {
            return false;
        }
        let Some(g) = t.geometry.as_ref() else {
            return false;
        };
        if !g.panel.to_f64().contains(pos) {
            return false;
        }
        let card = g.card_at(pos);
        let t = &mut self.hecate.alt_tab;
        t.pressed.push(button);
        self.hecate.suppressed_buttons.push(button);
        if button == crate::config::keys::BTN_LEFT
            && let Some(i) = card
        {
            self.hecate.alt_tab.index = i;
            self.alt_tab_commit();
        }
        true
    }

    /// Once per loop iteration: show it once the delay is over, close it for a lock, the
    /// overview or an exclusive-keyboard layer surface, follow windows that close and the
    /// focused output, and drop a finished transition.
    pub(crate) fn refresh_alt_tab(&mut self) {
        let now = self.hecate.wm.clock.now();
        if self.hecate.alt_tab.open {
            if self.hecate.wm.is_locked() {
                // Gone in the same frame, nothing switched.
                self.hecate.alt_tab.open = false;
                self.hecate.alt_tab.clear();
                self.hecate.queue_redraw_all();
                return;
            }
            if self.hecate.overview.open || self.keyboard_on_exclusive_layer() {
                self.alt_tab_cancel();
                return;
            }
            let alive: Vec<Window> = self.alt_tab_windows();
            let t = &self.hecate.alt_tab;
            if t.entries.iter().any(|w| !alive.contains(w)) {
                let current = t.selected().cloned();
                let old_index = t.index;
                let kept: Vec<Window> = t.entries.iter().filter(|w| alive.contains(w)).cloned().collect();
                if kept.is_empty() {
                    self.alt_tab_cancel();
                    return;
                }
                let index = current
                    .and_then(|c| kept.iter().position(|w| *w == c))
                    .unwrap_or(old_index.min(kept.len() - 1));
                let t = &mut self.hecate.alt_tab;
                t.entries = kept;
                t.index = index;
                self.relayout_alt_tab();
            }
            let focused = self.hecate.wm.focused_output.as_ref().map(|o| o.name());
            let on = self.hecate.alt_tab.geometry.as_ref().map(|g| g.output.clone());
            if focused.is_some() && focused != on {
                self.relayout_alt_tab();
            }
            let t = &self.hecate.alt_tab;
            if !t.shown && now >= t.opened_at + SHOW_DELAY {
                let anim = self.alt_tab_transition(false);
                let t = &mut self.hecate.alt_tab;
                t.shown = true;
                t.anim = anim;
                self.relayout_alt_tab();
            }
        }
        let t = &mut self.hecate.alt_tab;
        if t.anim.as_ref().is_some_and(|a| a.is_done(now)) {
            t.anim = None;
            if !t.open {
                t.clear();
            }
            self.hecate.queue_redraw_all();
        }
    }

    /// A window committed: redraw the output its card is on, if it has one there.
    pub(crate) fn alt_tab_window_commit(&mut self, window: &Window) {
        let now = self.hecate.wm.clock.now();
        let t = &self.hecate.alt_tab;
        if !t.is_visible(now) || !t.entries.contains(window) {
            return;
        }
        let output = t
            .geometry
            .as_ref()
            .and_then(|g| self.hecate.wm.output_by_name(&g.output).cloned());
        if let Some(o) = output {
            self.hecate.queue_redraw(&o);
        }
    }
}

impl AltTab {
    /// Closed and done: forget the windows and what was drawn for them.
    fn clear(&mut self) {
        self.entries.clear();
        self.index = 0;
        self.first = 0;
        self.shown = false;
        self.anim = None;
        self.geometry = None;
        self.cache.clear();
    }
}

impl crate::state::Hecate {
    /// Windows whose cards are on `output` but that are not on it themselves (another
    /// workspace, minimized, another output): they get frame callbacks from it while the
    /// switcher shows them, so their previews stay live.
    pub(crate) fn alt_tab_extra_windows(&self, output: &Output) -> Vec<Window> {
        let now = self.wm.clock.now();
        let t = &self.alt_tab;
        if !t.is_visible(now) || t.geometry.as_ref().is_none_or(|g| g.output != output.name()) {
            return Vec::new();
        }
        let on = self.wm.windows_on_output(output);
        t.entries.iter().filter(|w| !on.contains(w)).cloned().collect()
    }
}
