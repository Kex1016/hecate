//! The keyboard's settings while hecate runs: the keymap, num lock, and the layout, which is one
//! for everything or one per window (`keyboard.layout_scope`).

use smithay::input::keyboard::{Layout, XkbConfig};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use crate::config::action::LayoutRef;
use crate::config::{Keyboard, LayoutScope};
use crate::state::State;
use crate::wm::WindowExt;

/// Whose layout is in force, with `layout_scope = "window"`. Layouts are kept by name, so that
/// they survive a reload that changes the list.
#[derive(Debug, Default)]
pub struct WindowLayouts {
    /// The focus `owner` was worked out from.
    focus: Option<WlSurface>,
    owner: Option<Owner>,
    /// The layout of everything that isn't a window: the launcher, the lock screen.
    others: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    Window(u64),
    Others,
}

/// Whether two configs ask for the same keymap.
fn same_keymap(a: &Keyboard, b: &Keyboard) -> bool {
    // Spelled out, so that a new setting has to be put on one side or the other.
    let Keyboard {
        layout,
        variant,
        model,
        options,
        rules,
        repeat_rate: _,
        repeat_delay: _,
        numlock: _,
        layout_scope: _,
    } = a;
    *layout == b.layout
        && *variant == b.variant
        && *model == b.model
        && *options == b.options
        && *rules == b.rules
}

impl State {
    /// The keyboard settings changed from `old`. What the user set by hand since (the layout,
    /// caps lock, num lock) stays, unless its own setting is what changed.
    pub fn apply_keyboard_config(&mut self, old: &Keyboard) {
        let kb = self.hecate.config.keyboard.clone();
        let keyboard = self.hecate.seat.get_keyboard().unwrap();
        if !same_keymap(old, &kb) {
            let layout = self.layout_name();
            let before = keyboard.modifier_state();
            let xkb = XkbConfig {
                rules: &kb.rules,
                model: &kb.model,
                layout: &kb.layout,
                variant: &kb.variant,
                options: (!kb.options.is_empty()).then(|| kb.options.clone()),
            };
            if let Err(err) = keyboard.set_xkb_config(self, xkb) {
                tracing::warn!("error applying keymap: {err:?}");
            }
            // The new keymap starts on its first layout with nothing locked.
            self.set_lock_keys(before.caps_lock, before.num_lock);
            self.set_layout_named(Some(&layout));
        }
        if old.numlock != kb.numlock {
            self.set_lock_keys(keyboard.modifier_state().caps_lock, kb.numlock);
        }
        keyboard.change_repeat_info(kb.repeat_rate, kb.repeat_delay);
        self.sync_layout();
    }

    fn set_lock_keys(&mut self, caps_lock: bool, num_lock: bool) {
        let keyboard = self.hecate.seat.get_keyboard().unwrap();
        let mut mods = keyboard.modifier_state();
        if (mods.caps_lock, mods.num_lock) == (caps_lock, num_lock) {
            return;
        }
        mods.caps_lock = caps_lock;
        mods.num_lock = num_lock;
        let layout = self.layout_name();
        keyboard.set_modifier_state(mods);
        // smithay puts the first layout back with it, and tells neither the client nor the LEDs.
        self.set_layout_named(Some(&layout));
        keyboard.advertise_modifier_state(self);
        self.backend.update_led_state(keyboard.led_state());
    }

    fn layout_name(&mut self) -> String {
        let keyboard = self.hecate.seat.get_keyboard().unwrap();
        keyboard.with_xkb_state(self, |ctx| {
            let xkb = ctx.xkb().lock().unwrap();
            xkb.layout_name(xkb.active_layout()).to_owned()
        })
    }

    /// Switch to the layout called `name`, or to the first one if there is none by that name.
    fn set_layout_named(&mut self, name: Option<&str>) {
        let keyboard = self.hecate.seat.get_keyboard().unwrap();
        keyboard.with_xkb_state(self, |mut ctx| {
            let (active, wanted) = {
                let xkb = ctx.xkb().lock().unwrap();
                let wanted = xkb.layouts().find(|l| Some(xkb.layout_name(*l)) == name);
                (xkb.active_layout(), wanted.unwrap_or(Layout(0)))
            };
            if active != wanted {
                ctx.set_layout(wanted);
            }
        });
    }

    pub fn switch_layout(&mut self, r: LayoutRef) {
        // The switch is for what has the keyboard now.
        self.sync_layout();
        let keyboard = self.hecate.seat.get_keyboard().unwrap();
        keyboard.with_xkb_state(self, |mut ctx| match &r {
            LayoutRef::Named(n) if n == "next" => ctx.cycle_next_layout(),
            LayoutRef::Named(n) if n == "prev" => ctx.cycle_prev_layout(),
            LayoutRef::Index(i) => ctx.set_layout(Layout(*i)),
            LayoutRef::Named(name) => {
                let found = {
                    let xkb = ctx.xkb().lock().unwrap();
                    xkb.layouts().find(|l| xkb.layout_name(*l) == name)
                };
                if let Some(l) = found {
                    ctx.set_layout(l);
                }
            }
        });
    }

    /// With `layout_scope = "window"`: if the keyboard moved to another window, put away the
    /// layout of the one that had it and take out this one's.
    ///
    /// Runs before every key and on every turn of the event loop rather than where the focus is
    /// set, because smithay's popup grabs move the focus on their own. A layout switched by an
    /// xkb option (`grp:alt_shift_toggle`) is noticed the same way, when its window loses the
    /// keyboard.
    pub(crate) fn sync_layout(&mut self) {
        if self.hecate.config.keyboard.layout_scope != LayoutScope::Window {
            if self.hecate.window_layouts.owner.is_some() {
                self.hecate.window_layouts = WindowLayouts::default();
                for window in self.hecate.wm.all_windows() {
                    window.data().keyboard_layout = None;
                }
            }
            return;
        }
        // With no focus nobody types: the layout waits for whoever is next.
        let Some(focus) = self.keyboard_focus() else {
            return;
        };
        if self.hecate.window_layouts.focus.as_ref() == Some(&focus) {
            return;
        }
        let owner = match self.hecate.window_with_popups(&focus) {
            Some(window) => Owner::Window(window.wid()),
            None => Owner::Others,
        };
        self.hecate.window_layouts.focus = Some(focus);
        let Some(previous) = self.hecate.window_layouts.owner.replace(owner) else {
            // The first one keeps the layout it finds.
            return;
        };
        if previous == owner {
            return;
        }
        let layout = self.layout_name();
        match previous {
            Owner::Window(id) => {
                if let Some(window) = self.hecate.wm.window_by_id(id) {
                    window.data().keyboard_layout = Some(layout);
                }
            }
            Owner::Others => self.hecate.window_layouts.others = Some(layout),
        }
        let wanted = match owner {
            Owner::Window(id) => {
                let window = self.hecate.wm.window_by_id(id);
                window.and_then(|w| w.data().keyboard_layout.clone())
            }
            Owner::Others => self.hecate.window_layouts.others.clone(),
        };
        self.set_layout_named(wanted.as_deref());
    }
}
