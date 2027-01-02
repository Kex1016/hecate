//! The pad route to apps (portal plan J1, David 2026-12-13): in gamepad mode the focused app
//! window gets the pad as the kit's commands (`haiiro_iced::pad::Cmd`), if its app asked by
//! connecting to `$XDG_RUNTIME_DIR/hecate-shell/pad.sock`. Apps never open the pads (G1's owner
//! check would take them for games). The wire and the app side are `haiiro_iced::pad::route`.
//!
//! The shell keeps what is its own: Guide and the View + Menu chord never become commands (the
//! kit's pad layer leaves them out), and nothing is forwarded while one of the shell's panels
//! takes the pad, while the pad is blocked (the lock, the polkit dialog), outside gamepad mode,
//! or to an app whose pid isn't the focused window's (checked with the socket's peer
//! credentials, so an app can't ask for another's input).
//!
//! The service runs one kit [`Pad`] for the app it routes to (repeat, sticks, triggers), reset
//! whenever that app changes, so a held button never carries over to another window.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use haiiro_iced::pad::route::{HELLO, Routed, encode};
use haiiro_iced::pad::{self as kit, Kind};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Semaphore, mpsc};

/// What decides who gets the pad, as the service sees it now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Gate {
    /// Gamepad mode (not the desktop, not a game).
    pub pad_mode: bool,
    /// The lock or the polkit dialog blocks the pad.
    pub blocked: bool,
    /// A shell panel takes the pad (it is subscribed to the pad events).
    pub shell_takes_pad: bool,
    /// The focused window's pid.
    pub focus_pid: Option<i32>,
    /// The pad in use, for the glyphs.
    pub kind: Kind,
}

impl Gate {
    /// The pid whose app shows its pad layout now: gamepad mode, nothing blocking, its window
    /// focused. A shell panel on top doesn't change it (the app's layout stays drawn under it).
    pub fn shown(&self) -> Option<i32> {
        (self.pad_mode && !self.blocked)
            .then_some(self.focus_pid)
            .flatten()
    }

    /// The pid that gets commands now: the one shown, unless a shell panel has the pad.
    pub fn driven(&self) -> Option<i32> {
        self.shown().filter(|_| !self.shell_takes_pad)
    }
}

/// An app that asked (one connection).
#[derive(Debug)]
struct Client {
    id: u64,
    pid: i32,
    tx: mpsc::Sender<String>,
    /// What it was told last: its layout is on, with these glyphs.
    on: Option<Kind>,
}

/// From the socket's tasks to the service.
#[derive(Debug)]
pub enum Join {
    Joined {
        id: u64,
        pid: i32,
        tx: mpsc::Sender<String>,
    },
    Left(u64),
}

/// The route's state, kept by the gamepad service.
#[derive(Debug, Default)]
pub struct Router {
    clients: Vec<Client>,
    pad: kit::Pad,
    /// The pid the pad state belongs to.
    driving: Option<i32>,
    /// The right stick as last sent (hundredths), for apps that pan with it.
    stick: (i16, i16),
    stick_raw: (f32, f32),
    /// View is down: `true` while it is still alone (no Menu since).
    view: Option<bool>,
    /// The app being driven got an A that is still down.
    a: bool,
}

impl Router {
    /// The connected apps' pids.
    pub fn apps(&self) -> Vec<i32> {
        let mut v: Vec<i32> = self.clients.iter().map(|c| c.pid).collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// The pid commands go to now, if it asked.
    pub fn routed(&self, gate: &Gate) -> Option<i32> {
        gate.driven().filter(|p| self.clients.iter().any(|c| c.pid == *p))
    }

    pub fn set_dead_zone(&mut self, dz: f32) {
        self.pad.set_dead_zone(dz);
    }

    pub fn join(&mut self, j: Join, gate: &Gate) {
        match j {
            Join::Joined { id, pid, tx } => self.clients.push(Client {
                id,
                pid,
                tx,
                on: None,
            }),
            Join::Left(id) => self.clients.retain(|c| c.id != id),
        }
        self.sync(gate);
    }

    /// Tells each app whether its layout is on (only on changes), and drops held buttons when
    /// the app being driven changes.
    pub fn sync(&mut self, gate: &Gate) {
        let shown = gate.shown();
        let mut gone = Vec::new();
        for c in &mut self.clients {
            let want = (Some(c.pid) == shown).then_some(gate.kind);
            if want != c.on {
                let first = c.on.is_none();
                c.on = want;
                let told = match want {
                    Some(k) => send(&c.tx, &Routed::On(k)) && (!first || send(&c.tx, &Routed::LetGo)),
                    None => send(&c.tx, &Routed::Off),
                };
                if !told {
                    gone.push(c.id);
                }
            }
        }
        self.clients.retain(|c| !gone.contains(&c.id));
        let driving = self.routed(gate);
        if driving != self.driving {
            self.let_go();
            self.driving = driving;
            self.pad.release_all();
            self.stick = (0, 0);
            self.stick_raw = (0., 0.);
            self.view = None;
        }
        self.pad.set_kind(gate.kind);
    }

    /// One pad input: commands to the app being driven, if any.
    pub fn input(&mut self, gate: &Gate, input: kit::Input, now: Instant) {
        self.sync(gate);
        if self.driving.is_none() {
            return;
        }
        let cmds = self.pad.input(input, now);
        self.a |= cmds.contains(&kit::Cmd::A);
        self.forward(cmds);
        if input == kit::Input::Released(kit::Button::A) {
            self.let_go();
        }
        // View alone (the chord with Menu is the shell's)
        match input {
            kit::Input::Pressed(kit::Button::View) => self.view = Some(true),
            kit::Input::Pressed(kit::Button::Menu) => {
                if let Some(v) = &mut self.view {
                    *v = false;
                }
            }
            kit::Input::Released(kit::Button::View) if self.view.take() == Some(true) => {
                self.send_to_driven(&Routed::View);
            }
            _ => {}
        }
        if let kit::Input::Axis(a @ (kit::Axis::RightX | kit::Axis::RightY), v) = input {
            if a == kit::Axis::RightX {
                self.stick_raw.0 = v;
            } else {
                self.stick_raw.1 = v;
            }
            self.send_stick();
        }
    }

    /// The right stick's position, when it moved by a hundredth or more.
    fn send_stick(&mut self) {
        let q = |v: f32| (v.clamp(-1., 1.) * 100.).round() as i16;
        let now = (q(self.stick_raw.0), q(self.stick_raw.1));
        if now == self.stick {
            return;
        }
        self.stick = now;
        let Some(pid) = self.driving else { return };
        let msg = Routed::Stick(now.0 as f32 / 100., now.1 as f32 / 100.);
        self.clients.retain(|c| c.pid != pid || send(&c.tx, &msg));
    }

    /// Tells the app being driven that its A is up, once per A. One that was told
    /// [`Routed::Off`] knows.
    fn let_go(&mut self) {
        if !std::mem::take(&mut self.a) {
            return;
        }
        let Some(pid) = self.driving else { return };
        self.clients
            .retain(|c| c.pid != pid || c.on.is_none() || send(&c.tx, &Routed::LetGo));
    }

    fn send_to_driven(&mut self, msg: &Routed) {
        let Some(pid) = self.driving else { return };
        self.clients.retain(|c| c.pid != pid || send(&c.tx, msg));
    }

    /// Whether held buttons need [`Router::tick`]: to repeat, or to end when the app loses the pad.
    pub fn ticking(&self) -> bool {
        self.driving.is_some() && (self.pad.ticking() || self.a)
    }

    pub fn tick(&mut self, gate: &Gate, now: Instant) {
        self.sync(gate);
        if self.driving.is_none() {
            return;
        }
        let cmds = self.pad.tick(now);
        self.forward(cmds);
    }

    fn forward(&mut self, cmds: Vec<kit::Cmd>) {
        let Some(pid) = self.driving else { return };
        for cmd in cmds {
            let msg = Routed::Cmd(cmd);
            self.clients.retain(|c| c.pid != pid || send(&c.tx, &msg));
        }
    }
}

/// Apps connected at once, at most.
const CONNECTIONS: usize = 32;
/// Lines waiting for an app that doesn't read, before it is dropped.
const QUEUE: usize = 1024;
/// How long one line may take to be written.
const WRITE_WAIT: Duration = Duration::from_secs(5);

/// Queues one message; false when the connection is gone or its queue is full.
fn send(tx: &mpsc::Sender<String>, msg: &Routed) -> bool {
    match encode(msg) {
        Some(line) => tx.try_send(line).is_ok(),
        None => true,
    }
}

/// `$HECATE_PAD_SOCKET`, else `$XDG_RUNTIME_DIR/hecate-shell/pad.sock`.
pub fn socket_path() -> Option<PathBuf> {
    haiiro_iced::pad::route::socket()
}

/// Binds the socket (the folder made 0700, a stale socket replaced).
pub fn bind(path: &Path) -> std::io::Result<UnixListener> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    UnixListener::bind(path)
}

/// Accepts apps until the service ends: each connection is checked (same user, a pid) and
/// handed to the service as a [`Join`].
pub async fn serve(listener: UnixListener, tx: mpsc::UnboundedSender<Join>) {
    // SAFETY: getuid can't fail.
    let uid = unsafe { libc::getuid() };
    let mut next = 0u64;
    let open = Arc::new(Semaphore::new(CONNECTIONS));
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(e) => {
                // out of descriptors: the socket stays readable, so wait before trying again
                tracing::warn!("gamepad: pad socket: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let Ok(cred) = stream.peer_cred() else { continue };
        let Some(pid) = cred.pid().filter(|p| *p > 0) else {
            continue;
        };
        if cred.uid() != uid {
            continue;
        }
        let Ok(place) = open.clone().try_acquire_owned() else {
            continue;
        };
        next += 1;
        let joins = tx.clone();
        tokio::spawn(async move {
            client(stream, next, pid, joins).await;
            drop(place);
        });
    }
}

async fn client(stream: UnixStream, id: u64, pid: i32, joins: mpsc::UnboundedSender<Join>) {
    let (mut rd, mut wr) = stream.into_split();
    if wr.write_all(format!("{HELLO}\n").as_bytes()).await.is_err() {
        return;
    }
    let (tx, mut rx) = mpsc::channel::<String>(QUEUE);
    if joins.send(Join::Joined { id, pid, tx }).is_err() {
        return;
    }
    tracing::debug!("gamepad: app {pid} asked for the pad");
    let mut buf = [0u8; 256];
    loop {
        tokio::select! {
            line = rx.recv() => match line {
                Some(mut l) => {
                    l.push('\n');
                    // an app that doesn't read would hold this task, and its place, for ever
                    let sent = tokio::time::timeout(WRITE_WAIT, wr.write_all(l.as_bytes())).await;
                    if !matches!(sent, Ok(Ok(()))) {
                        break;
                    }
                }
                None => break,
            },
            // apps say nothing: this only notices the hang-up
            n = rd.read(&mut buf) => match n {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            },
        }
    }
    let _ = joins.send(Join::Left(id));
}

#[cfg(test)]
mod tests {
    use super::*;
    use haiiro_iced::pad::route::decode;
    use haiiro_iced::pad::{Button, Cmd, Dir, Input};
    use std::time::Duration;

    fn gate(pid: Option<i32>) -> Gate {
        Gate {
            pad_mode: true,
            focus_pid: pid,
            ..Gate::default()
        }
    }

    fn app(r: &mut Router, id: u64, pid: i32, g: &Gate) -> mpsc::Receiver<String> {
        let (tx, rx) = mpsc::channel(QUEUE);
        r.join(Join::Joined { id, pid, tx }, g);
        rx
    }

    fn got(rx: &mut mpsc::Receiver<String>) -> Vec<Routed> {
        let mut v = Vec::new();
        while let Ok(l) = rx.try_recv() {
            v.push(decode(&l).unwrap());
        }
        v
    }

    fn tap(r: &mut Router, g: &Gate, b: Button) {
        let now = Instant::now();
        r.input(g, Input::Pressed(b), now);
        r.input(g, Input::Released(b), now);
    }

    #[test]
    fn only_the_focused_app_gets_commands() {
        let mut r = Router::default();
        let g = gate(Some(10));
        let mut a = app(&mut r, 1, 10, &g);
        let mut b = app(&mut r, 2, 20, &g);
        assert_eq!(got(&mut a), [Routed::On(Kind::One), Routed::LetGo]);
        assert_eq!(got(&mut b), []);
        tap(&mut r, &g, Button::A);
        tap(&mut r, &g, Button::Down);
        assert_eq!(
            got(&mut a),
            [
                Routed::Cmd(Cmd::A),
                Routed::LetGo,
                Routed::Cmd(Cmd::Move(Dir::Down))
            ]
        );
        assert_eq!(got(&mut b), []);
        // focus moves to the other app
        let g2 = gate(Some(20));
        tap(&mut r, &g2, Button::B);
        assert_eq!(got(&mut a), [Routed::Off]);
        assert_eq!(
            got(&mut b),
            [Routed::On(Kind::One), Routed::LetGo, Routed::Cmd(Cmd::B)]
        );
        assert_eq!(r.apps(), [10, 20]);
    }

    /// An app counts how long A is held from `Cmd::A` to `LetGo`, so no A may stay down for it
    /// that isn't.
    #[test]
    fn every_a_is_let_go() {
        let (g, now) = (gate(Some(10)), Instant::now());
        let mut r = Router::default();
        let mut a = app(&mut r, 1, 10, &g);
        got(&mut a);
        let (down, up) = (Input::Pressed(Button::A), Input::Released(Button::A));
        // held, with another button in between
        r.input(&g, down, now);
        tap(&mut r, &g, Button::X);
        assert_eq!(got(&mut a), [Routed::Cmd(Cmd::A), Routed::Cmd(Cmd::X)]);
        r.input(&g, up, now);
        assert_eq!(got(&mut a), [Routed::LetGo]);
        // a shell panel takes the pad while A is down: the app hears it once
        let panel = Gate {
            shell_takes_pad: true,
            ..g
        };
        r.input(&g, down, now);
        assert!(r.ticking(), "no other event has to come");
        r.tick(&panel, now);
        assert_eq!(got(&mut a), [Routed::Cmd(Cmd::A), Routed::LetGo]);
        assert!(!r.ticking());
        r.input(&panel, up, now);
        r.input(&g, up, now);
        assert_eq!(got(&mut a), []);
        // another window: `Off` says it
        r.input(&g, down, now);
        r.sync(&gate(Some(20)));
        assert_eq!(got(&mut a), [Routed::Cmd(Cmd::A), Routed::Off]);
        // an A that went down elsewhere isn't this app's
        r.input(&g, up, now);
        assert_eq!(got(&mut a), [Routed::On(Kind::One), Routed::LetGo]);
    }

    #[test]
    fn a_window_that_did_not_ask_gets_nothing() {
        let mut r = Router::default();
        let g = gate(Some(10));
        let mut a = app(&mut r, 1, 10, &g);
        got(&mut a);
        let other = gate(Some(99));
        tap(&mut r, &other, Button::A);
        assert_eq!(got(&mut a), [Routed::Off]);
        assert_eq!(r.routed(&other), None);
        // no focus at all
        tap(&mut r, &gate(None), Button::A);
        assert_eq!(got(&mut a), []);
    }

    #[test]
    fn the_shell_keeps_guide_and_the_chord() {
        let mut r = Router::default();
        let g = gate(Some(10));
        let mut a = app(&mut r, 1, 10, &g);
        got(&mut a);
        tap(&mut r, &g, Button::Guide);
        // View + Menu is the shell menu's chord: Menu with View held is no command
        let now = Instant::now();
        r.input(&g, Input::Pressed(Button::View), now);
        r.input(&g, Input::Pressed(Button::Menu), now);
        r.input(&g, Input::Released(Button::Menu), now);
        r.input(&g, Input::Released(Button::View), now);
        assert_eq!(got(&mut a), []);
        // Menu alone is the app's, and View alone
        tap(&mut r, &g, Button::Menu);
        tap(&mut r, &g, Button::View);
        assert_eq!(got(&mut a), [Routed::Cmd(Cmd::Menu), Routed::View]);
    }

    #[test]
    fn a_shell_panel_lock_or_desktop_stops_it() {
        let mut r = Router::default();
        let g = gate(Some(10));
        let mut a = app(&mut r, 1, 10, &g);
        got(&mut a);
        // a shell panel takes the pad: the app's layout stays, no commands
        let panel = Gate {
            shell_takes_pad: true,
            ..g
        };
        tap(&mut r, &panel, Button::A);
        assert_eq!(got(&mut a), []);
        // locked: off, and nothing
        let locked = Gate { blocked: true, ..g };
        tap(&mut r, &locked, Button::A);
        assert_eq!(got(&mut a), [Routed::Off]);
        // back to the desktop
        r.sync(&g);
        got(&mut a);
        let desktop = Gate { pad_mode: false, ..g };
        tap(&mut r, &desktop, Button::A);
        assert_eq!(got(&mut a), [Routed::Off]);
    }

    #[test]
    fn held_buttons_do_not_carry_over() {
        let mut r = Router::default();
        let g = gate(Some(10));
        let mut a = app(&mut r, 1, 10, &g);
        let mut b = app(&mut r, 2, 20, &g);
        let t0 = Instant::now();
        r.input(&g, Input::Pressed(Button::Down), t0);
        assert!(r.ticking());
        // held past the repeat delay: repeats
        r.tick(&g, t0 + Duration::from_millis(400));
        assert_eq!(
            got(&mut a),
            [
                Routed::On(Kind::One),
                Routed::LetGo,
                Routed::Cmd(Cmd::Move(Dir::Down)),
                Routed::Cmd(Cmd::Move(Dir::Down))
            ]
        );
        // the focus moves while it is held: the other app gets no repeat
        let g2 = gate(Some(20));
        r.sync(&g2);
        r.tick(&g2, t0 + Duration::from_millis(800));
        assert_eq!(got(&mut b), [Routed::On(Kind::One), Routed::LetGo]);
        assert!(!r.ticking());
    }

    #[test]
    fn the_right_stick_position_goes_too() {
        let mut r = Router::default();
        let g = gate(Some(10));
        let mut a = app(&mut r, 1, 10, &g);
        got(&mut a);
        let now = Instant::now();
        r.input(&g, Input::Axis(kit::Axis::RightX, 0.501), now);
        r.input(&g, Input::Axis(kit::Axis::RightX, 0.502), now);
        r.input(&g, Input::Axis(kit::Axis::RightY, -1.0), now);
        r.input(&g, Input::Axis(kit::Axis::RightX, 0.), now);
        r.input(&g, Input::Axis(kit::Axis::RightY, 0.), now);
        assert_eq!(
            got(&mut a),
            [
                Routed::Stick(0.5, 0.),
                Routed::Stick(0.5, -1.),
                Routed::Stick(0., -1.),
                Routed::Stick(0., 0.)
            ]
        );
    }

    #[test]
    fn glyphs_follow_the_pad() {
        let mut r = Router::default();
        let g = gate(Some(10));
        let mut a = app(&mut r, 1, 10, &g);
        r.sync(&Gate {
            kind: Kind::X360,
            ..g
        });
        assert_eq!(
            got(&mut a),
            [Routed::On(Kind::One), Routed::LetGo, Routed::On(Kind::X360)]
        );
    }

    #[test]
    fn a_closed_app_is_dropped() {
        let mut r = Router::default();
        let g = gate(Some(10));
        let a = app(&mut r, 1, 10, &g);
        drop(a);
        tap(&mut r, &g, Button::A);
        assert_eq!(r.apps(), Vec::<i32>::new());
    }

    #[tokio::test]
    async fn the_socket_checks_the_peer_and_writes_lines() {
        use tokio::io::AsyncBufReadExt;
        let dir = std::env::temp_dir().join(format!("hecate-pad-route-{}", std::process::id()));
        let path = dir.join("pad.sock");
        let listener = bind(&path).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        let (jtx, mut jrx) = mpsc::unbounded_channel();
        let server = tokio::spawn(serve(listener, jtx));
        let stream = UnixStream::connect(&path).await.unwrap();
        let mut lines = tokio::io::BufReader::new(stream).lines();
        assert_eq!(lines.next_line().await.unwrap().as_deref(), Some(HELLO));
        let Some(Join::Joined { pid, tx, id }) = jrx.recv().await else {
            panic!("no join")
        };
        assert_eq!(pid, std::process::id() as i32);
        tx.try_send("cmd a".into()).unwrap();
        assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("cmd a"));
        drop(lines);
        match jrx.recv().await {
            Some(Join::Left(l)) => assert_eq!(l, id),
            other => panic!("{other:?}"),
        }
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An app that asks for the pad and stops reading is dropped, not queued for ever.
    #[test]
    fn an_app_that_stops_reading_is_dropped() {
        let mut r = Router::default();
        let g = gate(Some(7));
        let _rx = app(&mut r, 1, 7, &g);
        for _ in 0..2 * QUEUE {
            r.input(&g, Input::Pressed(Button::Down), Instant::now());
            r.input(&g, Input::Released(Button::Down), Instant::now());
        }
        assert!(r.apps().is_empty());
    }
}
