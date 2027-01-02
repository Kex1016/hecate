//! Remote control (P5): RemoteDesktop and InputCapture sessions over hecate's socket, driven
//! and watched by a real EI client (reis) on the connection hecate hands over.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use reis::ei;
use serde_json::{Value, json};
use smithay::backend::input::{
    self as si, Event, InputBackend, InputEvent, InputTime, KeyState, KeyboardKeyEvent, Keycode,
    PointerMotionEvent, UnusedEvent,
};

use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
use smithay::reexports::wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::KeyboardInteractivity;
use wayland_client::protocol::wl_surface::WlSurface;

use super::client::{KeyboardEvent, LayerConfigureProps};
use super::fixture::Fixture;

const RED: [u8; 4] = [255, 0, 0, 255];
const KEY_A: u32 = 30;
const KEY_ESC: u32 = 1;
const KEY_Y: u32 = 21;
const BTN_LEFT: u32 = 0x110;
const KEY_LEFTMETA: u32 = 125;

// ---- a fake input backend, for physical input in tests ----

#[derive(Debug)]
pub(super) struct Fake;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct FakeDevice;

impl si::Device for FakeDevice {
    fn id(&self) -> String {
        "fake".into()
    }
    fn name(&self) -> String {
        "fake".into()
    }
    fn has_capability(&self, _: si::DeviceCapability) -> bool {
        true
    }
    fn usb_id(&self) -> Option<(u32, u32)> {
        None
    }
    fn syspath(&self) -> Option<PathBuf> {
        None
    }
}

pub(super) struct Key(u32, KeyState);

impl Event<Fake> for Key {
    fn time(&self) -> InputTime {
        InputTime::now()
    }
    fn device(&self) -> FakeDevice {
        FakeDevice
    }
}

impl KeyboardKeyEvent<Fake> for Key {
    fn key_code(&self) -> Keycode {
        (self.0 + 8).into()
    }
    fn state(&self) -> KeyState {
        self.1
    }
    fn count(&self) -> u32 {
        1
    }
}

pub(super) struct Motion(f64, f64);

impl Event<Fake> for Motion {
    fn time(&self) -> InputTime {
        InputTime::now()
    }
    fn device(&self) -> FakeDevice {
        FakeDevice
    }
}

impl PointerMotionEvent<Fake> for Motion {
    fn delta_x(&self) -> f64 {
        self.0
    }
    fn delta_y(&self) -> f64 {
        self.1
    }
    fn delta_x_unaccel(&self) -> f64 {
        self.0
    }
    fn delta_y_unaccel(&self) -> f64 {
        self.1
    }
}

/// A wheel turned down by this many v120 units (120 a notch).
pub(super) struct Wheel(pub f64);

impl Event<Fake> for Wheel {
    fn time(&self) -> InputTime {
        InputTime::now()
    }
    fn device(&self) -> FakeDevice {
        FakeDevice
    }
}

impl si::PointerAxisEvent<Fake> for Wheel {
    fn amount(&self, _: si::Axis) -> Option<f64> {
        None
    }
    fn amount_v120(&self, axis: si::Axis) -> Option<f64> {
        (axis == si::Axis::Vertical).then_some(self.0)
    }
    fn source(&self) -> si::AxisSource {
        si::AxisSource::Wheel
    }
    fn relative_direction(&self, _: si::Axis) -> si::AxisRelativeDirection {
        si::AxisRelativeDirection::Identical
    }
}

/// A finger in the middle of the screen.
pub(super) struct Finger;

impl Event<Fake> for Finger {
    fn time(&self) -> InputTime {
        InputTime::now()
    }
    fn device(&self) -> FakeDevice {
        FakeDevice
    }
}

impl si::TouchEvent<Fake> for Finger {
    fn slot(&self) -> si::TouchSlot {
        Some(0).into()
    }
}

impl si::AbsolutePositionEvent<Fake> for Finger {
    fn x(&self) -> f64 {
        0.5
    }
    fn y(&self) -> f64 {
        0.5
    }
    fn x_transformed(&self, width: i32) -> f64 {
        width as f64 / 2.
    }
    fn y_transformed(&self, height: i32) -> f64 {
        height as f64 / 2.
    }
}

impl si::TouchDownEvent<Fake> for Finger {}
impl si::TouchUpEvent<Fake> for Finger {}

impl InputBackend for Fake {
    type Device = FakeDevice;
    type KeyboardKeyEvent = Key;
    type PointerAxisEvent = Wheel;
    type PointerButtonEvent = UnusedEvent;
    type PointerMotionEvent = Motion;
    type PointerMotionAbsoluteEvent = UnusedEvent;
    type GestureSwipeBeginEvent = UnusedEvent;
    type GestureSwipeUpdateEvent = UnusedEvent;
    type GestureSwipeEndEvent = UnusedEvent;
    type GesturePinchBeginEvent = UnusedEvent;
    type GesturePinchUpdateEvent = UnusedEvent;
    type GesturePinchEndEvent = UnusedEvent;
    type GestureHoldBeginEvent = UnusedEvent;
    type GestureHoldEndEvent = UnusedEvent;
    type TouchDownEvent = Finger;
    type TouchUpEvent = Finger;
    type TouchMotionEvent = UnusedEvent;
    type TouchCancelEvent = UnusedEvent;
    type TouchFrameEvent = UnusedEvent;
    type TabletToolAxisEvent = UnusedEvent;
    type TabletToolProximityEvent = UnusedEvent;
    type TabletToolTipEvent = UnusedEvent;
    type TabletToolButtonEvent = UnusedEvent;
    type SwitchToggleEvent = UnusedEvent;
    type SpecialEvent = UnusedEvent;
}

pub(super) fn physical_key(f: &mut Fixture, key: u32, pressed: bool) {
    let state = if pressed {
        KeyState::Pressed
    } else {
        KeyState::Released
    };
    f.hecate().process_input_event::<Fake>(InputEvent::Keyboard {
        event: Key(key, state),
    });
}

pub(super) fn physical_motion(f: &mut Fixture, dx: f64, dy: f64) {
    f.hecate().process_input_event::<Fake>(InputEvent::PointerMotion {
        event: Motion(dx, dy),
    });
}

// ---- hecate's socket ----

struct Socket {
    stream: UnixStream,
    buf: Vec<u8>,
}

impl Socket {
    fn connect(path: &PathBuf) -> Socket {
        let stream = UnixStream::connect(path).unwrap();
        stream.set_nonblocking(true).unwrap();
        Socket {
            stream,
            buf: Vec::new(),
        }
    }

    fn send(&mut self, v: Value) {
        let mut line = v.to_string();
        line.push('\n');
        self.stream.write_all(line.as_bytes()).unwrap();
    }

    /// The next line, dispatching the compositor while waiting.
    fn line(&mut self, f: &mut Fixture) -> Option<Value> {
        for _ in 0..2000 {
            f.dispatch();
            let mut chunk = [0u8; 4096];
            if let Ok(n) = self.stream.read(&mut chunk) {
                self.buf.extend_from_slice(&chunk[..n]);
            }
            if let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=pos).collect();
                return Some(serde_json::from_slice(&line).unwrap());
            }
        }
        None
    }

    fn ask(&mut self, f: &mut Fixture, v: Value) -> Value {
        self.send(v);
        self.line(f).expect("no reply")
    }

    /// A `Remote` event for `session`, skipping anything else.
    fn event(&mut self, f: &mut Fixture) -> Option<Value> {
        for _ in 0..5 {
            let v = self.line(f)?;
            if let Some(r) = v.get("Remote") {
                return Some(r["event"].clone());
            }
        }
        None
    }

    /// `remote eis`: the reply read byte by byte, then the socket as it is.
    fn hand_over(mut self, f: &mut Fixture, session: u64) -> UnixStream {
        self.send(json!({"remote": {"eis": {"session": session}}}));
        let mut line = Vec::new();
        for _ in 0..2000 {
            f.dispatch();
            let mut b = [0u8; 1];
            if let Ok(1) = self.stream.read(&mut b) {
                if b[0] == b'\n' {
                    break;
                }
                line.push(b[0]);
            }
        }
        assert_eq!(
            serde_json::from_slice::<Value>(&line).unwrap(),
            json!({"ok": {}}),
            "remote eis"
        );
        self.stream
    }
}

fn listen(f: &mut Fixture) -> (PathBuf, PathBuf) {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("hecate-rd-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("hecate.sock");
    crate::ipc::IpcServer::listen(f.hecate(), path.clone()).unwrap();
    (dir, path)
}

fn open(f: &mut Fixture, ctl: &mut Socket, kind: Value) -> u64 {
    let r = ctl.ask(
        f,
        json!({"remote": {"open": {"app": "org.example.remote", "kind": kind}}}),
    );
    r["ok"]["session"].as_u64().unwrap_or_else(|| panic!("open: {r}"))
}

// ---- an EI client ----

#[derive(Default, Debug)]
struct Dev {
    name: String,
    interfaces: Vec<reis::Object>,
    resumed: bool,
    emulating: Option<u32>,
}

/// What a receiver saw.
#[derive(Debug, Clone, PartialEq)]
enum Got {
    Motion(f32, f32),
    Key(u32, bool),
    Start(u32),
    Stop,
}

struct Probe {
    ctx: ei::Context,
    sender: bool,
    serial: u32,
    seat_caps: u64,
    devices: Vec<(ei::Device, Dev)>,
    got: Vec<Got>,
    disconnected: Option<String>,
    sequence: u32,
}

impl Probe {
    fn new(stream: UnixStream, sender: bool) -> Probe {
        stream.set_nonblocking(true).unwrap();
        Probe {
            ctx: ei::Context::new(stream).unwrap(),
            sender,
            serial: 0,
            seat_caps: 0,
            devices: Vec::new(),
            got: Vec::new(),
            disconnected: None,
            sequence: 0,
        }
    }

    fn pump(&mut self) {
        let _ = self.ctx.read();
        while let Some(r) = self.ctx.pending_event() {
            let reis::PendingRequestResult::Request(e) = r else {
                continue;
            };
            self.on(e);
        }
        let _ = self.ctx.flush();
    }

    fn on(&mut self, e: ei::Event) {
        use ei::Event as E;
        match e {
            E::Handshake(h, ei::handshake::Event::HandshakeVersion { .. }) => {
                h.handshake_version(1);
                h.name("hecate-test");
                h.context_type(if self.sender {
                    ei::handshake::ContextType::Sender
                } else {
                    ei::handshake::ContextType::Receiver
                });
                for (i, v) in [
                    ("ei_connection", 1),
                    ("ei_callback", 1),
                    ("ei_pingpong", 1),
                    ("ei_seat", 1),
                    ("ei_device", 2),
                    ("ei_pointer", 1),
                    ("ei_pointer_absolute", 1),
                    ("ei_scroll", 1),
                    ("ei_button", 1),
                    ("ei_keyboard", 1),
                    ("ei_touchscreen", 1),
                ] {
                    h.interface_version(i, v);
                }
                h.finish();
            }
            E::Handshake(_, ei::handshake::Event::Connection { serial, .. }) => self.serial = serial,
            E::Connection(_, ei::connection::Event::Ping { ping }) => ping.done(0),
            E::Connection(
                _,
                ei::connection::Event::Disconnected {
                    reason, explanation, ..
                },
            ) => {
                self.disconnected = Some(format!("{reason:?}: {}", explanation.unwrap_or_default()));
            }
            E::Seat(_, ei::seat::Event::Capability { mask, .. }) => self.seat_caps |= mask,
            E::Seat(seat, ei::seat::Event::Done) => seat.bind(self.seat_caps),
            E::Seat(_, ei::seat::Event::Device { device }) => self.devices.push((device, Dev::default())),
            E::Device(d, ev) => {
                let Some((_, dev)) = self.devices.iter_mut().find(|(x, _)| *x == d) else {
                    return;
                };
                match ev {
                    ei::device::Event::Name { name } => dev.name = name,
                    ei::device::Event::Interface { object } => dev.interfaces.push(object),
                    ei::device::Event::Resumed { serial } => {
                        dev.resumed = true;
                        self.serial = serial;
                    }
                    ei::device::Event::Paused { serial } => {
                        dev.resumed = false;
                        self.serial = serial;
                    }
                    ei::device::Event::StartEmulating { serial, sequence } => {
                        self.serial = serial;
                        dev.emulating = Some(sequence);
                        self.got.push(Got::Start(sequence));
                    }
                    ei::device::Event::StopEmulating { serial } => {
                        self.serial = serial;
                        if dev.emulating.take().is_some() {
                            self.got.push(Got::Stop);
                        }
                    }
                    ei::device::Event::Destroyed { .. } => dev.resumed = false,
                    _ => {}
                }
            }
            E::Pointer(_, ei::pointer::Event::MotionRelative { x, y }) => self.got.push(Got::Motion(x, y)),
            E::Keyboard(_, ei::keyboard::Event::Key { key, state }) => self
                .got
                .push(Got::Key(key, state == ei::keyboard::KeyState::Press)),
            _ => {}
        }
    }

    fn device(&self, name: &str) -> Option<&(ei::Device, Dev)> {
        self.devices.iter().find(|(_, d)| d.name == name)
    }

    fn iface<T: reis::Interface>(&self, name: &str) -> T {
        let (_, d) = self.device(name).unwrap();
        d.interfaces
            .iter()
            .find(|o| o.interface() == T::NAME)
            .and_then(|o| o.clone().downcast())
            .unwrap()
    }

    fn resumed(&self, name: &str) -> bool {
        self.device(name).is_some_and(|(_, d)| d.resumed)
    }

    /// Emulate on a device: start, `f`, frame.
    fn emulate(&mut self, name: &str, f: impl FnOnce(&Probe)) {
        self.sequence += 1;
        let device = self.device(name).unwrap().0.clone();
        device.start_emulating(self.serial, self.sequence);
        f(self);
        device.frame(self.serial, InputTime::now().micros());
        device.stop_emulating(self.serial);
        let _ = self.ctx.flush();
    }
}

/// Dispatch and pump until `done`.
fn until(f: &mut Fixture, p: &mut Probe, what: &str, done: impl Fn(&Probe, &mut Fixture) -> bool) {
    for _ in 0..3000 {
        f.dispatch();
        p.pump();
        if done(p, f) {
            return;
        }
        std::thread::sleep(Duration::from_micros(200));
    }
    panic!("timed out waiting for {what}: {:?} {:?}", p.devices, p.got);
}

/// Dispatch and pump a while.
fn settle(f: &mut Fixture, p: &mut Probe) {
    for _ in 0..50 {
        f.dispatch();
        p.pump();
        std::thread::sleep(Duration::from_micros(200));
    }
}

fn pressed(f: &mut Fixture, key: u32) -> bool {
    f.hecate()
        .hecate
        .seat
        .get_keyboard()
        .unwrap()
        .pressed_keys()
        .contains(&Keycode::from(key + 8))
}

#[test]
fn a_remote_desktop_drives_the_seat_but_not_while_locked_and_the_chord_takes_it_back() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, Some("org.example.app"));
    let (dir, path) = listen(&mut f);

    let mut ctl = Socket::connect(&path);
    let session = open(
        &mut f,
        &mut ctl,
        json!({"desktop": {"keyboard": true, "pointer": true, "touch": false}}),
    );
    // one session per connection
    let again = ctl.ask(
        &mut f,
        json!({"remote": {"open": {"app": "x", "kind": {"desktop": {"keyboard": true, "pointer": false, "touch": false}}}}}),
    );
    assert!(again.get("error").is_some(), "{again}");

    let eis = Socket::connect(&path).hand_over(&mut f, session);
    let mut p = Probe::new(eis, true);
    until(&mut f, &mut p, "the devices", |p, _| {
        p.resumed("hecate keyboard") && p.resumed("hecate pointer") && p.resumed("hecate absolute pointer")
    });
    assert!(p.device("hecate touch").is_none(), "touch wasn't granted");
    let list = ctl.ask(&mut f, json!({"remote": "list"}));
    assert_eq!(list["ok"][0]["eis"], 1, "{list}");

    // relative motion moves the pointer
    f.hecate().warp_pointer((500., 500.).into());
    p.emulate("hecate pointer", |p| {
        p.iface::<ei::Pointer>("hecate pointer")
            .motion_relative(100., 50.)
    });
    until(&mut f, &mut p, "the pointer to move", |_, f| {
        f.hecate().hecate.pointer_location == (600., 550.).into()
    });
    // absolute motion puts it there
    p.emulate("hecate absolute pointer", |p| {
        p.iface::<ei::PointerAbsolute>("hecate absolute pointer")
            .motion_absolute(1000., 200.)
    });
    until(&mut f, &mut p, "the absolute move", |_, f| {
        f.hecate().hecate.pointer_location == (1000., 200.).into()
    });
    // keys reach the seat
    p.emulate("hecate keyboard", |p| {
        p.iface::<ei::Keyboard>("hecate keyboard")
            .key(KEY_A, ei::keyboard::KeyState::Press)
    });
    until(&mut f, &mut p, "the key", |_, f| pressed(f, KEY_A));
    p.emulate("hecate keyboard", |p| {
        p.iface::<ei::Keyboard>("hecate keyboard")
            .key(KEY_A, ei::keyboard::KeyState::Released)
    });
    until(&mut f, &mut p, "the release", |_, f| !pressed(f, KEY_A));
    // the same over Notify*: no reply comes for input
    ctl.send(json!({"remote": {"input": {"pointer_motion": {"dx": -10.0, "dy": 0.0}}}}));
    until(&mut f, &mut p, "notify motion", |_, f| {
        f.hecate().hecate.pointer_location == (990., 200.).into()
    });

    // locked: devices pause and nothing gets through
    f.client(id).lock_session();
    f.double_roundtrip(id);
    until(&mut f, &mut p, "paused devices", |p, _| {
        !p.resumed("hecate pointer")
    });
    let at = f.hecate().hecate.pointer_location;
    ctl.send(json!({"remote": {"input": {"pointer_motion": {"dx": 5.0, "dy": 5.0}}}}));
    settle(&mut f, &mut p);
    assert_eq!(
        f.hecate().hecate.pointer_location,
        at,
        "no notify input under the lock"
    );
    // a new EI connection is refused under the lock
    let mut late = Socket::connect(&path);
    let r = late.ask(&mut f, json!({"remote": {"eis": {"session": session}}}));
    assert!(r.get("error").is_some(), "{r}");
    f.client(id).unlock_session();
    f.double_roundtrip(id);
    until(&mut f, &mut p, "resumed devices", |p, _| {
        p.resumed("hecate pointer")
    });

    // the release chord ends the session: the app is disconnected, Crossroads hears it
    physical_key(&mut f, KEY_LEFTMETA, true);
    physical_key(&mut f, KEY_ESC, true);
    physical_key(&mut f, KEY_ESC, false);
    physical_key(&mut f, KEY_LEFTMETA, false);
    let e = ctl.event(&mut f).expect("closed event");
    assert_eq!(e, json!({"closed": {"reason": "taken back"}}));
    until(&mut f, &mut p, "the disconnect", |p, _| p.disconnected.is_some());
    assert!(f.hecate().hecate.remote.sessions.is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_session_ends_with_its_connection_and_eis_is_only_for_its_opener() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let (dir, path) = listen(&mut f);
    let mut ctl = Socket::connect(&path);
    let session = open(
        &mut f,
        &mut ctl,
        json!({"desktop": {"keyboard": false, "pointer": true, "touch": true}}),
    );
    // a receiver can't join a remote desktop session
    let eis = Socket::connect(&path).hand_over(&mut f, session);
    let mut p = Probe::new(eis, false);
    until(&mut f, &mut p, "the refusal", |p, _| p.disconnected.is_some());
    assert!(
        p.disconnected.as_deref().unwrap().contains("Mode"),
        "{:?}",
        p.disconnected
    );
    // an unknown session
    let mut other = Socket::connect(&path);
    let r = other.ask(&mut f, json!({"remote": {"eis": {"session": 999}}}));
    assert!(r.get("error").is_some(), "{r}");

    let eis = Socket::connect(&path).hand_over(&mut f, session);
    let mut p = Probe::new(eis, true);
    until(&mut f, &mut p, "the devices", |p, _| p.resumed("hecate touch"));
    assert!(
        p.device("hecate keyboard").is_none(),
        "the keyboard wasn't granted"
    );
    drop(ctl);
    until(&mut f, &mut p, "the disconnect", |p, _| p.disconnected.is_some());
    assert!(f.hecate().hecate.remote.sessions.is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn input_capture_takes_the_input_past_a_barrier_until_the_chord() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    let surface = f.map_window(id, (400, 300), RED, Some("org.example.app"));
    f.double_roundtrip(id);
    let (dir, path) = listen(&mut f);
    let mut ctl = Socket::connect(&path);
    let session = open(
        &mut f,
        &mut ctl,
        json!({"capture": {"keyboard": true, "pointer": true}}),
    );
    let r = ctl.ask(
        &mut f,
        json!({"remote": {"barriers": {"barriers": [
            {"id": 5, "x1": 0, "y1": 0, "x2": 0, "y2": 1079},
            {"id": 6, "x1": 100, "y1": 0, "x2": 100, "y2": 1079}
        ]}}}),
    );
    assert_eq!(r, json!({"ok": {"failed": [6]}}));

    // a sender can't join a capture session
    let eis = Socket::connect(&path).hand_over(&mut f, session);
    let mut wrong = Probe::new(eis, true);
    until(&mut f, &mut wrong, "the refusal", |p, _| p.disconnected.is_some());

    let eis = Socket::connect(&path).hand_over(&mut f, session);
    let mut p = Probe::new(eis, false);
    until(&mut f, &mut p, "the devices", |p, _| {
        p.resumed("hecate keyboard") && p.resumed("hecate pointer")
    });

    // not enabled yet: the edge is just an edge
    f.hecate().warp_pointer((2., 500.).into());
    physical_motion(&mut f, -10., 0.);
    settle(&mut f, &mut p);
    assert!(!f.hecate().hecate.remote.capturing());
    // the window has the keyboard, so the check below means something
    physical_key(&mut f, KEY_A, true);
    physical_key(&mut f, KEY_A, false);
    f.double_roundtrip(id);
    assert!(
        f.client(id)
            .state
            .recent_keyboard_events(&surface)
            .any(|e| matches!(e, KeyboardEvent::Key { key, .. } if *key == KEY_A)),
        "the window gets keys before the capture"
    );
    assert_eq!(ctl.ask(&mut f, json!({"remote": "enable"})), json!({"ok": {}}));

    // crossing it hands the input over
    physical_motion(&mut f, -10., 0.);
    let e = ctl.event(&mut f).expect("activated");
    let activation = e["activated"]["activation_id"].as_u64().unwrap() as u32;
    assert_eq!(e["activated"]["barrier_id"], 5);
    until(&mut f, &mut p, "start emulating", |p, _| {
        p.got.contains(&Got::Start(activation))
    });
    let at = f.hecate().hecate.pointer_location;
    physical_motion(&mut f, 3., 4.);
    physical_key(&mut f, KEY_A, true);
    until(&mut f, &mut p, "the press", |p, _| {
        p.got.contains(&Got::Key(KEY_A, true))
    });
    f.double_roundtrip(id);
    let got_a = f
        .client(id)
        .state
        .recent_keyboard_events(&surface)
        .any(|e| matches!(e, KeyboardEvent::Key { key, .. } if *key == KEY_A));
    assert!(!got_a, "a captured key doesn't reach the window");
    physical_key(&mut f, KEY_A, false);
    until(&mut f, &mut p, "the input", |p, _| {
        p.got.contains(&Got::Key(KEY_A, false))
    });
    assert!(p.got.contains(&Got::Motion(3., 4.)), "{:?}", p.got);
    assert_eq!(
        f.hecate().hecate.pointer_location,
        at,
        "the pointer stays at the edge"
    );

    // the chord takes it back: Deactivated, StopEmulating, and Super let go on the app's side
    physical_key(&mut f, KEY_LEFTMETA, true);
    physical_key(&mut f, KEY_ESC, true);
    let e = ctl.event(&mut f).expect("deactivated");
    assert_eq!(e["deactivated"]["activation_id"], activation);
    until(&mut f, &mut p, "stop emulating", |p, _| {
        p.got.contains(&Got::Stop)
    });
    assert!(p.got.contains(&Got::Key(KEY_LEFTMETA, false)), "{:?}", p.got);
    physical_key(&mut f, KEY_ESC, false);
    physical_key(&mut f, KEY_LEFTMETA, false);
    physical_motion(&mut f, 50., 0.);
    assert_eq!(
        f.hecate().hecate.pointer_location.x,
        at.x + 50.,
        "the desktop has the pointer again"
    );

    // the app releases a second capture, and puts the pointer back where it says
    f.hecate().warp_pointer((1., 300.).into());
    physical_motion(&mut f, -5., 0.);
    let e = ctl.event(&mut f).expect("activated again");
    let second = e["activated"]["activation_id"].as_u64().unwrap();
    assert_ne!(second as u32, activation);
    let r = ctl.ask(
        &mut f,
        json!({"remote": {"release": {"activation_id": second, "cursor": [700.0, 700.0]}}}),
    );
    assert_eq!(r, json!({"ok": {}}));
    assert!(!f.hecate().hecate.remote.capturing());
    assert_eq!(f.hecate().hecate.pointer_location, (700., 700.).into());

    // never under the lock
    f.client(id).lock_session();
    f.double_roundtrip(id);
    until(&mut f, &mut p, "paused devices", |p, _| {
        !p.resumed("hecate pointer")
    });
    f.hecate().warp_pointer((1., 300.).into());
    physical_motion(&mut f, -5., 0.);
    settle(&mut f, &mut p);
    assert!(!f.hecate().hecate.remote.capturing(), "no capture under the lock");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_capture_ends_when_the_session_locks() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.double_roundtrip(id);
    let (dir, path) = listen(&mut f);
    let mut ctl = Socket::connect(&path);
    let session = open(
        &mut f,
        &mut ctl,
        json!({"capture": {"keyboard": true, "pointer": true}}),
    );
    ctl.ask(
        &mut f,
        json!({"remote": {"barriers": {"barriers": [{"id": 1, "x1": 0, "y1": 1080, "x2": 1919, "y2": 1080}]}}}),
    );
    let eis = Socket::connect(&path).hand_over(&mut f, session);
    let mut p = Probe::new(eis, false);
    until(&mut f, &mut p, "the devices", |p, _| p.resumed("hecate pointer"));
    ctl.ask(&mut f, json!({"remote": "enable"}));
    f.hecate().warp_pointer((800., 1079.).into());
    physical_motion(&mut f, 0., 4.);
    let e = ctl.event(&mut f).expect("activated");
    assert_eq!(e["activated"]["barrier_id"], 1);
    // the lock screen needs the keyboard: the capture ends at once
    f.client(id).lock_session();
    f.double_roundtrip(id);
    let e = ctl.event(&mut f).expect("deactivated");
    assert!(e.get("deactivated").is_some(), "{e}");
    assert!(!f.hecate().hecate.remote.capturing());
    std::fs::remove_dir_all(&dir).ok();
}

/// A shell dialog: an exclusive-keyboard overlay layer in the middle of the screen.
fn dialog(f: &mut Fixture, id: super::client::ClientId, namespace: &str) -> WlSurface {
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
    layer.attach_color(RED);
    layer.set_size(600, 400);
    layer.ack_last_and_commit();
    f.double_roundtrip(id);
    surface
}

fn emulate_key(p: &mut Probe, key: u32, down: bool) {
    let st = if down {
        ei::keyboard::KeyState::Press
    } else {
        ei::keyboard::KeyState::Released
    };
    p.emulate("hecate keyboard", |p| {
        p.iface::<ei::Keyboard>("hecate keyboard").key(key, st)
    });
}

fn got_key(f: &mut Fixture, id: super::client::ClientId, surface: &WlSurface, key: u32) -> bool {
    f.client(id)
        .state
        .recent_keyboard_events(surface)
        .any(|e| matches!(e, KeyboardEvent::Key { key: k, .. } if *k == key))
}

#[test]
fn remote_input_doesnt_answer_consent_dialogs_but_reaches_polkit() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let app = f.add_client();
    f.map_window(app, (400, 300), RED, Some("org.example.app"));
    let (dir, path) = listen(&mut f);
    let mut ctl = Socket::connect(&path);
    let session = open(
        &mut f,
        &mut ctl,
        json!({"desktop": {"keyboard": true, "pointer": true, "touch": false}}),
    );
    let eis = Socket::connect(&path).hand_over(&mut f, session);
    let mut p = Probe::new(eis, true);
    until(&mut f, &mut p, "the devices", |p, _| {
        p.resumed("hecate keyboard") && p.resumed("hecate pointer")
    });

    // polkit: a remote admin may type the password
    let shell = f.add_client();
    let polkit = dialog(&mut f, shell, "hecate-shell:polkit");
    assert!(!f.hecate().consent_has_keyboard());
    emulate_key(&mut p, KEY_A, true);
    until(&mut f, &mut p, "the key in polkit", |_, f| pressed(f, KEY_A));
    emulate_key(&mut p, KEY_A, false);
    until(&mut f, &mut p, "its release", |_, f| !pressed(f, KEY_A));
    assert!(got_key(&mut f, shell, &polkit, KEY_A), "polkit gets remote keys");

    // a portal ask: neither keys nor clicks get there
    let asker = f.add_client();
    let ask = dialog(&mut f, asker, "hecate-shell:portal");
    assert!(f.hecate().consent_has_keyboard());
    emulate_key(&mut p, KEY_Y, true);
    settle(&mut f, &mut p);
    assert!(!pressed(&mut f, KEY_Y), "the press is dropped");
    emulate_key(&mut p, KEY_Y, false);
    settle(&mut f, &mut p);
    assert!(
        !got_key(&mut f, asker, &ask, KEY_Y),
        "the ask never hears the remote y"
    );
    assert!(f.hecate().hecate.remote.held_keys.is_empty());

    f.hecate().warp_pointer((960., 540.).into());
    assert!(f.hecate().consent_under((960., 540.).into()));
    p.emulate("hecate pointer", |p| {
        p.iface::<ei::Button>("hecate pointer")
            .button(BTN_LEFT, ei::button::ButtonState::Press)
    });
    settle(&mut f, &mut p);
    assert!(
        f.hecate().hecate.remote.held_buttons.is_empty(),
        "the click on the ask is dropped"
    );
    p.emulate("hecate pointer", |p| {
        p.iface::<ei::Button>("hecate pointer")
            .button(BTN_LEFT, ei::button::ButtonState::Released)
    });
    // the pointer still moves, so the remote person sees where things are
    p.emulate("hecate pointer", |p| {
        p.iface::<ei::Pointer>("hecate pointer").motion_relative(10., 0.)
    });
    until(&mut f, &mut p, "the motion", |_, f| {
        f.hecate().hecate.pointer_location == (970., 540.).into()
    });
    // the person at the desk still answers
    physical_key(&mut f, KEY_Y, true);
    physical_key(&mut f, KEY_Y, false);
    f.roundtrip(asker);
    assert!(got_key(&mut f, asker, &ask, KEY_Y));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn the_file_chooser_is_a_consent_surface_and_held_remote_keys_go_with_the_session() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let app = f.add_client();
    f.map_window(app, (400, 300), RED, Some("org.example.app"));
    let (dir, path) = listen(&mut f);
    let mut ctl = Socket::connect(&path);
    let session = open(
        &mut f,
        &mut ctl,
        json!({"desktop": {"keyboard": true, "pointer": true, "touch": false}}),
    );
    let eis = Socket::connect(&path).hand_over(&mut f, session);
    let mut p = Probe::new(eis, true);
    until(&mut f, &mut p, "the devices", |p, _| p.resumed("hecate keyboard"));

    // a key the app holds down in a window
    emulate_key(&mut p, KEY_A, true);
    until(&mut f, &mut p, "the held key", |_, f| pressed(f, KEY_A));

    // Satchel's chooser takes the focus: remote presses stop there
    let chooser = f.add_client();
    f.map_window(chooser, (600, 400), RED, Some("hecate-satchel-chooser"));
    assert!(f.hecate().consent_has_keyboard());
    emulate_key(&mut p, KEY_Y, true);
    settle(&mut f, &mut p);
    assert!(!pressed(&mut f, KEY_Y));
    emulate_key(&mut p, KEY_Y, false);

    // the session ends with the key still down: it is let go
    drop(ctl);
    until(&mut f, &mut p, "the disconnect", |p, _| p.disconnected.is_some());
    until(&mut f, &mut p, "the let-go", |_, f| !pressed(f, KEY_A));
    assert!(f.hecate().hecate.remote.held_keys.is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

/// What a remote app holds when the session locks is let go: its release can't come through the
/// lock, and the password would be typed with Super down (CB26).
#[test]
fn held_remote_input_is_let_go_when_the_session_locks() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let id = f.add_client();
    f.map_window(id, (400, 300), RED, Some("org.example.app"));
    let (dir, path) = listen(&mut f);
    let mut ctl = Socket::connect(&path);
    let session = open(
        &mut f,
        &mut ctl,
        json!({"desktop": {"keyboard": true, "pointer": true, "touch": true}}),
    );
    let eis = Socket::connect(&path).hand_over(&mut f, session);
    let mut p = Probe::new(eis, true);
    until(&mut f, &mut p, "the devices", |p, _| p.resumed("hecate keyboard"));
    f.hecate().warp_pointer((1900., 1060.).into());

    emulate_key(&mut p, KEY_LEFTMETA, true);
    ctl.send(json!({"remote": {"input": {"button": {"button": BTN_LEFT, "pressed": true}}}}));
    ctl.send(
        json!({"remote": {"input": {"touch_down": {"output": "headless-1", "slot": 3, "x": 1900.0, "y": 1000.0}}}}),
    );
    until(&mut f, &mut p, "all three held", |_, f| {
        let r = &f.hecate().hecate.remote;
        let held = !r.held_buttons.is_empty() && !r.held_touches.is_empty();
        held && pressed(f, KEY_LEFTMETA)
    });

    f.client(id).lock_session();
    f.double_roundtrip(id);
    assert!(f.hecate().hecate.wm.is_locked());
    assert!(!pressed(&mut f, KEY_LEFTMETA), "up before a password is typed");
    let s = &f.hecate().hecate;
    assert!(!s.seat.get_pointer().unwrap().is_grabbed(), "the button is up");
    assert!(s.touch_points.is_empty());

    // the late release, and the unlock, change nothing
    ctl.send(json!({"remote": {"input": {"key": {"key": KEY_LEFTMETA, "pressed": false}}}}));
    settle(&mut f, &mut p);
    f.client(id).unlock_session();
    f.double_roundtrip(id);
    settle(&mut f, &mut p);
    assert!(
        !f.hecate()
            .hecate
            .seat
            .get_keyboard()
            .unwrap()
            .modifier_state()
            .logo
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// An output that comes or goes gives an app new devices: nobody sends the releases of the old ones.
#[test]
fn held_remote_keys_go_with_their_device() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let (dir, path) = listen(&mut f);
    let mut ctl = Socket::connect(&path);
    let session = open(
        &mut f,
        &mut ctl,
        json!({"desktop": {"keyboard": true, "pointer": true, "touch": false}}),
    );
    let eis = Socket::connect(&path).hand_over(&mut f, session);
    let mut p = Probe::new(eis, true);
    until(&mut f, &mut p, "the devices", |p, _| p.resumed("hecate keyboard"));
    emulate_key(&mut p, KEY_A, true);
    until(&mut f, &mut p, "the held key", |_, f| pressed(f, KEY_A));
    f.add_output("headless-2", (1920, 1080));
    f.dispatch();
    assert!(!pressed(&mut f, KEY_A));
    std::fs::remove_dir_all(&dir).ok();
}

/// A connection that drops takes its held keys with it, and no others, though its session goes on.
#[test]
fn a_dropped_link_lets_go_of_its_own_keys_only() {
    let mut f = Fixture::new();
    f.add_output("headless-1", (1920, 1080));
    let (dir, path) = listen(&mut f);
    let mut ctl = Socket::connect(&path);
    let session = open(
        &mut f,
        &mut ctl,
        json!({"desktop": {"keyboard": true, "pointer": true, "touch": false}}),
    );
    let eis = Socket::connect(&path).hand_over(&mut f, session);
    let mut p = Probe::new(eis, true);
    until(&mut f, &mut p, "the devices", |p, _| p.resumed("hecate keyboard"));
    emulate_key(&mut p, KEY_A, true);
    ctl.send(json!({"remote": {"input": {"key": {"key": KEY_Y, "pressed": true}}}}));
    until(&mut f, &mut p, "both keys", |_, f| {
        pressed(f, KEY_A) && pressed(f, KEY_Y)
    });

    drop(p);
    for _ in 0..500 {
        f.dispatch();
        if !pressed(&mut f, KEY_A) {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(f.hecate().hecate.remote.sessions.len(), 1, "the session goes on");
    assert!(!pressed(&mut f, KEY_A), "the link's key is up");
    assert!(pressed(&mut f, KEY_Y), "the session's own key isn't");
    std::fs::remove_dir_all(&dir).ok();
}
