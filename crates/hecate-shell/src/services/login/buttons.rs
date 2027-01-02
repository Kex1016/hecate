//! What the power button and the lid do (`power.button`, `power.lid`).
//!
//! logind handles both by itself, and with `system` (the default) it keeps them. For anything
//! else the shell takes a *block* inhibitor on that one switch and acts in its place. The
//! inhibitor closes with the shell, so a shell that died never leaves a dead power button.
//!
//! - **The button** reaches the shell as a signal from hecate: `XF86PowerOff` is bound to
//!   `signal = "power-button"` in the shell's keybind profile. Without that bind (taken off, or
//!   used for something else) the inhibitor is not taken and logind goes on as before.
//! - **The lid** comes from UPower. As logind does, it is left alone while another monitor is
//!   connected.
//!
//! On the lock screen the button can sleep, but it opens no menu.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use futures::future::BoxFuture;
use futures::stream::BoxStream;
use futures::{FutureExt, StreamExt};
use hecate_ipc::{Bind, Event, Output, Payload, Request};
use tokio::sync::{mpsc, watch};
use zbus::zvariant::OwnedFd;

use super::{DEST, MANAGER, PATH, block};
use crate::config::Config;
use crate::ipc::{Call, compositor};
use crate::panels::lock::sleep;
use crate::services::hub::{self, Backoff, Handle, bus};
use crate::services::upower::UPower;
use crate::services::{dbus, idle};

/// The signal hecate's `XF86PowerOff` bind sends.
pub const SIGNAL: &str = "power-button";

/// A press this soon after waking up is the one that woke the machine.
const AFTER_WAKE: Duration = Duration::from_secs(3);

/// How long UPower may be away before the lid goes back to logind. A restart is shorter, and
/// letting go of a closed lid in the middle of one could put the machine to sleep.
const UPOWER_AWAY: Duration = Duration::from_secs(20);

/// What the power button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    System,
    Menu,
    Sleep,
    Nothing,
}

impl Button {
    /// Anything unknown is logind's.
    pub fn from_config(s: &str) -> Button {
        match s {
            "menu" => Button::Menu,
            "sleep" => Button::Sleep,
            "nothing" => Button::Nothing,
            _ => Button::System,
        }
    }
}

/// What closing the lid does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lid {
    System,
    Lock,
    Nothing,
}

impl Lid {
    pub fn from_config(s: &str) -> Lid {
        match s {
            "lock" => Lid::Lock,
            "nothing" => Lid::Nothing,
            _ => Lid::System,
        }
    }
}

/// What the shell handles now in logind's place.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Held {
    pub button: bool,
    pub lid: bool,
}

/// What a watch shares with the rest of the shell.
struct Shared {
    held: watch::Sender<Held>,
    /// Where [`event`] sends. `None` while no watch runs.
    news: watch::Sender<Option<mpsc::UnboundedSender<News>>>,
}

impl Shared {
    fn new() -> Self {
        Self {
            held: watch::channel(Held::default()).0,
            news: watch::channel(None).0,
        }
    }

    fn event(&self, event: &Event) {
        let what = match event {
            Event::Signal { name } if name == SIGNAL => News::Pressed,
            // the first LockChanged opens every event stream, a restarted hecate's too
            Event::ConfigReloaded { .. } | Event::LockChanged { .. } => News::Binds,
            Event::OutputsChanged { .. } => News::Outputs,
            _ => return,
        };
        if let Some(tx) = &*self.news.borrow() {
            let _ = tx.send(what);
        }
    }
}

/// The shell's own. A test makes one for itself, since the idle service's tests start the
/// real watch in the same process.
fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(Shared::new)
}

/// [`Held`] now and whenever it changes.
pub fn held() -> BoxStream<'static, Held> {
    futures::stream::unfold((shared().held.subscribe(), true), |(mut rx, first)| async move {
        if !first {
            rx.changed().await.ok()?;
        }
        let now = *rx.borrow_and_update();
        Some((now, (rx, false)))
    })
    .boxed()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum News {
    Pressed,
    /// The binds may have changed.
    Binds,
    /// A monitor came or went.
    Outputs,
}

/// A hecate event, from the idle panel.
pub fn event(event: &Event) {
    shared().event(event);
}

/// What to do about a press. `None`: nothing.
fn on_press(button: Button, locked: bool, woke: Option<Duration>) -> Option<Button> {
    if woke.is_some_and(|ago| ago < AFTER_WAKE) {
        return None;
    }
    match button {
        // logind has it
        Button::System | Button::Nothing => None,
        Button::Menu if locked => None,
        b => Some(b),
    }
}

/// Whether some bind's action sends [`SIGNAL`], wherever in the bind it is.
fn sends_signal(action: &serde_json::Value) -> bool {
    match action {
        serde_json::Value::Object(o) => o
            .iter()
            .any(|(k, v)| (k == "signal" && v == SIGNAL) || sends_signal(v)),
        _ => false,
    }
}

/// The bind that reports the button: that key alone, sending [`SIGNAL`].
fn reports_button(bind: &Bind) -> bool {
    bind.key.eq_ignore_ascii_case("XF86PowerOff") && sends_signal(&bind.action)
}

/// Whether hecate has the bind that reports the button.
fn bound() -> BoxFuture<'static, bool> {
    async {
        match compositor::request(Request::Binds).await {
            Ok(Payload::Binds(binds)) => binds.iter().any(reports_button),
            _ => false,
        }
    }
    .boxed()
}

/// The laptop's own screen, by its connector.
fn internal(connector: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|p| connector.starts_with(p))
}

/// Another monitor is connected, so a closed lid isn't the end of the session.
fn docked<'a>(outputs: impl IntoIterator<Item = &'a Output>) -> bool {
    outputs
        .into_iter()
        .any(|o| !internal(&o.name) && o.virtual_info.is_none())
}

fn press(button: Button, config: &Config) {
    match button {
        Button::Menu => {
            hub::runtime().spawn_blocking(|| {
                crate::ipc::client::msg(Call::new("session", "open", &[]));
            });
        }
        Button::Sleep => sleep::suspend(sleep::Verb::Suspend, sleep::lock_before_sleep(config)),
        Button::System | Button::Nothing => {}
    }
}

/// The lid as `power.lid = "lock"` sees it.
#[derive(Debug, Default)]
struct Shut {
    /// `None` until UPower has said so once: the first reading is where it stands, no closing.
    closed: Option<bool>,
    /// The closed lid was left alone for another monitor.
    left_alone: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LidStep {
    Close,
    Open,
}

impl Shut {
    /// UPower says how the lid is.
    fn lid(&mut self, closed: bool, docked: bool) -> Option<LidStep> {
        let before = self.closed.replace(closed);
        if before == Some(closed) {
            return None;
        }
        self.left_alone = closed && docked;
        before?;
        match closed {
            true if docked => None,
            true => Some(LidStep::Close),
            false => Some(LidStep::Open),
        }
    }

    /// A monitor came or went. Once the last one is unplugged, a lid that was left alone counts
    /// as closed now.
    fn outputs(&mut self, docked: bool) -> Option<LidStep> {
        if self.closed != Some(true) {
            return None;
        }
        let go = self.left_alone && !docked;
        self.left_alone = docked;
        go.then_some(LidStep::Close)
    }
}

/// Whether another monitor is connected. Not knowing counts as no: better locked than not.
async fn docked_now() -> bool {
    match compositor::request(Request::Outputs).await {
        Ok(Payload::Outputs(outputs)) => docked(outputs.values()),
        _ => false,
    }
}

/// Lock, then turn the screen off under the lid. `closed` is the lid as it is by then: opened
/// in the meantime, the screen stays on.
async fn close_lid(closed: watch::Receiver<bool>) {
    tracing::info!("lid: closed, locking");
    if !idle::locked() {
        let _ = tokio::task::spawn_blocking(|| {
            crate::ipc::client::msg(Call::new("lock", "activate", &[]));
        })
        .await;
        if !idle::wait_locked(sleep::LOCK_WAIT).await {
            tracing::warn!("lid: the screen didn't lock");
            let _ = crate::services::notify::send(
                "hecate",
                "Not locked",
                "The lid was closed, but the screen didn't lock.",
                false,
                true,
            )
            .await;
            return;
        }
    }
    if !*closed.borrow() {
        return;
    }
    if let Err(e) = compositor::action(serde_json::json!("power_off_outputs")).await {
        tracing::warn!("lid: screens off: {e}");
    }
    // opened while that was on its way: it may have come after the opening's screens on
    if !*closed.borrow() {
        open_lid().await;
    }
}

/// Opening the lid is no input, so the screen needs telling.
async fn open_lid() {
    if let Err(e) = compositor::action(serde_json::json!("power_on_outputs")).await {
        tracing::warn!("lid: screens on: {e}");
    }
}

/// Bring one inhibitor in line: taken when wanted, closed when not.
async fn hold(
    conn: &zbus::Connection,
    logind: &str,
    slot: &mut Option<OwnedFd>,
    want: bool,
    (what, why): (&str, &str),
) {
    if !want {
        *slot = None;
    } else if slot.is_none() {
        match block(conn, logind, what, why).await {
            Ok(fd) => *slot = Some(fd),
            Err(e) => tracing::warn!("login: {what}: {e}"),
        }
    }
}

/// Runs while the idle service does.
pub async fn run(config: watch::Receiver<Arc<Config>>) {
    let mut backoff = Backoff::default();
    loop {
        backoff.started();
        if let Err(e) = serve(config.clone(), DEST, bound, shared()).await {
            tracing::debug!("login: buttons: {e}");
        }
        backoff.wait().await;
    }
}

/// A watch's place in [`Shared`], left when the watch ends.
struct Place {
    shared: &'static Shared,
    news: mpsc::UnboundedSender<News>,
}

impl Place {
    fn take(shared: &'static Shared, news: mpsc::UnboundedSender<News>) -> Self {
        shared.news.send_replace(Some(news.clone()));
        Self { shared, news }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.shared.news.send_if_modified(|news| {
            // an aborted watch ends a moment later, and the next one may have the place by then
            let mine = news.as_ref().is_some_and(|n| n.same_channel(&self.news));
            if mine {
                // in here, so that a next one can't come between
                self.shared.held.send_replace(Held::default());
                *news = None;
            }
            mine
        });
    }
}

/// `logind`, `bound` and `shared` are the real ones but for the test.
async fn serve(
    mut config: watch::Receiver<Arc<Config>>,
    logind: &'static str,
    bound: fn() -> BoxFuture<'static, bool>,
    shared: &'static Shared,
) -> zbus::Result<()> {
    let conn = bus::system().await?;
    let (tx, mut events) = mpsc::unbounded_channel();
    let _place = Place::take(shared, tx);
    let mut owner = dbus::owner_changes(&conn, logind).await?;
    let mut sleeps = dbus::signals_from(&conn, logind, PATH, MANAGER, "PrepareForSleep").await?;
    let upower = Handle::<UPower>::get();
    let mut power = upower.changes().boxed();
    let mut lid_present = false;
    let mut shut = Shut::default();
    let closed = watch::Sender::new(false);
    let mut upower_gone: Option<tokio::time::Instant> = None;
    let mut bound_now = bound().await;
    let mut woke: Option<Instant> = None;
    let (mut button_fd, mut lid_fd) = (None, None);
    loop {
        let now = config.borrow_and_update().clone();
        let button = Button::from_config(&now.power.button);
        let lid = Lid::from_config(&now.power.lid);
        hold(
            &conn,
            logind,
            &mut button_fd,
            button != Button::System && bound_now,
            ("handle-power-key", "The shell handles the power button"),
        )
        .await;
        hold(
            &conn,
            logind,
            &mut lid_fd,
            lid != Lid::System && lid_present,
            ("handle-lid-switch", "The shell handles the lid"),
        )
        .await;
        let held = Held {
            button: button_fd.is_some(),
            lid: lid_fd.is_some(),
        };
        shared
            .held
            .send_if_modified(|h| std::mem::replace(h, held) != held);

        let mut step = None;
        tokio::select! {
            changed = config.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
            }
            Some(what) = events.recv() => match what {
                News::Binds => bound_now = bound().await,
                News::Outputs => {
                    // nothing to ask hecate about while the lid is open
                    if shut.closed == Some(true) {
                        step = shut.outputs(docked_now().await);
                    }
                }
                News::Pressed => {
                    // without the inhibitor logind acts on it
                    if held.button
                        && let Some(b) = on_press(button, idle::locked(), woke.map(|t| t.elapsed()))
                    {
                        tracing::info!("power button: {b:?}");
                        press(b, &now);
                    }
                }
            },
            Some(state) = power.next() => {
                if state.status.is_ready() {
                    upower_gone = None;
                    lid_present = state.lid_present;
                    closed.send_replace(state.lid_closed);
                    let docked = state.lid_closed && shut.closed != Some(true) && docked_now().await;
                    step = shut.lid(state.lid_closed, docked);
                } else if upower_gone.is_none() {
                    upower_gone = Some(tokio::time::Instant::now());
                }
            }
            () = async {
                match upower_gone {
                    Some(at) if lid_present => tokio::time::sleep_until(at + UPOWER_AWAY).await,
                    _ => std::future::pending().await,
                }
            } => lid_present = false,
            Some(m) = sleeps.next() => {
                if m.body().deserialize::<bool>().is_ok_and(|start| !start) {
                    woke = Some(Instant::now());
                }
            }
            Some(_) = owner.next() => {
                // a new logind may not know the old one's inhibitors
                button_fd = None;
                lid_fd = None;
            }
        }
        match step {
            Some(step) if held.lid && lid == Lid::Lock => {
                hub::runtime().spawn(match step {
                    LidStep::Close => close_lid(closed.subscribe()).boxed(),
                    LidStep::Open => open_lid().boxed(),
                });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
