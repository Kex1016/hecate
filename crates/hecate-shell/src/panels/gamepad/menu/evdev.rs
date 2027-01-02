//! The pads as evdev nodes: which nodes are pads, one reader thread for all of them, and the
//! exclusive grab (`EVIOCGRAB`) the shell menu takes over a game.
//!
//! The grab must never strand a pad, so it is released on every path that can end it:
//! - the menu closing asks for it back ([`grab`] with `None`);
//! - every grab has a deadline ([`GRAB_FOR`] after the last input the menu saw) that the
//!   reader thread enforces on its own, so a stalled UI thread still lets go;
//! - the reader stops when nobody listens any more (the panel switched off), and closing a
//!   file descriptor ends its grab;
//! - a pad unplugged takes its node (and that grab) with it;
//! - the kernel drops every grab of a process that exits or crashes.
//!
//! `EVIOCGRAB` covers a pad's `eventN` and `jsN` nodes only. A game that reads the pad's
//! `hidrawN` node itself (SDL's HIDAPI drivers do, for PlayStation and Switch pads) still sees
//! every press; the menu looks for those and says so ([`super::hid_readers`]).
//!
//! A pad node is one with `BTN_GAMEPAD` and absolute axes (sysfs `capabilities`), as G1's
//! owner check counts them; a virtual node (`/devices/virtual/`) only when it is Steam's
//! (vendor 28de), so the game reading Steam's virtual pad is cut off too.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tokio::sync::broadcast;

use super::button::{Button, PadEvent};
use super::mapping::{self, Hw, Map};
use crate::config::schema::GamepadController;

/// How long a grab lasts after the last pad input the menu saw.
pub const GRAB_FOR: Duration = Duration::from_secs(30);
/// How often the reader looks for pads that came or went, where the kernel doesn't tell it
/// ([`Watch`]) or a pad it found would not open.
const RESCAN: Duration = Duration::from_secs(2);
/// How long the reader sleeps with nothing to wait for: only to see that nobody listens any more.
const IDLE: Duration = Duration::from_secs(30);

const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;
const BTN_GAMEPAD: usize = 0x130;

const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const EV_SYN: u16 = 0x00;
const ABS_Z: u16 = 0x02;
const ABS_RX: u16 = 0x03;
const ABS_RY: u16 = 0x04;
const ABS_RZ: u16 = 0x05;
const ABS_GAS: u16 = 0x09;
const ABS_BRAKE: u16 = 0x0a;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;

/// `_IOW('E', 0x90, int)`.
const EVIOCGRAB: libc::c_ulong = 0x4004_4590;

/// `_IOR('E', 0x40 + abs, struct input_absinfo)`.
fn eviocgabs(abs: u16) -> libc::c_ulong {
    0x8018_4540 + abs as libc::c_ulong
}

/// One pad node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// `eventN`'s N: the pad's id in [`PadEvent`].
    pub id: u32,
    pub path: PathBuf,
    pub name: String,
    pub vendor: u16,
    pub product: u16,
    /// Under `/devices/virtual/` (Steam's virtual pad).
    pub virtual_: bool,
}

impl Node {
    /// A 360 (or something that says it is one, like Steam's virtual pad): Back/Start glyphs.
    pub fn is_360(&self) -> bool {
        (self.vendor == 0x045e && matches!(self.product, 0x028e | 0x028f | 0x0719 | 0x0291))
            || self.vendor == 0x28de
    }
}

/// What the reader tells its listeners.
#[derive(Debug, Clone)]
pub enum Input {
    /// The pads now (after a hotplug, and once at start).
    Pads(Vec<Node>),
    Event(PadEvent),
    /// A key code as the pad sent it, before any map (Settings › gamepad learns buttons from
    /// these). No autorepeats.
    Key {
        pad: u32,
        code: u16,
        pressed: bool,
    },
    /// `true` once the shell holds every pad (never when one could not be taken: see
    /// [`leaking`]), `false` when it gave them back.
    Grabbed(bool),
}

/// Whether a `capabilities/key` bitmap (sysfs: one hex `unsigned long` per word, most
/// significant first, leading zeros dropped) has `bit`.
pub fn has_bit(bitmap: &str, bit: usize) -> bool {
    let word_bits = libc::c_ulong::BITS as usize;
    let words: Vec<&str> = bitmap.split_whitespace().collect();
    let index = bit / word_bits;
    let Some(word) = words.len().checked_sub(1 + index).and_then(|i| words.get(i)) else {
        return false;
    };
    u64::from_str_radix(word, 16).is_ok_and(|w| (w >> (bit % word_bits)) & 1 == 1)
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default().trim().to_owned()
}

/// The pad nodes under `sys` (`/sys/class/input`), with their `/dev/input` paths. Virtual
/// (uinput) pads count only when they are Steam's, or every one with `any_virtual` (the test
/// pads, the same rule as the gamepad service).
pub fn pad_nodes_in(sys: &Path, dev: &Path, any_virtual: bool) -> Vec<Node> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(sys) else {
        return out;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_prefix("event").and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let device = e.path().join("device");
        let keys = read(&device.join("capabilities/key"));
        let abs = read(&device.join("capabilities/abs"));
        if !has_bit(&keys, BTN_GAMEPAD)
            || abs
                .split_whitespace()
                .all(|w| w.trim_start_matches('0').is_empty())
        {
            continue;
        }
        let hex = |f: &str| u16::from_str_radix(&read(&device.join("id").join(f)), 16).unwrap_or(0);
        let vendor = hex("vendor");
        let real = fs::canonicalize(e.path()).unwrap_or_else(|_| e.path());
        let virtual_ = real.to_string_lossy().contains("/devices/virtual/");
        if virtual_ && vendor != 0x28de && !any_virtual {
            continue;
        }
        out.push(Node {
            id,
            path: dev.join(&name),
            name: read(&device.join("name")),
            vendor,
            product: hex("product"),
            virtual_,
        });
    }
    out.sort_by_key(|n| n.id);
    out
}

pub fn pad_nodes() -> Vec<Node> {
    pad_nodes_in(
        Path::new("/sys/class/input"),
        Path::new("/dev/input"),
        std::env::var_os("HECATE_TEST_PADS").is_some_and(|v| v == "1"),
    )
}

/// The processes holding `path` open, as (pid, name): the tester's "held by".
pub fn holders(path: &Path) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    let me = std::process::id();
    let Ok(procs) = fs::read_dir("/proc") else {
        return out;
    };
    for p in procs.flatten() {
        let Ok(pid) = p.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if pid == me {
            continue;
        }
        let Ok(fds) = fs::read_dir(p.path().join("fd")) else {
            continue;
        };
        if fds
            .flatten()
            .any(|fd| fs::read_link(fd.path()).is_ok_and(|l| l == path))
        {
            out.push((pid, read(&p.path().join("comm"))));
        }
    }
    out
}

/// An axis' range, from `EVIOCGABS`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    pub min: i32,
    pub max: i32,
}

impl Range {
    /// -1 to 1 for a stick, 0 to 1 for a trigger (when `min` is 0).
    pub fn norm(self, v: i32) -> f32 {
        // the device picks the range: the difference of two `i32`s needs 33 bits
        let (min, max) = (i64::from(self.min), i64::from(self.max));
        let span = (max - min).max(1) as f32;
        let up = (i64::from(v) - min) as f32 / span;
        if self.min < 0 { up * 2.0 - 1.0 } else { up }
    }
}

/// What a node's `ABS_Z` and `ABS_RZ` are. Many HID pads report their right stick there, and a
/// HID descriptor does not tell that from two triggers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ZAxes {
    #[default]
    Triggers,
    Stick,
    /// The pad has reported neither yet: the kernel says 0 for both, which is where nothing of
    /// a stick need rest. The raw values as they come in; the first report that moves one
    /// decides.
    Unread(i32, i32),
}

/// Turns one node's raw events into button events: keys as they are, the D-pad hat and the
/// left stick into directions, the analog triggers into LT and RT.
#[derive(Debug, Clone, Default)]
pub struct Decoder {
    pub ranges: BTreeMap<u16, Range>,
    pub deadzone: f32,
    /// The pad's own map (`gamepad.controllers` and the built-ins).
    pub map: Map,
    /// The keys down, with the button each was when pressed: a map that changes meanwhile must
    /// not turn a release into another button's.
    keys: BTreeMap<u16, Button>,
    dpad: BTreeSet<Button>,
    stick: BTreeSet<Button>,
    /// The directions as last sent (D-pad and stick together).
    dirs: BTreeSet<Button>,
    triggers: BTreeSet<Button>,
    pub z_axes: ZAxes,
    x: f32,
    y: f32,
}

pub fn key_button(code: u16) -> Option<Button> {
    Some(match code {
        0x130 => Button::A,
        0x131 => Button::B,
        // xpad and xpadneo send X and Y as BTN_X (0x133) and BTN_Y (0x134).
        0x133 => Button::X,
        0x134 => Button::Y,
        0x136 => Button::LB,
        0x137 => Button::RB,
        0x138 => Button::LT,
        0x139 => Button::RT,
        0x13a => Button::View,
        0x13b => Button::Menu,
        0x13c => Button::Guide,
        0x13d => Button::LS,
        0x13e => Button::RS,
        0x220 => Button::Up,
        0x221 => Button::Down,
        0x222 => Button::Left,
        0x223 => Button::Right,
        // xpad's dpad_to_buttons (wireless 360): left, right, up, down.
        0x2c0 => Button::Left,
        0x2c1 => Button::Right,
        0x2c2 => Button::Up,
        0x2c3 => Button::Down,
        _ => return None,
    })
}

impl Decoder {
    pub fn new(ranges: BTreeMap<u16, Range>, deadzone: f32) -> Decoder {
        Decoder {
            ranges,
            deadzone,
            ..Decoder::default()
        }
    }

    /// Take what `ABS_Z` and `ABS_RZ` are from what the device declares and, where that says
    /// nothing, from their raw values as it was opened.
    pub fn opened_at(&mut self, z: Option<i32>, rz: Option<i32>) {
        let pedals = [ABS_GAS, ABS_BRAKE].iter().any(|c| self.ranges.contains_key(c));
        self.z_axes = match (z, rz) {
            // its triggers are the pedals
            (Some(_), Some(_)) if pedals => ZAxes::Stick,
            (Some(z), Some(rz)) => ZAxes::Unread(z, rz),
            _ => ZAxes::Triggers,
        };
        // what is already down as it opens is not a press: as before, the next report says
        self.settle_z(0);
        self.triggers.clear();
    }

    /// Decide an unread pair once either axis has a value. A stick then has both away from the
    /// low end. A trigger rests there, so one pulled by itself leaves the other.
    fn settle_z(&mut self, pad: u32) -> Vec<PadEvent> {
        let ZAxes::Unread(z, rz) = self.z_axes else {
            return vec![];
        };
        if (z, rz) == (0, 0) {
            return vec![];
        }
        // 0 to 1 whatever the sign of the range
        let up = |code, value| {
            let r = self.range(code);
            let v = r.norm(value);
            if r.min < 0 { (v + 1.0) / 2.0 } else { v }
        };
        if up(ABS_Z, z) > 0.25 && up(ABS_RZ, rz) > 0.25 {
            self.z_axes = ZAxes::Stick;
            return vec![];
        }
        self.z_axes = ZAxes::Triggers;
        let (lt, rt) = (self.range(ABS_Z).norm(z), self.range(ABS_RZ).norm(rz));
        let mut out = self.trigger_level(pad, Button::LT, lt);
        out.extend(self.trigger_level(pad, Button::RT, rt));
        out
    }

    /// Take the node's current map. The D-pad is a hat when the device says so, whether gilrs
    /// has seen the pad yet or not.
    fn remap(&mut self, node: &Node) {
        self.map = map_of(node);
        self.map.hw.hat |= self.ranges.contains_key(&ABS_HAT0X);
    }

    fn range(&self, code: u16) -> Range {
        self.ranges.get(&code).copied().unwrap_or(match code {
            ABS_HAT0X | ABS_HAT0Y => Range { min: -1, max: 1 },
            ABS_Z | ABS_RZ | ABS_GAS | ABS_BRAKE => Range { min: 0, max: 255 },
            _ => Range {
                min: -32768,
                max: 32767,
            },
        })
    }

    /// One `input_event`'s type, code and value; `pad` goes into the events.
    pub fn decode(&mut self, pad: u32, kind: u16, code: u16, value: i32) -> Vec<PadEvent> {
        let ev = |button, pressed| PadEvent { pad, button, pressed };
        match kind {
            EV_KEY => {
                if value == 2 {
                    return vec![]; // autorepeat
                }
                let was = (value == 0).then(|| self.keys.remove(&code)).flatten();
                let Some(b) = was.or_else(|| self.map.key(code, key_button)) else {
                    return vec![];
                };
                if value != 0 {
                    self.keys.insert(code, b);
                }
                if b.is_direction() {
                    if value != 0 {
                        self.dpad.insert(b);
                    } else {
                        self.dpad.remove(&b);
                    }
                    return self.directions(pad);
                }
                if matches!(b, Button::LT | Button::RT) {
                    return self.trigger(pad, b, value != 0);
                }
                vec![ev(b, value != 0)]
            }
            EV_ABS => {
                let r = self.range(code);
                match code {
                    ABS_HAT0X | ABS_HAT0Y => {
                        let (neg, pos) = if code == ABS_HAT0X {
                            (Button::Left, Button::Right)
                        } else {
                            (Button::Up, Button::Down)
                        };
                        let v = r.norm(value);
                        self.dpad.remove(&neg);
                        self.dpad.remove(&pos);
                        if v < -0.5 {
                            self.dpad.insert(neg);
                        } else if v > 0.5 {
                            self.dpad.insert(pos);
                        }
                        self.directions(pad)
                    }
                    ABS_X | ABS_Y => {
                        let v = r.norm(value);
                        if code == ABS_X {
                            self.x = v;
                        } else {
                            self.y = v;
                        }
                        self.stick_dirs();
                        self.directions(pad)
                    }
                    ABS_Z | ABS_RZ if self.z_axes == ZAxes::Stick => vec![],
                    ABS_Z | ABS_RZ if matches!(self.z_axes, ZAxes::Unread(..)) => {
                        if let ZAxes::Unread(z, rz) = &mut self.z_axes {
                            *(if code == ABS_Z { z } else { rz }) = value;
                        }
                        vec![]
                    }
                    ABS_Z | ABS_BRAKE => {
                        let v = r.norm(value);
                        self.trigger_level(pad, Button::LT, v)
                    }
                    ABS_RZ | ABS_GAS => {
                        let v = r.norm(value);
                        self.trigger_level(pad, Button::RT, v)
                    }
                    _ => vec![],
                }
            }
            // the end of a report: both axes have their values
            EV_SYN => self.settle_z(pad),
            _ => vec![],
        }
    }

    /// Whether a button, a direction or a trigger is down.
    pub fn any_down(&self) -> bool {
        !(self.keys.is_empty() && self.dirs.is_empty() && self.triggers.is_empty())
    }

    /// Lets go of everything down: the pad is gone.
    pub fn let_go(&mut self, pad: u32) -> Vec<PadEvent> {
        let keys = std::mem::take(&mut self.keys);
        let mut down: BTreeSet<Button> = keys
            .into_values()
            .filter(|b| !b.is_direction() && !matches!(b, Button::LT | Button::RT))
            .collect();
        down.append(&mut self.dirs);
        down.append(&mut self.triggers);
        self.dpad.clear();
        self.stick.clear();
        down.into_iter()
            .map(|button| PadEvent {
                pad,
                button,
                pressed: false,
            })
            .collect()
    }

    fn stick_dirs(&mut self) {
        // Press past the dead zone, let go a little inside it, so a stick resting on the edge
        // doesn't chatter.
        let dz = self.deadzone.clamp(0.05, 0.95);
        let off = dz * 0.8;
        let mut axis = |v: f32, neg: Button, pos: Button| {
            let (n, p) = (self.stick.contains(&neg), self.stick.contains(&pos));
            let want_n = if n { v < -off } else { v < -dz };
            let want_p = if p { v > off } else { v > dz };
            for (b, want) in [(neg, want_n), (pos, want_p)] {
                if want {
                    self.stick.insert(b);
                } else {
                    self.stick.remove(&b);
                }
            }
        };
        axis(self.x, Button::Left, Button::Right);
        axis(self.y, Button::Up, Button::Down);
    }

    fn directions(&mut self, pad: u32) -> Vec<PadEvent> {
        let now: BTreeSet<Button> = self.dpad.union(&self.stick).copied().collect();
        let mut out = Vec::new();
        for b in self.dirs.difference(&now) {
            out.push(PadEvent {
                pad,
                button: *b,
                pressed: false,
            });
        }
        for b in now.difference(&self.dirs) {
            out.push(PadEvent {
                pad,
                button: *b,
                pressed: true,
            });
        }
        self.dirs = now;
        out
    }

    fn trigger_level(&mut self, pad: u32, b: Button, v: f32) -> Vec<PadEvent> {
        let down = self.triggers.contains(&b);
        let want = if down { v > 0.4 } else { v > 0.5 };
        self.trigger(pad, b, want)
    }

    fn trigger(&mut self, pad: u32, b: Button, pressed: bool) -> Vec<PadEvent> {
        if pressed == self.triggers.contains(&b) {
            return vec![];
        }
        if pressed {
            self.triggers.insert(b);
        } else {
            self.triggers.remove(&b);
        }
        vec![PadEvent {
            pad,
            button: b,
            pressed,
        }]
    }
}

// ── the reader ──

struct Control {
    /// Grab until then; `None`: no grab.
    grab_until: Option<Instant>,
    deadzone: f32,
    /// `gamepad.controllers`, and how often it changed (the reader re-maps its pads then).
    controllers: BTreeMap<String, GamepadController>,
    /// The grab was asked for, but not every pad could be taken: the game still sees one.
    leaking: bool,
    /// The pads being read, and whether anything on them is down.
    nodes: Vec<Node>,
    down: bool,
    /// What gilrs knows about the pads, by vendor and product.
    hardware: BTreeMap<(u16, u16), Hw>,
    generation: u64,
}

fn control() -> &'static Mutex<Control> {
    static C: OnceLock<Mutex<Control>> = OnceLock::new();
    C.get_or_init(|| {
        Mutex::new(Control {
            grab_until: None,
            deadzone: 0.35,
            controllers: BTreeMap::new(),
            leaking: false,
            nodes: Vec::new(),
            down: false,
            hardware: BTreeMap::new(),
            generation: 0,
        })
    })
}

/// A pipe that wakes a reader's `poll`: read end, write end.
fn pipe() -> Option<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: fds is two ints.
    let r = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) };
    // SAFETY: pipe2 just made both.
    (r == 0).then(|| unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// The newest reader's write end. Each reader has its own pipe: one on its way out must not
/// take a wake meant for the next.
fn waker() -> &'static Mutex<Option<OwnedFd>> {
    static W: Mutex<Option<OwnedFd>> = Mutex::new(None);
    &W
}

fn wake() {
    if let Ok(w) = waker().lock()
        && let Some(w) = w.as_ref()
    {
        // SAFETY: one byte from a valid buffer.
        unsafe { libc::write(w.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
    }
}

/// The kernel's word that a node came to `dir` or left it, or that udev changed who may open one.
pub struct Watch(OwnedFd);

impl Watch {
    pub fn new(dir: &Path) -> Option<Watch> {
        // SAFETY: no pointers.
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        if fd < 0 {
            return None;
        }
        // SAFETY: inotify_init1 just returned it.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let path = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()).ok()?;
        let mask = libc::IN_CREATE | libc::IN_DELETE | libc::IN_ATTRIB;
        // SAFETY: a valid C string.
        let w = unsafe { libc::inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), mask) };
        (w >= 0).then_some(Watch(fd))
    }

    /// Whether anything happened since the last call.
    pub fn changed(&self) -> bool {
        drain(self.0.as_raw_fd())
    }
}

/// Reads everything `fd` (non-blocking) has; whether there was anything.
fn drain(fd: RawFd) -> bool {
    let mut sink = [0u8; 512];
    let mut any = false;
    // SAFETY: reads into a valid buffer.
    while unsafe { libc::read(fd, sink.as_mut_ptr().cast(), sink.len()) } > 0 {
        any = true;
    }
    any
}

/// How long the reader sleeps. `retry`: pads can come without waking it, or one would not open
/// or be grabbed.
pub fn sleep_for(retry: bool, grab_until: Option<Instant>, now: Instant) -> Duration {
    let most = if retry { RESCAN } else { IDLE };
    match grab_until {
        Some(until) if until > now => most.min(until - now),
        _ => most,
    }
}

/// Take the pads (`Some(until)`) or give them back (`None`). The reader gives them back on its
/// own at `until`.
pub fn grab(until: Option<Instant>) {
    if let Ok(mut c) = control().lock() {
        c.grab_until = until;
    }
    wake();
}

/// The stick dead zone the reader uses (`gamepad.deadzone`).
pub fn set_deadzone(dz: f64) {
    if let Ok(mut c) = control().lock()
        && c.deadzone != dz as f32
    {
        c.deadzone = dz as f32;
        drop(c);
        wake();
    }
}

/// The per-controller maps the reader uses (`gamepad.controllers`).
pub fn set_controllers(controllers: &BTreeMap<String, GamepadController>) {
    if let Ok(mut c) = control().lock()
        && &c.controllers != controllers
    {
        c.controllers = controllers.clone();
        c.generation += 1;
        drop(c);
        wake();
    }
}

/// What the pad service's gilrs knows about the pads, by vendor and product, so both readers
/// map a pad the same way ([`mapping`]).
pub fn set_hardware(hardware: BTreeMap<(u16, u16), Hw>) {
    if let Ok(mut c) = control().lock()
        && c.hardware != hardware
    {
        c.hardware = hardware;
        c.generation += 1;
        drop(c);
        wake();
    }
}

/// A node's map under the current `gamepad.controllers`, warning about entries that can't be
/// read.
pub fn map_of(node: &Node) -> Map {
    let (controllers, hw) = control()
        .lock()
        .map(|c| {
            let hw = c.hardware.get(&(node.vendor, node.product)).cloned();
            (c.controllers.clone(), hw.unwrap_or_default())
        })
        .unwrap_or_default();
    let (map, bad) = mapping::resolve_with(node, hw, &controllers);
    for b in bad {
        tracing::warn!("gamepad.controllers: {b}");
    }
    map
}

/// Until when the pads are to be held (`None`: not held).
pub fn grab_until() -> Option<Instant> {
    control().lock().ok().and_then(|c| c.grab_until)
}

/// Whether a pad the menu wanted could not be taken, so the game still sees its presses.
pub fn leaking() -> bool {
    control().lock().is_ok_and(|c| c.leaking)
}

/// The pads being read now, for a panel that starts to listen after [`Input::Pads`] was sent.
pub fn nodes() -> Vec<Node> {
    control().lock().map(|c| c.nodes.clone()).unwrap_or_default()
}

/// Whether anything is down on a pad. A grab taken now would keep its release from the game.
pub fn any_down() -> bool {
    control().lock().is_ok_and(|c| c.down)
}

/// No grab outlives the reader that would have enforced its deadline: without this the next
/// reader, started for any other listener, took the pads with no menu up.
fn forget_grab() {
    if let Ok(mut c) = control().lock() {
        c.grab_until = None;
        c.leaking = false;
        c.nodes.clear();
        c.down = false;
    }
}

/// Whether the pads should be grabbed now.
fn want_grab(now: Instant) -> bool {
    control()
        .lock()
        .ok()
        .and_then(|c| c.grab_until)
        .is_some_and(|t| now < t)
}

type Reader = (broadcast::Sender<Input>, std::thread::JoinHandle<()>);

fn broadcaster() -> &'static Mutex<Option<Reader>> {
    static B: Mutex<Option<Reader>> = Mutex::new(None);
    &B
}

/// Listen to the pads. The first listener starts the reader; it stops (closing every node,
/// which ends any grab) once the last listener is gone.
pub fn subscribe() -> broadcast::Receiver<Input> {
    let mut b = broadcaster().lock().unwrap_or_else(|e| e.into_inner());
    // a reader that ended (a panic, a thread that would not start) is started again
    if let Some((tx, thread)) = b.as_ref()
        && tx.receiver_count() > 0
        && !thread.is_finished()
    {
        return tx.subscribe();
    }
    // the one nobody listens to any more leaves now
    wake();
    let (tx, rx) = broadcast::channel(256);
    forget_grab();
    let (wake_read, wake_write) = pipe().unzip();
    if let Ok(mut w) = waker().lock() {
        *w = wake_write;
    }
    let theirs = tx.clone();
    match std::thread::Builder::new()
        .name("pad-reader".into())
        .spawn(move || reader(theirs, wake_read))
    {
        Ok(thread) => *b = Some((tx, thread)),
        Err(e) => {
            *b = None;
            tracing::warn!("gamepad: pad reader: {e}");
        }
    }
    rx
}

struct Open {
    node: Node,
    fd: OwnedFd,
    decoder: Decoder,
    grabbed: bool,
    /// Its grab failed since the menu last asked (said once, tried again every turn).
    failed: bool,
    /// Every key code down on it.
    down: BTreeSet<u16>,
}

/// How often a pad was given back after a grab.
static GIVEN_BACK: AtomicU64 = AtomicU64::new(0);

/// Changes whenever the menu gives a pad back. Nobody else saw what the pad did until then, so a
/// stick that came to rest meanwhile did so unseen ([`crate::services::gamepad::filter`]).
pub fn given_back() -> u64 {
    GIVEN_BACK.load(Ordering::Acquire)
}

/// What the grabs came to, for the listeners.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Hold {
    wanted: bool,
    held: bool,
}

impl Hold {
    /// One turn of the reader: whether the menu wants the pads, and which of them it has after
    /// trying. Answers what to tell the listeners: `Some(true)` once every pad is held,
    /// `Some(false)` when they are given back, held or not (the menu closes on it).
    pub fn turn(&mut self, want: bool, taken: &[bool]) -> Option<bool> {
        let held = want && !taken.is_empty() && taken.iter().all(|t| *t);
        let said = if !want && self.wanted {
            Some(false)
        } else if held && !self.held {
            Some(true)
        } else {
            None
        };
        self.wanted = want;
        // a pad plugged in while the menu holds the others doesn't make it say so again
        self.held = want && (held || self.held);
        said
    }
}

/// The releases of what is down on a pad that is gone: whoever waits for one (Settings ›
/// gamepad, while it learns a button or a chord) must not wait for ever. Sent after the
/// [`Input::Pads`] without it, on which the shell menu forgets the pad: there they mean nothing.
pub fn ups(pad: u32, down: &BTreeSet<u16>, decoder: &mut Decoder) -> Vec<Input> {
    let keys = down.iter().map(|&code| Input::Key {
        pad,
        code,
        pressed: false,
    });
    keys.chain(decoder.let_go(pad).into_iter().map(Input::Event))
        .collect()
}

fn open_node(node: &Node, deadzone: f32) -> Option<Open> {
    let c = std::ffi::CString::new(node.path.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: a valid C string.
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    // SAFETY: open just returned it.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut ranges = BTreeMap::new();
    let mut values = BTreeMap::new();
    for code in [
        ABS_X, ABS_Y, ABS_Z, ABS_RX, ABS_RY, ABS_RZ, ABS_GAS, ABS_BRAKE, ABS_HAT0X, ABS_HAT0Y,
    ] {
        let mut info = [0i32; 6];
        // SAFETY: input_absinfo is six i32s.
        if unsafe { libc::ioctl(fd.as_raw_fd(), eviocgabs(code), info.as_mut_ptr()) } == 0
            && info[2] != info[1]
        {
            let range = Range {
                min: info[1],
                max: info[2],
            };
            ranges.insert(code, range);
            values.insert(code, info[0]);
        }
    }
    let mut decoder = Decoder::new(ranges, deadzone);
    let raw = |axis| values.get(&axis).copied();
    decoder.opened_at(raw(ABS_Z), raw(ABS_RZ));
    decoder.remap(node);
    Some(Open {
        node: node.clone(),
        fd,
        decoder,
        grabbed: false,
        failed: false,
        down: BTreeSet::new(),
    })
}

fn set_grab(fd: RawFd, on: bool) -> bool {
    // SAFETY: EVIOCGRAB takes an int by value.
    unsafe { libc::ioctl(fd, EVIOCGRAB, libc::c_int::from(on)) == 0 }
}

/// One `struct input_event` on 64-bit: timeval (16), type, code (2 + 2), value (4).
const EVENT_SIZE: usize = 24;

fn reader(tx: broadcast::Sender<Input>, wake_read: Option<OwnedFd>) {
    let watch = Watch::new(Path::new("/dev/input"));
    // a pad is there that would not open
    let mut unopened = false;
    let mut open: Vec<Open> = Vec::new();
    let mut last_scan: Option<Instant> = None;
    let mut hold = Hold::default();
    let mut first = true;
    let mut generation = control().lock().map(|c| c.generation).unwrap_or(0);
    let mut buf = [0u8; EVENT_SIZE * 64];
    loop {
        if tx.receiver_count() == 0 {
            break;
        }
        let now = Instant::now();
        let deadzone = control().lock().map(|c| c.deadzone).unwrap_or(0.35);
        // with no watch, or a pad that would not open, look again every so often
        let retry = watch.is_none() || wake_read.is_none() || unopened;
        if last_scan.is_none_or(|t| retry && now >= t + RESCAN) {
            last_scan = Some(now);
            let nodes = pad_nodes();
            let before: Vec<u32> = open.iter().map(|o| o.node.id).collect();
            let mut gone = Vec::new();
            open.retain_mut(|o| {
                let stays = nodes.iter().any(|n| n == &o.node);
                if !stays {
                    gone.extend(ups(o.node.id, &o.down, &mut o.decoder));
                }
                stays
            });
            for n in &nodes {
                if !open.iter().any(|o| &o.node == n)
                    && let Some(o) = open_node(n, deadzone)
                {
                    open.push(o);
                }
            }
            unopened = nodes.iter().any(|n| !open.iter().any(|o| &o.node == n));
            let after: Vec<u32> = open.iter().map(|o| o.node.id).collect();
            if before != after || first {
                first = false;
                let _ = tx.send(Input::Pads(open.iter().map(|o| o.node.clone()).collect()));
            }
            for up in gone {
                let _ = tx.send(up);
            }
        }
        for o in &mut open {
            o.decoder.deadzone = deadzone;
        }
        let now_gen = control().lock().map(|c| c.generation).unwrap_or(0);
        if now_gen != generation {
            generation = now_gen;
            for o in &mut open {
                o.decoder.remap(&o.node);
            }
        }

        // Grab or release to match what the menu wants.
        let want = want_grab(now);
        for o in &mut open {
            if o.grabbed != want {
                if o.grabbed {
                    // before the first event the others get again
                    GIVEN_BACK.fetch_add(1, Ordering::Release);
                }
                let ok = set_grab(o.fd.as_raw_fd(), want);
                o.grabbed = want && ok;
                if want && !ok && !o.failed {
                    tracing::warn!(
                        "gamepad: could not grab {}: the game still sees it",
                        o.node.path.display()
                    );
                }
                o.failed = want && !ok;
            }
        }
        if let Ok(mut c) = control().lock() {
            c.leaking = want && open.iter().any(|o| !o.grabbed);
            c.down = open.iter().any(|o| o.decoder.any_down());
            if !c.nodes.iter().eq(open.iter().map(|o| &o.node)) {
                c.nodes = open.iter().map(|o| o.node.clone()).collect();
            }
        }
        let taken: Vec<bool> = open.iter().map(|o| o.grabbed).collect();
        if let Some(on) = hold.turn(want, &taken) {
            tracing::debug!(
                "gamepad: pads {} ({})",
                if on { "grabbed" } else { "released" },
                open.iter()
                    .map(|o| o.node.path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            let _ = tx.send(Input::Grabbed(on));
        }

        // Sleep until input, a pad coming or going, a wake or the grab's deadline.
        let mut pfds: Vec<libc::pollfd> = open
            .iter()
            .map(|o| libc::pollfd {
                fd: o.fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        // the watch and the wake pipe come after the pads, whose indexes are theirs
        for fd in [
            watch.as_ref().map(|w| w.0.as_raw_fd()),
            wake_read.as_ref().map(AsRawFd::as_raw_fd),
        ]
        .into_iter()
        .flatten()
        {
            pfds.push(libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
        }
        // a grab that failed is tried again too
        let again = retry || (want && open.iter().any(|o| !o.grabbed));
        let until = control().lock().ok().and_then(|c| c.grab_until);
        let timeout = sleep_for(again, until, now);
        // SAFETY: pfds is a valid array of pfds.len() entries.
        let n = unsafe {
            libc::poll(
                pfds.as_mut_ptr(),
                pfds.len() as libc::nfds_t,
                timeout.as_millis().max(1) as libc::c_int,
            )
        };
        if n <= 0 {
            continue;
        }
        if watch.as_ref().is_some_and(Watch::changed) {
            last_scan = None;
        }
        if let Some(r) = &wake_read {
            drain(r.as_raw_fd());
        }
        let mut gone = Vec::new();
        for (i, o) in open.iter_mut().enumerate() {
            let re = pfds[i].revents;
            if re == 0 {
                continue;
            }
            if re & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                gone.push(i);
                continue;
            }
            loop {
                // SAFETY: reads into a valid buffer.
                let got = unsafe { libc::read(o.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                if got < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() != std::io::ErrorKind::WouldBlock {
                        gone.push(i);
                    }
                    break;
                }
                if got == 0 {
                    break;
                }
                for ev in buf[..got as usize].as_chunks::<EVENT_SIZE>().0 {
                    let kind = u16::from_ne_bytes([ev[16], ev[17]]);
                    let code = u16::from_ne_bytes([ev[18], ev[19]]);
                    let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
                    if kind == EV_KEY && value != 2 {
                        if value != 0 {
                            o.down.insert(code);
                        } else {
                            o.down.remove(&code);
                        }
                        let _ = tx.send(Input::Key {
                            pad: o.node.id,
                            code,
                            pressed: value != 0,
                        });
                    }
                    for e in o.decoder.decode(o.node.id, kind, code, value) {
                        let _ = tx.send(Input::Event(e));
                    }
                }
            }
        }
        if !gone.is_empty() {
            let mut left = Vec::new();
            for i in gone.into_iter().rev() {
                // Dropping the fd ends its grab (the node is gone anyway).
                let mut o = open.remove(i);
                left.extend(ups(o.node.id, &o.down, &mut o.decoder));
            }
            let _ = tx.send(Input::Pads(open.iter().map(|o| o.node.clone()).collect()));
            for up in left {
                let _ = tx.send(up);
            }
        }
    }
    // Every fd closes here, and with it every grab.
    drop(open);
    // ... and the wish for one, unless a new reader has taken over.
    let b = broadcaster().lock().unwrap_or_else(|e| e.into_inner());
    if b.as_ref().is_some_and(|(now, _)| now.same_channel(&tx)) {
        forget_grab();
    }
    drop(b);
    tracing::debug!("gamepad: pad reader stopped");
}

#[cfg(test)]
mod uinput {
    use super::*;
    use crate::services::gamepad::testpad::{Model, TestPad};

    /// What the kernel reports for a pad with its right stick on `ABS_Z`/`ABS_RZ`. Needs
    /// `/dev/uinput`: run with `--ignored` on a machine or a VM that has it.
    #[test]
    #[ignore = "needs /dev/uinput"]
    fn the_kernel_says_which_pads_have_a_stick_on_z() {
        // the centred pad is decided as it opens, the other once it says something
        for (model, axes) in [(Model::DInput, ZAxes::Stick), (Model::X360, ZAxes::Unread(0, 0))] {
            let pad = TestPad::new(model).expect("a uinput pad");
            let node = pad_nodes_in(Path::new("/sys/class/input"), Path::new("/dev/input"), true)
                .into_iter()
                .find(|n| n.path == pad.node())
                .expect("the pad is listed");
            let open = open_node(&node, 0.35).expect("the node opens");
            assert_eq!(open.decoder.z_axes, axes, "{model:?}");
        }
    }

    /// A pad nobody has touched reads 0 everywhere, which is not where its stick rests.
    #[test]
    #[ignore = "needs /dev/uinput"]
    fn a_freshly_plugged_pad_keeps_its_right_stick() {
        let mut pad = TestPad::new(Model::DInputFresh).expect("a uinput pad");
        let node = pad_nodes_in(Path::new("/sys/class/input"), Path::new("/dev/input"), true)
            .into_iter()
            .find(|n| n.path == pad.node())
            .expect("the pad is listed");
        let mut open = open_node(&node, 0.35).expect("the node opens");
        pad.first_report().expect("the pad reports");
        std::thread::sleep(Duration::from_millis(200));
        let mut buf = [0u8; EVENT_SIZE * 16];
        // SAFETY: a valid fd and a buffer of that length.
        let got = unsafe { libc::read(open.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        assert!(got > 0, "no events");
        for ev in buf[..got as usize].as_chunks::<EVENT_SIZE>().0 {
            let kind = u16::from_ne_bytes([ev[16], ev[17]]);
            let code = u16::from_ne_bytes([ev[18], ev[19]]);
            let value = i32::from_ne_bytes([ev[20], ev[21], ev[22], ev[23]]);
            assert!(open.decoder.decode(node.id, kind, code, value).is_empty());
        }
        assert!(!open.decoder.any_down(), "the resting stick reads as triggers");
    }
}
