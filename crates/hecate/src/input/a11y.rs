//! Accessibility keys: slow, bounce and sticky keys, and moving the pointer from the keypad.
//!
//! A key passes the helpers in that order. Each hands on what is left of it: slow keys a press
//! once it was held long enough, bounce keys what isn't the same key again right away, mouse keys
//! what isn't the keypad with Num Lock off, and sticky keys everything, with the releases of
//! modifiers pressed alone held back. What comes out goes through `handle_key`, `pointer_motion`
//! and `pointer_button`, so binds, the lock and private keys work as they do for any key.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use smithay::backend::input::{ButtonState, InputTime, KeyState};
use smithay::input::keyboard::{Keycode, Keysym};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point};

use crate::config::accessibility::MouseKeysSpeed;
use crate::config::keys::{BTN_LEFT, BTN_MIDDLE, BTN_RIGHT};
use crate::state::State;

/// How often a held keypad key moves the pointer.
const MOVE_EVERY: Duration = Duration::from_millis(16);
/// The bar of a slow key is drawn this often.
const BAR_EVERY: Duration = Duration::from_millis(40);

/// What a modifier key is, left or right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sticky {
    Ctrl,
    Shift,
    Alt,
    Super,
    AltGr,
}

impl Sticky {
    /// As the IPC names it.
    fn name(self) -> &'static str {
        match self {
            Sticky::Ctrl => "ctrl",
            Sticky::Shift => "shift",
            Sticky::Alt => "alt",
            Sticky::Super => "super",
            Sticky::AltGr => "altgr",
        }
    }

    fn of(sym: Keysym) -> Option<Sticky> {
        Some(match sym {
            Keysym::Control_L | Keysym::Control_R => Sticky::Ctrl,
            Keysym::Shift_L | Keysym::Shift_R => Sticky::Shift,
            Keysym::Alt_L | Keysym::Alt_R | Keysym::Meta_L | Keysym::Meta_R => Sticky::Alt,
            Keysym::Super_L | Keysym::Super_R => Sticky::Super,
            Keysym::ISO_Level3_Shift => Sticky::AltGr,
            _ => return None,
        })
    }
}

/// A modifier that is down for the apps with nobody holding it.
#[derive(Debug, Clone, Copy)]
struct Stuck {
    code: Keycode,
    kind: Sticky,
    locked: bool,
}

/// A modifier key someone holds.
#[derive(Debug, Clone, Copy)]
struct Held {
    code: Keycode,
    kind: Sticky,
    /// Something was pressed along with it: it is an ordinary modifier this time.
    used: bool,
}

/// What gets the keys.
#[derive(Debug, Clone, PartialEq)]
enum Target {
    /// The lock screen, on whichever monitor.
    Lock,
    Surface(Option<WlSurface>),
}

/// A slow key on its way.
#[derive(Debug, Clone)]
struct Pending {
    code: Keycode,
    since: Instant,
    /// When it went down, by the keyboard.
    time: InputTime,
    delay: Duration,
    /// What it was pressed in. It counts nowhere else.
    target: Target,
    /// What its cap says. None for a key that types something, and wherever a password may be.
    cap: Option<String>,
}

/// What the bar of a slow key shows.
pub struct SlowProgress {
    /// None for a key that types something, and on the lock screen and in password prompts.
    pub cap: Option<String>,
    pub done: Duration,
    pub of: Duration,
}

/// What the key helpers remember between keys.
#[derive(Debug, Default)]
pub struct A11yKeys {
    pending: Vec<Pending>,
    pending_timer: bool,
    /// Keys whose press was dropped: so is their release.
    dropped: Vec<Keycode>,
    /// When a key that counted was let go.
    let_go: HashMap<Keycode, InputTime>,

    held: Vec<Held>,
    stuck: Vec<Stuck>,
    /// The key the stuck modifiers were for, while it is down.
    spent_on: Option<Keycode>,
    /// Modifier keys whose press locked or freed one.
    swallowed: Vec<Keycode>,

    /// Keypad keys that are down and not typing.
    keypad: Vec<Keycode>,
    moving: Option<Moving>,
    /// The button 5 clicks. None is the left one.
    button: Option<u32>,
    /// The button 0 holds down.
    dragging: Option<u32>,

    /// The lock or the password prompt that has the keyboard.
    private: Option<Target>,
}

#[derive(Debug, Clone, Copy)]
struct Moving {
    since: Instant,
    last: Instant,
}

impl A11yKeys {
    /// The slow key pressed last that hasn't counted yet.
    pub fn slow_key(&self) -> Option<SlowProgress> {
        let p = self.pending.last()?;
        Some(SlowProgress {
            cap: p.cap.clone(),
            done: p.since.elapsed().min(p.delay),
            of: p.delay,
        })
    }

    /// The modifiers down for the next key, and those locked.
    pub fn stuck_modifiers(&self) -> hecate_ipc::StickyModifiers {
        let names = |locked| {
            let of = self.stuck.iter().filter(|s| s.locked == locked);
            of.map(|s| s.kind.name().to_string()).collect()
        };
        hecate_ipc::StickyModifiers {
            latched: names(false),
            locked: names(true),
        }
    }

    fn idle(&self) -> bool {
        self.pending.is_empty()
            && self.dropped.is_empty()
            && self.held.is_empty()
            && self.stuck.is_empty()
            && self.swallowed.is_empty()
            && self.keypad.is_empty()
            && self.dragging.is_none()
    }

    /// A key goes down: whatever is known of an earlier press is over. Its release can have gone
    /// elsewhere, to an app that captured the input.
    fn forget(&mut self, code: Keycode) {
        self.pending.retain(|p| p.code != code);
        self.held.retain(|h| h.code != code);
        for list in [&mut self.dropped, &mut self.swallowed, &mut self.keypad] {
            list.retain(|c| *c != code);
        }
    }

    fn take(list: &mut Vec<Keycode>, code: Keycode) -> bool {
        let found = list.iter().position(|c| *c == code);
        found.map(|i| list.remove(i)).is_some()
    }
}

/// What a keypad key does with Num Lock off, by its evdev code: the number pad's layout is the
/// same on every keyboard, its symbols are not.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Pad {
    Move(f64, f64),
    Click,
    DoubleClick,
    Hold,
    LetGo,
    Pick(u32),
}

fn pad_key(code: Keycode) -> Option<Pad> {
    Some(match code.raw().checked_sub(8)? {
        71 => Pad::Move(-1., -1.),
        72 => Pad::Move(0., -1.),
        73 => Pad::Move(1., -1.),
        75 => Pad::Move(-1., 0.),
        76 => Pad::Click,
        77 => Pad::Move(1., 0.),
        79 => Pad::Move(-1., 1.),
        80 => Pad::Move(0., 1.),
        81 => Pad::Move(1., 1.),
        78 => Pad::DoubleClick,
        82 => Pad::Hold,
        83 => Pad::LetGo,
        98 => Pad::Pick(BTN_LEFT),
        55 => Pad::Pick(BTN_MIDDLE),
        74 => Pad::Pick(BTN_RIGHT),
        _ => return None,
    })
}

/// Pixels a second after a key was held this long: slow at first, to hit what is near, then
/// faster, to cross a screen in about two seconds.
fn pad_speed(held: Duration, speed: MouseKeysSpeed) -> f64 {
    let ramp = (held.as_secs_f64() / 1.5).min(1.);
    let factor = match speed {
        MouseKeysSpeed::Slow => 0.5,
        MouseKeysSpeed::Normal => 1.,
        MouseKeysSpeed::Fast => 2.,
    };
    (60. + 1140. * ramp * ramp) * factor
}

impl State {
    /// A key from a keyboard, before the binds and the client see it; the lock screen and the
    /// login screen included. Keys typed by a remote session or an input method don't come
    /// through here.
    ///
    /// True takes the key: what should come of it (later, once, or as pointer motion) goes on
    /// through `handle_key`, `pointer_motion` and `pointer_button`, which keep their own rules
    /// for the lock and for private keys. A key whose press was taken has its release taken too.
    ///
    /// While an app captures the input (`eis`), no key comes here at all. One that was taken when a
    /// capture starts never sees its release, so what is held then has to be let go
    /// (`a11y_let_go`).
    pub(super) fn a11y_key(&mut self, code: Keycode, state: KeyState, time: InputTime) -> bool {
        let cfg = &self.hecate.config.accessibility;
        let any =
            cfg.sticky_keys.enable || cfg.slow_keys.enable || cfg.bounce_keys.enable || cfg.mouse_keys.enable;
        if !any && self.hecate.a11y_keys.idle() {
            return false;
        }
        self.a11y_target_changed();
        match state {
            KeyState::Pressed => {
                self.hecate.a11y_keys.forget(code);
                self.slow_press(code, time);
            }
            KeyState::Released => self.slow_release(code, time),
        }
        true
    }

    // ---- slow and bounce keys ----

    fn slow_press(&mut self, code: Keycode, time: InputTime) {
        let cfg = &self.hecate.config.accessibility;
        let sticky = cfg.sticky_keys.enable;
        let slow = cfg.slow_keys.delay();
        // Bounce keys go by the finger, not by when a slow key counts.
        let bounced = cfg.bounce_keys.delay().is_some_and(|within| {
            let last = self.hecate.a11y_keys.let_go.get(&code);
            last.is_some_and(|t| time.micros().saturating_sub(t.micros()) < within.as_micros() as u64)
        });
        // A modifier pressed twice is how a sticky one is locked.
        if bounced && !(sticky && self.sticky_kind(code).is_some()) {
            self.hecate.a11y_keys.dropped.push(code);
            return;
        }
        let Some(delay) = slow else {
            self.pad_press(code, time);
            return;
        };
        let pending = Pending {
            code,
            since: Instant::now(),
            time,
            delay,
            target: self.keys_go_to(),
            cap: if self.keys_are_private() {
                None
            } else {
                self.key_cap(code)
            },
        };
        self.hecate.a11y_keys.pending.push(pending);
        self.hecate.queue_redraw_all();
        self.arm_slow_timer();
    }

    fn slow_release(&mut self, code: Keycode, time: InputTime) {
        let keys = &mut self.hecate.a11y_keys;
        if A11yKeys::take(&mut keys.dropped, code) {
            return;
        }
        if let Some(i) = keys.pending.iter().position(|p| p.code == code) {
            // Let go too soon. If the timer is just late, the key still counts. The keyboard says
            // how long it was held: hecate may have been held up meanwhile.
            let p = keys.pending.remove(i);
            self.hecate.queue_redraw_all();
            let held = time.micros().saturating_sub(p.time.micros());
            if held < p.delay.as_micros() as u64 || !self.slow_counts(p) {
                return;
            }
        }
        let bounce = self.hecate.config.accessibility.bounce_keys.enable;
        let let_go = &mut self.hecate.a11y_keys.let_go;
        if bounce {
            let_go.insert(code, time);
        } else {
            let_go.clear();
        }
        self.pad_release(code, time);
    }

    /// A slow key was held long enough. False when something else has the keyboard since it went
    /// down (a window, the lock, a password prompt or the one after it): it was not meant for that.
    fn slow_counts(&mut self, p: Pending) -> bool {
        self.a11y_target_changed();
        if p.target != self.keys_go_to() {
            return false;
        }
        self.pad_press(p.code, InputTime::now());
        true
    }

    /// The timer runs while a slow key is on its way, to draw its bar and to make it count.
    fn arm_slow_timer(&mut self) {
        let keys = &mut self.hecate.a11y_keys;
        let left = |p: &Pending| p.delay.saturating_sub(p.since.elapsed());
        let Some(next) = keys.pending.iter().map(left).min() else {
            return;
        };
        if std::mem::replace(&mut keys.pending_timer, true) {
            return;
        }
        let timer = Timer::from_duration(next.min(BAR_EVERY));
        let res = self.hecate.event_loop.insert_source(timer, |_, _, state| {
            state.hecate.a11y_keys.pending_timer = false;
            let (ready, waiting) = std::mem::take(&mut state.hecate.a11y_keys.pending)
                .into_iter()
                .partition(|p| p.since.elapsed() >= p.delay);
            state.hecate.a11y_keys.pending = waiting;
            let ready: Vec<Pending> = ready;
            for p in ready {
                let code = p.code;
                if !state.slow_counts(p) {
                    state.hecate.a11y_keys.dropped.push(code);
                }
            }
            state.hecate.queue_redraw_all();
            state.arm_slow_timer();
            TimeoutAction::Drop
        });
        if let Err(err) = res {
            self.hecate.a11y_keys.pending_timer = false;
            tracing::warn!("error arming the slow keys' timer: {err}");
        }
    }

    fn keys_go_to(&self) -> Target {
        if self.hecate.wm.is_locked() {
            return Target::Lock;
        }
        Target::Surface(self.hecate.seat.get_keyboard().and_then(|k| k.current_focus()))
    }

    /// What is typed now is a password, or may be.
    pub(crate) fn keys_are_private(&self) -> bool {
        self.hecate.wm.is_locked() || self.keyboard_on_exclusive_layer()
    }

    // ---- sticky keys ----

    /// The key's symbol with no modifiers, in the layout in use.
    fn plain_sym(&mut self, code: Keycode) -> Option<Keysym> {
        let keyboard = self.hecate.seat.get_keyboard()?;
        keyboard.with_xkb_state(self, |ctx| {
            let xkb = ctx.xkb().lock().unwrap();
            let layout = xkb.active_layout();
            xkb.raw_syms_for_key_in_layout(code, layout).first().copied()
        })
    }

    fn sticky_kind(&mut self, code: Keycode) -> Option<Sticky> {
        self.plain_sym(code).and_then(Sticky::of)
    }

    /// What a drawn key says: its name. None for one that types something, the keypad's too: it
    /// can be a letter of a password in an app's own field, which nothing here can tell.
    fn key_cap(&mut self, code: Keycode) -> Option<String> {
        let sym = self.plain_sym(code)?;
        if let Some(kind) = Sticky::of(sym) {
            return Some(kind.name().to_string());
        }
        // Return, the arrows and F1 to F12 are among the first two, the media keys are the last.
        let names = matches!(sym.raw(), 0xff00..=0xff7f | 0xffbe..=0xffff | 0x1008_0000..=0x1008_ffff);
        names.then(|| smithay::input::keyboard::xkb::keysym_get_name(sym).to_lowercase())
    }

    fn sticky_press(&mut self, code: Keycode, time: InputTime) {
        let kind = if self.hecate.config.accessibility.sticky_keys.enable {
            self.sticky_kind(code)
        } else {
            None
        };
        // The key they were for is still down, and here is another.
        if self.hecate.a11y_keys.spent_on.is_some() {
            self.free_latched(time);
        }
        let keys = &mut self.hecate.a11y_keys;
        let Some(kind) = kind else {
            if !keys.stuck.is_empty() {
                keys.spent_on = Some(code);
            }
            self.modifiers_used();
            self.handle_key(code, KeyState::Pressed, time);
            return;
        };
        match keys.stuck.iter_mut().find(|s| s.kind == kind) {
            Some(stuck) if !stuck.locked => {
                stuck.locked = true;
                keys.swallowed.push(code);
            }
            Some(stuck) => {
                let (freed, kind) = (stuck.code, stuck.kind);
                keys.stuck.retain(|s| s.kind != kind);
                keys.swallowed.push(code);
                self.free_modifier(freed, time);
            }
            None => {
                let used = false;
                keys.held.push(Held { code, kind, used });
                self.handle_key(code, KeyState::Pressed, time);
            }
        }
    }

    fn sticky_release(&mut self, code: Keycode, time: InputTime) {
        let keys = &mut self.hecate.a11y_keys;
        if A11yKeys::take(&mut keys.swallowed, code) {
            return;
        }
        if let Some(i) = keys.held.iter().position(|h| h.code == code) {
            let held = keys.held.remove(i);
            if !held.used && self.hecate.config.accessibility.sticky_keys.enable {
                self.hecate.a11y_keys.stuck.push(Stuck {
                    code,
                    kind: held.kind,
                    locked: false,
                });
                // It is still down for everyone else, so it wasn't a tap (`Super_L` alone).
                self.hecate.pending_mod_tap = None;
                return;
            }
        }
        self.handle_key(code, KeyState::Released, time);
        if self.hecate.a11y_keys.spent_on == Some(code) {
            self.free_latched(time);
        }
    }

    /// The modifiers held down are part of something else: they don't stick when let go.
    fn modifiers_used(&mut self) {
        for held in &mut self.hecate.a11y_keys.held {
            held.used = true;
        }
    }

    fn free_latched(&mut self, time: InputTime) {
        let keys = &mut self.hecate.a11y_keys;
        keys.spent_on = None;
        let latched: Vec<Keycode> = keys.stuck.iter().filter(|s| !s.locked).map(|s| s.code).collect();
        keys.stuck.retain(|s| s.locked);
        for code in latched {
            self.free_modifier(code, time);
        }
    }

    fn free_modifier(&mut self, code: Keycode, time: InputTime) {
        self.hecate.pending_mod_tap = None;
        self.handle_key(code, KeyState::Released, time);
    }

    /// A mouse button (a mouse's or the keypad's), a finger or a pen has been handled: held modifiers belong to the
    /// click, and it was what those that are down for the next key were for.
    pub(super) fn a11y_button_done(&mut self, state: ButtonState) {
        if self.hecate.a11y_keys.idle() {
            return;
        }
        match state {
            ButtonState::Pressed => self.modifiers_used(),
            ButtonState::Released => self.free_latched(InputTime::now()),
        }
    }

    /// The wheel turned or fingers swipe: Ctrl and the wheel zoom a page, so a held Ctrl is used.
    /// One that is down for the next key stays, or a second notch would scroll.
    pub(super) fn a11y_wheel_done(&mut self) {
        self.modifiers_used();
    }

    // ---- mouse keys ----

    fn pad_press(&mut self, code: Keycode, time: InputTime) {
        let keyboard = self.hecate.seat.get_keyboard().unwrap();
        let on = self.hecate.config.accessibility.mouse_keys.enable && !keyboard.modifier_state().num_lock;
        let Some(pad) = pad_key(code).filter(|_| on) else {
            self.sticky_press(code, time);
            return;
        };
        self.modifiers_used();
        self.hecate.a11y_keys.keypad.push(code);
        let before = self.hecate.pointer_location;
        match pad {
            Pad::Move(..) => self.pad_start_moving(),
            Pad::Click => {
                if self.hecate.a11y_keys.dragging.is_some() {
                    self.pad_let_go();
                } else {
                    self.pad_click();
                }
            }
            Pad::DoubleClick => {
                self.pad_let_go();
                self.pad_click();
                self.pad_click();
            }
            Pad::Hold => {
                if self.hecate.a11y_keys.dragging.is_none() {
                    let button = self.pad_button();
                    self.hecate.a11y_keys.dragging = Some(button);
                    self.pointer_button(button, ButtonState::Pressed, InputTime::now());
                }
            }
            Pad::LetGo => self.pad_let_go(),
            Pad::Pick(button) => self.hecate.a11y_keys.button = Some(button),
        }
        // It is the pointer that was used: gamepad mode ends, and a hidden pointer shows again.
        self.note_input_activity(crate::ipc::activity::Seen::PointerAction, before);
        self.show_pointer();
    }

    fn pad_release(&mut self, code: Keycode, time: InputTime) {
        if A11yKeys::take(&mut self.hecate.a11y_keys.keypad, code) {
            return;
        }
        self.sticky_release(code, time);
    }

    fn pad_button(&self) -> u32 {
        self.hecate.a11y_keys.button.unwrap_or(BTN_LEFT)
    }

    fn pad_click(&mut self) {
        let button = self.pad_button();
        for state in [ButtonState::Pressed, ButtonState::Released] {
            self.pointer_button(button, state, InputTime::now());
        }
        self.a11y_button_done(ButtonState::Released);
    }

    fn pad_let_go(&mut self) {
        if let Some(button) = self.hecate.a11y_keys.dragging.take() {
            self.pointer_button(button, ButtonState::Released, InputTime::now());
            self.a11y_button_done(ButtonState::Released);
        }
    }

    /// Which way the keys that are down push.
    fn pad_direction(&self) -> Option<(f64, f64)> {
        let mut sum = (0., 0.);
        for code in &self.hecate.a11y_keys.keypad {
            if let Some(Pad::Move(x, y)) = pad_key(*code) {
                sum = (sum.0 + x, sum.1 + y);
            }
        }
        let (x, y): (f64, f64) = sum;
        let len = x.hypot(y);
        (len > 0.).then(|| (x / len, y / len))
    }

    fn pad_start_moving(&mut self) {
        // A tap is a small step at once.
        self.pad_move(2.);
        if self.hecate.a11y_keys.moving.is_some() {
            return;
        }
        let now = Instant::now();
        self.hecate.a11y_keys.moving = Some(Moving {
            since: now,
            last: now,
        });
        let timer = Timer::from_duration(MOVE_EVERY);
        let res = self.hecate.event_loop.insert_source(timer, |_, _, state| {
            let speed = state.hecate.config.accessibility.mouse_keys.speed;
            let held = state.pad_direction().is_some();
            let Some(moving) = state.hecate.a11y_keys.moving.as_mut().filter(|_| held) else {
                state.hecate.a11y_keys.moving = None;
                return TimeoutAction::Drop;
            };
            let now = Instant::now();
            // A loop that was held up doesn't fling the pointer across the screen.
            let step = now.duration_since(moving.last).min(3 * MOVE_EVERY);
            moving.last = now;
            let pixels = pad_speed(now.duration_since(moving.since), speed) * step.as_secs_f64();
            state.pad_move(pixels);
            TimeoutAction::ToDuration(MOVE_EVERY)
        });
        if let Err(err) = res {
            self.hecate.a11y_keys.moving = None;
            tracing::warn!("error arming the mouse keys' timer: {err}");
        }
    }

    fn pad_move(&mut self, pixels: f64) {
        let Some((x, y)) = self.pad_direction() else {
            return;
        };
        let delta: Point<f64, Logical> = (x * pixels, y * pixels).into();
        self.hecate.zoom.absolute = false;
        self.pointer_motion(delta, delta, InputTime::now());
        self.show_pointer();
    }

    // ---- letting go ----

    /// Let go of everything held down for the user: the lock came on or went, an app captures
    /// the input, the session is switched away from, or a helper was turned off.
    pub(crate) fn a11y_let_go(&mut self) {
        if self.hecate.a11y_keys.idle() {
            return;
        }
        // The keypad's keys are still down: their releases are not for anyone.
        let keys = &mut self.hecate.a11y_keys;
        let keypad = std::mem::take(&mut keys.keypad);
        keys.dropped.extend(keypad);
        self.let_go_of_keys();
        self.pad_let_go();
    }

    /// The same for what is typed only: the keypad's button stays down.
    fn let_go_of_keys(&mut self) {
        if self.hecate.a11y_keys.idle() {
            return;
        }
        let keys = &mut self.hecate.a11y_keys;
        keys.spent_on = None;
        // Slow keys that haven't counted won't, and nor do their releases.
        let pending = std::mem::take(&mut keys.pending);
        keys.dropped.extend(pending.into_iter().map(|p| p.code));
        for held in &mut keys.held {
            held.used = true;
        }
        let stuck = std::mem::take(&mut keys.stuck);
        for s in stuck {
            self.free_modifier(s.code, InputTime::now());
        }
        self.hecate.queue_redraw_all();
    }

    /// A modifier locked on the desktop must not change what is typed on the lock screen or into a
    /// password prompt, where nothing shows it, nor the other way round.
    pub(crate) fn a11y_target_changed(&mut self) {
        let private = self.keys_are_private().then(|| self.keys_go_to());
        let before = std::mem::replace(&mut self.hecate.a11y_keys.private, private.clone());
        if before == private {
            return;
        }
        // Only the lock lets go of the keypad's button: for a prompt it is as a mouse's would be.
        if [before, private].contains(&Some(Target::Lock)) {
            self.a11y_let_go();
        } else {
            self.let_go_of_keys();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keypad_moves_as_it_is_laid_out() {
        let at = |evdev: u32| pad_key((evdev + 8).into());
        assert_eq!(at(71), Some(Pad::Move(-1., -1.)), "7");
        assert_eq!(at(81), Some(Pad::Move(1., 1.)), "3");
        assert_eq!(at(76), Some(Pad::Click), "5");
        assert_eq!(at(96), None, "Enter still types");
        assert_eq!(at(69), None, "Num Lock is what turns it off");
        assert_eq!(at(30), None);
    }

    #[test]
    fn the_pointer_starts_slowly_and_speeds_up() {
        let speed = |ms| pad_speed(Duration::from_millis(ms), MouseKeysSpeed::Normal);
        assert!(speed(0) < 100.);
        assert!(speed(500) < speed(1000) && speed(1000) < speed(1500));
        assert_eq!(speed(1500), speed(5000));
    }
}
