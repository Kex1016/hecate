//! Shortcuts registered by clients over IPC: what the GlobalShortcuts portal (Crossroads) binds
//! for apps (push-to-talk, OBS's record key).
//!
//! A shortcut belongs to the IPC connection that registered it and goes when it closes. Its
//! press and release reach that connection only, as `Shortcut` events, and nothing else does:
//! no other key, nothing typed, nothing while the session is locked or a dialog (polkit) has
//! the keyboard to itself, nothing while the overview or a pick has the keys, or while a
//! client inhibits shortcuts. A combo that would take a typing key from every app (a letter
//! with Shift or nothing) is refused, so a registration can't become a key logger, and so is
//! one a config bind or another client already holds. Config binds are matched first, so a
//! bind added to the config later wins over a shortcut registered before it.

use hecate_ipc::{self as ipc, Event};
use smithay::input::keyboard::{Keysym, keysyms};

use crate::config::binds::Bind;
use crate::config::keys::{KeyCombo, Modifiers, Trigger};
use crate::state::State;

/// At most this many shortcuts per owner, and in all.
pub const MAX_PER_OWNER: usize = 64;
pub const MAX_TOTAL: usize = 512;
/// Longest owner, id or description accepted, in bytes.
pub const MAX_TEXT: usize = 256;

#[derive(Debug, Clone, PartialEq)]
pub struct Shortcut {
    /// The IPC connection that registered it.
    pub conn: u64,
    pub owner: String,
    pub id: String,
    pub combo: KeyCombo,
    pub description: Option<String>,
    pub pid: Option<i32>,
}

/// A shortcut's key that is down: its release goes to the same connection.
#[derive(Debug, Clone, PartialEq)]
struct Held {
    keycode: u32,
    conn: u64,
    owner: String,
    id: String,
    /// The release was already sent (the session locked, the shortcut went): the key's real
    /// release is only swallowed.
    released: bool,
}

/// The registered shortcuts and the keys of theirs that are down. Lives in the IPC server.
#[derive(Debug, Default)]
pub struct Shortcuts {
    list: Vec<Shortcut>,
    held: Vec<Held>,
}

/// Keys that may be a shortcut on their own: function, media and the like, which type nothing.
fn stands_alone(sym: Keysym) -> bool {
    let raw = sym.raw();
    (keysyms::KEY_F1..=keysyms::KEY_F35).contains(&raw)
        || matches!(
            raw,
            keysyms::KEY_Pause | keysyms::KEY_Scroll_Lock | keysyms::KEY_Print | keysyms::KEY_Cancel
        )
        || smithay::input::keyboard::xkb::keysym_get_name(sym).starts_with("XF86")
}

/// Keys that lock, sleep or power off the machine: kept for the session whether or not the
/// config binds them, so an app can never take the person's "lock now" key (X1 #7).
const RESERVED: &[u32] = &[
    keysyms::KEY_XF86ScreenSaver,
    keysyms::KEY_XF86Sleep,
    keysyms::KEY_XF86Suspend,
    keysyms::KEY_XF86Hibernate,
    keysyms::KEY_XF86PowerOff,
    keysyms::KEY_XF86PowerDown,
    keysyms::KEY_XF86Standby,
    keysyms::KEY_XF86LogOff,
    keysyms::KEY_XF86WakeUp,
];

/// Parse a combo a client asks for and check it may be a shortcut at all.
pub fn check_combo(key: &str) -> Result<KeyCombo, String> {
    let combo: KeyCombo = key.parse().map_err(|e| format!("{e}"))?;
    let sym = match combo.trigger {
        Trigger::Keysym(sym) => sym,
        _ => return Err("only keyboard keys can be shortcuts".into()),
    };
    if RESERVED.contains(&sym.raw()) {
        return Err(format!(
            "{} is kept for the session: lock, sleep and power keys can't be shortcuts",
            smithay::input::keyboard::xkb::keysym_get_name(sym)
        ));
    }
    if sym.is_modifier_key() {
        return Err("a modifier key can't be a shortcut on its own".into());
    }
    let held = Modifiers::CTRL | Modifiers::ALT | Modifiers::SUPER | Modifiers::MOD;
    if !combo.modifiers.intersects(held) && !stands_alone(sym) {
        return Err(format!(
            "{combo} would take a typing key from every app: add Ctrl, Alt or Super \
             (only function and media keys work alone)"
        ));
    }
    Ok(combo)
}

fn same_keys(a: &KeyCombo, b: &KeyCombo, mod_key: Modifiers) -> bool {
    a.trigger == b.trigger && a.modifiers.resolve(mod_key) == b.modifiers.resolve(mod_key)
}

/// Which config bind holds this combo, if one does.
pub fn taken_by_bind<'a>(combo: &KeyCombo, binds: &'a [Bind], mod_key: Modifiers) -> Option<&'a Bind> {
    binds.iter().find(|b| same_keys(&b.combo, combo, mod_key))
}

impl Shortcuts {
    pub fn iter(&self) -> impl Iterator<Item = &Shortcut> {
        self.list.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Replace `conn`'s shortcuts for `owner`. Returns a result per request and the releases
    /// to send for keys of the replaced shortcuts that are down.
    #[allow(clippy::too_many_arguments)]
    pub fn register(
        &mut self,
        conn: u64,
        pid: Option<i32>,
        owner: &str,
        requests: &[ipc::ShortcutRequest],
        binds: &[Bind],
        release_combo: Option<KeyCombo>,
        mod_key: Modifiers,
    ) -> (Vec<ipc::ShortcutResult>, Vec<(u64, Event)>) {
        let releases = self.drop_where(|s| s.conn == conn && s.owner == owner);
        if owner.is_empty() || owner.len() > MAX_TEXT {
            let results = requests
                .iter()
                .map(|r| refuse(&r.id, "the owner must be 1 to 256 bytes"))
                .collect();
            return (results, releases);
        }
        let mut results = Vec::with_capacity(requests.len());
        let mut added = 0;
        for r in requests {
            let check = || -> Result<KeyCombo, String> {
                if r.id.is_empty() || r.id.len() > MAX_TEXT {
                    return Err("the id must be 1 to 256 bytes".into());
                }
                if r.description.as_ref().is_some_and(|d| d.len() > MAX_TEXT) {
                    return Err("the description is longer than 256 bytes".into());
                }
                if self
                    .list
                    .iter()
                    .any(|s| s.conn == conn && s.owner == owner && s.id == r.id)
                {
                    return Err(format!("{:?} is listed twice", r.id));
                }
                if added >= MAX_PER_OWNER || self.list.len() >= MAX_TOTAL {
                    return Err("too many shortcuts".into());
                }
                let combo = check_combo(&r.key)?;
                if let Some(b) = taken_by_bind(&combo, binds, mod_key) {
                    return Err(format!("{combo} is a {} bind", b.source));
                }
                if release_combo.is_some_and(|c| same_keys(&c, &combo, mod_key)) {
                    return Err(format!("{combo} releases the pointer lock"));
                }
                if let Some(s) = self.list.iter().find(|s| same_keys(&s.combo, &combo, mod_key)) {
                    return Err(format!("{combo} is already {}'s shortcut", s.owner));
                }
                Ok(combo)
            };
            match check() {
                Ok(combo) => {
                    added += 1;
                    self.list.push(Shortcut {
                        conn,
                        owner: owner.to_string(),
                        id: r.id.clone(),
                        combo,
                        description: r.description.clone(),
                        pid,
                    });
                    results.push(ipc::ShortcutResult {
                        id: r.id.clone(),
                        key: Some(combo.to_string()),
                        error: None,
                    });
                }
                Err(e) => results.push(refuse(&r.id, &e)),
            }
        }
        (results, releases)
    }

    /// Drop `conn`'s shortcuts for `owner`, or all of them. Returns the releases to send.
    pub fn unregister(&mut self, conn: u64, owner: Option<&str>) -> Vec<(u64, Event)> {
        self.drop_where(|s| s.conn == conn && owner.is_none_or(|o| s.owner == o))
    }

    /// The connection is gone: its shortcuts go, and the keys of theirs that are down are only
    /// swallowed when they come up.
    pub fn connection_closed(&mut self, conn: u64) {
        self.list.retain(|s| s.conn != conn);
        for h in &mut self.held {
            if h.conn == conn {
                h.released = true;
            }
        }
    }

    fn drop_where(&mut self, gone: impl Fn(&Shortcut) -> bool) -> Vec<(u64, Event)> {
        let dropped: Vec<Shortcut> = self.list.iter().filter(|s| gone(s)).cloned().collect();
        self.list.retain(|s| !gone(s));
        let mut out = Vec::new();
        for h in &mut self.held {
            if !h.released
                && dropped
                    .iter()
                    .any(|s| s.conn == h.conn && s.owner == h.owner && s.id == h.id)
            {
                h.released = true;
                out.push((h.conn, release(h)));
            }
        }
        out
    }

    /// Release every shortcut that is down (the session locks). Their keys are swallowed when
    /// they come up.
    pub fn release_all(&mut self) -> Vec<(u64, Event)> {
        self.held
            .iter_mut()
            .filter(|h| !h.released)
            .map(|h| {
                h.released = true;
                (h.conn, release(h))
            })
            .collect()
    }

    /// The shortcut a press matches.
    pub fn find(&self, sym: Keysym, modifiers: Modifiers, mod_key: Modifiers) -> Option<usize> {
        let pressed = KeyCombo {
            modifiers,
            trigger: Trigger::Keysym(sym),
        };
        self.list
            .iter()
            .position(|s| same_keys(&s.combo, &pressed, mod_key))
    }

    pub fn is_held(&self, keycode: u32) -> bool {
        self.held.iter().any(|h| h.keycode == keycode)
    }

    /// A press fired shortcut `idx`: the event to send, and where.
    pub fn press(&mut self, idx: usize, keycode: u32, time: u64) -> Option<(u64, Event)> {
        let s = self.list.get(idx)?;
        // A key can only be down once; a stale entry (a missed release) gives way.
        self.held.retain(|h| h.keycode != keycode);
        self.held.push(Held {
            keycode,
            conn: s.conn,
            owner: s.owner.clone(),
            id: s.id.clone(),
            released: false,
        });
        Some((
            s.conn,
            Event::Shortcut {
                owner: s.owner.clone(),
                id: s.id.clone(),
                pressed: true,
                time,
            },
        ))
    }

    /// A held shortcut's key came up: the event to send, unless it was released already.
    pub fn release_key(&mut self, keycode: u32, time: u64) -> Option<(u64, Event)> {
        let pos = self.held.iter().position(|h| h.keycode == keycode)?;
        let h = self.held.remove(pos);
        if h.released {
            return None;
        }
        let Event::Shortcut { owner, id, .. } = release(&h) else {
            unreachable!()
        };
        Some((
            h.conn,
            Event::Shortcut {
                owner,
                id,
                pressed: false,
                time,
            },
        ))
    }
}

fn refuse(id: &str, why: &str) -> ipc::ShortcutResult {
    ipc::ShortcutResult {
        id: id.to_string(),
        key: None,
        error: Some(why.to_string()),
    }
}

fn release(h: &Held) -> Event {
    Event::Shortcut {
        owner: h.owner.clone(),
        id: h.id.clone(),
        pressed: false,
        time: now_ms(),
    }
}

/// CLOCK_MONOTONIC in milliseconds, the clock input events carry.
pub fn now_ms() -> u64 {
    smithay::backend::input::InputTime::now().micros() / 1000
}

/// The pid at the other end of a Unix socket.
pub fn peer_pid(stream: &std::os::unix::net::UnixStream) -> Option<i32> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: SO_PEERCRED fills a ucred of the length passed.
    let r = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    (r == 0 && cred.pid > 0).then_some(cred.pid)
}

impl State {
    /// `shortcuts` from IPC connection `conn`.
    pub fn ipc_shortcuts(&mut self, conn: u64, request: ipc::Shortcuts) -> ipc::Reply {
        use hecate_ipc::{Payload, Reply};
        let mod_key = self.hecate.mod_key;
        let release_combo = self.release_pointer_lock_combo();
        let binds = self.hecate.binds.clone();
        let Some(server) = self.hecate.ipc.as_mut() else {
            return Reply::error("no IPC server");
        };
        let (reply, sends) = match request {
            ipc::Shortcuts::Register { owner, shortcuts } => {
                let pid = server.peer_pid(conn);
                let (results, releases) =
                    server
                        .shortcuts
                        .register(conn, pid, &owner, &shortcuts, &binds, release_combo, mod_key);
                (Reply::ok(Payload::ShortcutResults(results)), releases)
            }
            ipc::Shortcuts::Unregister { owner } => {
                let releases = server.shortcuts.unregister(conn, owner.as_deref());
                (Reply::unit(), releases)
            }
            ipc::Shortcuts::List => {
                let list = server
                    .shortcuts
                    .iter()
                    .map(|s| ipc::ClientShortcut {
                        owner: s.owner.clone(),
                        id: s.id.clone(),
                        key: s.combo.to_string(),
                        description: s.description.clone(),
                        pid: s.pid,
                        shadowed: taken_by_bind(&s.combo, &binds, mod_key).is_some(),
                    })
                    .collect();
                (Reply::ok(Payload::Shortcuts(list)), Vec::new())
            }
        };
        for (to, event) in sends {
            self.ipc_send_to(to, &event);
        }
        reply
    }

    /// The session locked: every shortcut that is down is released now, so nothing pressed
    /// before the lock stays down behind it and no key on the lock screen is reported.
    pub fn release_shortcuts(&mut self) {
        let Some(server) = self.hecate.ipc.as_mut() else {
            return;
        };
        for (to, event) in server.shortcuts.release_all() {
            self.ipc_send_to(to, &event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::binds::BindValue;

    fn req(id: &str, key: &str) -> ipc::ShortcutRequest {
        ipc::ShortcutRequest {
            id: id.into(),
            key: key.into(),
            description: None,
        }
    }

    fn bind(key: &str) -> Bind {
        Bind {
            combo: key.parse().unwrap(),
            source: "config".into(),
            value: BindValue::default(),
        }
    }

    fn errors(results: &[ipc::ShortcutResult]) -> Vec<Option<&str>> {
        results.iter().map(|r| r.error.as_deref()).collect()
    }

    #[test]
    fn typing_keys_are_refused() {
        for key in ["a", "Shift+a", "Shift+Return", "space", "Shift+1", "BackSpace"] {
            let err = check_combo(key).unwrap_err();
            assert!(err.contains("typing key"), "{key}: {err}");
        }
        for key in [
            "Ctrl+Alt+p",
            "Mod+F5",
            "F13",
            "XF86AudioPlay",
            "Super+a",
            "Alt+Shift+m",
            "Pause",
        ] {
            check_combo(key).unwrap_or_else(|e| panic!("{key}: {e}"));
        }
        assert!(check_combo("Ctrl+BTN_LEFT").unwrap_err().contains("keyboard"));
        assert!(
            check_combo("Ctrl+WheelScrollUp")
                .unwrap_err()
                .contains("keyboard")
        );
        assert!(check_combo("Super").unwrap_err().contains("keyboard"));
        for key in [
            "XF86ScreenSaver",
            "Ctrl+XF86Sleep",
            "XF86PowerOff",
            "Super+XF86Suspend",
        ] {
            let err = check_combo(key).unwrap_err();
            assert!(err.contains("kept for the session"), "{key}: {err}");
        }
        assert!(check_combo("Ctrl+Shift_L").unwrap_err().contains("modifier"));
        assert!(check_combo("Ctrl+nope").is_err());
    }

    #[test]
    fn binds_and_other_clients_keep_their_keys() {
        let mut s = Shortcuts::default();
        let binds = [bind("Mod+Return")];
        let (r, _) = s.register(
            1,
            None,
            "app",
            &[
                req("term", "Super+Return"),
                req("ptt", "Ctrl+Alt+p"),
                req("ptt", "Ctrl+Alt+o"),
                req("rec", "Escape"),
            ],
            &binds,
            None,
            Modifiers::SUPER,
        );
        assert_eq!(r[0].error.as_deref(), Some("Super+Return is a config bind"));
        assert_eq!(r[1].key.as_deref(), Some("Ctrl+Alt+p"));
        assert!(r[2].error.as_deref().unwrap().contains("twice"));
        assert!(r[3].error.is_some());
        // Another connection can't take it, even under the same owner name.
        let (r, _) = s.register(
            2,
            None,
            "app",
            &[req("x", "Alt+Ctrl+P")],
            &binds,
            None,
            Modifiers::SUPER,
        );
        assert_eq!(errors(&r), [Some("Ctrl+Alt+p is already app's shortcut")]);
        // The pointer-lock release isn't up for grabs either.
        let release = "Mod+Escape".parse().ok();
        let (r, _) = s.register(
            2,
            None,
            "b",
            &[req("x", "Super+Escape")],
            &binds,
            release,
            Modifiers::SUPER,
        );
        assert!(r[0].error.as_deref().unwrap().contains("pointer lock"));
    }

    #[test]
    fn press_and_release_go_to_the_owner_only() {
        let mut s = Shortcuts::default();
        s.register(
            7,
            None,
            "ses",
            &[req("ptt", "Ctrl+Alt+p")],
            &[],
            None,
            Modifiers::SUPER,
        );
        let p = Keysym::from(keysyms::KEY_p);
        assert_eq!(
            s.find(p, Modifiers::CTRL, Modifiers::SUPER),
            None,
            "Ctrl+p is not it"
        );
        let idx = s
            .find(p, Modifiers::CTRL | Modifiers::ALT, Modifiers::SUPER)
            .unwrap();
        let (to, ev) = s.press(idx, 33, 1000).unwrap();
        assert_eq!(to, 7);
        assert_eq!(
            ev,
            Event::Shortcut {
                owner: "ses".into(),
                id: "ptt".into(),
                pressed: true,
                time: 1000
            }
        );
        assert!(s.is_held(33));
        let (to, ev) = s.release_key(33, 1200).unwrap();
        assert_eq!(to, 7);
        assert!(matches!(
            ev,
            Event::Shortcut {
                pressed: false,
                time: 1200,
                ..
            }
        ));
        assert!(!s.is_held(33));
        assert_eq!(s.release_key(33, 1300), None);
    }

    #[test]
    fn releases_when_the_shortcut_or_its_connection_goes() {
        let mut s = Shortcuts::default();
        s.register(7, None, "ses", &[req("ptt", "F13")], &[], None, Modifiers::SUPER);
        let f13 = Keysym::from(keysyms::KEY_F13);
        let idx = s.find(f13, Modifiers::empty(), Modifiers::SUPER).unwrap();
        s.press(idx, 191, 1).unwrap();
        // Re-registering without it releases it at once; the key's own release is swallowed.
        let (_, rel) = s.register(7, None, "ses", &[], &[], None, Modifiers::SUPER);
        assert!(matches!(rel[..], [(7, Event::Shortcut { pressed: false, .. })]));
        assert!(s.is_held(191), "still swallowed");
        assert_eq!(s.release_key(191, 2), None);

        s.register(7, None, "ses", &[req("ptt", "F13")], &[], None, Modifiers::SUPER);
        s.press(0, 191, 3).unwrap();
        assert_eq!(s.release_all().len(), 1, "the lock releases it");
        assert!(s.release_all().is_empty());
        assert_eq!(s.release_key(191, 4), None);

        s.press(0, 191, 5).unwrap();
        s.connection_closed(7);
        assert!(s.is_empty());
        assert_eq!(s.release_key(191, 6), None, "nobody to tell");
    }

    #[test]
    fn limits() {
        let mut s = Shortcuts::default();
        let many: Vec<_> = (1..=70)
            .map(|i| req(&format!("f{i}"), &format!("Ctrl+Alt+F{}", i.min(35))))
            .collect();
        let (r, _) = s.register(1, None, "o", &many, &[], None, Modifiers::SUPER);
        assert!(r.iter().filter(|r| r.key.is_some()).count() <= MAX_PER_OWNER);
        let (r, _) = s.register(1, None, "", &[req("a", "F20")], &[], None, Modifiers::SUPER);
        assert!(r[0].error.is_some());
        let long = "x".repeat(MAX_TEXT + 1);
        let (r, _) = s.register(1, None, "p", &[req(&long, "F21")], &[], None, Modifiers::SUPER);
        assert!(r[0].error.is_some());
    }
}
