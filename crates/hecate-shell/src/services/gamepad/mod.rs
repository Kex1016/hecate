//! Gamepads (plan parts 1 to 3, task G1): the pads ([`pads`]), who holds them ([`owner`]) and
//! the mode switch between the desktop, gamepad mode and "a game has the pad" ([`mode`]).
//!
//! Panels read [`State`] with `services::watch::<Gamepad>(ctx)`: `mode` flips there, so a
//! panel switches to its pad layout in place. Pad input comes from [`events`]: buttons by the
//! pad's map (`gamepad.controllers` included, the same map the shell menu uses), without what the
//! shell button and its chords use ([`filter`]). The kit's pad layer does dead zones, repeat and
//! held-A. A panel whose text field takes or loses the
//! keyboard calls [`set_text_field`], so typing on the real keyboard keeps gamepad mode on
//! (part 9).
//!
//! In gamepad mode the focused app window that asked gets the pad as the kit's commands
//! ([`route`], portal plan J1): apps never open the pads themselves.
//!
//! The owner check runs only while a pad is connected: right away on a pad hotplug or a focus
//! change, every 3 s, and just before a pad press would enter gamepad mode.

pub mod activity;
pub mod filter;
mod hotplug;
pub mod mode;
pub mod nodes;
pub mod owner;
pub mod pads;
pub mod procs;
pub mod route;
pub mod target;
pub mod testpad;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures::{Stream, StreamExt};
use iced::Subscription;
use tokio::sync::{broadcast, mpsc};

pub use mode::{Activity, Mode};
pub use owner::{Focus, Owner, Rules};
pub use pads::{Axis, Battery, Button, Connection, Input, Kind, Pad, PadEvent, PadId};

use super::hub::{Handle, Io, Service, Status};
use crate::config::Config;
use crate::ipc::compositor;
use crate::panels::gamepad::menu::{evdev, mapping};
use nodes::Roots;

/// The service.
pub struct Gamepad;

/// A process holding a pad node, for Settings › gamepad's tester.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub pid: i32,
    pub name: String,
    pub node: PathBuf,
    pub app_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    /// `gamepad.enable`: off means never gamepad mode (the owner check still runs).
    pub enabled: bool,
    pub mode: Mode,
    pub owner: Owner,
    /// Connected pads, by player number.
    pub pads: Vec<Pad>,
    /// Who holds a pad node now (the Steam client included): kept current only while
    /// someone asked with [`Command::Holders`] (Settings › gamepad's tester).
    pub holders: Vec<Holder>,
    /// A shell text field has the keyboard.
    pub text_field: bool,
    /// The pids of the apps that asked for pad input ([`route`]).
    pub route_apps: Vec<i32>,
    /// The app getting pad commands now.
    pub routed_to: Option<i32>,
}

#[derive(Debug)]
pub enum Command {
    /// A shell text field took (true) or lost (false) the keyboard.
    TextField(bool),
    /// A short rumble: on one pad, or every pad that can. 120 ms confirms a held A.
    Rumble { pad: Option<PadId>, ms: u32 },
    /// Run the owner check now.
    Recheck,
    /// Keep [`State::holders`] current (true) or stop (false). Counted: each true needs a false.
    Holders(bool),
    /// The shell blocked the pad (true) or stopped blocking it: see [`block`].
    Blocked(bool),
    /// Input that reached the shell's own surfaces. hecate's `input_activity_stream` leaves out
    /// keys typed into an exclusive-keyboard layer surface (RG1 #2), and the controller home
    /// is one, so the shell reports the keys its own surfaces get itself.
    Activity(Activity),
}

impl Service for Gamepad {
    const NAME: &'static str = "gamepad";
    type State = State;
    type Command = Command;

    fn run(io: Io<Self>) -> impl std::future::Future<Output = ()> + Send + 'static {
        run(io)
    }
}

/// Every pad event that isn't the shell button's from now on, for as long as the subscription lives.
pub fn events() -> Subscription<PadEvent> {
    Subscription::run_with("gamepad-events", |_| event_stream())
}

/// The same as a stream (it holds the service running).
pub fn event_stream() -> impl Stream<Item = PadEvent> + Send + 'static {
    carried(Handle::<Gamepad>::get(), bus().subscribe())
}

/// What `rx` carries, with the service kept running.
fn carried(
    handle: Handle<Gamepad>,
    rx: broadcast::Receiver<PadEvent>,
) -> impl Stream<Item = PadEvent> + Send + 'static {
    futures::stream::unfold((handle, Listener::new(rx)), |(handle, mut rx)| async move {
        rx.next().await.map(|ev| (ev, (handle, rx)))
    })
}

/// One subscriber's end, and what it has heard as down. A listener that fell behind may have
/// missed a release, so it hears all of that let go first: nothing repeats or holds on what it
/// didn't see.
struct Listener {
    rx: broadcast::Receiver<PadEvent>,
    down: BTreeSet<(PadId, Button)>,
    off_centre: BTreeSet<(PadId, Axis)>,
    /// The releases still to be heard after a lag.
    owed: VecDeque<PadEvent>,
}

impl Listener {
    fn new(rx: broadcast::Receiver<PadEvent>) -> Listener {
        Listener {
            rx,
            down: BTreeSet::new(),
            off_centre: BTreeSet::new(),
            owed: VecDeque::new(),
        }
    }

    async fn next(&mut self) -> Option<PadEvent> {
        loop {
            if let Some(ev) = self.owed.pop_front() {
                return Some(ev);
            }
            match self.rx.recv().await {
                Ok(ev) => {
                    match ev.input {
                        Input::Pressed(b) => _ = self.down.insert((ev.pad, b)),
                        Input::Released(b) => _ = self.down.remove(&(ev.pad, b)),
                        Input::Axis(a, 0.0) => _ = self.off_centre.remove(&(ev.pad, a)),
                        Input::Axis(a, _) => _ = self.off_centre.insert((ev.pad, a)),
                    }
                    return Some(ev);
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let at = Instant::now();
                    let buttons = std::mem::take(&mut self.down);
                    let axes = std::mem::take(&mut self.off_centre);
                    self.owed.extend(buttons.into_iter().map(|(pad, b)| PadEvent {
                        pad,
                        input: Input::Released(b),
                        at,
                    }));
                    self.owed.extend(axes.into_iter().map(|(pad, a)| PadEvent {
                        pad,
                        input: Input::Axis(a, 0.0),
                        at,
                    }));
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

/// While a game has the pad, input asks for an owner check no more often than this: every
/// stick report of the game being played comes through here, and a check reads all of `/proc`.
const GAME_CHECK: Duration = Duration::from_millis(250);

/// Whether input that would wake gamepad mode runs a check now.
fn check_for_input(mode: Mode, last: Option<Instant>, now: Instant) -> bool {
    match mode {
        Mode::Pad => false,
        Mode::Desktop => true,
        Mode::Game => last.is_none_or(|t| now.saturating_duration_since(t) >= GAME_CHECK),
    }
}

/// The pad for the lock and the login screen while they have the session locked, so somebody
/// without a keyboard can log in. A stream of its own: [`events`] stays silent under the lock, and
/// so do the shell menu, the chords, the pad route for apps and gamepad mode. It carries nothing
/// while anything else blocks the pad too (a polkit dialog), and a button's release only after its
/// press. Nothing but `panels/lock` may listen (a test reads the sources).
pub fn lock_events() -> Subscription<PadEvent> {
    Subscription::run_with("gamepad-lock-events", |_| {
        carried(Handle::<Gamepad>::get(), lock_bus().subscribe())
    })
}

/// Tell the service a shell text field took or lost the keyboard. No-op when it isn't running.
pub fn set_text_field(on: bool) {
    if Handle::<Gamepad>::is_running() {
        Handle::<Gamepad>::get().send(Command::TextField(on));
    }
}

/// Who blocks the pad now (`"lock"`, `"polkit"`). See [`block`].
static BLOCKERS: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
/// Whether anyone blocks the pad, for checks that can't wait for the service.
static BLOCKED: AtomicBool = AtomicBool::new(false);

/// The pad must not drive the shell (N18 #2): from the lock request until the unlock, and
/// while the polkit dialog is up. While any `who` blocks it, gamepad mode is left and never
/// entered, and [`events`] carries nothing, so no panel acts on the pad (the shell menu over a
/// game reads the pads itself and resets on the lock). Call it whenever the answer may have
/// changed; the service hears only real changes.
pub fn block(who: &'static str, on: bool) {
    let mut b = BLOCKERS.lock().unwrap_or_else(|e| e.into_inner());
    let (before, after) = count_blocker(&mut b, who, on);
    BLOCKED.store(after, Ordering::SeqCst);
    if before != after && Handle::<Gamepad>::is_running() {
        Handle::<Gamepad>::get().send(Command::Blocked(after));
    }
}

/// Adds or takes `who` in `blockers`: whether anyone blocked before, and whether anyone does now.
fn count_blocker(blockers: &mut Vec<&'static str>, who: &'static str, on: bool) -> (bool, bool) {
    let before = !blockers.is_empty();
    blockers.retain(|w| *w != who);
    if on {
        blockers.push(who);
    }
    (before, !blockers.is_empty())
}

/// Whether the pad is blocked now (see [`block`]).
pub fn blocked() -> bool {
    BLOCKED.load(Ordering::SeqCst)
}

/// Whether the lock is among those who block the pad: then its own screen may have it. It is
/// in front of whatever else is open, so a dialog that waits behind it doesn't count.
fn the_lock_has_it(blockers: &[&'static str]) -> bool {
    blockers.contains(&"lock")
}

fn lock_has_the_pad() -> bool {
    the_lock_has_it(&BLOCKERS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Which buttons went down on [`lock_events`]: a press from before the lock is
/// never finished on it.
#[derive(Default)]
struct LockPad(HashSet<(PadId, Button)>);

impl LockPad {
    /// What to pass on of `ev`; `open`: the lock's screen has the pad.
    fn pass(&mut self, ev: PadEvent, open: bool) -> Option<PadEvent> {
        if !open {
            self.0.clear();
            return None;
        }
        match ev.input {
            Input::Pressed(b) => {
                self.0.insert((ev.pad, b));
            }
            Input::Released(b) if !self.0.remove(&(ev.pad, b)) => return None,
            _ => {}
        }
        Some(ev)
    }
}

/// The mode now, without starting the service (Desktop when it isn't running).
pub fn mode() -> Mode {
    if Handle::<Gamepad>::is_running() {
        Handle::<Gamepad>::get().state().mode
    } else {
        Mode::Desktop
    }
}

/// How long the last owner check took, in microseconds (part 12's budget is 5 ms). Not in
/// [`State`], so a check that changes nothing wakes no panel.
pub static LAST_CHECK_US: AtomicU64 = AtomicU64::new(0);

/// The buttons each pad has down now, by the events the pad thread sent (pressed and not yet
/// released).
/// Not in [`State`] either; `gamepad state` prints it, so a test can tell a release went missing.
static HELD: Mutex<BTreeSet<(PadId, Button)>> = Mutex::new(BTreeSet::new());

/// [`HELD`] now.
pub fn held() -> Vec<(PadId, Button)> {
    HELD.lock()
        .map(|h| h.iter().copied().collect())
        .unwrap_or_default()
}

fn track_held(ev: &PadEvent) {
    let Ok(mut held) = HELD.lock() else {
        return;
    };
    match ev.input {
        Input::Pressed(b) => {
            held.insert((ev.pad, b));
        }
        Input::Released(b) => {
            held.remove(&(ev.pad, b));
        }
        Input::Axis(..) => {}
    }
}

fn bus() -> &'static broadcast::Sender<PadEvent> {
    static TX: OnceLock<broadcast::Sender<PadEvent>> = OnceLock::new();
    TX.get_or_init(|| broadcast::channel(256).0)
}

/// [`lock_events`]'s. Apart from [`bus`], whose listeners count as panels that take the pad.
fn lock_bus() -> &'static broadcast::Sender<PadEvent> {
    static TX: OnceLock<broadcast::Sender<PadEvent>> = OnceLock::new();
    TX.get_or_init(|| broadcast::channel(256).0)
}

/// Where the owner check looks.
#[derive(Debug, Clone)]
pub struct Paths {
    pub roots: Roots,
    pub proc: PathBuf,
    pub uid: u32,
}

impl Default for Paths {
    fn default() -> Self {
        Paths {
            roots: Roots::default(),
            proc: PathBuf::from("/proc"),
            // SAFETY: getuid can't fail.
            uid: unsafe { libc::getuid() },
        }
    }
}

/// The pad nodes and the user's processes, as one check sees them.
pub fn snapshot(paths: &Paths) -> procs::Table {
    let set: HashSet<PathBuf> = nodes::scan(&paths.roots)
        .iter()
        .flat_map(|n| n.all().map(|p| p.to_owned()).collect::<Vec<_>>())
        .collect();
    procs::Table::scan(&paths.proc, paths.uid, &set)
}

/// One owner check: sysfs for the pad nodes, /proc for their holders, then the rules.
pub fn check(paths: &Paths, focus: Option<&Focus>, rules: &Rules) -> Owner {
    owner::decide(focus, &snapshot(paths), rules)
}

/// Every process holding a pad node (reads every process's descriptors: for the tester, not
/// for the periodic check).
pub fn holders(paths: &Paths) -> Vec<Holder> {
    let table = snapshot(paths);
    let mut out = Vec::new();
    for &pid in table.procs.keys() {
        for node in table.holds(pid) {
            out.push(Holder {
                pid,
                name: table.exe_name(pid),
                node,
                app_id: table.steam_app_id(pid),
            });
        }
    }
    out
}

fn rules(config: &Config) -> Rules {
    Rules {
        games: config.gamepad.games.clone(),
        ignore: config.gamepad.ignore.clone(),
        self_pid: std::process::id() as i32,
    }
}

/// Stops the pad thread and the activity stream when the service task ends.
struct Guard {
    tasks: Vec<tokio::task::AbortHandle>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

/// Whether an input is the pad being used, for [`mode::Switch::pad_seen`]: any button, or any
/// axis (triggers included, Steam's desktop configuration clicks with them) past the dead zone.
fn used(input: &Input, deadzone: f32) -> bool {
    match input {
        Input::Pressed(_) | Input::Released(_) => true,
        Input::Axis(_, v) => v.abs() > deadzone,
    }
}

/// Whether an input should wake gamepad mode: a press, or a stick past the dead zone.
fn wakes(input: &Input, deadzone: f32) -> bool {
    match input {
        Input::Pressed(_) => true,
        Input::Released(_) => false,
        Input::Axis(Axis::LT | Axis::RT, _) => false,
        Input::Axis(_, v) => v.abs() > deadzone,
    }
}

/// Whether an input counts as activity for idle: any button, and any axis past the dead zone
/// (triggers included: holding the throttle is playing). Stick drift doesn't.
pub fn counts_as_activity(input: &Input, deadzone: f32) -> bool {
    match input {
        Input::Pressed(_) | Input::Released(_) => true,
        Input::Axis(_, v) => v.abs() > deadzone,
    }
}

struct Run {
    io: Io<Gamepad>,
    paths: Paths,
    config: Arc<Config>,
    rules: Rules,
    switch: mode::Switch,
    comp: compositor::State,
    raw: Vec<pads::RawPad>,
    pads: Vec<Pad>,
    holders_wanted: u32,
    route: route::Router,
    /// The pad pressed last, for the glyphs of the app being routed to.
    last_kind: Option<pads::Kind>,
    /// Which key is which button, per pad: the shell menu's map.
    maps: BTreeMap<PadId, mapping::Map>,
    /// Keeps the shell button and its chords from the kit and the apps.
    filter: filter::Filter,
    /// [`evdev::given_back`] as last seen.
    given_back: u64,
    lock_pad: LockPad,
    /// When input last ran an owner check.
    input_check: Option<Instant>,
}

impl Run {
    fn new(io: Io<Gamepad>, config: Arc<Config>, paths: Paths) -> Self {
        let mut r = Run {
            rules: rules(&config),
            config,
            io,
            paths,
            switch: mode::Switch::default(),
            comp: compositor::State::default(),
            raw: Vec::new(),
            pads: Vec::new(),
            holders_wanted: 0,
            route: route::Router::default(),
            last_kind: None,
            maps: BTreeMap::new(),
            filter: filter::Filter::default(),
            given_back: evdev::given_back(),
            lock_pad: LockPad::default(),
            input_check: None,
        };
        r.filter.configure(&r.config.gamepad, Instant::now());
        r.route.set_dead_zone(r.config.gamepad.deadzone as f32);
        r
    }

    /// Whether `pad` is listened to. Steam's virtual pad mirrors a real one: its input would
    /// come twice.
    fn heard(&self, pad: &Pad) -> bool {
        !pad.steam_virtual || self.pads.iter().all(|p| p.steam_virtual)
    }

    /// What decides who gets the pad ([`route`]).
    fn gate(&self) -> route::Gate {
        let kind = self
            .last_kind
            .or_else(|| self.pads.first().map(|p| p.kind))
            .map_or(haiiro_iced::pad::Kind::One, crate::panels::pad::kit_kind);
        route::Gate {
            pad_mode: self.config.gamepad.enable && self.switch.mode() == Mode::Pad,
            blocked: self.switch.blocked() || blocked(),
            // every shell panel that takes the pad subscribes to `events` while it does
            shell_takes_pad: bus().receiver_count() > 0,
            focus_pid: self.comp.focused_window().and_then(|w| w.pid),
            kind,
        }
    }

    fn focus(&self) -> Option<Focus> {
        self.comp
            .focused_window()
            .map(|w| Focus::from_window(w, &self.comp.windows))
    }

    /// Run the owner check (only with a pad connected) and fold it into the mode.
    fn recheck(&mut self) -> Owner {
        let owner = if self.pads.is_empty() {
            Owner::Free
        } else {
            let started = Instant::now();
            let r = check(&self.paths, self.focus().as_ref(), &self.rules);
            let took = started.elapsed();
            LAST_CHECK_US.store(took.as_micros() as u64, Ordering::Relaxed);
            if took > Duration::from_millis(5) {
                tracing::debug!("gamepad: owner check took {took:?}");
            }
            r
        };
        let holders = (self.holders_wanted > 0).then(|| holders(&self.paths));
        let changed = self.switch.owner(&owner);
        self.publish(Some(owner.clone()), holders, changed);
        owner
    }

    fn publish(&mut self, owner: Option<Owner>, holders: Option<Vec<Holder>>, changed: Option<Mode>) {
        let mode = self.switch.mode();
        let text_field = self.switch.text_field();
        let pads = self.pads.clone();
        let enabled = self.config.gamepad.enable;
        let gate = self.gate();
        self.route.sync(&gate);
        let route_apps = self.route.apps();
        let routed_to = self.route.routed(&gate);
        self.io.state.modify(|s| {
            s.route_apps = route_apps;
            s.routed_to = routed_to;
            s.mode = mode;
            s.text_field = text_field;
            s.pads = pads;
            s.enabled = enabled;
            if let Some(o) = owner {
                s.owner = o;
            }
            if let Some(h) = holders {
                s.holders = h;
            }
        });
        if changed == Some(Mode::Pad) {
            tracing::debug!("gamepad: pad mode");
            super::hub::runtime().spawn(activity::hide_pointer());
        } else if let Some(m) = changed {
            tracing::debug!("gamepad: {m:?}");
        }
    }

    /// A pad of `before` that is gone, or not listened to from now on, holds nothing down: what
    /// lets go of it.
    fn let_go_of_unheard(&mut self, before: &[Pad]) -> Vec<PadEvent> {
        let mut out = Vec::new();
        for p in before {
            if !self.pads.iter().any(|n| n.id == p.id && self.heard(n)) {
                out.extend(self.filter.forget(p.id, Instant::now()));
            }
        }
        out
    }

    fn pads_changed(&mut self, raw: Vec<pads::RawPad>) {
        self.raw = raw;
        let nodes = nodes::scan(&self.paths.roots);
        let before = std::mem::take(&mut self.pads);
        self.pads = pads::assemble(&self.raw, &nodes, &before);
        self.pads.sort_by_key(|p| p.player);
        if let Ok(mut held) = HELD.lock() {
            held.retain(|(pad, _)| self.pads.iter().any(|p| p.id == *pad && self.heard(p)));
        }
        let gone = self.let_go_of_unheard(&before);
        self.deliver(gone);
        self.remap();
        for p in &self.pads {
            let new = before.iter().all(|b| b.id != p.id);
            if new && let Some(node) = p.event_node() {
                pads::set_led(&self.paths.roots, node, p.player);
            }
        }
        self.io.state.modify(|s| s.status = Status::Ready);
        if self.pads.is_empty() {
            let changed = self.switch.leave_pad();
            self.publish(None, None, changed);
        }
        self.recheck();
    }

    /// Each pad's map, from its ids and name, what gilrs knows about it and
    /// `gamepad.controllers`. The menu's reader gets what gilrs knows too.
    fn remap(&mut self) {
        if !self.raw.is_empty() {
            evdev::set_hardware(
                self.raw
                    .iter()
                    .map(|r| ((r.vendor, r.product), r.hw.clone()))
                    .collect(),
            );
        }
        let mut maps = BTreeMap::new();
        for r in &self.raw {
            let node = evdev::Node {
                id: r.id.0 as u32,
                path: PathBuf::new(),
                name: r.os_name.clone(),
                vendor: r.vendor,
                product: r.product,
                virtual_: false,
            };
            // the menu's reader warns about entries nobody can read
            let (map, _) = mapping::resolve_with(&node, r.hw.clone(), &self.config.gamepad.controllers);
            maps.insert(r.id, map);
        }
        let before = std::mem::replace(&mut self.maps, maps);
        for (id, map) in before {
            // the same press may now be another button: nothing half-seen carries over
            if self.maps.get(&id).is_some_and(|now| *now != map) {
                let gone = self.filter.forget(id, Instant::now());
                self.deliver(gone);
            }
        }
    }

    /// Hand events on to the app being driven and the shell's panels.
    fn deliver(&mut self, events: Vec<PadEvent>) {
        if events.is_empty() || self.switch.blocked() || blocked() {
            return;
        }
        // Before the shell's own panels see it, so `shell_takes_pad` is the count from before
        // this press. The press that wakes gamepad mode isn't routed (the mode is still off).
        let gate = self.gate();
        for ev in events {
            self.route
                .input(&gate, crate::panels::pad::kit_input(ev.input), ev.at);
            let _ = bus().send(ev);
        }
    }

    /// A View or Menu press that waited long enough for its partner.
    fn filter_tick(&mut self) {
        let late = self.filter.tick(Instant::now());
        self.deliver(late);
    }

    fn input(&mut self, raw: pads::RawEvent) {
        let pads::RawEvent { pad, input, at } = raw;
        if self.pads.iter().any(|p| p.id == pad && !self.heard(p)) {
            return;
        }
        let button = match input {
            pads::RawInput::Button { code, name, pressed } => {
                let name = name.map(filter::menu_button);
                let b = match self.maps.get(&pad) {
                    Some(map) => map.gilrs(code, name),
                    None => name,
                };
                // a button nobody named, or one the config ignores
                let Some(b) = b else { return };
                Some((b, pressed))
            }
            pads::RawInput::Axis(..) => None,
        };
        // As the kit would see it; Capture and the grips are only ever the shell's.
        let seen = match (input, button) {
            (pads::RawInput::Axis(a, v), _) => Some(Input::Axis(a, v)),
            (_, Some((b, pressed))) => filter::kit_button(b).map(|b| {
                if pressed {
                    Input::Pressed(b)
                } else {
                    Input::Released(b)
                }
            }),
            _ => None,
        };
        let deadzone = self.config.gamepad.deadzone as f32;
        // Pad input is activity for idle (plan part 3): a pad-only game must not lock, and
        // under the lock a press wakes the screens (it still unlocks nothing: see below).
        if seen.is_none_or(|i| counts_as_activity(&i, deadzone)) {
            super::idle::activity();
        }
        // Blocked (locked, polkit): the pad reaches no panel and wakes nothing.
        if let Some(input) = seen {
            track_held(&PadEvent { pad, input, at });
        }
        if seen.is_none_or(|i| used(&i, deadzone)) {
            self.switch.pad_seen(Instant::now());
        }
        if self.switch.blocked() || blocked() {
            self.filter.reset();
            if let Some(input) = seen
                && let Some(ev) = self
                    .lock_pad
                    .pass(PadEvent { pad, input, at }, lock_has_the_pad())
            {
                let _ = lock_bus().send(ev);
            }
            return;
        }
        self.lock_pad = LockPad::default();
        if let Some(p) = self.pads.iter().find(|p| p.id == pad) {
            self.last_kind = Some(p.kind);
        }
        let given_back = evdev::given_back();
        if given_back != self.given_back {
            self.given_back = given_back;
            self.filter.given_back();
        }
        let listened = bus().receiver_count() > 0;
        let passed = match (input, button) {
            (pads::RawInput::Axis(a, v), _) => self.filter.axis(pad, a, v, at).into_iter().collect(),
            (_, Some((b, pressed))) => self.filter.button(pad, b, pressed, at),
            _ => Vec::new(),
        };
        self.deliver(passed);
        let now = Instant::now();
        if self.config.gamepad.enable
            && seen.is_some_and(|i| wakes(&i, deadzone))
            && check_for_input(self.switch.mode(), self.input_check, now)
        {
            self.input_check = Some(now);
            // A fresh check: a game may have opened the pad since the last one.
            let owner = self.recheck();
            let changed = self.switch.pad_input(&owner);
            if changed == Some(Mode::Pad) && !listened {
                self.filter.mute_pending(pad);
            }
            self.publish(None, None, changed);
        }
    }

    fn compositor(&mut self, update: &compositor::Update) {
        let before = self.focus();
        if self.comp.apply(update) && self.focus() != before {
            self.recheck();
        }
        if self.focus().and_then(|f| f.pid) != before.and_then(|f| f.pid) {
            self.publish(None, None, None);
        }
    }

    fn activity(&mut self, a: Activity) {
        let now = Instant::now();
        if self.switch.mode() == Mode::Pad && self.switch.echo(now) {
            tracing::debug!("gamepad: {a:?} right after pad input, its echo: staying in pad mode");
        }
        let changed = self.switch.activity(a, now);
        if changed.is_some() {
            self.publish(None, None, changed);
        }
    }

    fn command(&mut self, cmd: Command) {
        match cmd {
            Command::TextField(on) => {
                self.switch.set_text_field(on);
                self.publish(None, None, None);
            }
            Command::Rumble { pad, ms } => {
                if self.config.gamepad.rumble {
                    let ms = u16::try_from(ms).unwrap_or(u16::MAX);
                    for node in pads::rumble_nodes(&self.pads, pad) {
                        pads::start_rumble(node.to_owned(), ms);
                    }
                }
            }
            Command::Recheck => {
                self.recheck();
            }
            Command::Blocked(on) => {
                let changed = self.switch.set_blocked(on);
                if on {
                    tracing::debug!("gamepad: blocked");
                    self.filter.reset();
                }
                self.publish(None, None, changed);
            }
            Command::Activity(a) => {
                if self.switch.mode() == Mode::Pad {
                    tracing::debug!("gamepad: {a:?} on the shell's own surfaces");
                }
                self.activity(a)
            }
            Command::Holders(on) => {
                if on {
                    self.holders_wanted += 1;
                } else {
                    self.holders_wanted = self.holders_wanted.saturating_sub(1);
                }
                if self.holders_wanted == 0 {
                    self.io.state.modify(|s| s.holders.clear());
                } else {
                    self.recheck();
                }
            }
        }
    }

    fn configured(&mut self, config: Arc<Config>) {
        self.config = config;
        self.rules = rules(&self.config);
        self.route.set_dead_zone(self.config.gamepad.deadzone as f32);
        let gone = self.filter.configure(&self.config.gamepad, Instant::now());
        self.deliver(gone);
        self.remap();
        let changed = if self.config.gamepad.enable {
            None
        } else {
            self.switch.leave_pad()
        };
        self.publish(None, None, changed);
        self.recheck();
    }
}

async fn run(mut io: Io<Gamepad>) {
    let config = io.config.borrow_and_update().clone();
    let (pad_tx, mut pad_rx) = mpsc::unbounded_channel();
    let (act_tx, mut act_rx) = mpsc::unbounded_channel();
    pads::spawn(pad_tx);
    let activity = tokio::spawn(activity::stream(act_tx)).abort_handle();
    let mut guard = Guard {
        tasks: vec![activity],
    };
    let mut comp_events = Box::pin(compositor::events());
    let mut tick = tokio::time::interval(Duration::from_secs(3));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut config_rx = io.config.clone();
    let mut commands = std::mem::replace(&mut io.commands, mpsc::unbounded_channel().1);
    let mut r = Run::new(io, config, Paths::default());
    // Apps ask for the pad on the shell's socket ([`route`]).
    let (join_tx, mut join_rx) = mpsc::unbounded_channel();
    // unit tests never take the running shell's socket
    let path =
        route::socket_path().filter(|_| !cfg!(test) || std::env::var_os("HECATE_PAD_SOCKET").is_some());
    match path.map(|p| (route::bind(&p), p)) {
        Some((Ok(listener), _)) => {
            let server = tokio::spawn(route::serve(listener, join_tx)).abort_handle();
            guard.tasks.push(server);
        }
        Some((Err(e), p)) => tracing::warn!("gamepad: no pad route for apps ({}): {e}", p.display()),
        None => tracing::warn!("gamepad: no pad route for apps (no XDG_RUNTIME_DIR)"),
    }
    let mut route_tick = tokio::time::interval(haiiro_iced::pad::TICK);
    route_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // A block set before the service started (the shell came up locked).
    let changed = r.switch.set_blocked(blocked());
    r.publish(None, None, changed);
    let mut pads_alive = true;
    loop {
        let filter_due = r.filter.deadline();
        tokio::select! {
            _ = tokio::time::sleep_until(filter_due.unwrap_or_else(Instant::now).into()), if filter_due.is_some() => {
                r.filter_tick()
            }
            msg = pad_rx.recv(), if pads_alive => match msg {
                Some(pads::FromPads::Failed(e)) => {
                    tracing::warn!("gamepad: {e}");
                    r.io.state.modify(|s| s.status = Status::Unavailable(e));
                }
                Some(pads::FromPads::Pads(raw)) => r.pads_changed(raw),
                Some(pads::FromPads::Input(ev)) => r.input(ev),
                // The pad thread ended (gilrs failed): keep answering the rest.
                None => pads_alive = false,
            },
            Some(update) = comp_events.next() => r.compositor(&update),
            Some(a) = act_rx.recv() => r.activity(a),
            Some(j) = join_rx.recv() => {
                let gate = r.gate();
                r.route.join(j, &gate);
                r.publish(None, None, None);
            }
            _ = route_tick.tick(), if r.route.ticking() => {
                // the gate too: a panel that starts to listen tells nobody
                let gate = r.gate();
                r.route.tick(&gate, Instant::now());
            }
            _ = tick.tick(), if !r.pads.is_empty() => {
                r.recheck();
            }
            Some(cmd) = commands.recv() => r.command(cmd),
            Ok(()) = config_rx.changed() => {
                let c = config_rx.borrow_and_update().clone();
                r.configured(c);
            }
        }
    }
}
