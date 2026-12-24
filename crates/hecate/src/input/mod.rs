//! Input handling: keyboard binds, pointer focus, mouse binds.

pub mod a11y;
pub mod caret;
pub mod chord;
pub mod corners;
pub mod gestures;
pub mod grabs;
pub mod idle_pointer;
pub mod keyboard;
pub mod menu;
pub mod pointer_lock;
pub mod shortcuts;
pub mod tablet;
pub mod touch;

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::time::{Duration, Instant};

use smithay::backend::input::{
    AbsolutePositionEvent, Axis, AxisSource, ButtonState, Device, Event, InputBackend, InputEvent, KeyState,
    KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent, ProximityState,
    TabletToolButtonEvent, TabletToolProximityEvent, TabletToolTipEvent, TabletToolTipState,
};
use smithay::desktop::{Window, WindowSurfaceType, layer_map_for_output};
use smithay::input::keyboard::FilterResult;
use smithay::input::pointer::{AxisFrame, ButtonEvent, MotionEvent, RelativeMotionEvent};
use smithay::reexports::wayland_server::Resource;
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point, SERIAL_COUNTER, Serial};
use smithay::wayland::pointer_constraints::{PointerConstraint, with_pointer_constraint};
use smithay::wayland::shell::wlr_layer::Layer;

use crate::config::action::Action;
use crate::config::binds::{BindValue, MouseContext};
use crate::config::keys::{Modifiers, Trigger};
use crate::state::State;
use crate::wm::{WindowExt, Wm};

/// Pointer travel that counts as the user touching the mouse, as in cakeos-remote-root.py.
pub const WAKE_MOTION: f64 = 10.0;
pub const WAKE_WINDOW: Duration = Duration::from_secs(1);

/// Where an input event came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputOrigin {
    Physical,
    /// A uinput device (Sunshine, ydotool, Steam Input).
    Virtual,
}

enum WakeActivity {
    Press,
    /// Pointer travel, |dx| + |dy|.
    Motion(f64),
}

/// True for a sysfs path under `/sys/devices/virtual/input/`, where uinput puts its devices.
/// uhid devices (Bluetooth keyboards and mice) sit under `/sys/devices/virtual/misc/uhid/`
/// and are physical.
pub fn is_uinput_syspath(path: &Path) -> bool {
    path.starts_with("/sys/devices/virtual/input/")
}

/// Pointer travel of one device over the last `WAKE_WINDOW`.
#[derive(Debug, Default)]
pub struct MotionWindow {
    moves: VecDeque<(Instant, f64)>,
    total: f64,
}

impl MotionWindow {
    /// Adds travel at `now`; true once the window holds `WAKE_MOTION` or more.
    pub fn add(&mut self, units: f64, now: Instant) -> bool {
        self.moves.push_back((now, units));
        self.total += units;
        while let Some(&(at, old)) = self.moves.front() {
            if now.saturating_duration_since(at) <= WAKE_WINDOW {
                break;
            }
            self.total -= old;
            self.moves.pop_front();
        }
        self.total >= WAKE_MOTION
    }
}

/// What is known about each input device: whether it is virtual, and its recent motion.
#[derive(Debug, Default)]
pub struct InputDevices {
    origin: HashMap<String, InputOrigin>,
    motion: HashMap<String, MotionWindow>,
}

impl InputDevices {
    /// The device's origin, resolved once from its sysfs path. A path that can't be
    /// resolved counts as physical.
    pub fn origin_of<D: smithay::backend::input::Device>(&mut self, device: &D) -> InputOrigin {
        *self.origin.entry(device.id()).or_insert_with(|| {
            match device.syspath().map(|p| p.canonicalize().unwrap_or(p)) {
                Some(p) if is_uinput_syspath(&p) => InputOrigin::Virtual,
                _ => InputOrigin::Physical,
            }
        })
    }

    pub fn forget(&mut self, id: &str) {
        self.origin.remove(id);
        self.motion.remove(id);
    }

    fn motion(&mut self, id: &str, units: f64, now: Instant) -> bool {
        self.motion.entry(id.to_owned()).or_default().add(units, now)
    }
}

/// What's under a point.
#[derive(Debug, Clone, Default)]
pub struct PointContents {
    pub surface: Option<(WlSurface, Point<f64, Logical>)>,
    pub window: Option<Window>,
    /// Over a window's border (outside its geometry).
    pub on_border: bool,
}

/// The last press a client was given: a key, a button, a finger or the pen's tip.
#[derive(Debug, Clone)]
pub struct LastPress {
    pub client: ClientId,
    pub serial: Serial,
}

/// What a key event resolved to inside the keyboard filter.
enum KeyResult {
    Bind(BindValue, bool),
    Swallow,
    /// Ctrl+Alt+Fn: switch virtual terminal.
    Vt(i32),
    CancelPick,
    /// A key a `chord` request reads.
    Chord(crate::config::keys::KeyCombo),
    /// A press while the overview is open: its key, modifiers and typed character.
    Overview(smithay::input::keyboard::Keysym, Modifiers, Option<char>),
    /// A press that drives the open Alt+Tab switcher.
    AltTab(crate::alttab::Key),
    /// A press while the snap picker has the keyboard: its key, the digit on it, modifiers.
    Snap(smithay::input::keyboard::Keysym, Option<usize>, Modifiers),
    /// A press while the window menu is out: its key, the digit on it, modifiers.
    Menu(smithay::input::keyboard::Keysym, Option<usize>, Modifiers),
    /// A press of a client's shortcut (index into the registered list).
    ShortcutDown(usize),
    /// The release of a key whose press was a client's shortcut.
    ShortcutUp,
    /// The release chord while RemoteDesktop sessions run: take the input back.
    TakeBack,
}

impl State {
    /// A press goes to `surface` with `serial`: from now on that is the user's latest word, and
    /// any press before it (another client's, or this one's own) is stale.
    pub(super) fn note_press(&mut self, surface: Option<&WlSurface>, serial: Serial) {
        self.hecate.last_press = surface.and_then(|s| s.client()).map(|c| LastPress {
            client: c.id(),
            serial,
        });
    }

    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        self.hecate.idle_notifier_state.notify_activity(&self.hecate.seat);
        if let Some(origin) = self.classify_wake_input(&event) {
            self.on_user_input(origin);
        }
        let mut seen = crate::ipc::activity::Seen::of(&event);
        // Like `key_stream`: a key typed on the lock screen or into an exclusive-keyboard
        // layer surface (the polkit dialog) may be a password, and even a content-free
        // activity event would give away its timing. Decided before the key is handled, so
        // the Enter that unlocks or closes the dialog stays quiet too.
        if seen.is_some_and(|s| self.activity_is_private(s)) {
            seen = None;
        }
        // InputCapture: while an app has the input, it goes there and nowhere else
        if self.hecate.remote.capturing() && self.capture_input(&event) {
            return;
        }
        let before = self.hecate.pointer_location;
        let uses_pointer = crate::ipc::activity::Seen::of(&event).is_some_and(|s| {
            !matches!(
                s,
                crate::ipc::activity::Seen::KeyPress | crate::ipc::activity::Seen::Touch
            )
        });
        self.dispatch_input_event(event);
        if uses_pointer {
            self.show_pointer();
        }
        if let Some(seen) = seen {
            self.note_input_activity(seen, before);
        }
    }

    fn dispatch_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        match event {
            InputEvent::Keyboard { event } => self.on_keyboard::<I>(event),
            InputEvent::PointerMotion { event } => {
                self.hecate.zoom.absolute = false;
                self.on_pointer_motion::<I>(event);
            }
            InputEvent::PointerMotionAbsolute { event } => {
                self.hecate.zoom.absolute = true;
                self.on_pointer_motion_absolute::<I>(event);
            }
            InputEvent::PointerButton { event } => {
                let state = event.state();
                self.on_pointer_button::<I>(event);
                self.a11y_button_done(state);
            }
            InputEvent::PointerAxis { event } => {
                self.on_pointer_axis::<I>(event);
                self.a11y_wheel_done();
            }
            InputEvent::GestureSwipeBegin { event } => {
                self.on_swipe_begin::<I>(event);
                self.a11y_wheel_done();
            }
            InputEvent::GestureSwipeUpdate { event } => self.on_swipe_update::<I>(event),
            InputEvent::GestureSwipeEnd { event } => self.on_swipe_end::<I>(event),
            InputEvent::GesturePinchBegin { event } => {
                self.on_pinch_begin::<I>(event);
                self.a11y_wheel_done();
            }
            InputEvent::GesturePinchUpdate { event } => self.on_pinch_update::<I>(event),
            InputEvent::GesturePinchEnd { event } => self.on_pinch_end::<I>(event),
            InputEvent::GestureHoldBegin { event } => self.on_hold_begin::<I>(event),
            InputEvent::GestureHoldEnd { event } => self.on_hold_end::<I>(event),
            InputEvent::TouchDown { event } => {
                self.on_touch_down::<I>(event);
                self.a11y_button_done(ButtonState::Pressed);
            }
            InputEvent::TouchMotion { event } => self.on_touch_motion::<I>(event),
            InputEvent::TouchUp { event } => {
                self.on_touch_up::<I>(event);
                self.a11y_button_done(ButtonState::Released);
            }
            InputEvent::TouchCancel { .. } => self.touch_cancel(),
            InputEvent::TouchFrame { .. } => self.touch_frame(),
            InputEvent::DeviceAdded { device } => {
                self.on_tablet_added(&device);
                self.backend.on_device_added(&device, &self.hecate.config);
            }
            InputEvent::DeviceRemoved { device } => self.on_tablet_removed(&device),
            InputEvent::TabletToolAxis { event } => self.on_tablet_axis::<I>(event),
            InputEvent::TabletToolProximity { event } => self.on_tablet_proximity::<I>(event),
            InputEvent::TabletToolTip { event } => {
                let state = match event.tip_state() {
                    TabletToolTipState::Down => ButtonState::Pressed,
                    TabletToolTipState::Up => ButtonState::Released,
                };
                self.on_tablet_tip::<I>(event);
                self.a11y_button_done(state);
            }
            InputEvent::TabletToolButton { event } => {
                let state = event.button_state();
                self.on_tablet_button::<I>(event);
                self.a11y_button_done(state);
            }
            _ => {}
        }
    }

    /// Whether `event` counts as the user's input for waking the outputs, and where it came
    /// from. This follows cakeos-remote-root.py, which reads the same devices' evdev nodes:
    /// - keys, buttons, touches and the wheel count (its key presses and wheel events);
    /// - pointer motion counts once a device has moved `WAKE_MOTION` units, |dx| + |dy|,
    ///   within `WAKE_WINDOW`. libinput's unaccelerated deltas of a mouse or pointing stick
    ///   are its raw REL counts, so both count the same units;
    /// - a touchpad gesture starting (a finger resting or several moving) and a pen coming
    ///   into proximity count, standing in for the BTN_TOUCH and BTN_TOOL_* presses the
    ///   watcher sees, which libinput doesn't pass on as such;
    /// - absolute positions (stick drift, a pen hovering) never count.
    ///
    /// What still differs: gamepads (libinput doesn't handle them; the watcher counts their
    /// buttons), events libinput drops (palm and thumb detection, a motion event whose
    /// accelerated delta is zero), and a single finger touching a touchpad without moving
    /// before libinput's hold gesture starts.
    ///
    /// Also keeps the cache of which devices are virtual.
    fn classify_wake_input<I: InputBackend>(&mut self, event: &InputEvent<I>) -> Option<InputOrigin> {
        let (device, activity): (I::Device, Option<WakeActivity>) = match event {
            InputEvent::DeviceAdded { device } => {
                self.hecate.input_devices.origin_of(device);
                return None;
            }
            InputEvent::DeviceRemoved { device } => {
                self.hecate.input_devices.forget(&device.id());
                return None;
            }
            InputEvent::Keyboard { event } => (
                event.device(),
                (event.state() == KeyState::Pressed).then_some(WakeActivity::Press),
            ),
            InputEvent::PointerButton { event } => (
                event.device(),
                (event.state() == ButtonState::Pressed).then_some(WakeActivity::Press),
            ),
            InputEvent::PointerAxis { event } => {
                let moved = |axis| {
                    event.amount(axis).is_some_and(|a| a != 0.0)
                        || event.amount_v120(axis).is_some_and(|a| a != 0.0)
                };
                (
                    event.device(),
                    (moved(Axis::Horizontal) || moved(Axis::Vertical)).then_some(WakeActivity::Press),
                )
            }
            InputEvent::PointerMotion { event } => (
                event.device(),
                Some(WakeActivity::Motion(
                    event.delta_x_unaccel().abs() + event.delta_y_unaccel().abs(),
                )),
            ),
            InputEvent::TouchDown { event } => (event.device(), Some(WakeActivity::Press)),
            InputEvent::GestureSwipeBegin { event } => (event.device(), Some(WakeActivity::Press)),
            InputEvent::GesturePinchBegin { event } => (event.device(), Some(WakeActivity::Press)),
            InputEvent::GestureHoldBegin { event } => (event.device(), Some(WakeActivity::Press)),
            InputEvent::TabletToolProximity { event } => (
                event.device(),
                (event.state() == ProximityState::In).then_some(WakeActivity::Press),
            ),
            InputEvent::TabletToolTip { event } => (
                event.device(),
                (event.tip_state() == TabletToolTipState::Down).then_some(WakeActivity::Press),
            ),
            InputEvent::TabletToolButton { event } => (
                event.device(),
                (event.button_state() == ButtonState::Pressed).then_some(WakeActivity::Press),
            ),
            _ => return None,
        };
        let origin = self.hecate.input_devices.origin_of(&device);
        let active = match activity? {
            WakeActivity::Press => true,
            WakeActivity::Motion(units) => {
                self.hecate
                    .input_devices
                    .motion(&device.id(), units, Instant::now())
            }
        };
        active.then_some(origin)
    }

    /// The user did something on a device of this origin. Virtual input (uinput: Sunshine,
    /// ydotool) never wakes anything. Physical input powers the outputs back on when
    /// `power-off-outputs` turned them off, and removes the virtual outputs that were added
    /// while every monitor was off (remote mode), which puts the windows back
    /// (`virtual_output_removing`). One added at the desk, with a monitor on, stays.
    pub fn on_user_input(&mut self, origin: InputOrigin) {
        if origin == InputOrigin::Virtual || !self.hecate.wake_outputs_on_input {
            return;
        }
        self.hecate.wake_outputs_on_input = false;
        self.backend.set_outputs_powered(&mut self.hecate, true);
        let names: Vec<String> = self
            .hecate
            .virtual_outputs
            .iter()
            .filter(|v| v.added_dark)
            .map(|v| v.output.name())
            .collect();
        for name in names {
            self.virtual_output_remove(&name);
        }
    }

    pub(crate) fn modifiers_now(&self) -> Modifiers {
        let kb = self.hecate.seat.get_keyboard().unwrap();
        Modifiers::from_xkb(&kb.modifier_state())
    }

    fn shortcuts_inhibited(&self) -> bool {
        let kb = self.hecate.seat.get_keyboard().unwrap();
        kb.current_focus().is_some_and(|f| {
            self.hecate
                .shortcut_inhibitors
                .contains(&crate::utils::root_surface(&f))
                || self.hecate.shortcut_inhibitors.contains(&f)
        })
    }

    fn on_keyboard<I: InputBackend>(&mut self, event: I::KeyboardKeyEvent) {
        self.on_key(event.key_code(), event.state(), Event::time(&event));
    }

    /// A key of a real keyboard, through the accessibility helpers.
    pub(crate) fn on_key(
        &mut self,
        code: smithay::input::keyboard::Keycode,
        state: KeyState,
        time: smithay::backend::input::InputTime,
    ) {
        if !self.a11y_key(code, state, time) {
            self.handle_key(code, state, time);
        }
    }

    /// A key press or release, from any input backend.
    pub fn handle_key(
        &mut self,
        keycode: smithay::input::keyboard::Keycode,
        state: KeyState,
        time: smithay::backend::input::InputTime,
    ) {
        // The focus may have moved since the last turn of the event loop.
        self.sync_layout();
        let serial = SERIAL_COUNTER.next_serial();
        let pressed = state == KeyState::Pressed;
        let raw_code = keycode.raw();
        let inhibited = self.shortcuts_inhibited();
        let locked = self.hecate.wm.is_locked();
        // What is typed on the lock screen or into an exclusive-keyboard layer surface (the
        // polkit dialog) is a password: `hecate msg keys` gets nothing for it.
        // A key pressed then stays private until its release, which can come after the unlock
        // or after the dialog closed (R4 #18: the password's last key and Enter).
        let held_private = !pressed && self.hecate.private_keys.contains(&raw_code);
        let private = locked || self.keyboard_on_exclusive_layer() || held_private;
        if pressed && private {
            self.hecate.private_keys.push(raw_code);
        } else if !pressed {
            self.hecate.private_keys.retain(|k| *k != raw_code);
        }
        let keybinds_enabled = self.hecate.keybinds_enabled;
        let mod_key = self.hecate.mod_key;
        let binds = self.hecate.binds.clone();
        let was_suppressed = self.hecate.suppressed_keys.contains(&raw_code);
        let pending_tap = self.hecate.pending_mod_tap.take();
        // The pointer-lock release: ahead of every bind, but only while a lock is active, so
        // its keys (Mod+Escape) keep their bind the rest of the time. Works while a game
        // inhibits shortcuts, since that is when it's needed.
        // RemoteDesktop: the same chord ends every remote session, ahead of everything else
        let take_back_combo = if !locked && self.hecate.remote.has_desktop() {
            self.remote_release_combo()
        } else {
            None
        };
        let held = self.pointer_constraint_active() || self.pointer_held_by_warps().is_some();
        let release_combo = if locked || !held {
            None
        } else {
            self.release_pointer_lock_combo()
        };

        let picking = self.has_pending_pick();
        let chord = self.chord_takes(raw_code, pressed);
        // Not while a layer surface has the keyboard to itself: what is typed into a polkit
        // prompt is that prompt's alone, even before the overview has closed for it.
        let overview = self.hecate.overview.open && !self.keyboard_on_exclusive_layer();
        let alt_tab = self.hecate.alt_tab.open && !locked && !self.keyboard_on_exclusive_layer();
        let snap_picker = self.hecate.snap_layouts.picking && !locked && !self.keyboard_on_exclusive_layer();
        let menu_out = self.hecate.window_menu.is_open() && !locked && !self.keyboard_on_exclusive_layer();
        // Client shortcuts: only while nothing private, modal or inhibiting has the keys.
        let shortcuts = self.hecate.ipc.as_ref().map(|s| &s.shortcuts);
        let shortcut_held = !pressed && shortcuts.is_some_and(|s| s.is_held(raw_code));
        let shortcuts_live = pressed
            && !private
            && !overview
            && !alt_tab
            && !snap_picker
            && !menu_out
            && keybinds_enabled
            && !inhibited
            && shortcuts.is_some_and(|s| !s.is_empty());
        let keyboard = self.hecate.seat.get_keyboard().unwrap();
        let mut key_report: Option<hecate_ipc::KeyEvent> = None;
        let mut modifier_key = false;
        let (result, mods_changed) = keyboard.input_intercept(self, keycode, state, |st, mods, handle| {
            let modifiers = Modifiers::from_xkb(mods);
            {
                let sym = handle
                    .raw_latin_sym_or_raw_current_sym()
                    .unwrap_or_else(|| handle.modified_sym());
                let combo = crate::config::keys::KeyCombo {
                    modifiers,
                    trigger: Trigger::Keysym(sym),
                };
                key_report = Some(hecate_ipc::KeyEvent {
                    pressed,
                    keycode: raw_code,
                    keysym: smithay::input::keyboard::xkb::keysym_get_name(sym),
                    modifiers: combo
                        .to_string()
                        .split('+')
                        .rev()
                        .skip(1)
                        .map(String::from)
                        .collect(),
                    bind: combo.to_string(),
                    fired: None,
                });
            }
            if shortcut_held {
                // Its press went to a client's shortcut: so does its release, whatever the
                // modifiers are now.
                return FilterResult::Intercept(KeyResult::ShortcutUp);
            }
            let modified = handle.modified_sym().raw();
            let vt_key = (smithay::input::keyboard::keysyms::KEY_XF86Switch_VT_1
                ..=smithay::input::keyboard::keysyms::KEY_XF86Switch_VT_12)
                .contains(&modified);
            if chord && !(pressed && vt_key) {
                let sym = handle
                    .raw_latin_sym_or_raw_current_sym()
                    .unwrap_or_else(|| handle.modified_sym());
                return FilterResult::Intercept(KeyResult::Chord(crate::config::keys::KeyCombo {
                    modifiers,
                    trigger: Trigger::Keysym(sym),
                }));
            }
            if picking {
                if pressed && handle.modified_sym() == smithay::input::keyboard::Keysym::Escape {
                    return FilterResult::Intercept(KeyResult::CancelPick);
                }
                return FilterResult::Intercept(KeyResult::Swallow);
            }
            let sym = handle
                .raw_latin_sym_or_raw_current_sym()
                .unwrap_or_else(|| handle.modified_sym());
            let is_modifier_key = handle.modified_sym().is_modifier_key();
            modifier_key = is_modifier_key;

            if !pressed {
                // Modifier tap: the modifier released with nothing else pressed in between.
                if let Some(tap_mods) = pending_tap
                    && is_modifier_key
                {
                    let tap = binds.iter().find(|b| {
                        b.combo.trigger == Trigger::ModTap
                            && b.combo.modifiers.resolve(mod_key) == tap_mods
                            && b.value.tap.is_some()
                    });
                    if let Some(b) = tap
                        && (keybinds_enabled && (!inhibited || b.value.flags.allow_when_inhibited))
                        && (!locked || b.value.flags.allow_when_locked)
                        && (!overview || b.value.flags.allow_when_locked)
                    {
                        return FilterResult::Intercept(KeyResult::Bind(b.value.clone(), false));
                    }
                }
                // Release of a key whose press fired a bind.
                if was_suppressed {
                    let release = binds
                        .iter()
                        .find(|b| b.combo.trigger == Trigger::Keysym(sym) && b.value.on_release.is_some());
                    if let Some(b) = release {
                        return FilterResult::Intercept(KeyResult::Bind(b.value.clone(), false));
                    }
                    return FilterResult::Intercept(KeyResult::Swallow);
                }
                return FilterResult::Forward;
            }

            if vt_key {
                let vt = (modified - smithay::input::keyboard::keysyms::KEY_XF86Switch_VT_1 + 1) as i32;
                return FilterResult::Intercept(KeyResult::Vt(vt));
            }

            if let Some(c) = &take_back_combo
                && c.trigger == Trigger::Keysym(sym)
                && c.modifiers.resolve(mod_key) == modifiers
            {
                return FilterResult::Intercept(KeyResult::TakeBack);
            }

            if let Some(c) = &release_combo
                && c.trigger == Trigger::Keysym(sym)
                && c.modifiers.resolve(mod_key) == modifiers
            {
                return FilterResult::Intercept(KeyResult::Bind(
                    BindValue {
                        action: Some(Action::ReleasePointerLock),
                        ..Default::default()
                    },
                    true,
                ));
            }

            if alt_tab && let Some(k) = crate::alttab::key_for(handle.modified_sym(), modifiers) {
                return FilterResult::Intercept(KeyResult::AltTab(k));
            }

            let digit = || {
                // The number row by its place: some layouts have the digits behind Shift.
                const KEY_1: u32 = 2 + 8;
                let typed = handle.modified_sym().key_char().and_then(|c| c.to_digit(10));
                let row = raw_code.checked_sub(KEY_1).map(|n| n + 1).filter(|n| *n <= 9);
                typed.or(row).map(|d| d as usize)
            };
            // The window menu's own keys come before a bind on the bare key.
            if menu_out && !is_modifier_key && st.hecate.window_menu.wants(sym, modifiers) {
                return FilterResult::Intercept(KeyResult::Menu(sym, digit(), modifiers));
            }

            for b in &binds {
                if b.combo.trigger != Trigger::Keysym(sym) {
                    continue;
                }
                // A modifier key bound on its own (e.g. Super_L hold) matches regardless of the
                // modifier state it itself sets.
                let want = b.combo.modifiers.resolve(mod_key);
                let have = if is_modifier_key && want.is_empty() {
                    Modifiers::empty()
                } else {
                    modifiers
                };
                if want != have {
                    continue;
                }
                let f = b.value.flags;
                if locked && !f.allow_when_locked {
                    continue;
                }
                // The overview takes every key but the ones that work on a lock screen, the
                // overview's own toggle and workspace switches (it stays open over them).
                let passes = matches!(
                    b.value.action,
                    Some(
                        crate::config::action::Action::ToggleOverview
                            | crate::config::action::Action::Workspace(_)
                    )
                );
                if overview && !f.allow_when_locked && !passes {
                    continue;
                }
                // So does the snap picker: locking and the volume keys work from everywhere.
                if snap_picker && !is_modifier_key && !f.allow_when_locked {
                    continue;
                }
                if (!keybinds_enabled || inhibited) && !f.allow_when_inhibited {
                    continue;
                }
                return FilterResult::Intercept(KeyResult::Bind(b.value.clone(), true));
            }
            if snap_picker && !is_modifier_key {
                return FilterResult::Intercept(KeyResult::Snap(sym, digit(), modifiers));
            }
            if menu_out && !is_modifier_key {
                // With the bind's Alt still down, a letter is a letter.
                return FilterResult::Intercept(KeyResult::Menu(sym, digit(), modifiers));
            }
            if shortcuts_live
                && let Some(idx) = st
                    .hecate
                    .ipc
                    .as_ref()
                    .and_then(|s| s.shortcuts.find(sym, modifiers, mod_key))
            {
                return FilterResult::Intercept(KeyResult::ShortcutDown(idx));
            }
            if overview {
                let modified = handle.modified_sym();
                return FilterResult::Intercept(KeyResult::Overview(
                    modified,
                    modifiers,
                    modified.key_char(),
                ));
            }
            FilterResult::Forward
        });
        // The client resolves a key against the modifiers it was last told about. A modifier
        // key that fires a bind never reaches it, so what that key did to the modifiers goes
        // out before the next key that does (an Alt_L hold bind, then Alt+Left in a browser).
        let result = match result {
            FilterResult::Intercept(r) => {
                self.hecate.mods_changed_pending |= mods_changed;
                Some(r)
            }
            FilterResult::Forward => {
                self.send_pending_modifiers(serial);
                if pressed && !modifier_key {
                    self.pointer_typed_over();
                }
                if pressed {
                    self.note_press(keyboard.current_focus().as_ref(), serial);
                }
                keyboard.input_forward(self, keycode, state, serial, time, mods_changed);
                None
            }
        };

        if let Some(mut report) = key_report.filter(|_| !private) {
            if let Some(KeyResult::Bind(value, _)) = &result {
                report.fired = value
                    .action
                    .as_ref()
                    .or(value.on_press.as_ref())
                    .or(value.tap.as_ref())
                    .and_then(|a| serde_json::to_string(a).ok());
            }
            self.ipc_broadcast_key(report);
        }

        // Track modifier taps: a lone modifier press arms it, anything else disarms.
        let is_mod_press = pressed && {
            let kb = self.hecate.seat.get_keyboard().unwrap();
            let mods = Modifiers::from_xkb(&kb.modifier_state());
            !mods.is_empty() && kb.pressed_keys().len() == 1
        };
        if is_mod_press {
            self.hecate.pending_mod_tap = Some(self.modifiers_now());
        }

        match result {
            Some(KeyResult::Bind(value, is_press)) => {
                if is_press {
                    self.hecate.suppressed_keys.push(raw_code);
                    if !value.flags.transparent {
                        self.hecate.pending_mod_tap = None;
                    }
                    self.window_menu_before_bind(&value);
                    let action = value.action.clone().or(value.on_press.clone());
                    if let Some(a) = action {
                        self.do_action(a, None);
                    }
                    if value.flags.transparent {
                        // Forward the key to the client as well.
                        let kb = self.hecate.seat.get_keyboard().unwrap();
                        // Not pending: this key's own modifier change goes with it.
                        self.hecate.mods_changed_pending = false;
                        self.note_press(kb.current_focus().as_ref(), serial);
                        kb.input_forward(self, keycode, state, serial, time, mods_changed);
                        self.hecate.suppressed_keys.retain(|k| *k != raw_code);
                        // Its release goes to the client too, so remember the release action
                        // here: the suppressed-key path above never sees it.
                        if let Some(a) = value.on_release.clone() {
                            self.hecate.transparent_holds.retain(|(k, _)| *k != raw_code);
                            self.hecate.transparent_holds.push((raw_code, a));
                        }
                    }
                } else {
                    self.hecate.suppressed_keys.retain(|k| *k != raw_code);
                    if let Some(a) = value.tap.clone().or(value.on_release.clone()) {
                        self.do_action(a, None);
                    }
                }
            }
            Some(KeyResult::Swallow) => {
                self.hecate.suppressed_keys.retain(|k| *k != raw_code);
            }
            Some(KeyResult::Overview(sym, mods, text)) => {
                // Its release is swallowed too.
                self.hecate.suppressed_keys.push(raw_code);
                self.overview_key(sym, mods, text);
            }
            Some(KeyResult::AltTab(k)) => {
                // Its release is swallowed too.
                self.hecate.suppressed_keys.push(raw_code);
                self.alt_tab_key(k);
            }
            Some(KeyResult::Snap(key, digit, modifiers)) => {
                // Its release is swallowed too.
                self.hecate.suppressed_keys.push(raw_code);
                self.snap_key(key, digit, modifiers);
            }
            Some(KeyResult::Menu(key, digit, modifiers)) => {
                // Its release is swallowed too.
                self.hecate.suppressed_keys.push(raw_code);
                self.window_menu_key(key, digit, modifiers);
            }
            Some(KeyResult::ShortcutDown(idx)) => {
                self.hecate.pending_mod_tap = None;
                let time = time.micros() / 1000;
                let sent = self
                    .hecate
                    .ipc
                    .as_mut()
                    .and_then(|s| s.shortcuts.press(idx, raw_code, time));
                if let Some((to, event)) = sent {
                    self.ipc_send_to(to, &event);
                }
            }
            Some(KeyResult::ShortcutUp) => {
                let time = time.micros() / 1000;
                let sent = self
                    .hecate
                    .ipc
                    .as_mut()
                    .and_then(|s| s.shortcuts.release_key(raw_code, time));
                if let Some((to, event)) = sent {
                    self.ipc_send_to(to, &event);
                }
            }
            Some(KeyResult::TakeBack) => {
                self.hecate.suppressed_keys.push(raw_code);
                self.hecate.pending_mod_tap = None;
                self.remote_take_back();
            }
            Some(KeyResult::Chord(combo)) => self.chord_key(raw_code, pressed, combo),
            Some(KeyResult::CancelPick) => {
                self.hecate.suppressed_keys.push(raw_code);
                self.finish_picks(true);
            }
            Some(KeyResult::Vt(vt)) => {
                self.hecate.suppressed_keys.push(raw_code);
                if let crate::backend::Backend::Tty(tty) = &mut self.backend {
                    tty.change_vt(vt);
                }
            }
            None => {}
        }

        // Release of a transparent hold-style bind's key (forwarded to the client as well).
        if !pressed
            && let Some(pos) = self
                .hecate
                .transparent_holds
                .iter()
                .position(|(k, _)| *k == raw_code)
        {
            let (_, action) = self.hecate.transparent_holds.remove(pos);
            self.do_action(action, None);
        }

        // The modifiers that opened the Alt+Tab switcher are up: switch.
        if !pressed {
            self.alt_tab_check_hold();
        }
    }

    /// Tell the focused client about modifiers it missed (changed by keys that fired binds).
    fn send_pending_modifiers(&mut self, serial: smithay::utils::Serial) {
        if !std::mem::take(&mut self.hecate.mods_changed_pending) {
            return;
        }
        use smithay::input::keyboard::KeyboardTarget;
        let seat = self.hecate.seat.clone();
        let keyboard = seat.get_keyboard().unwrap();
        if let Some(focus) = keyboard.current_focus() {
            focus.modifiers(&seat, self, keyboard.modifier_state(), serial);
        }
    }

    /// The topmost thing at a point, in render order.
    pub fn contents_under(&self, point: Point<f64, Logical>) -> PointContents {
        let mut out = PointContents::default();
        let Some(output) = self.hecate.wm.output_at(point).cloned() else {
            return out;
        };
        let output_geo = Wm::output_geometry(&output);

        if self.hecate.wm.is_locked() {
            if let Some(lock) = self.hecate.wm.lock_surface(&output) {
                let local = point - output_geo.loc.to_f64();
                if let Some((s, loc)) = smithay::desktop::utils::under_from_surface_tree(
                    lock.wl_surface(),
                    local,
                    (0, 0),
                    WindowSurfaceType::ALL,
                ) {
                    out.surface = Some((s, (loc + output_geo.loc).to_f64()));
                }
            }
            return out;
        }
        if self.hecate.snap_layouts.takes_pointer() || self.hecate.window_menu.is_open() {
            return out;
        }

        let layer_hit = |layer: Layer| -> Option<(WlSurface, Point<f64, Logical>)> {
            let map = layer_map_for_output(&output);
            let local = point - output_geo.loc.to_f64();
            let l = map.layer_under(layer, local)?;
            let lg = map.layer_geometry(l)?;
            let (s, loc) = l.surface_under(local - lg.loc.to_f64(), WindowSurfaceType::ALL)?;
            Some((s, (loc + lg.loc + output_geo.loc).to_f64()))
        };

        let fullscreen = self
            .hecate
            .wm
            .windows_on_output(&output)
            .iter()
            .any(|w| w.data().fullscreen);

        if let Some(hit) = layer_hit(Layer::Overlay) {
            out.surface = Some(hit);
            return out;
        }
        if !fullscreen && let Some(hit) = layer_hit(Layer::Top) {
            out.surface = Some(hit);
            return out;
        }
        if let Some((w, s, loc)) = self.hecate.wm.surface_under(point) {
            out.surface = Some((s, loc));
            out.window = Some(w);
            return out;
        }
        // The frame of a window: its border, and the label's band above it.
        let framed = self
            .hecate
            .wm
            .windows_on_output(&output)
            .into_iter()
            .rev()
            .find(|w| {
                let ext = crate::render::border::extents_for(&self.hecate.config, w);
                ext != Default::default()
                    && ext.around(self.hecate.wm.window_rect(w)).to_f64().contains(point)
            });
        if let Some(w) = framed {
            out.window = Some(w);
            out.on_border = true;
            return out;
        }
        if fullscreen && let Some(hit) = layer_hit(Layer::Top) {
            out.surface = Some(hit);
            return out;
        }
        if let Some(hit) = layer_hit(Layer::Bottom).or_else(|| layer_hit(Layer::Background)) {
            out.surface = Some(hit);
        }
        out
    }

    pub(crate) fn clamp_to_outputs(
        &self,
        old: Point<f64, Logical>,
        mut new: Point<f64, Logical>,
    ) -> Point<f64, Logical> {
        if self.hecate.wm.output_at(new).is_some() {
            return new;
        }
        let wm = &self.hecate.wm;
        let output = wm
            .output_at(old)
            .or_else(|| wm.outputs().find(|o| !wm.barred.contains(o)));
        if let Some(o) = output {
            let g = Wm::output_geometry(o).to_f64();
            new.x = new.x.clamp(g.loc.x, g.loc.x + g.size.w - 1.);
            new.y = new.y.clamp(g.loc.y, g.loc.y + g.size.h - 1.);
        }
        new
    }

    fn on_pointer_motion<I: InputBackend>(&mut self, event: I::PointerMotionEvent) {
        // an InputCapture barrier: this motion starts the capture instead
        if self.capture_check(event.delta()) {
            return;
        }
        self.pointer_motion(event.delta(), event.delta_unaccel(), Event::time(&event));
    }

    /// Relative pointer motion, from any input backend.
    pub fn pointer_motion(
        &mut self,
        delta: Point<f64, Logical>,
        delta_unaccel: Point<f64, Logical>,
        time: smithay::backend::input::InputTime,
    ) {
        if self.hecate.wm.outputs().next().is_none() {
            return;
        }
        let pointer = self.hecate.seat.get_pointer().unwrap();
        let pos = pointer.current_location();
        let serial = SERIAL_COUNTER.next_serial();

        // The overview takes the pointer: no constraints, no client focus.
        if self.hecate.overview.open {
            let new_pos = self.clamp_to_outputs(pos, pos + delta);
            self.overview_motion(new_pos);
            self.pointer_in_corner(new_pos);
            return;
        }

        // Pointer constraints on the focused surface.
        let focus = self.contents_under(pos).surface;
        let mut locked = false;
        let mut confined: Option<(
            WlSurface,
            Point<f64, Logical>,
            Option<smithay::wayland::compositor::RegionAttributes>,
        )> = None;
        if let Some((surface, origin)) = &focus {
            with_pointer_constraint(surface, &pointer, |c| {
                let Some(c) = c else { return };
                if !c.is_active() {
                    return;
                }
                let local = pos - *origin;
                if let Some(region) = c.region()
                    && !region.contains(local.to_i32_round())
                {
                    return;
                }
                match &*c {
                    PointerConstraint::Locked(_) => locked = true,
                    PointerConstraint::Confined(conf) => {
                        confined = Some((surface.clone(), *origin, conf.region().cloned()));
                    }
                }
            });
        }
        let rel = RelativeMotionEvent {
            delta,
            delta_unaccel,
            time,
        };
        if locked {
            pointer.relative_motion(self, focus.clone(), &rel);
            pointer.frame(self);
            return;
        }

        let new_pos = self.clamp_to_outputs(pos, pos + delta);
        let under = self.contents_under(new_pos);

        if let Some((surface, origin, region)) = confined {
            let leaves_surface = under.surface.as_ref().map(|(s, _)| s) != Some(&surface);
            let leaves_region = region.is_some_and(|r| !r.contains((new_pos - origin).to_i32_round()));
            if leaves_surface || leaves_region {
                pointer.relative_motion(self, Some((surface, origin)), &rel);
                pointer.frame(self);
                return;
            }
        }

        self.focus_follows_mouse(&under);
        self.hecate.pointer_location = new_pos;
        pointer.motion(
            self,
            under.surface.clone(),
            &MotionEvent {
                location: new_pos,
                serial,
                time,
            },
        );
        pointer.relative_motion(self, under.surface, &rel);
        pointer.frame(self);
        self.maybe_activate_constraint();
        self.update_focused_output_from_pointer();
        self.pointer_in_corner(new_pos);
        self.hecate.queue_redraw_all();
    }

    /// Tell the hot corners where the pointer went, and whether it is free to use them.
    fn pointer_in_corner(&mut self, at: Point<f64, Logical>) {
        let pointer = self.hecate.seat.get_pointer().unwrap();
        let free = !self.hecate.wm.is_locked()
            && self.hecate.keybinds_enabled
            // A prompt or the region tool has the input to itself, and corners are touched by
            // accident.
            && !self.keyboard_on_exclusive_layer()
            && !pointer.is_grabbed()
            // The overview drags without a grab, and an absolute device moves on inside a
            // pointer lock.
            && self.hecate.overview.drag.is_none()
            && !self.pointer_constraint_active();
        self.corner_motion(at, free);
    }

    /// The output an absolute pointer covers. A virtual one (Sunshine's `… (Absolute)` mouse,
    /// which Moonlight drives when the mouse isn't captured) moves the pointer on the stream:
    /// the virtual output holding a takeover, else the one captured most recently. Anything
    /// else (winit, a VM's absolute mouse) covers `map_to_output`, else the first output.
    /// Never a barred output.
    pub(crate) fn absolute_pointer_output<D: Device>(
        &mut self,
        device: &D,
    ) -> Option<smithay::output::Output> {
        if self.hecate.input_devices.origin_of(device) == InputOrigin::Virtual
            && let Some(o) = self.hecate.streamed_output()
        {
            return Some(o);
        }
        let wm = &self.hecate.wm;
        let kind = crate::config::DeviceKind {
            pointer: true,
            ..Default::default()
        };
        self.hecate
            .config
            .input_for(&device.name(), kind)
            .map_to_output
            .and_then(|name| wm.output_by_name(&name).cloned())
            .filter(|o| !wm.barred.contains(o))
            .or_else(|| wm.outputs().find(|o| !wm.barred.contains(o)).cloned())
    }

    fn on_pointer_motion_absolute<I: InputBackend>(&mut self, event: I::PointerMotionAbsoluteEvent) {
        let Some(output) = self.absolute_pointer_output(&event.device()) else {
            return;
        };
        let geo = Wm::output_geometry(&output);
        let pos = event.position_transformed(geo.size) + geo.loc.to_f64();
        if self.overview_motion(pos) {
            self.pointer_in_corner(pos);
            return;
        }
        let serial = SERIAL_COUNTER.next_serial();
        let under = self.contents_under(pos);
        self.focus_follows_mouse(&under);
        self.hecate.pointer_location = pos;
        let pointer = self.hecate.seat.get_pointer().unwrap();
        pointer.motion(
            self,
            under.surface,
            &MotionEvent {
                location: pos,
                serial,
                time: event.time(),
            },
        );
        pointer.frame(self);
        self.update_focused_output_from_pointer();
        self.pointer_in_corner(pos);
        self.hecate.queue_redraw_all();
    }

    fn update_focused_output_from_pointer(&mut self) {
        if let Some(o) = self.hecate.wm.output_at(self.hecate.pointer_location).cloned()
            && self.hecate.wm.focused_output.as_ref() != Some(&o)
        {
            self.hecate.wm.focused_output = Some(o);
        }
    }

    fn maybe_activate_constraint(&mut self) {
        let pointer = self.hecate.seat.get_pointer().unwrap();
        let Some(focus) = pointer.current_focus() else {
            return;
        };
        if !self.constraint_allowed(&focus) {
            return;
        }
        let pos = pointer.current_location();
        let origin = self.contents_under(pos).surface.map(|(_, o)| o);
        with_pointer_constraint(&focus, &pointer, |c| {
            let Some(c) = c else { return };
            if c.is_active() {
                return;
            }
            if let (Some(region), Some(origin)) = (c.region(), origin)
                && !region.contains((pos - origin).to_i32_round())
            {
                return;
            }
            c.activate();
        });
    }

    fn focus_follows_mouse(&mut self, under: &PointContents) {
        if !self.hecate.config.focus.follow_mouse {
            return;
        }
        if self.hecate.seat.get_pointer().unwrap().is_grabbed() {
            return;
        }
        if let Some(w) = &under.window
            && self.focused_window().as_ref() != Some(w)
        {
            let raise = self.hecate.config.focus.raise_on_focus;
            self.hecate.config.focus.raise_on_focus = false;
            self.focus_window(w);
            self.hecate.config.focus.raise_on_focus = raise;
        }
    }

    pub fn warp_pointer(&mut self, pos: Point<f64, Logical>) {
        let pointer = self.hecate.seat.get_pointer().unwrap();
        // The overview keeps the pointer off its hidden windows, wherever it is put.
        let focus = if self.hecate.overview.open {
            None
        } else {
            self.contents_under(pos).surface
        };
        self.hecate.pointer_location = pos;
        pointer.motion(
            self,
            focus,
            &MotionEvent {
                location: pos,
                serial: SERIAL_COUNTER.next_serial(),
                time: smithay::backend::input::InputTime::now(),
            },
        );
        pointer.frame(self);
        self.hecate.queue_redraw_all();
    }

    fn on_pointer_button<I: InputBackend>(&mut self, event: I::PointerButtonEvent) {
        self.pointer_button(event.button_code(), event.state(), Event::time(&event));
    }

    /// A pointer button, from any input backend.
    pub fn pointer_button(
        &mut self,
        button: u32,
        state: ButtonState,
        time: smithay::backend::input::InputTime,
    ) {
        let serial = SERIAL_COUNTER.next_serial();
        let pointer = self.hecate.seat.get_pointer().unwrap();

        if state == ButtonState::Pressed && self.has_pending_pick() {
            self.hecate.suppressed_buttons.push(button);
            self.finish_picks(button != crate::config::keys::BTN_LEFT);
            return;
        }

        if self.overview_button(pointer.current_location(), button, state == ButtonState::Pressed) {
            return;
        }
        if self.alt_tab_button(pointer.current_location(), button, state == ButtonState::Pressed) {
            return;
        }
        if self.snap_button(pointer.current_location(), button, state == ButtonState::Pressed) {
            return;
        }
        if self.window_menu_button(pointer.current_location(), button, state == ButtonState::Pressed) {
            return;
        }

        // A click in a window whose lock was released hands the lock back, and does only that.
        let mut retakes_lock = false;
        if state == ButtonState::Pressed && self.hecate.pointer_lock_released.is_some() {
            let under = self.contents_under(pointer.current_location());
            retakes_lock = self.rearm_pointer_lock(under.surface.as_ref().map(|(s, _)| s));
        }

        if state == ButtonState::Pressed && self.hecate.focus_grab_state.is_active() {
            let under = self.contents_under(pointer.current_location());
            let root = under.surface.as_ref().map(|(s, _)| crate::utils::root_surface(s));
            self.focus_grab_on_press(root.as_ref());
        }

        if state == ButtonState::Pressed && self.hecate.wm.is_locked() {
            self.focus_lock_surface_at(pointer.current_location());
        }

        if state == ButtonState::Pressed && !pointer.is_grabbed() {
            let pos = pointer.current_location();
            let under = self.contents_under(pos);
            let mods = self.modifiers_now();

            // Mouse binds.
            let context = if under.on_border {
                MouseContext::Border
            } else if under.window.is_some() {
                MouseContext::Window
            } else {
                MouseContext::Desktop
            };
            let bind = if self.hecate.keybinds_enabled && !self.hecate.wm.is_locked() {
                self.hecate
                    .mouse_binds
                    .iter()
                    .find(|(combo, mb)| {
                        combo.trigger == Trigger::Button(button)
                            && combo.modifiers.resolve(self.hecate.mod_key) == mods
                            && (mb.context == context || mb.context == MouseContext::Any)
                    })
                    .map(|(_, mb)| mb.action.clone())
            } else {
                None
            };

            if let Some(w) = &under.window {
                if self.focused_window().as_ref() != Some(w) {
                    self.focus_window(w);
                } else if self.hecate.config.focus.raise_on_focus {
                    self.hecate.wm.raise(w);
                }
            } else if let Some((surface, _)) = &under.surface {
                // Clicked a layer surface: give it focus if it wants keyboard input.
                self.focus_layer_if_wanted(surface);
            }

            if let Some(action) = bind {
                self.hecate.suppressed_buttons.push(button);
                match action {
                    Action::Move | Action::Resize => self.do_action(action, under.window.clone()),
                    other => self.do_action(other, under.window.clone()),
                }
                return;
            }

            // A right click on the frame with nothing bound to it asks for the window's menu.
            if button == crate::config::keys::BTN_RIGHT
                && under.on_border
                && !self.hecate.wm.is_locked()
                && let Some(window) = &under.window
                && self.open_window_menu(window, pos)
            {
                self.hecate.swallowed_buttons.push(button);
                return;
            }
        }

        if state == ButtonState::Released && self.hecate.suppressed_buttons.contains(&button) {
            self.hecate.suppressed_buttons.retain(|b| *b != button);
            // Still deliver the release so grabs can end.
            pointer.button(
                self,
                &ButtonEvent {
                    button,
                    state,
                    serial,
                    time,
                },
            );
            pointer.frame(self);
            return;
        }

        if retakes_lock {
            self.hecate.swallowed_buttons.push(button);
            return;
        }
        if state == ButtonState::Released
            && let Some(i) = self.hecate.swallowed_buttons.iter().position(|b| *b == button)
        {
            self.hecate.swallowed_buttons.remove(i);
            return;
        }
        if state == ButtonState::Pressed {
            self.note_press(pointer.current_focus().as_ref(), serial);
        }
        pointer.button(
            self,
            &ButtonEvent {
                button,
                state,
                serial,
                time,
            },
        );
        pointer.frame(self);
    }

    pub(crate) fn focus_layer_if_wanted(&mut self, surface: &WlSurface) {
        let root = crate::utils::root_surface(surface);
        let target = self.hecate.wm.outputs().find_map(|o| {
            let map = layer_map_for_output(o);
            map.layer_for_surface(&root, WindowSurfaceType::TOPLEVEL)
                .filter(|l| l.can_receive_keyboard_focus())
                .map(|l| l.wl_surface().clone())
        });
        if let Some(s) = target {
            self.set_keyboard_focus(Some(s), SERIAL_COUNTER.next_serial());
        }
    }

    /// How much further than it says `device` scrolls (`scroll_factor` in its settings).
    fn scroll_factor<D: Device>(&self, device: &D, source: AxisSource) -> f64 {
        let kind = crate::config::DeviceKind {
            // Only touchpads scroll with fingers.
            touchpad: source == AxisSource::Finger,
            pointer: true,
            ..Default::default()
        };
        let settings = self.hecate.config.input_for(&device.name(), kind);
        settings.scroll_factor.unwrap_or(1.)
    }

    fn on_pointer_axis<I: InputBackend>(&mut self, event: I::PointerAxisEvent) {
        let source = event.source();
        let h = event
            .amount(Axis::Horizontal)
            .unwrap_or_else(|| event.amount_v120(Axis::Horizontal).unwrap_or(0.) * 15. / 120.);
        let v = event
            .amount(Axis::Vertical)
            .unwrap_or_else(|| event.amount_v120(Axis::Vertical).unwrap_or(0.) * 15. / 120.);

        // Wheel binds (discrete wheels only).
        if source == AxisSource::Wheel {
            let locked = self.hecate.wm.is_locked();
            let enabled = self.hecate.keybinds_enabled;
            let mods = self.modifiers_now();
            let trigger = if v < 0. {
                Some(Trigger::WheelUp)
            } else if v > 0. {
                Some(Trigger::WheelDown)
            } else if h < 0. {
                Some(Trigger::WheelLeft)
            } else if h > 0. {
                Some(Trigger::WheelRight)
            } else {
                None
            };
            if let Some(t) = trigger
                && !mods.is_empty()
            {
                let bind = self
                    .hecate
                    .binds
                    .iter()
                    .find(|b| b.combo.trigger == t && b.combo.modifiers.resolve(self.hecate.mod_key) == mods)
                    .filter(|b| {
                        let flags = b.value.flags;
                        (!locked || flags.allow_when_locked) && (enabled || flags.allow_when_inhibited)
                    })
                    .and_then(|b| b.value.action.clone());
                if let Some(a) = bind {
                    self.do_action(a, None);
                    return;
                }
            }
        }

        // The window menu has the wheel while it is out.
        if self.hecate.window_menu.is_open() {
            if source == AxisSource::Wheel && v != 0. {
                self.window_menu_wheel(v > 0.);
            }
            return;
        }

        let factor = self.scroll_factor(&event.device(), source);
        let mut frame = AxisFrame::new(event.time()).source(source);
        if h != 0. {
            frame = frame.value(Axis::Horizontal, h * factor);
            if let Some(d) = event.amount_v120(Axis::Horizontal) {
                frame = frame.v120(Axis::Horizontal, (d * factor).round() as i32);
            }
        }
        if v != 0. {
            frame = frame.value(Axis::Vertical, v * factor);
            if let Some(d) = event.amount_v120(Axis::Vertical) {
                frame = frame.v120(Axis::Vertical, (d * factor).round() as i32);
            }
        }
        if source == AxisSource::Finger {
            if event.amount(Axis::Horizontal) == Some(0.) {
                frame = frame.stop(Axis::Horizontal);
            }
            if event.amount(Axis::Vertical) == Some(0.) {
                frame = frame.stop(Axis::Vertical);
            }
        }
        let pointer = self.hecate.seat.get_pointer().unwrap();
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    /// Focused toplevel's surface or any keyboard focus.
    pub fn keyboard_focus(&self) -> Option<WlSurface> {
        self.hecate.seat.get_keyboard()?.current_focus()
    }

    pub fn pointer_focus_window(&self) -> Option<Window> {
        let pointer = self.hecate.seat.get_pointer()?;
        let focus = pointer.current_focus()?;
        self.hecate
            .window_for_surface(&crate::utils::root_surface(&focus))
    }
}
