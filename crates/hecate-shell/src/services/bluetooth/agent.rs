//! The BlueZ pairing agent (`org.bluez.Agent1`): what makes PIN and passkey devices pair.
//!
//! Without an agent of our own BlueZ pairs only "just works" devices. The agent is registered
//! as the default one (`KeyboardDisplay`, so every pairing method is open) on a system-bus
//! connection of its own: dropping the Bluetooth service drops the connection and BlueZ
//! forgets the agent.
//!
//! Every question becomes a [`Pairing`] in the service's state, which the shell's pairing
//! dialog (`panels/pairing`) draws whether or not Settings is open. The rules, which the
//! Wave 1 review checks:
//!
//! - **Nothing is accepted without the user.** A passkey to compare, an incoming pairing, a
//!   service a device wants and a PIN or passkey to type all wait for an answer from the
//!   dialog. The one code the agent makes up itself is the PIN of a keyboard *this shell*
//!   asked to pair with legacy pairing: it is random, shown in the dialog, and pairing only
//!   finishes once someone types it on that keyboard.
//! - An answer names the question it answers (its serial), so a click meant for one question
//!   never answers the next one.
//! - A question nobody answers is refused after [`TIMEOUT`].
//! - Only bluetoothd may ask: a call from any other bus name is refused before it reaches the
//!   dialog (the system bus policy should already stop it; root could still send one).
//! - A pairing the device started (not this shell) is refused at once unless the adapter is
//!   discoverable or pairable, that is, unless the user opened it for pairing.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use zbus::message::Header;
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, interface};

pub const PATH: &str = "/org/hecate/BluetoothAgent";
pub const CAPABILITY: &str = "KeyboardDisplay";
const MANAGER: &str = "org.bluez.AgentManager1";

/// How long a question waits for the user before it is refused (BlueZ gives up on its side
/// after about as long).
pub const TIMEOUT: Duration = Duration::from_secs(60);

/// [`TIMEOUT`] in ms; tests shorten it.
static TIMEOUT_MS: AtomicU64 = AtomicU64::new(60_000);

#[cfg(test)]
pub fn set_timeout(t: Duration) {
    TIMEOUT_MS.store(t.as_millis() as u64, Ordering::SeqCst);
}

fn timeout() -> Duration {
    Duration::from_millis(TIMEOUT_MS.load(Ordering::SeqCst))
}

/// What BlueZ asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// Do both sides show this number? (`RequestConfirmation`, numeric comparison.)
    Confirm { passkey: u32 },
    /// The device wants to pair, and has nothing to show (`RequestAuthorization`).
    Authorize,
    /// A paired, untrusted device wants a service (`AuthorizeService`).
    Service {
        uuid: String,
        /// What it wants to do, in words ("send files"), else the UUID.
        name: String,
    },
    /// Type the PIN the device shows or its manual gives (`RequestPinCode`).
    Pin,
    /// Type the six-digit passkey the device shows (`RequestPasskey`).
    Passkey,
    /// Type this PIN on the device (`DisplayPinCode`, or a keyboard's made-up PIN).
    ShowPin { pin: String },
    /// Type this passkey on the device; `entered` keys are typed so far (`DisplayPasskey`).
    ShowPasskey { passkey: u32, entered: u16 },
}

impl Ask {
    /// The dialog waits for an answer; the `Show*` kinds only show a code (cancel ends them).
    pub fn needs_answer(&self) -> bool {
        !matches!(self, Ask::ShowPin { .. } | Ask::ShowPasskey { .. })
    }

    /// A question about pairing (not about a service of a paired device).
    fn pairs(&self) -> bool {
        !matches!(self, Ask::Service { .. })
    }
}

/// A passkey as the devices show it: six digits with leading zeros.
pub fn passkey_text(passkey: u32) -> String {
    format!("{passkey:06}")
}

/// One question, for the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pairing {
    /// New for every question; an answer names it.
    pub serial: u64,
    /// The device's object path.
    pub device: String,
    pub name: String,
    pub icon: String,
    pub ask: Ask,
    /// This shell asked to pair (Settings or the quick panel); else the device started it.
    pub ours: bool,
}

/// The user's answer.
#[derive(Clone, PartialEq, Eq)]
pub enum Reply {
    /// Yes: the numbers match, allow the pairing, allow the service.
    Accept,
    /// No, or cancel. For a shown code it cancels the pairing.
    Reject,
    /// The PIN or passkey typed.
    Code(String),
}

impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Reply::Accept => f.write_str("Accept"),
            Reply::Reject => f.write_str("Reject"),
            // Never log a code.
            Reply::Code(_) => f.write_str("Code(..)"),
        }
    }
}

/// What goes back to BlueZ.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Yes,
    Pin(String),
    Passkey(u32),
    Rejected(&'static str),
    Canceled(&'static str),
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
pub(super) enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Rejected(String),
    Canceled(String),
}

/// From the D-Bus object to the service loop.
#[derive(Debug)]
pub(super) enum Incoming {
    Ask {
        device: String,
        ask: Ask,
        /// `None` for the `Show*` kinds, which BlueZ doesn't wait on.
        reply: Option<oneshot::Sender<Answer>>,
    },
    /// BlueZ gave up on the question it asked last.
    Cancel,
    /// BlueZ unregistered the agent.
    Release,
}

/// The object BlueZ calls.
pub(super) struct Agent {
    tx: mpsc::UnboundedSender<Incoming>,
}

impl Agent {
    pub(super) fn new(tx: mpsc::UnboundedSender<Incoming>) -> Agent {
        Agent { tx }
    }

    async fn ask(
        &self,
        conn: &Connection,
        header: &Header<'_>,
        device: OwnedObjectPath,
        ask: Ask,
    ) -> Result<Answer, AgentError> {
        if !from_bluez(conn, header).await {
            tracing::warn!(
                "bluetooth agent: refused a {ask:?} from {:?}, which is not bluetoothd",
                header.sender()
            );
            return Err(AgentError::Rejected("only bluetoothd may ask".into()));
        }
        let (reply, answer) = oneshot::channel();
        self.tx
            .send(Incoming::Ask {
                device: device.to_string(),
                ask,
                reply: Some(reply),
            })
            .map_err(|_| AgentError::Canceled("the agent stopped".into()))?;
        match answer.await {
            Ok(Answer::Rejected(why)) => Err(AgentError::Rejected(why.into())),
            Ok(Answer::Canceled(why)) => Err(AgentError::Canceled(why.into())),
            Ok(a) => Ok(a),
            Err(_) => Err(AgentError::Canceled("the agent stopped".into())),
        }
    }

    async fn show(
        &self,
        conn: &Connection,
        header: &Header<'_>,
        device: OwnedObjectPath,
        ask: Ask,
    ) -> Result<(), AgentError> {
        if !from_bluez(conn, header).await {
            tracing::warn!(
                "bluetooth agent: refused a {ask:?} from {:?}, which is not bluetoothd",
                header.sender()
            );
            return Err(AgentError::Rejected("only bluetoothd may ask".into()));
        }
        let _ = self.tx.send(Incoming::Ask {
            device: device.to_string(),
            ask,
            reply: None,
        });
        Ok(())
    }
}

/// Whether the call comes from the current owner of `org.bluez`.
async fn from_bluez(conn: &Connection, header: &Header<'_>) -> bool {
    let Some(sender) = header.sender() else {
        return false;
    };
    let owner = conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetNameOwner",
            &(super::DEST,),
        )
        .await
        .and_then(|r| r.body().deserialize::<String>());
    owner.is_ok_and(|o| o == sender.as_str())
}

#[interface(name = "org.bluez.Agent1")]
impl Agent {
    async fn release(&self, #[zbus(connection)] conn: &Connection, #[zbus(header)] header: Header<'_>) {
        if from_bluez(conn, &header).await {
            let _ = self.tx.send(Incoming::Release);
        }
    }

    async fn request_pin_code(
        &self,
        device: OwnedObjectPath,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<String, AgentError> {
        match self.ask(conn, &header, device, Ask::Pin).await? {
            Answer::Pin(pin) => Ok(pin),
            _ => Err(AgentError::Rejected("no PIN".into())),
        }
    }

    async fn display_pin_code(
        &self,
        device: OwnedObjectPath,
        pincode: String,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<(), AgentError> {
        self.show(conn, &header, device, Ask::ShowPin { pin: pincode })
            .await
    }

    async fn request_passkey(
        &self,
        device: OwnedObjectPath,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<u32, AgentError> {
        match self.ask(conn, &header, device, Ask::Passkey).await? {
            Answer::Passkey(p) => Ok(p),
            _ => Err(AgentError::Rejected("no passkey".into())),
        }
    }

    async fn display_passkey(
        &self,
        device: OwnedObjectPath,
        passkey: u32,
        entered: u16,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<(), AgentError> {
        self.show(conn, &header, device, Ask::ShowPasskey { passkey, entered })
            .await
    }

    async fn request_confirmation(
        &self,
        device: OwnedObjectPath,
        passkey: u32,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<(), AgentError> {
        yes(self.ask(conn, &header, device, Ask::Confirm { passkey }).await?)
    }

    async fn request_authorization(
        &self,
        device: OwnedObjectPath,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<(), AgentError> {
        yes(self.ask(conn, &header, device, Ask::Authorize).await?)
    }

    async fn authorize_service(
        &self,
        device: OwnedObjectPath,
        uuid: String,
        #[zbus(connection)] conn: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> Result<(), AgentError> {
        let name = service_name(&uuid);
        yes(self
            .ask(conn, &header, device, Ask::Service { uuid, name })
            .await?)
    }

    async fn cancel(&self, #[zbus(connection)] conn: &Connection, #[zbus(header)] header: Header<'_>) {
        if from_bluez(conn, &header).await {
            let _ = self.tx.send(Incoming::Cancel);
        }
    }
}

fn yes(a: Answer) -> Result<(), AgentError> {
    match a {
        Answer::Yes => Ok(()),
        _ => Err(AgentError::Rejected("not accepted".into())),
    }
}

/// Register as BlueZ's default agent, on the agent's own connection.
pub(super) async fn register(conn: &Connection) -> zbus::Result<()> {
    let path = OwnedObjectPath::try_from(PATH).expect("agent path");
    let r = conn
        .call_method(
            Some(super::DEST),
            "/org/bluez",
            Some(MANAGER),
            "RegisterAgent",
            &(&path, CAPABILITY),
        )
        .await;
    match r {
        Ok(_) => {}
        // Still registered from before bluetoothd's last word: fine.
        Err(zbus::Error::MethodError(name, _, _)) if name.as_str() == "org.bluez.Error.AlreadyExists" => {}
        Err(e) => return Err(e),
    }
    conn.call_method(
        Some(super::DEST),
        "/org/bluez",
        Some(MANAGER),
        "RequestDefaultAgent",
        &(&path,),
    )
    .await
    .map(|_| ())
}

/// What a profile UUID lets a device do, as the dialog's "<device> wants to …".
pub fn service_name(uuid: &str) -> String {
    let lower = uuid.to_ascii_lowercase();
    let short = lower
        .strip_suffix("-0000-1000-8000-00805f9b34fb")
        .and_then(|u| u.strip_prefix("0000"));
    let name = match short {
        Some("1105") => "send files",
        Some("1106") => "browse and transfer files",
        Some("110a") => "play its audio here",
        Some("110b") => "play audio from this pc",
        Some("110c" | "110e" | "110f") => "use media controls",
        Some("1108" | "1112" | "111e" | "111f") => "make and take calls",
        Some("1115" | "1116" | "1117") => "share a network connection",
        Some("1124" | "1812") => "act as a keyboard, mouse or controller",
        Some("112f") => "read the phone book",
        Some("1132" | "1133" | "1134") => "read messages",
        Some("1101") => "open a serial port",
        _ => return uuid.to_owned(),
    };
    name.to_owned()
}

/// A random six-digit PIN, for a keyboard paired the legacy way.
pub fn random_pin() -> String {
    let mut b = [0u8; 4];
    // SAFETY: writes at most `b.len()` bytes into `b`.
    let n = unsafe { libc::getrandom(b.as_mut_ptr().cast(), b.len(), 0) };
    // Never fall back to a guessable PIN.
    assert_eq!(n, b.len() as isize, "getrandom");
    let v = u32::from_ne_bytes(b);
    format!("{:06}", v % 1_000_000)
}

/// A typed PIN BlueZ takes: 1 to 16 printable ASCII characters.
pub fn valid_pin(s: &str) -> bool {
    (1..=16).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic())
}

/// A typed passkey: one to six digits.
pub fn parse_passkey(s: &str) -> Option<u32> {
    let s = s.trim();
    if s.is_empty() || s.len() > 6 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

struct Pending {
    pairing: Pairing,
    reply: Option<oneshot::Sender<Answer>>,
    deadline: Instant,
}

impl Pending {
    fn send(mut self, a: Answer) {
        if let Some(r) = self.reply.take() {
            let _ = r.send(a);
        }
    }
}

/// What the loop must do after an answer.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Then {
    Nothing,
    /// Cancel the pairing with this device (the user cancelled a shown code).
    CancelPairing(String),
}

/// The questions: one shown, the rest waiting.
#[derive(Default)]
pub(super) struct Questions {
    serial: u64,
    active: Option<Pending>,
    waiting: VecDeque<Pending>,
}

/// What the loop knows about the device and the adapter when a question comes in.
pub(super) struct Context {
    pub name: String,
    pub icon: String,
    /// This shell asked to pair with it.
    pub ours: bool,
    /// The user opened the adapter for pairing (discoverable or pairable).
    pub open: bool,
}

impl Questions {
    /// The question the dialog shows.
    pub fn current(&self) -> Option<&Pairing> {
        self.active.as_ref().map(|p| &p.pairing)
    }

    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// A question from BlueZ.
    pub fn ask(
        &mut self,
        device: String,
        ask: Ask,
        reply: Option<oneshot::Sender<Answer>>,
        cx: Context,
        now: Instant,
    ) {
        // A pairing nobody here started, while the adapter isn't open for it: refused.
        if ask.pairs() && !cx.ours && !cx.open {
            tracing::info!("bluetooth agent: refused a pairing {device} started while the adapter is closed");
            if let Some(r) = reply {
                let _ = r.send(Answer::Rejected("the adapter is not open for pairing"));
            }
            return;
        }
        // A keyboard we pair the legacy way: make up the PIN and show it.
        let (ask, reply) = match ask {
            Ask::Pin if cx.ours && cx.icon == "input-keyboard" => {
                let pin = random_pin();
                if let Some(r) = reply {
                    let _ = r.send(Answer::Pin(pin.clone()));
                }
                (Ask::ShowPin { pin }, None)
            }
            ask => (ask, reply),
        };
        // DisplayPasskey comes again for every key typed: update it in place.
        if let Ask::ShowPasskey { passkey, entered } = &ask {
            for p in self.active.iter_mut().chain(self.waiting.iter_mut()) {
                if p.pairing.device == device
                    && let Ask::ShowPasskey {
                        passkey: old,
                        entered: e,
                    } = &mut p.pairing.ask
                    && old == passkey
                {
                    *e = *entered;
                    return;
                }
            }
        }
        self.serial += 1;
        let pending = Pending {
            pairing: Pairing {
                serial: self.serial,
                device,
                name: cx.name,
                icon: cx.icon,
                ask,
                ours: cx.ours,
            },
            reply,
            deadline: now + timeout(),
        };
        if self.active.is_none() {
            self.active = Some(pending);
        } else {
            self.waiting.push_back(pending);
        }
    }

    fn next(&mut self, now: Instant) {
        self.active = self.waiting.pop_front().map(|mut p| {
            // Its wait starts when it is shown.
            p.deadline = now + timeout();
            p
        });
    }

    /// The user's answer to question `serial`. Anything else (an old serial, a code that
    /// doesn't fit) is ignored and the question stays.
    pub fn answer(&mut self, serial: u64, reply: Reply, now: Instant) -> Then {
        let Some(active) = self.active.as_ref() else {
            return Then::Nothing;
        };
        if active.pairing.serial != serial {
            return Then::Nothing;
        }
        let answer = match (&active.pairing.ask, reply) {
            (Ask::ShowPin { .. } | Ask::ShowPasskey { .. }, Reply::Reject) => {
                let device = active.pairing.device.clone();
                self.next(now);
                return Then::CancelPairing(device);
            }
            (Ask::ShowPin { .. } | Ask::ShowPasskey { .. }, _) => return Then::Nothing,
            (_, Reply::Reject) => Answer::Rejected("refused by the user"),
            (Ask::Confirm { .. } | Ask::Authorize | Ask::Service { .. }, Reply::Accept) => Answer::Yes,
            (Ask::Pin, Reply::Code(c)) if valid_pin(&c) => Answer::Pin(c),
            (Ask::Passkey, Reply::Code(c)) => match parse_passkey(&c) {
                Some(p) => Answer::Passkey(p),
                None => return Then::Nothing,
            },
            _ => return Then::Nothing,
        };
        if let Some(p) = self.active.take() {
            p.send(answer);
        }
        self.next(now);
        Then::Nothing
    }

    /// BlueZ's `Cancel`: the question it asked last is void. It names no device; it cancels what
    /// it waits for, so a shown code only goes when there is no question.
    pub fn cancel(&mut self, now: Instant) {
        let asked = |p: &Pending| p.reply.is_some();
        let last = if let Some(i) = self.waiting.iter().rposition(asked) {
            self.waiting.remove(i)
        } else if self.active.as_ref().is_some_and(asked) {
            self.active.take()
        } else {
            self.waiting.pop_back().or_else(|| self.active.take())
        };
        if let Some(p) = last {
            p.send(Answer::Canceled("cancelled by bluetoothd"));
        }
        if self.active.is_none() {
            self.next(now);
        }
    }

    /// A pairing with `device` ended (the Pair call returned, or the device is paired):
    /// shown codes for it go, questions about it are cancelled.
    pub fn done(&mut self, device: &str, now: Instant) {
        let (gone, keep): (VecDeque<Pending>, VecDeque<Pending>) = self
            .waiting
            .drain(..)
            .partition(|p| p.pairing.device == device && p.pairing.ask.pairs());
        self.waiting = keep;
        for p in gone {
            p.send(Answer::Canceled("the pairing ended"));
        }
        if self
            .active
            .as_ref()
            .is_some_and(|p| p.pairing.device == device && p.pairing.ask.pairs())
        {
            if let Some(p) = self.active.take() {
                p.send(Answer::Canceled("the pairing ended"));
            }
            self.next(now);
        }
    }

    /// Everything goes (BlueZ released the agent or went away).
    pub fn clear(&mut self) {
        if let Some(p) = self.active.take() {
            p.send(Answer::Canceled("the agent stopped"));
        }
        for p in self.waiting.drain(..) {
            p.send(Answer::Canceled("the agent stopped"));
        }
    }

    /// When the shown question runs out, if one is shown.
    pub fn deadline(&self) -> Option<Instant> {
        self.active.as_ref().map(|p| p.deadline)
    }

    /// Refuse the shown question if its time is up; BlueZ gave up on its side by then too.
    pub fn expire(&mut self, now: Instant) -> Then {
        match &self.active {
            Some(p) if p.deadline <= now => {
                let shown = !p.pairing.ask.needs_answer();
                let device = p.pairing.device.clone();
                if let Some(p) = self.active.take() {
                    p.send(Answer::Rejected("nobody answered"));
                }
                self.next(now);
                if shown {
                    Then::CancelPairing(device)
                } else {
                    Then::Nothing
                }
            }
            _ => Then::Nothing,
        }
    }

    /// The device's name changed or became known.
    pub fn rename(&mut self, device: &str, name: &str) {
        for p in self.active.iter_mut().chain(self.waiting.iter_mut()) {
            if p.pairing.device == device {
                p.pairing.name = name.to_owned();
            }
        }
    }
}

/// `dev_AA_BB_CC_DD_EE_FF` as `AA:BB:CC:DD:EE:FF`, for a device BlueZ hasn't described yet.
pub fn address_of(path: &str) -> String {
    path.rsplit('/')
        .next()
        .and_then(|l| l.strip_prefix("dev_"))
        .map(|a| a.replace('_', ":"))
        .unwrap_or_else(|| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cx(ours: bool, open: bool) -> Context {
        Context {
            name: "Pad".into(),
            icon: "input-gaming".into(),
            ours,
            open,
        }
    }

    fn ask(q: &mut Questions, ask: Ask, ours: bool, open: bool) -> oneshot::Receiver<Answer> {
        let (tx, rx) = oneshot::channel();
        q.ask(
            "/org/bluez/hci0/dev_A".into(),
            ask,
            Some(tx),
            cx(ours, open),
            Instant::now(),
        );
        rx
    }

    #[tokio::test]
    async fn a_comparison_waits_for_the_user() {
        let mut q = Questions::default();
        let mut rx = ask(&mut q, Ask::Confirm { passkey: 4_913 }, true, false);
        assert!(rx.try_recv().is_err(), "never answered by itself");
        let s = q.current().unwrap().serial;
        assert_eq!(passkey_text(4_913), "004913");
        // an old serial answers nothing
        assert_eq!(q.answer(s + 7, Reply::Accept, Instant::now()), Then::Nothing);
        assert!(rx.try_recv().is_err());
        // a code doesn't answer a yes/no question
        q.answer(s, Reply::Code("1".into()), Instant::now());
        assert!(rx.try_recv().is_err());
        q.answer(s, Reply::Accept, Instant::now());
        assert_eq!(rx.await.unwrap(), Answer::Yes);
        assert!(q.current().is_none());
    }

    #[tokio::test]
    async fn a_pairing_the_device_started_is_refused_while_closed() {
        let mut q = Questions::default();
        let rx = ask(&mut q, Ask::Authorize, false, false);
        assert!(matches!(rx.await.unwrap(), Answer::Rejected(_)));
        assert!(q.current().is_none());
        // open: asked
        let mut rx = ask(&mut q, Ask::Authorize, false, true);
        assert!(rx.try_recv().is_err());
        assert!(!q.current().unwrap().ours);
        // a service of a paired device is always asked
        let mut q = Questions::default();
        let mut rx = ask(
            &mut q,
            Ask::Service {
                uuid: "x".into(),
                name: "x".into(),
            },
            false,
            false,
        );
        assert!(rx.try_recv().is_err());
        let s = q.current().unwrap().serial;
        q.answer(s, Reply::Reject, Instant::now());
        assert!(matches!(rx.await.unwrap(), Answer::Rejected(_)));
    }

    #[tokio::test]
    async fn codes_are_checked() {
        let mut q = Questions::default();
        let mut rx = ask(&mut q, Ask::Passkey, true, false);
        let s = q.current().unwrap().serial;
        for bad in ["", "1234567", "12a4", "-1"] {
            q.answer(s, Reply::Code(bad.into()), Instant::now());
            assert!(rx.try_recv().is_err(), "{bad:?} answered");
        }
        q.answer(s, Reply::Code("012345".into()), Instant::now());
        assert_eq!(rx.await.unwrap(), Answer::Passkey(12_345));

        let mut rx = ask(&mut q, Ask::Pin, true, false);
        let s = q.current().unwrap().serial;
        q.answer(s, Reply::Code("0000 0".into()), Instant::now());
        assert!(rx.try_recv().is_err(), "a space isn't a PIN character");
        q.answer(s, Reply::Code("0000".into()), Instant::now());
        assert_eq!(rx.await.unwrap(), Answer::Pin("0000".into()));
    }

    #[tokio::test]
    async fn a_keyboard_we_pair_gets_a_random_pin_to_type() {
        let mut q = Questions::default();
        let (tx, rx) = oneshot::channel();
        let kb = Context {
            name: "K2".into(),
            icon: "input-keyboard".into(),
            ours: true,
            open: false,
        };
        q.ask("/d".into(), Ask::Pin, Some(tx), kb, Instant::now());
        let Answer::Pin(pin) = rx.await.unwrap() else {
            panic!()
        };
        assert_eq!(pin.len(), 6);
        assert_eq!(q.current().unwrap().ask, Ask::ShowPin { pin: pin.clone() });
        // a keyboard the device side started pairing with is not given a PIN
        let mut q = Questions::default();
        let (tx, mut rx) = oneshot::channel();
        let kb = Context {
            name: "K2".into(),
            icon: "input-keyboard".into(),
            ours: false,
            open: true,
        };
        q.ask("/d".into(), Ask::Pin, Some(tx), kb, Instant::now());
        assert!(rx.try_recv().is_err());
        assert_eq!(q.current().unwrap().ask, Ask::Pin);
    }

    #[tokio::test]
    async fn a_shown_passkey_counts_keys_and_cancels_the_pairing() {
        let mut q = Questions::default();
        let d = "/org/bluez/hci0/dev_A".to_string();
        for entered in 0..3 {
            q.ask(
                d.clone(),
                Ask::ShowPasskey {
                    passkey: 41_772,
                    entered,
                },
                None,
                cx(true, false),
                Instant::now(),
            );
        }
        assert_eq!(
            q.current().unwrap().ask,
            Ask::ShowPasskey {
                passkey: 41_772,
                entered: 2
            }
        );
        assert_eq!(q.waiting(), 0);
        let s = q.current().unwrap().serial;
        assert_eq!(q.answer(s, Reply::Accept, Instant::now()), Then::Nothing);
        assert_eq!(
            q.answer(s, Reply::Reject, Instant::now()),
            Then::CancelPairing(d.clone())
        );
        assert!(q.current().is_none());
        // the pairing ending removes a shown code
        q.ask(
            d.clone(),
            Ask::ShowPin { pin: "1".into() },
            None,
            cx(true, false),
            Instant::now(),
        );
        q.done(&d, Instant::now());
        assert!(q.current().is_none());
    }

    #[tokio::test]
    async fn one_at_a_time_and_cancel_hits_the_last() {
        let mut q = Questions::default();
        let mut a = ask(&mut q, Ask::Confirm { passkey: 1 }, true, false);
        let b = ask(&mut q, Ask::Authorize, true, false);
        assert_eq!(q.waiting(), 1);
        q.cancel(Instant::now());
        assert!(matches!(b.await.unwrap(), Answer::Canceled(_)));
        assert!(a.try_recv().is_err());
        q.cancel(Instant::now());
        assert!(matches!(a.await.unwrap(), Answer::Canceled(_)));
        assert!(q.current().is_none());
    }

    /// BlueZ only cancels what it waits for an answer to, and a shown code is not that.
    #[tokio::test]
    async fn cancel_leaves_another_devices_code_alone() {
        let mut q = Questions::default();
        let rx = ask(&mut q, Ask::Confirm { passkey: 1 }, true, false);
        let code = Ask::ShowPasskey {
            passkey: 2,
            entered: 0,
        };
        q.ask("/d/B".into(), code.clone(), None, cx(true, false), Instant::now());
        q.cancel(Instant::now());
        assert!(matches!(rx.await.unwrap(), Answer::Canceled(_)));
        assert_eq!(q.current().unwrap().ask, code);
        // with nothing else there, the code is what it means
        q.cancel(Instant::now());
        assert!(q.current().is_none());
    }

    #[tokio::test]
    async fn nobody_answering_is_a_no() {
        let mut q = Questions::default();
        let rx = ask(&mut q, Ask::Confirm { passkey: 1 }, true, false);
        let later = Instant::now() + TIMEOUT + Duration::from_secs(1);
        assert_eq!(q.expire(Instant::now()), Then::Nothing);
        q.expire(later);
        assert!(matches!(rx.await.unwrap(), Answer::Rejected(_)));
    }

    #[test]
    fn names() {
        assert_eq!(service_name("00001105-0000-1000-8000-00805f9b34fb"), "send files");
        assert_eq!(
            service_name("0000110B-0000-1000-8000-00805F9B34FB"),
            "play audio from this pc"
        );
        assert_eq!(service_name("1234"), "1234");
        assert_eq!(
            address_of("/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF"),
            "AA:BB:CC:DD:EE:FF"
        );
        for _ in 0..50 {
            let p = random_pin();
            assert!(p.len() == 6 && p.bytes().all(|b| b.is_ascii_digit()));
        }
    }
}
