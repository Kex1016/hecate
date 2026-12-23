//! System updates waiting, for the bar's count (the check half of `services/Updates.qml`).
//!
//! On CakeOS (`/etc/cakeos/flake.nix` and `update-cakeos`), the updates are the upstream
//! commits not installed yet (`update-cakeos check --json`); on Arch, `checkupdates` plus the
//! AUR helper's list. It checks 15 s after the start on CakeOS (60 s on Arch) and once
//! NetworkManager says the network is up, then every `updates.checkInterval` minutes, while
//! `updates.enableCheck` is on. A check that fails is tried again sooner. The updater window
//! reports its own checks here, so the count follows an update that was just applied.

use std::future::Future;
use std::time::Duration;

use futures::StreamExt;
use zbus::Connection;

use crate::config::Config;
use crate::panels::updater::{self, Status};
use crate::services::hub::{Io, Service, bus};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// There is a way to check on this machine.
    pub available: bool,
    /// The way is `update-cakeos` (else Arch's `checkupdates`).
    pub cakeos: bool,
    /// Updates waiting: commits on CakeOS (an unknown installed version counts as one,
    /// updating records it), packages on Arch.
    pub count: i64,
    /// The last CakeOS check.
    pub status: Option<Status>,
}

#[derive(Debug)]
pub enum Command {
    /// Check now.
    Refresh,
    /// A check the updater window ran.
    Report(Status),
}

/// How this machine checks.
#[derive(Debug, Clone, PartialEq)]
enum Way {
    CakeOS(String),
    Arch,
}

pub struct Updates;

impl Service for Updates {
    const NAME: &'static str = "updates";
    type State = State;
    type Command = Command;

    async fn run(io: Io<Self>) {
        serve(io, Real).await;
    }
}

/// What the service asks of the machine; the tests stand in for it.
trait Machine: Send + Sync + 'static {
    fn probe(&self) -> impl Future<Output = Option<Way>> + Send;
    /// Returns once the network is up, or when there is no telling.
    fn online(&self) -> impl Future<Output = ()> + Send;
    fn check(&self, way: &Way) -> impl Future<Output = Checked> + Send;
}

/// What one check found.
enum Checked {
    CakeOS(Status),
    /// How many packages wait; `None` when that couldn't be read.
    Arch(Option<i64>),
}

struct Real;

/// A network that stays down holds a due check back this long, and no longer.
const NETWORK_WAIT: Duration = Duration::from_secs(120);
const NETWORK_MANAGER: &str = "org.freedesktop.NetworkManager";

impl Machine for Real {
    async fn probe(&self) -> Option<Way> {
        probe().await
    }

    async fn online(&self) {
        let Ok(bus) = bus::system().await else { return };
        let _ = tokio::time::timeout(NETWORK_WAIT, network_up(&bus, NETWORK_MANAGER)).await;
    }

    async fn check(&self, way: &Way) -> Checked {
        match way {
            Way::CakeOS(tool) => {
                Checked::CakeOS(Status::parse(updater::check(tool.clone()).await.as_deref()))
            }
            Way::Arch => {
                let out = crate::panels::quick::support::out(ARCH.into()).await;
                Checked::Arch(out.and_then(|o| o.trim().parse::<i64>().ok()))
            }
        }
    }
}

/// Wait until NetworkManager (`name` on `bus`) says it has a full connection. At once where
/// it isn't there to ask.
async fn network_up(bus: &Connection, name: &str) {
    /// `NM_STATE_CONNECTED_GLOBAL`.
    const CONNECTED: u32 = 70;
    let proxy = zbus::Proxy::new(
        bus,
        name.to_owned(),
        "/org/freedesktop/NetworkManager",
        NETWORK_MANAGER,
    )
    .await;
    let Ok(proxy) = proxy else { return };
    let mut changes = proxy.receive_property_changed::<u32>("State").await;
    while proxy
        .get_property::<u32>("State")
        .await
        .is_ok_and(|s| s < CONNECTED)
    {
        if changes.next().await.is_none() {
            return;
        }
    }
}

/// How long after a failed check, the `failures`th in a row, to try again: 30 s, doubling,
/// never longer than the usual interval.
fn retry_after(failures: u32, every: Duration) -> Duration {
    Duration::from_secs(30 << failures.saturating_sub(1).min(16)).min(every)
}

async fn serve<M: Machine>(mut io: Io<Updates>, machine: M) {
    let mut way: Option<Way> = None;
    // Whether the next check is the first since the start (or since being switched on).
    let mut first = true;
    let mut failures = 0u32;
    'start: loop {
        let config: std::sync::Arc<Config> = io.config.borrow_and_update().clone();
        if !config.updates.enable_check {
            io.state.set(State::default());
            (way, first, failures) = (None, true, 0);
            if io.config.changed().await.is_err() {
                return;
            }
            continue;
        }
        if way.is_none() {
            way = machine.probe().await;
            io.state.modify(|s| {
                s.available = way.is_some();
                s.cakeos = matches!(way, Some(Way::CakeOS(_)));
            });
        }
        let Some(found) = &way else {
            // nothing to check with; a config change looks again
            if io.config.changed().await.is_err() {
                return;
            }
            continue;
        };

        // A check is due. The first one holds off a little, and any one waits for the
        // network. A config change doesn't cut that short; "check now" does.
        let hold = match found {
            _ if !first => Duration::ZERO,
            Way::CakeOS(_) => Duration::from_secs(15),
            Way::Arch => Duration::from_secs(60),
        };
        first = false;
        let ready = async {
            tokio::time::sleep(hold).await;
            machine.online().await;
        };
        tokio::pin!(ready);
        loop {
            tokio::select! {
                _ = &mut ready => break,
                c = io.commands.recv() => match c {
                    None => return,
                    Some(Command::Refresh) => break,
                    Some(Command::Report(status)) => report(&io, status),
                },
                ch = io.config.changed() => {
                    if ch.is_err() { return }
                    if !io.config.borrow().updates.enable_check {
                        continue 'start;
                    }
                }
            }
        }

        let ok = match machine.check(found).await {
            Checked::CakeOS(status) => {
                let ok = status.error.is_none();
                report(&io, status);
                ok
            }
            Checked::Arch(count) => {
                if let Some(n) = count {
                    io.state.modify(|s| s.count = n);
                }
                count.is_some()
            }
        };
        // read again: the interval may have changed during the waits above
        let config = io.config.borrow_and_update().clone();
        let every = Duration::from_secs(config.updates.check_interval.max(1) as u64 * 60);
        failures = if ok { 0 } else { failures.saturating_add(1) };
        let pause = if ok { every } else { retry_after(failures, every) };
        let wait = tokio::time::sleep(pause);
        tokio::pin!(wait);
        loop {
            tokio::select! {
                _ = &mut wait => break,
                c = io.commands.recv() => match c {
                    None => return,
                    Some(Command::Refresh) => break,
                    Some(Command::Report(status)) => {
                        // the updater window got through: no retry is owed any more
                        if status.error.is_none() && failures > 0 {
                            failures = 0;
                            wait.as_mut().reset(tokio::time::Instant::now() + every);
                        }
                        report(&io, status);
                    }
                },
                ch = io.config.changed() => {
                    if ch.is_err() { return }
                    // a new interval or the check switched off
                    let now = io.config.borrow().clone();
                    if !now.updates.enable_check
                        || now.updates.check_interval != config.updates.check_interval
                    {
                        break;
                    }
                }
            }
        }
    }
}

async fn probe() -> Option<Way> {
    if let Some(tool) = updater::probe().await {
        return Some(Way::CakeOS(tool));
    }
    crate::panels::quick::support::ok("command -v checkupdates >/dev/null".into())
        .await
        .then_some(Way::Arch)
}

fn report(io: &Io<Updates>, status: Status) {
    io.state.modify(|s| fold(s, status));
}

/// A CakeOS check folded into the state, as `Updates.qml` did: an error keeps the count.
fn fold(s: &mut State, status: Status) {
    if status.error.is_none() {
        s.count = status.behind.unwrap_or(1);
    }
    s.status = Some(status);
}

/// Arch: repository updates plus the AUR helper's.
const ARCH: &str = "pacman=$(checkupdates 2>/dev/null | wc -l); aur=$(yay -Qua 2>/dev/null | wc -l || paru -Qua 2>/dev/null | wc -l || echo 0); echo $((pacman + aur))";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_sets_the_count_and_an_error_keeps_it() {
        let mut s = State::default();
        fold(
            &mut s,
            Status::parse(Some(r#"{"behind":3,"commits":[{"sha":"abc","subject":"x"}]}"#)),
        );
        assert_eq!(s.count, 3);
        fold(&mut s, Status::parse(Some(r#"{"error":"offline"}"#)));
        assert_eq!(s.count, 3, "an error keeps the last count");
        assert!(s.status.as_ref().is_some_and(|st| st.error.is_some()));
        // an unknown installed version counts as one: updating records it
        fold(&mut s, Status::parse(Some(r#"{"behind":null,"commits":[]}"#)));
        assert_eq!(s.count, 1);
        fold(&mut s, Status::parse(Some(r#"{"behind":0,"commits":[]}"#)));
        assert_eq!(s.count, 0);
    }

    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use tokio::sync::{Notify, mpsc, watch};
    use tokio::time::Instant;

    use crate::services::hub::Publisher;

    /// A machine that answers from a list and notes when it was asked.
    #[derive(Clone)]
    struct Fake {
        started: Instant,
        /// Seconds after the start of every check.
        checks: Arc<Mutex<Vec<u64>>>,
        /// Whether the next checks fail, in order; then they succeed.
        failing: Arc<Mutex<u32>>,
        down: Arc<AtomicBool>,
        up: Arc<Notify>,
    }

    impl Fake {
        fn new() -> Fake {
            Fake {
                started: Instant::now(),
                checks: Default::default(),
                failing: Default::default(),
                down: Default::default(),
                up: Default::default(),
            }
        }

        fn checks(&self) -> Vec<u64> {
            self.checks.lock().unwrap().clone()
        }
    }

    impl Machine for Fake {
        async fn probe(&self) -> Option<Way> {
            Some(Way::CakeOS("update-cakeos".into()))
        }

        async fn online(&self) {
            if self.down.load(Ordering::SeqCst) {
                self.up.notified().await;
            }
        }

        async fn check(&self, _: &Way) -> Checked {
            self.checks.lock().unwrap().push(self.started.elapsed().as_secs());
            let mut failing = self.failing.lock().unwrap();
            if *failing > 0 {
                *failing -= 1;
                return Checked::CakeOS(Status::parse(Some(r#"{"error":"offline"}"#)));
            }
            Checked::CakeOS(Status::parse(Some(r#"{"behind":2,"commits":[]}"#)))
        }
    }

    struct Running {
        config: watch::Sender<Arc<Config>>,
        commands: mpsc::UnboundedSender<Command>,
        state: watch::Receiver<Arc<State>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for Running {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    fn start(machine: Fake) -> Running {
        let (state_tx, state) = watch::channel(Arc::new(State::default()));
        let (commands, commands_rx) = mpsc::unbounded_channel();
        let (config, config_rx) = watch::channel(Arc::new(Config::default()));
        let io = Io {
            state: Publisher::new(state_tx),
            commands: commands_rx,
            config: config_rx,
        };
        Running {
            config,
            commands,
            state,
            task: tokio::spawn(serve(io, machine)),
        }
    }

    async fn secs(n: u64) {
        tokio::time::sleep(Duration::from_secs(n)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_config_change_does_not_cut_the_first_wait() {
        let fake = Fake::new();
        let running = start(fake.clone());
        secs(1).await;
        let mut changed = Config::default();
        changed.updates.advise_update_threshold += 1;
        running.config.send(Arc::new(changed)).unwrap();
        secs(9).await;
        assert_eq!(fake.checks(), [] as [u64; 0]);
        secs(10).await;
        assert_eq!(fake.checks(), [15]);
        assert_eq!(running.state.borrow().count, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_check_waits_for_the_network() {
        let fake = Fake::new();
        fake.down.store(true, Ordering::SeqCst);
        let _running = start(fake.clone());
        secs(60).await;
        assert_eq!(fake.checks(), [] as [u64; 0]);
        fake.down.store(false, Ordering::SeqCst);
        fake.up.notify_one();
        secs(1).await;
        assert_eq!(fake.checks(), [60]);
    }

    #[tokio::test(start_paused = true)]
    async fn check_now_does_not_wait() {
        let fake = Fake::new();
        fake.down.store(true, Ordering::SeqCst);
        let running = start(fake.clone());
        secs(2).await;
        running.commands.send(Command::Refresh).unwrap();
        secs(1).await;
        assert_eq!(fake.checks(), [2]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_check_is_tried_again_soon() {
        let fake = Fake::new();
        *fake.failing.lock().unwrap() = 2;
        let _running = start(fake.clone());
        // 15 s, then 30 s and 60 s after the failures, then the usual two hours
        secs(15 + 30 + 60 + 7200 + 5).await;
        assert_eq!(fake.checks(), [15, 45, 105, 7305]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_interval_set_while_waiting_counts_for_the_next_check() {
        let fake = Fake::new();
        fake.down.store(true, Ordering::SeqCst);
        let running = start(fake.clone());
        secs(20).await;
        let mut changed = Config::default();
        changed.updates.check_interval = 10;
        running.config.send(Arc::new(changed)).unwrap();
        secs(1).await;
        fake.down.store(false, Ordering::SeqCst);
        fake.up.notify_one();
        secs(605).await;
        assert_eq!(fake.checks(), [21, 621]);
    }

    #[test]
    fn retries_back_off_up_to_the_interval() {
        let every = Duration::from_secs(600);
        let after = |n| retry_after(n, every).as_secs();
        assert_eq!(
            [after(1), after(2), after(3), after(4), after(5)],
            [30, 60, 120, 240, 480]
        );
        assert_eq!((after(6), after(1000)), (600, 600));
    }

    struct FakeNm(u32);

    #[zbus::interface(name = "org.freedesktop.NetworkManager")]
    impl FakeNm {
        #[zbus(property)]
        fn state(&self) -> u32 {
            self.0
        }
    }

    #[tokio::test]
    async fn the_network_is_up_when_network_manager_says_so() {
        let Some(test) = crate::services::testing::bus() else {
            return;
        };
        // a name of its own: the network service's test owns NetworkManager's on this bus
        const NAME: &str = "org.hecate.test.UpdatesNetworkManager";
        let soon = Duration::from_millis(500);
        let client = Connection::session().await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), network_up(&client, NAME))
            .await
            .expect("no NetworkManager is nothing to wait for");

        let server = zbus::connection::Builder::address(test.address.as_str())
            .unwrap()
            .serve_at("/org/freedesktop/NetworkManager", FakeNm(20))
            .unwrap()
            .name(NAME)
            .unwrap()
            .build()
            .await
            .unwrap();
        let up = network_up(&client, NAME);
        tokio::pin!(up);
        assert!(tokio::time::timeout(soon, &mut up).await.is_err(), "disconnected");
        let nm = server
            .object_server()
            .interface::<_, FakeNm>("/org/freedesktop/NetworkManager")
            .await
            .unwrap();
        nm.get_mut().await.0 = 70;
        nm.get().await.state_changed(nm.signal_emitter()).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), up)
            .await
            .expect("connected");
    }
}
