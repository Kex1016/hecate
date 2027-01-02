//! Remote control: hecate's EIS server (libei, through `reis`) behind the RemoteDesktop and
//! InputCapture portals. Crossroads asks the person, then opens a session over hecate's socket
//! (`hecate_ipc::Remote`); the app gets an EI connection to it (`ConnectToEIS`).
//!
//! - **RemoteDesktop** (`RemoteKind::Desktop`): the app is an EI *sender*. Its devices are
//!   virtual input: what they send goes through the same paths as a real keyboard, pointer or
//!   touchscreen (binds included), counts as activity for idle, and never wakes the outputs (the
//!   WoL plan's §8a.9 rule, which uinput devices get the same way). The release chord (the
//!   pointer-lock one, Mod+Escape) ends every RemoteDesktop session at once.
//! - **InputCapture** (`RemoteKind::Capture`): the app is an EI *receiver*. When the pointer
//!   crosses one of its barriers ([`barrier`]) while it is enabled, this desktop's keyboard and
//!   pointer go to the app instead of the desktop ([`capture`]) until it releases them, the
//!   release chord is pressed, or the session locks.
//!
//! Nothing remote happens while the session is locked: emulated input is dropped and the
//! devices are paused, a capture ends and barriers don't fire.

pub mod barrier;
pub mod capture;
pub mod consent;
pub mod server;

use hecate_ipc::{Barrier, Event, RemoteEvent, RemoteKind, RemoteSession};

use crate::state::State;

/// One portal session: lives as long as the hecate socket connection that opened it.
pub struct Session {
    /// The opening connection's id (its news goes there).
    pub id: u64,
    pub app: String,
    pub kind: RemoteKind,
    pub barriers: Vec<Barrier>,
    pub enabled: bool,
    /// Its EI connections.
    pub links: Vec<server::Link>,
}

/// The capture in progress.
#[derive(Debug, Clone, PartialEq)]
pub struct Active {
    pub session: u64,
    pub activation_id: u32,
    /// Where the pointer stays while the input is away.
    pub at: (f64, f64),
    /// Keys and buttons down when it began: their releases stay here.
    pub local_keys: Vec<u32>,
    pub local_buttons: Vec<u32>,
    /// Keys and buttons sent to the app: let go there when the capture ends.
    pub sent_keys: Vec<u32>,
    pub sent_buttons: Vec<u32>,
}

#[derive(Default)]
pub struct Remote {
    pub sessions: Vec<Session>,
    pub active: Option<Active>,
    next_activation: u32,
    next_link: u64,
    /// The lock state the devices were last paused or resumed for.
    locked: bool,
    /// The outputs the barriers were checked against.
    zones: Vec<barrier::Zone>,
    /// Emulated keys, buttons and touch slots pressed through to the desktop, with who holds
    /// them: only their releases go through ([`consent`] drops the presses meant for a consent
    /// surface).
    pub held_keys: Vec<(Holder, u32)>,
    pub held_buttons: Vec<(Holder, u32)>,
    pub held_touches: Vec<(Holder, u32)>,
}

/// Who pressed an emulated key, button or finger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Holder {
    pub session: u64,
    /// The EI connection; None for `Notify*` input on the session's own socket.
    pub link: Option<u64>,
}

impl Remote {
    pub fn session(&self, id: u64) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn session_mut(&mut self, id: u64) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    /// Whether `holder` is still connected.
    fn is_there(&self, holder: Holder) -> bool {
        self.session(holder.session)
            .is_some_and(|s| holder.link.is_none_or(|id| s.links.iter().any(|l| l.id == id)))
    }

    /// A RemoteDesktop session is open: the release chord ends them.
    pub fn has_desktop(&self) -> bool {
        self.sessions
            .iter()
            .any(|s| matches!(s.kind, RemoteKind::Desktop { .. }))
    }

    pub fn capturing(&self) -> bool {
        self.active.is_some()
    }

    fn next_activation(&mut self) -> u32 {
        // "increase by an unspecified amount": a step that makes wrapping easy to spot
        self.next_activation = self.next_activation.wrapping_add(16);
        if self.next_activation == 0 {
            self.next_activation = 16;
        }
        self.next_activation
    }

    fn next_link(&mut self) -> u64 {
        self.next_link += 1;
        self.next_link
    }

    pub fn list(&self) -> Vec<RemoteSession> {
        self.sessions
            .iter()
            .map(|s| RemoteSession {
                id: s.id,
                app: s.app.clone(),
                kind: s.kind,
                eis: s.links.len(),
                barriers: s.barriers.clone(),
                enabled: s.enabled,
                active: self
                    .active
                    .as_ref()
                    .filter(|a| a.session == s.id)
                    .map(|a| a.activation_id),
            })
            .collect()
    }
}

/// The outputs as the portal's zones.
pub fn zones(state: &State) -> Vec<barrier::Zone> {
    let mut z: Vec<barrier::Zone> = state
        .hecate
        .wm
        .outputs()
        .map(|o| {
            let g = crate::wm::Wm::output_geometry(o);
            barrier::Zone {
                x: g.loc.x,
                y: g.loc.y,
                w: g.size.w,
                h: g.size.h,
            }
        })
        .collect();
    z.sort_by_key(|z| (z.x, z.y));
    z
}

impl State {
    /// Tell a session's connection something.
    pub(crate) fn remote_tell(&mut self, session: u64, event: RemoteEvent) {
        self.ipc_send_to(session, &Event::Remote { session, event });
    }

    /// `remote open` on connection `id`.
    pub(crate) fn remote_open(&mut self, id: u64, app: String, kind: RemoteKind) -> Result<u64, String> {
        if id == 0 {
            return Err("remote sessions live on a socket connection".into());
        }
        if self.hecate.remote.session(id).is_some() {
            return Err("this connection already has a remote session".into());
        }
        if self.hecate.wm.is_locked() {
            return Err("the session is locked".into());
        }
        tracing::info!("remote: session {id} for {app:?}: {kind:?}");
        self.hecate.remote.zones = zones(self);
        self.hecate.remote.sessions.push(Session {
            id,
            app,
            kind,
            barriers: Vec::new(),
            enabled: false,
            links: Vec::new(),
        });
        Ok(id)
    }

    /// The connection that opened a session closed: the session ends with it.
    pub(crate) fn remote_connection_closed(&mut self, id: u64) {
        let Some(pos) = self.hecate.remote.sessions.iter().position(|s| s.id == id) else {
            return;
        };
        if self
            .hecate
            .remote
            .active
            .as_ref()
            .is_some_and(|a| a.session == id)
        {
            self.capture_end(false);
        }
        let session = self.hecate.remote.sessions.remove(pos);
        tracing::info!("remote: session {id} ({}) ended", session.app);
        for link in session.links {
            self.link_drop(link, None);
        }
    }

    /// `remote barriers`: keep the valid ones, say which failed. The session is disabled.
    pub(crate) fn remote_barriers(&mut self, id: u64, barriers: Vec<Barrier>) -> Result<Vec<u32>, String> {
        let zones = zones(self);
        let Some(s) = self.hecate.remote.session(id) else {
            return Err("no remote session on this connection".into());
        };
        if !matches!(s.kind, RemoteKind::Capture { .. }) {
            return Err("barriers are for input capture sessions".into());
        }
        if self
            .hecate
            .remote
            .active
            .as_ref()
            .is_some_and(|a| a.session == id)
        {
            self.capture_end(false);
        }
        let (ok, failed): (Vec<Barrier>, Vec<Barrier>) =
            barriers.into_iter().partition(|b| barrier::valid(b, &zones));
        for b in &failed {
            tracing::info!(
                "remote: session {id}: barrier {} refused: {}",
                b.id,
                barrier::describe(b)
            );
        }
        self.hecate.remote.zones = zones;
        let s = self.hecate.remote.session_mut(id).expect("checked above");
        s.barriers = ok;
        s.enabled = false;
        Ok(failed.into_iter().map(|b| b.id).collect())
    }

    pub(crate) fn remote_enable(&mut self, id: u64, on: bool) -> Result<(), String> {
        let Some(s) = self.hecate.remote.session_mut(id) else {
            return Err("no remote session on this connection".into());
        };
        if !matches!(s.kind, RemoteKind::Capture { .. }) {
            return Err("only input capture sessions are enabled".into());
        }
        s.enabled = on;
        if !on
            && self
                .hecate
                .remote
                .active
                .as_ref()
                .is_some_and(|a| a.session == id)
        {
            // Disable ends a capture without Deactivated
            self.capture_end(false);
        }
        Ok(())
    }

    /// `remote release`: the app gives the input back.
    pub(crate) fn remote_release(
        &mut self,
        id: u64,
        activation_id: Option<u32>,
        cursor: Option<(f64, f64)>,
    ) -> Result<(), String> {
        if self.hecate.remote.session(id).is_none() {
            return Err("no remote session on this connection".into());
        }
        let current = self
            .hecate
            .remote
            .active
            .as_ref()
            .filter(|a| a.session == id)
            .map(|a| a.activation_id);
        // a release for a capture that already ended is ignored
        if current.is_none() || activation_id.is_some_and(|a| Some(a) != current) {
            return Ok(());
        }
        self.capture_end(false);
        if let Some((x, y)) = cursor {
            let p = smithay::utils::Point::from((x, y));
            if self.hecate.wm.output_at(p).is_some() {
                self.warp_pointer(p);
            }
        }
        Ok(())
    }

    /// The release chord with RemoteDesktop sessions open: every one of them ends.
    pub(crate) fn remote_take_back(&mut self) {
        let ids: Vec<u64> = self
            .hecate
            .remote
            .sessions
            .iter()
            .filter(|s| matches!(s.kind, RemoteKind::Desktop { .. }))
            .map(|s| s.id)
            .collect();
        for id in ids {
            tracing::info!("remote: session {id}: the keyboard and pointer were taken back");
            let links = match self.hecate.remote.session_mut(id) {
                Some(s) => std::mem::take(&mut s.links),
                None => continue,
            };
            for link in links {
                self.link_drop(link, Some("taken back"));
            }
            self.hecate.remote.sessions.retain(|s| s.id != id);
            self.remote_tell(
                id,
                RemoteEvent::Closed {
                    reason: "taken back".into(),
                },
            );
        }
    }

    /// Let go of what the holders `whose` picks still have down: a session or a connection that
    /// ended, or all of them when the session locks.
    pub(crate) fn remote_let_go(&mut self, whose: impl Fn(Holder) -> bool) {
        let r = &mut self.hecate.remote;
        let take = |held: &mut Vec<(Holder, u32)>| -> Vec<u32> {
            held.extract_if(.., |(h, _)| whose(*h)).map(|(_, x)| x).collect()
        };
        let keys = take(&mut r.held_keys);
        let buttons = take(&mut r.held_buttons);
        let touches = take(&mut r.held_touches);
        let time = smithay::backend::input::InputTime::now();
        for key in keys {
            self.handle_key(
                (key + 8).into(),
                smithay::backend::input::KeyState::Released,
                time,
            );
        }
        for button in buttons {
            self.pointer_button(button, smithay::backend::input::ButtonState::Released, time);
        }
        if !touches.is_empty() {
            for id in touches {
                self.touch_up(smithay::backend::input::TouchSlot::from(Some(id)), time);
            }
            self.touch_frame();
        }
    }

    /// Every loop iteration: follow the lock and the outputs.
    pub fn refresh_remote(&mut self) {
        let r = &self.hecate.remote;
        let gone: Vec<Holder> = [&r.held_keys, &r.held_buttons, &r.held_touches]
            .into_iter()
            .flatten()
            .map(|(h, _)| *h)
            .filter(|h| !r.is_there(*h))
            .collect();
        if !gone.is_empty() {
            self.remote_let_go(|h| gone.contains(&h));
        }
        if self.hecate.remote.sessions.is_empty() {
            self.hecate.remote.locked = self.hecate.wm.is_locked();
            return;
        }
        let locked = self.hecate.wm.is_locked();
        if locked != self.hecate.remote.locked {
            self.hecate.remote.locked = locked;
            if locked {
                if self.hecate.remote.active.is_some() {
                    self.capture_end(true);
                }
                tracing::info!("remote: locked, devices paused");
            } else {
                tracing::info!("remote: unlocked, devices resumed");
            }
            for s in &self.hecate.remote.sessions {
                for link in &s.links {
                    link.set_paused(locked);
                }
            }
        }
        let zones = zones(self);
        if zones != self.hecate.remote.zones {
            let first = self.hecate.remote.zones.is_empty();
            self.hecate.remote.zones = zones;
            if first {
                return;
            }
            if self.hecate.remote.active.is_some() {
                self.capture_end(true);
            }
            // the barriers were checked against outputs that are gone: the app sets new ones
            // (GetZones, SetPointerBarriers, Enable) when it hears ZonesChanged
            let ids: Vec<u64> = self
                .hecate
                .remote
                .sessions
                .iter_mut()
                .filter(|s| matches!(s.kind, RemoteKind::Capture { .. }))
                .map(|s| {
                    s.barriers.clear();
                    s.enabled = false;
                    s.id
                })
                .collect();
            for id in ids {
                tracing::info!("remote: session {id}: the outputs changed");
                self.remote_tell(id, RemoteEvent::ZonesChanged);
            }
            // absolute devices' regions follow the outputs
            self.relayout_links();
        }
    }
}
