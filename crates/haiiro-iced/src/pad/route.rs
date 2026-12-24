//! The pad route to apps (portal plan J1, David 2026-12-13): an app window gets pad input from
//! the shell, never from the pad devices (G1's owner check would take an app that opens them for
//! a game).
//!
//! In gamepad mode the shell's gamepad service runs a [`Pad`](super::Pad) for the focused window
//! and forwards the [`Cmd`]s it makes to that window's app, if the app asked for them by
//! connecting to the shell's socket ([`socket`]). The shell keeps Guide and the shell menu chords
//! (View + Menu): the kit's pad layer never turns those into commands. It sends nothing while one
//! of its own panels takes the pad, under the lock or the polkit dialog, or to an app whose
//! window isn't focused: it checks the socket peer's pid against the focused window's.
//!
//! An app subscribes and draws its pad layout while [`Routed::On`]:
//!
//! ```ignore
//! use haiiro_iced::pad::route;
//!
//! fn subscription(&self) -> Subscription<Message> {
//!     route::subscription().map(Message::Route)
//! }
//!
//! fn update(&mut self, message: Message) -> Task<Message> {
//!     match message {
//!         Message::Route(route::Routed::On(kind)) => self.pad = Some(kind),
//!         Message::Route(route::Routed::Off) => self.pad = None,
//!         Message::Route(route::Routed::Cmd(cmd)) => return self.pad_cmd(cmd),
//!         ..
//!     }
//! }
//! ```
//!
//! The wire is one line per message, shell to app only (connecting is the ask):
//! `hecate-pad 1` first, then `on one|360`, `off`, and `cmd <command>` with the command as
//! [`encode`] writes it (`move up`, `a`, `tab -1`, `step 1`, `scroll 12.5`), and `stick <x> <y>`, `view`,
//! `a up`.

use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use iced::Subscription;
use iced::futures::Stream;
use iced::futures::channel::mpsc;

use super::{Cmd, Dir, Kind};

/// The first line the shell writes: the protocol and its version.
pub const HELLO: &str = "hecate-pad 1";

/// What the shell tells an app.
#[derive(Clone, Debug, PartialEq)]
pub enum Routed {
    /// Gamepad mode, and this app's window has the focus: draw the pad layout, with this pad's
    /// glyphs. Sent again when the pad in use changes.
    On(Kind),
    /// Not any more (the desktop again, another window focused, the session locked, or the
    /// shell went away).
    Off,
    /// A pad command, only while [`Routed::On`].
    Cmd(Cmd),
    /// Where the right stick is (-1..1 each way, down and right positive), sent as it moves
    /// while [`Routed::On`], for an app that pans in two directions (the kit's [`Cmd::Scroll`]
    /// is the vertical part only). `0 0` when it is let go.
    Stick(f32, f32),
    /// View pressed and let go alone (not the View + Menu chord, which is the shell's). The
    /// kit's pad layer gives panels no command for it; an app may use it (Satchel's find).
    View,
    /// The A of the last [`Cmd::A`] is up again, for an app that wants A held for a moment before a
    /// risky yes. It comes too, within a few [`TICK`](super::TICK)s, when the shell stops passing the
    /// pad on with A down (a panel of its own opened). [`Routed::Off`] ends a hold as well.
    ///
    /// It comes once right after the [`Routed::On`] that follows an `Off`: a shell that doesn't is older
    /// than this message, and never says that A came up.
    LetGo,
}

/// The shell's socket: `$HECATE_PAD_SOCKET`, else `$XDG_RUNTIME_DIR/hecate-shell/pad.sock`.
pub fn socket() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("HECATE_PAD_SOCKET") {
        return Some(PathBuf::from(p));
    }
    let run = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(PathBuf::from(run).join("hecate-shell").join("pad.sock"))
}

fn dir_word(d: Dir) -> &'static str {
    match d {
        Dir::Up => "up",
        Dir::Down => "down",
        Dir::Left => "left",
        Dir::Right => "right",
    }
}

fn kind_word(k: Kind) -> &'static str {
    match k {
        Kind::One => "one",
        Kind::X360 => "360",
    }
}

/// One message as its line (no newline). `None` for what never crosses: a held part's
/// [`Cmd::HoldDone`] (the shell has no parts of the app's to hold).
pub fn encode(r: &Routed) -> Option<String> {
    Some(match r {
        Routed::On(k) => format!("on {}", kind_word(*k)),
        Routed::Off => "off".into(),
        Routed::Stick(x, y) if x.is_finite() && y.is_finite() => format!("stick {x} {y}"),
        Routed::Stick(..) => return None,
        Routed::View => "view".into(),
        Routed::LetGo => "a up".into(),
        Routed::Cmd(c) => format!(
            "cmd {}",
            match c {
                Cmd::Move(d) => format!("move {}", dir_word(*d)),
                Cmd::A => "a".into(),
                Cmd::B => "b".into(),
                Cmd::X => "x".into(),
                Cmd::Y => "y".into(),
                Cmd::Menu => "menu".into(),
                Cmd::Tab(n) => format!("tab {n}"),
                Cmd::Step(n) => format!("step {n}"),
                Cmd::Scroll(px) if px.is_finite() => format!("scroll {px}"),
                Cmd::Scroll(_) | Cmd::HoldDone(_) => return None,
            }
        ),
    })
}

/// A line back into a message. Anything unknown is `None` (and skipped), so a newer shell can
/// add messages.
pub fn decode(line: &str) -> Option<Routed> {
    let mut w = line.split_ascii_whitespace();
    match w.next()? {
        "on" => Some(Routed::On(match w.next() {
            Some("360") => Kind::X360,
            _ => Kind::One,
        })),
        "off" => Some(Routed::Off),
        "view" => Some(Routed::View),
        "a" => (w.next()? == "up").then_some(Routed::LetGo),
        "stick" => {
            let x: f32 = w.next()?.parse().ok()?;
            let y: f32 = w.next()?.parse().ok()?;
            (x.is_finite() && y.is_finite()).then(|| Routed::Stick(x.clamp(-1., 1.), y.clamp(-1., 1.)))
        }
        "cmd" => {
            let cmd = match w.next()? {
                "move" => Cmd::Move(match w.next()? {
                    "up" => Dir::Up,
                    "down" => Dir::Down,
                    "left" => Dir::Left,
                    "right" => Dir::Right,
                    _ => return None,
                }),
                "a" => Cmd::A,
                "b" => Cmd::B,
                "x" => Cmd::X,
                "y" => Cmd::Y,
                "menu" => Cmd::Menu,
                "tab" => Cmd::Tab(w.next()?.parse::<i8>().ok()?.signum()),
                "step" => Cmd::Step(w.next()?.parse::<i8>().ok()?.signum()),
                "scroll" => {
                    let px: f32 = w.next()?.parse().ok()?;
                    if !px.is_finite() {
                        return None;
                    }
                    Cmd::Scroll(px.clamp(-10_000., 10_000.))
                }
                _ => return None,
            };
            Some(Routed::Cmd(cmd))
        }
        _ => None,
    }
}

/// How long to wait before connecting again (no shell yet, or it restarted).
const RETRY: Duration = Duration::from_secs(2);

/// The shell's messages for this app, for as long as the subscription lives. Connects (and
/// reconnects) on its own; [`Routed::Off`] whenever the connection is lost.
pub fn subscription() -> Subscription<Routed> {
    Subscription::run(stream)
}

/// The same as a stream.
pub fn stream() -> impl Stream<Item = Routed> {
    let (tx, rx) = mpsc::unbounded();
    std::thread::Builder::new()
        .name("pad-route".into())
        .spawn(move || reader(tx))
        .ok();
    rx
}

fn reader(tx: mpsc::UnboundedSender<Routed>) {
    loop {
        if let Some(path) = socket()
            && let Ok(stream) = UnixStream::connect(&path)
        {
            read(stream, &tx);
            if tx.unbounded_send(Routed::Off).is_err() {
                return;
            }
        }
        if tx.is_closed() {
            return;
        }
        std::thread::sleep(RETRY);
    }
}

/// Reads one connection to its end. Returns when the shell hangs up or speaks another protocol.
fn read(stream: UnixStream, tx: &mpsc::UnboundedSender<Routed>) {
    let mut lines = BufReader::new(stream).lines();
    match lines.next() {
        Some(Ok(l)) if l.trim() == HELLO => {}
        _ => return,
    }
    for line in lines {
        let Ok(line) = line else { return };
        if let Some(r) = decode(&line)
            && tx.unbounded_send(r).is_err()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::net::UnixListener;

    #[test]
    fn every_message_round_trips() {
        let all = [
            Routed::On(Kind::One),
            Routed::On(Kind::X360),
            Routed::Off,
            Routed::Cmd(Cmd::Move(Dir::Up)),
            Routed::Cmd(Cmd::Move(Dir::Down)),
            Routed::Cmd(Cmd::Move(Dir::Left)),
            Routed::Cmd(Cmd::Move(Dir::Right)),
            Routed::Cmd(Cmd::A),
            Routed::Cmd(Cmd::B),
            Routed::Cmd(Cmd::X),
            Routed::Cmd(Cmd::Y),
            Routed::Cmd(Cmd::Menu),
            Routed::Cmd(Cmd::Tab(-1)),
            Routed::Cmd(Cmd::Tab(1)),
            Routed::Cmd(Cmd::Step(-1)),
            Routed::Cmd(Cmd::Step(1)),
            Routed::Cmd(Cmd::Scroll(-12.5)),
            Routed::Stick(0.5, -1.),
            Routed::Stick(0., 0.),
            Routed::View,
            Routed::LetGo,
        ];
        for r in all {
            let line = encode(&r).unwrap();
            assert_eq!(decode(&line), Some(r), "{line}");
        }
    }

    #[test]
    fn what_never_crosses() {
        assert_eq!(
            encode(&Routed::Cmd(Cmd::HoldDone(super::super::Id::new("x")))),
            None
        );
        assert_eq!(encode(&Routed::Cmd(Cmd::Scroll(f32::NAN))), None);
        assert_eq!(decode("cmd scroll NaN"), None);
        assert_eq!(decode("cmd scroll inf"), None);
        assert_eq!(decode("cmd guide"), None);
        assert_eq!(decode("cmd move sideways"), None);
        assert_eq!(decode("later 1"), None);
        assert_eq!(decode("a"), None);
        assert_eq!(decode("a down"), None);
        assert_eq!(decode(""), None);
        assert_eq!(decode("stick 1"), None);
        assert_eq!(decode("stick NaN 0"), None);
        assert_eq!(decode("stick 3 -3"), Some(Routed::Stick(1., -1.)));
        // out of range steps are clamped to one step
        assert_eq!(decode("cmd tab 9"), Some(Routed::Cmd(Cmd::Tab(1))));
        assert_eq!(decode("cmd scroll 1e9"), Some(Routed::Cmd(Cmd::Scroll(10_000.))));
    }

    #[test]
    fn reads_a_connection_after_the_hello() {
        let dir = std::env::temp_dir().join(format!("pad-route-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pad.sock");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let shell = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            writeln!(s, "{HELLO}\non 360\nnonsense\ncmd move down\ncmd b\noff").unwrap();
        });
        let (tx, mut rx) = mpsc::unbounded();
        read(UnixStream::connect(&path).unwrap(), &tx);
        shell.join().unwrap();
        drop(tx);
        let mut got = Vec::new();
        while let Ok(r) = rx.try_recv() {
            got.push(r);
        }
        assert_eq!(
            got,
            [
                Routed::On(Kind::X360),
                Routed::Cmd(Cmd::Move(Dir::Down)),
                Routed::Cmd(Cmd::B),
                Routed::Off
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn another_protocol_is_refused() {
        let dir = std::env::temp_dir().join(format!("pad-route-x-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pad.sock");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let shell = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            writeln!(s, "hecate-pad 2\non one").unwrap();
        });
        let (tx, mut rx) = mpsc::unbounded();
        read(UnixStream::connect(&path).unwrap(), &tx);
        shell.join().unwrap();
        drop(tx);
        assert!(rx.try_recv().is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
