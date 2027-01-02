//! The EIS side of a remote session: one [`Link`] per EI connection Crossroads handed to an
//! app. RemoteDesktop links get devices the app drives (keyboard, pointer, absolute pointer,
//! touch, as the person allowed); InputCapture links get a keyboard and a pointer that hecate
//! drives while a capture is active ([`super::capture`]).

use std::ffi::CString;
use std::os::unix::io::AsFd;
use std::os::unix::net::UnixStream;

use hecate_ipc::{RemoteInput, RemoteKind};
use reis::Interface as _;
use reis::calloop::{EisRequestSource, EisRequestSourceEvent};
use reis::eis::{self, device::DeviceType};
use reis::enumflags2::BitFlags;
use reis::request::{Connection, Device, DeviceCapability, EisRequest, Seat};
use smithay::backend::input::{Axis, AxisSource, ButtonState, InputTime, KeyState, TouchSlot};
use smithay::input::pointer::AxisFrame;
use smithay::reexports::calloop::{PostAction, RegistrationToken};
use smithay::utils::{Logical, Point};

use super::Holder;
use crate::state::State;

/// What a device is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevKind {
    Keyboard,
    Pointer,
    Absolute,
    Touch,
}

pub struct Dev {
    pub device: Device,
    pub kind: DevKind,
}

/// One EI connection of a session.
pub struct Link {
    pub id: u64,
    pub connection: Option<Connection>,
    pub token: Option<RegistrationToken>,
    pub seat: Option<Seat>,
    pub devices: Vec<Dev>,
}

impl Link {
    pub fn set_paused(&self, paused: bool) {
        for d in &self.devices {
            if paused {
                d.device.paused();
            } else {
                d.device.resumed();
            }
        }
        self.flush();
    }

    pub fn flush(&self) {
        if let Some(c) = &self.connection {
            let _ = c.flush();
        }
    }

    pub fn device(&self, kind: DevKind) -> Option<&Device> {
        self.devices.iter().find(|d| d.kind == kind).map(|d| &d.device)
    }
}

/// The capabilities a session may have on its seat.
pub fn allowed(kind: RemoteKind) -> BitFlags<DeviceCapability> {
    let mut caps = BitFlags::empty();
    match kind {
        RemoteKind::Desktop {
            keyboard,
            pointer,
            touch,
        } => {
            if keyboard {
                caps |= DeviceCapability::Keyboard;
            }
            if pointer {
                caps |= DeviceCapability::Pointer
                    | DeviceCapability::PointerAbsolute
                    | DeviceCapability::Button
                    | DeviceCapability::Scroll;
            }
            if touch {
                caps |= DeviceCapability::Touch;
            }
        }
        RemoteKind::Capture { keyboard, pointer } => {
            if keyboard {
                caps |= DeviceCapability::Keyboard;
            }
            if pointer {
                caps |= DeviceCapability::Pointer | DeviceCapability::Button | DeviceCapability::Scroll;
            }
        }
    }
    caps
}

/// The devices to make for what a client bound: `(kind, capabilities)`.
pub fn devices_for(bound: BitFlags<DeviceCapability>) -> Vec<(DevKind, BitFlags<DeviceCapability>)> {
    let mut out = Vec::new();
    if bound.contains(DeviceCapability::Keyboard) {
        out.push((DevKind::Keyboard, DeviceCapability::Keyboard.into()));
    }
    let extras = bound & (DeviceCapability::Button | DeviceCapability::Scroll);
    let rel = bound.contains(DeviceCapability::Pointer);
    let abs = bound.contains(DeviceCapability::PointerAbsolute);
    if rel || (!abs && !extras.is_empty()) {
        let mut c = extras;
        if rel {
            c |= DeviceCapability::Pointer;
        }
        out.push((DevKind::Pointer, c));
    }
    if abs {
        out.push((DevKind::Absolute, extras | DeviceCapability::PointerAbsolute));
    }
    if bound.contains(DeviceCapability::Touch) {
        out.push((DevKind::Touch, DeviceCapability::Touch.into()));
    }
    out
}

fn name(kind: DevKind) -> &'static str {
    match kind {
        DevKind::Keyboard => "hecate keyboard",
        DevKind::Pointer => "hecate pointer",
        DevKind::Absolute => "hecate absolute pointer",
        DevKind::Touch => "hecate touch",
    }
}

fn time_of(us: u64) -> InputTime {
    if us == 0 {
        InputTime::now()
    } else {
        InputTime::from_micros(us)
    }
}

impl State {
    /// Turn a hecate socket connection into an EI connection of `session`.
    pub(crate) fn remote_eis_attach(&mut self, session: u64, stream: UnixStream) {
        let context = match eis::Context::new(stream) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("remote: session {session}: EI connection: {e}");
                return;
            }
        };
        let id = self.hecate.remote.next_link();
        let source = EisRequestSource::new(context, 1);
        let token = self
            .hecate
            .event_loop
            .insert_source(source, move |event, connection, state: &mut State| {
                Ok(state.link_event(session, id, event, connection))
            });
        let token = match token {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!("remote: session {session}: {e}");
                return;
            }
        };
        let Some(s) = self.hecate.remote.session_mut(session) else {
            self.hecate.event_loop.remove(token);
            return;
        };
        tracing::info!("remote: session {session}: EI connection {id}");
        s.links.push(Link {
            id,
            connection: None,
            token: Some(token),
            seat: None,
            devices: Vec::new(),
        });
    }

    /// End an EI connection. The source goes away by itself: `disconnected` shuts the
    /// socket's read side, and the source removes itself on its next read.
    pub(crate) fn link_drop(&mut self, link: Link, reason: Option<&str>) {
        if let Some(c) = &link.connection {
            c.disconnected(eis::connection::DisconnectReason::Disconnected, reason);
        } else if let Some(t) = link.token {
            // still in the handshake: nothing to say goodbye on
            self.hecate.event_loop.remove(t);
        }
    }

    fn link_mut(&mut self, session: u64, id: u64) -> Option<&mut Link> {
        self.hecate
            .remote
            .session_mut(session)?
            .links
            .iter_mut()
            .find(|l| l.id == id)
    }

    fn link_event(
        &mut self,
        session: u64,
        id: u64,
        event: Result<EisRequestSourceEvent, reis::Error>,
        connection: &mut Connection,
    ) -> PostAction {
        let event = match event {
            Ok(e) => e,
            Err(e) => {
                tracing::info!("remote: session {session}: EI connection {id}: {e}");
                self.link_gone(session, id);
                return PostAction::Remove;
            }
        };
        let Some(kind) = self.hecate.remote.session(session).map(|s| s.kind) else {
            connection.disconnected(eis::connection::DisconnectReason::Disconnected, None);
            return PostAction::Remove;
        };
        if self.link_mut(session, id).is_none() {
            connection.disconnected(eis::connection::DisconnectReason::Disconnected, None);
            return PostAction::Remove;
        }
        match event {
            EisRequestSourceEvent::Connected => {
                let receiver = connection.context_type() == eis::handshake::ContextType::Receiver;
                let capture = matches!(kind, RemoteKind::Capture { .. });
                if receiver != capture {
                    let why = if capture {
                        "input capture hands input to a receiver context"
                    } else {
                        "remote desktop takes input from a sender context"
                    };
                    tracing::info!("remote: session {session}: EI connection {id}: wrong mode");
                    connection.disconnected(eis::connection::DisconnectReason::Mode, Some(why));
                    self.link_gone(session, id);
                    return PostAction::Remove;
                }
                let seat = connection.add_seat(Some("hecate"), allowed(kind));
                let _ = connection.flush();
                tracing::info!(
                    "remote: session {session}: EI connection {id} is {:?}",
                    connection.name().unwrap_or("unnamed")
                );
                if let Some(l) = self.link_mut(session, id) {
                    l.connection = Some(connection.clone());
                    l.seat = Some(seat);
                }
            }
            EisRequestSourceEvent::Request(EisRequest::Disconnect) => {
                self.link_gone(session, id);
                return PostAction::Remove;
            }
            EisRequestSourceEvent::Request(EisRequest::Bind(bind)) => {
                let caps = bind.capabilities & allowed(kind);
                self.link_bind(session, id, &bind.seat, caps, connection);
            }
            EisRequestSourceEvent::Request(request) => {
                if matches!(kind, RemoteKind::Desktop { .. }) {
                    self.link_input(
                        Holder {
                            session,
                            link: Some(id),
                        },
                        request,
                    );
                }
            }
        }
        let _ = connection.flush();
        PostAction::Continue
    }

    /// A link ended from its side: forget it.
    fn link_gone(&mut self, session: u64, id: u64) {
        if let Some(s) = self.hecate.remote.session_mut(session) {
            s.links.retain(|l| l.id != id);
            tracing::info!("remote: session {session}: EI connection {id} closed");
        }
    }

    /// The keymap the keyboard has now, as XKB text.
    fn keymap_text(&mut self) -> Option<String> {
        let kb = self.hecate.seat.get_keyboard()?;
        Some(kb.with_xkb_state(self, |ctx| {
            let xkb = ctx.xkb().lock().unwrap();
            // SAFETY: read only, while the lock is held.
            let keymap = unsafe { xkb.keymap() };
            keymap.get_as_string(smithay::input::keyboard::xkb::KEYMAP_FORMAT_TEXT_V1)
        }))
    }

    /// The outputs as EI regions: `(name, x, y, w, h, scale)`.
    fn regions(&self) -> Vec<(String, u32, u32, u32, u32, f32)> {
        self.hecate
            .wm
            .outputs()
            .filter_map(|o| {
                let g = crate::wm::Wm::output_geometry(o);
                // EI regions can't start left of or above 0
                (g.loc.x >= 0 && g.loc.y >= 0).then(|| {
                    (
                        o.name(),
                        g.loc.x as u32,
                        g.loc.y as u32,
                        g.size.w as u32,
                        g.size.h as u32,
                        o.current_scale().fractional_scale() as f32,
                    )
                })
            })
            .collect()
    }

    fn link_bind(
        &mut self,
        session: u64,
        id: u64,
        seat: &Seat,
        caps: BitFlags<DeviceCapability>,
        connection: &Connection,
    ) {
        // Its old devices go, and with them what they held down: no release comes for it.
        let by = Holder {
            session,
            link: Some(id),
        };
        self.remote_let_go(|h| h == by);
        let keymap = if caps.contains(DeviceCapability::Keyboard) {
            self.keymap_text()
                .and_then(|k| CString::new(k).ok())
                .and_then(|k| smithay::utils::SealedFile::with_content(c"hecate-eis-keymap", &k).ok())
        } else {
            None
        };
        let regions = self.regions();
        let mapping_ids = connection
            .interface_version(eis::Device::NAME)
            .is_some_and(|v| v >= 2);
        let locked = self.hecate.wm.is_locked();
        let active = self
            .hecate
            .remote
            .active
            .as_ref()
            .filter(|a| a.session == session)
            .map(|a| a.activation_id);
        let Some(link) = self.link_mut(session, id) else {
            return;
        };
        for d in link.devices.drain(..) {
            d.device.remove();
        }
        for (kind, c) in devices_for(caps) {
            let device = seat.add_device(Some(name(kind)), DeviceType::Virtual, c, |dev| match kind {
                DevKind::Keyboard => {
                    if let (Some(file), Some(kb)) = (&keymap, dev.interface::<eis::Keyboard>()) {
                        kb.keymap(eis::keyboard::KeymapType::Xkb, file.size() as u32, file.as_fd());
                    }
                }
                DevKind::Absolute | DevKind::Touch => {
                    for (name, x, y, w, h, scale) in &regions {
                        if mapping_ids {
                            dev.device().region_mapping_id(name);
                        }
                        dev.device().region(*x, *y, *w, *h, *scale);
                    }
                }
                DevKind::Pointer => {}
            });
            if !locked {
                device.resumed();
                if let Some(a) = active {
                    device.start_emulating(a);
                }
            }
            link.devices.push(Dev { device, kind });
        }
        tracing::info!(
            "remote: session {session}: EI connection {id} bound {:?}",
            link.devices.iter().map(|d| d.kind).collect::<Vec<_>>()
        );
    }

    /// The outputs changed: absolute pointers and touchscreens get new regions (their
    /// devices are made again).
    pub(crate) fn relayout_links(&mut self) {
        let mut todo = Vec::new();
        for s in &self.hecate.remote.sessions {
            for l in &s.links {
                if l.devices
                    .iter()
                    .any(|d| matches!(d.kind, DevKind::Absolute | DevKind::Touch))
                    && let (Some(seat), Some(conn)) = (&l.seat, &l.connection)
                {
                    let mut caps = BitFlags::empty();
                    for d in &l.devices {
                        caps |= match d.kind {
                            DevKind::Keyboard => BitFlags::from(DeviceCapability::Keyboard),
                            DevKind::Pointer => {
                                DeviceCapability::Pointer
                                    | DeviceCapability::Button
                                    | DeviceCapability::Scroll
                            }
                            DevKind::Absolute => {
                                DeviceCapability::PointerAbsolute
                                    | DeviceCapability::Button
                                    | DeviceCapability::Scroll
                            }
                            DevKind::Touch => DeviceCapability::Touch.into(),
                        };
                    }
                    todo.push((s.id, l.id, seat.clone(), caps, conn.clone()));
                }
            }
        }
        for (session, id, seat, caps, conn) in todo {
            self.link_bind(session, id, &seat, caps, &conn);
            let _ = conn.flush();
        }
    }

    /// Input a RemoteDesktop app sends over EI.
    fn link_input(&mut self, by: Holder, request: EisRequest) {
        if self.hecate.wm.is_locked() {
            return;
        }
        match request {
            EisRequest::PointerMotion(m) => {
                self.remote_motion(m.dx as f64, m.dy as f64, time_of(m.time));
            }
            EisRequest::PointerMotionAbsolute(m) => {
                self.remote_move_to(
                    (m.dx_absolute as f64, m.dy_absolute as f64).into(),
                    time_of(m.time),
                );
            }
            EisRequest::Button(b) => {
                let pressed = b.state == eis::button::ButtonState::Press;
                self.remote_button(by, b.button, pressed, time_of(b.time));
            }
            EisRequest::ScrollDelta(s) => {
                self.remote_axis(s.dx as f64, s.dy as f64, None, (false, false), time_of(s.time));
            }
            EisRequest::ScrollDiscrete(s) => {
                let (h, v) = (s.discrete_dx, s.discrete_dy);
                self.remote_axis(
                    h as f64 * 15. / 120.,
                    v as f64 * 15. / 120.,
                    Some((h, v)),
                    (false, false),
                    time_of(s.time),
                );
            }
            EisRequest::ScrollStop(s) => self.remote_axis(0., 0., None, (s.x, s.y), time_of(s.time)),
            EisRequest::ScrollCancel(s) => self.remote_axis(0., 0., None, (s.x, s.y), time_of(s.time)),
            EisRequest::KeyboardKey(k) => {
                let pressed = k.state == eis::keyboard::KeyState::Press;
                self.remote_key(by, k.key, pressed, time_of(k.time));
            }
            EisRequest::TouchDown(t) => {
                self.remote_touch(
                    by,
                    t.touch_id,
                    Some((t.x as f64, t.y as f64).into()),
                    true,
                    time_of(t.time),
                );
            }
            EisRequest::TouchMotion(t) => {
                self.remote_touch(
                    by,
                    t.touch_id,
                    Some((t.x as f64, t.y as f64).into()),
                    false,
                    time_of(t.time),
                );
            }
            EisRequest::TouchUp(t) => self.remote_touch(by, t.touch_id, None, false, time_of(t.time)),
            EisRequest::TouchCancel(t) => self.remote_touch(by, t.touch_id, None, false, time_of(t.time)),
            _ => {}
        }
    }

    /// RemoteDesktop's `Notify*` input over hecate's socket.
    pub(crate) fn remote_input(&mut self, session: u64, input: RemoteInput) {
        let Some(RemoteKind::Desktop {
            keyboard,
            pointer,
            touch,
        }) = self.hecate.remote.session(session).map(|s| s.kind)
        else {
            return;
        };
        if self.hecate.wm.is_locked() {
            return;
        }
        let by = Holder { session, link: None };
        let now = InputTime::now();
        let on_output = |state: &State, output: &str, x: f64, y: f64| -> Option<Point<f64, Logical>> {
            let o = state.hecate.wm.outputs().find(|o| o.name() == output)?;
            let g = crate::wm::Wm::output_geometry(o).to_f64();
            (x >= 0. && y >= 0. && x < g.size.w && y < g.size.h).then(|| g.loc + Point::from((x, y)))
        };
        match input {
            RemoteInput::PointerMotion { dx, dy } if pointer => self.remote_motion(dx, dy, now),
            RemoteInput::PointerAbsolute { output, x, y } if pointer => {
                if let Some(p) = on_output(self, &output, x, y) {
                    self.remote_move_to(p, now);
                }
            }
            RemoteInput::Button { button, pressed } if pointer => {
                self.remote_button(by, button, pressed, now)
            }
            RemoteInput::Axis { dx, dy, finish } if pointer => {
                self.remote_axis(dx, dy, None, (finish, finish), now);
            }
            RemoteInput::AxisDiscrete { axis, steps } if pointer => {
                let v120 = steps * 120;
                let (h, v) = if axis == 1 { (v120, 0) } else { (0, v120) };
                self.remote_axis(
                    h as f64 * 15. / 120.,
                    v as f64 * 15. / 120.,
                    Some((h, v)),
                    (false, false),
                    now,
                );
            }
            RemoteInput::Key { key, pressed } if keyboard => self.remote_key(by, key, pressed, now),
            RemoteInput::Keysym { keysym, pressed } if keyboard => {
                self.remote_keysym(by, keysym, pressed, now)
            }
            RemoteInput::TouchDown { output, slot, x, y } if touch => {
                if let Some(p) = on_output(self, &output, x, y) {
                    self.remote_touch(by, slot, Some(p), true, now);
                }
            }
            RemoteInput::TouchMotion { output, slot, x, y } if touch => {
                if let Some(p) = on_output(self, &output, x, y) {
                    self.remote_touch(by, slot, Some(p), false, now);
                }
            }
            RemoteInput::TouchUp { slot } if touch => self.remote_touch(by, slot, None, false, now),
            other => tracing::debug!("remote: session {session}: {other:?} isn't allowed"),
        }
    }

    /// Remote input is activity (ext-idle-notify), but virtual: it never wakes the outputs.
    pub(crate) fn remote_activity(&mut self) {
        self.hecate.idle_notifier_state.notify_activity(&self.hecate.seat);
    }

    pub(crate) fn remote_motion(&mut self, dx: f64, dy: f64, time: InputTime) {
        self.remote_activity();
        let d = Point::from((dx, dy));
        self.pointer_motion(d, d, time);
    }

    pub(crate) fn remote_move_to(&mut self, pos: Point<f64, Logical>, time: InputTime) {
        if self.hecate.wm.output_at(pos).is_none() {
            return;
        }
        self.remote_activity();
        let now = self.hecate.seat.get_pointer().unwrap().current_location();
        // as a relative move from where the pointer is: constraints and focus follow it
        self.pointer_motion(pos - now, pos - now, time);
    }

    fn remote_button(&mut self, by: Holder, button: u32, pressed: bool, time: InputTime) {
        self.remote_activity();
        let held = &mut self.hecate.remote.held_buttons;
        let state = if pressed {
            if self.consent_under(self.hecate.pointer_location) {
                tracing::info!("remote: button {button} dropped on a consent dialog");
                return;
            }
            self.hecate.remote.held_buttons.push((by, button));
            ButtonState::Pressed
        } else if let Some(i) = held.iter().position(|b| *b == (by, button)) {
            held.swap_remove(i);
            ButtonState::Released
        } else {
            return;
        };
        self.pointer_button(button, state, time);
    }

    fn remote_axis(&mut self, h: f64, v: f64, v120: Option<(i32, i32)>, stop: (bool, bool), time: InputTime) {
        self.remote_activity();
        let source = if v120.is_some() {
            AxisSource::Wheel
        } else {
            AxisSource::Continuous
        };
        let mut frame = AxisFrame::new(time).source(source);
        if h != 0. {
            frame = frame.value(Axis::Horizontal, h);
            if let Some((d, _)) = v120.filter(|(d, _)| *d != 0) {
                frame = frame.v120(Axis::Horizontal, d);
            }
        }
        if v != 0. {
            frame = frame.value(Axis::Vertical, v);
            if let Some((_, d)) = v120.filter(|(_, d)| *d != 0) {
                frame = frame.v120(Axis::Vertical, d);
            }
        }
        if stop.0 {
            frame = frame.stop(Axis::Horizontal);
        }
        if stop.1 {
            frame = frame.stop(Axis::Vertical);
        }
        let pointer = self.hecate.seat.get_pointer().unwrap();
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    fn remote_key(&mut self, by: Holder, key: u32, pressed: bool, time: InputTime) {
        self.remote_activity();
        let state = if pressed {
            KeyState::Pressed
        } else {
            KeyState::Released
        };
        let held = &mut self.hecate.remote.held_keys;
        if pressed {
            // not into a dialog that asks the person (X3 #3)
            if self.consent_has_keyboard() {
                tracing::info!("remote: key {key} dropped, a consent dialog has the keyboard");
                return;
            }
            self.hecate.remote.held_keys.push((by, key));
        } else if let Some(i) = held.iter().position(|k| *k == (by, key)) {
            held.swap_remove(i);
        } else {
            return;
        }
        // evdev code to xkb keycode
        self.handle_key((key + 8).into(), state, time);
    }

    /// A keysym through the key that types it in the current layout, Shift added for the
    /// second level.
    fn remote_keysym(&mut self, by: Holder, keysym: u32, pressed: bool, time: InputTime) {
        let Some(kb) = self.hecate.seat.get_keyboard() else {
            return;
        };
        let found = kb.with_xkb_state(self, |ctx| {
            let xkb = ctx.xkb().lock().unwrap();
            let layout = xkb.active_layout();
            // SAFETY: read only, while the lock is held.
            let keymap = unsafe { xkb.keymap() };
            let want = smithay::input::keyboard::Keysym::new(keysym);
            let mut found: Option<(u32, bool)> = None;
            keymap.key_for_each(|km, code| {
                if found.is_some() {
                    return;
                }
                for level in 0..2u32 {
                    if km.key_get_syms_by_level(code, layout.0, level).contains(&want) {
                        found = Some((code.raw(), level == 1));
                        return;
                    }
                }
            });
            found
        });
        let Some((code, shift)) = found else {
            tracing::debug!("remote: no key types keysym {keysym:#x}");
            return;
        };
        const SHIFT: u32 = 42; // KEY_LEFTSHIFT
        if shift && pressed {
            self.remote_key(by, SHIFT, true, time);
        }
        self.remote_key(by, code - 8, pressed, time);
        if shift && !pressed {
            self.remote_key(by, SHIFT, false, time);
        }
    }

    fn remote_touch(
        &mut self,
        by: Holder,
        id: u32,
        pos: Option<Point<f64, Logical>>,
        down: bool,
        time: InputTime,
    ) {
        self.remote_activity();
        let held = self
            .hecate
            .remote
            .held_touches
            .iter()
            .position(|t| *t == (by, id));
        // a slot is one finger, whoever holds it
        let taken = self.hecate.remote.held_touches.iter().any(|(_, t)| *t == id);
        match (pos, down, held) {
            (Some(_), true, None) if taken => return,
            (Some(p), true, None) => {
                if self.consent_under(p) {
                    tracing::info!("remote: touch dropped on a consent dialog");
                    return;
                }
                self.hecate.remote.held_touches.push((by, id));
            }
            // a touch that never went down here, or a second down on the same slot
            (_, _, None) | (Some(_), true, Some(_)) => return,
            (None, _, Some(i)) => {
                self.hecate.remote.held_touches.swap_remove(i);
            }
            (Some(_), false, Some(_)) => {}
        }
        let slot = TouchSlot::from(Some(id));
        match pos {
            Some(p) if down => self.touch_down(slot, p, time),
            Some(p) => self.touch_motion(slot, p, time),
            None => self.touch_up(slot, time),
        }
        self.touch_frame();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_follow_what_was_granted_and_bound() {
        let desktop = RemoteKind::Desktop {
            keyboard: true,
            pointer: false,
            touch: false,
        };
        assert_eq!(allowed(desktop), BitFlags::from(DeviceCapability::Keyboard));
        let capture = RemoteKind::Capture {
            keyboard: false,
            pointer: true,
        };
        assert!(!allowed(capture).contains(DeviceCapability::PointerAbsolute));
        assert!(!allowed(capture).contains(DeviceCapability::Keyboard));

        let all = DeviceCapability::Keyboard
            | DeviceCapability::Pointer
            | DeviceCapability::PointerAbsolute
            | DeviceCapability::Button
            | DeviceCapability::Scroll
            | DeviceCapability::Touch;
        let kinds: Vec<DevKind> = devices_for(all).into_iter().map(|(k, _)| k).collect();
        assert_eq!(
            kinds,
            [
                DevKind::Keyboard,
                DevKind::Pointer,
                DevKind::Absolute,
                DevKind::Touch
            ]
        );
        // an absolute-only client gets no relative device, but its buttons
        let abs = devices_for(DeviceCapability::PointerAbsolute | DeviceCapability::Button);
        assert_eq!(abs.len(), 1);
        assert_eq!(abs[0].0, DevKind::Absolute);
        assert!(abs[0].1.contains(DeviceCapability::Button));
        assert!(devices_for(BitFlags::empty()).is_empty());
    }
}
