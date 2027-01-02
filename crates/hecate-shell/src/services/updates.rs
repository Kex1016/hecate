//! System updates waiting, from every source this machine has.
//!
//! On CakeOS (`/etc/cakeos/flake.nix` and `update-cakeos`), the system's updates are the
//! upstream commits not installed yet (`update-cakeos check --json`); on Arch, `checkupdates`
//! plus the AUR helper's list. Flatpak apps and device firmware are asked for where `flatpak`
//! and `fwupdmgr` are there ([`flatpak`], [`fwupd`]). It checks 15 s after the start (60 s on
//! Arch) and once NetworkManager says the network is up, then every `updates.checkInterval`
//! minutes, while `updates.enableCheck` is on; "check now" works either way. A check that
//! fails is tried again sooner, and keeps the last real answer.

pub mod flatpak;
pub mod fwupd;
pub mod notice;
pub mod run;
pub mod text;

use std::future::Future;
use std::time::Duration;

use futures::StreamExt;
use zbus::Connection;

use crate::config::Config;
use crate::panels::quick::support::now_ms;
use crate::panels::updater::{self, Status};
use crate::services::hub::{Io, Service, bus};

/// One source of updates: what the last check that worked found, and why the last one didn't.
#[derive(Debug, Clone, PartialEq)]
pub struct Source<T> {
    pub found: Option<T>,
    /// When `found` was read, unix seconds.
    pub at: i64,
    pub error: Option<String>,
}

impl<T> Default for Source<T> {
    fn default() -> Source<T> {
        Source {
            found: None,
            at: 0,
            error: None,
        }
    }
}

impl<T> Source<T> {
    /// Whether this machine has it: a source that isn't part of the install has no row.
    pub fn present(&self) -> bool {
        self.found.is_some() || self.error.is_some()
    }

    fn take(&mut self, answer: Result<Option<T>, String>) {
        match answer {
            Ok(Some(found)) => {
                *self = Source {
                    found: Some(found),
                    at: now_ms() / 1000,
                    error: None,
                }
            }
            Ok(None) => *self = Source::default(),
            Err(e) => self.error = Some(e),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// Something on this machine can be checked.
    pub available: bool,
    /// The system is checked with `update-cakeos`, found here (else empty).
    pub tool: String,
    /// Updates waiting in all sources: commits (an unknown installed version counts as one,
    /// updating records it), packages, apps and runtimes, devices.
    pub count: i64,
    pub system: Source<Status>,
    /// Arch's packages.
    pub packages: Source<i64>,
    pub flatpak: Source<flatpak::Report>,
    pub firmware: Source<fwupd::Report>,
    pub checking: bool,
    /// When the last check ended, unix seconds.
    pub checked: i64,
    /// When a failed check is tried again.
    pub retry_at: Option<i64>,
    /// How far an install the updater runs has got, 0 to 1.
    pub installing: Option<f32>,
}

impl State {
    pub fn cakeos(&self) -> bool {
        !self.tool.is_empty()
    }

    /// The last check of some source failed.
    pub fn failed(&self) -> bool {
        self.system.error.is_some()
            || self.packages.error.is_some()
            || self.flatpak.error.is_some()
            || self.firmware.error.is_some()
    }

    /// Commits waiting.
    pub fn commits(&self) -> i64 {
        self.system.found.as_ref().map_or(0, |s| s.behind.unwrap_or(1))
    }

    pub fn apps(&self) -> i64 {
        self.flatpak.found.as_ref().map_or(0, |r| r.apps.len() as i64)
    }

    pub fn devices(&self) -> i64 {
        self.firmware
            .found
            .as_ref()
            .map_or(0, |r| r.waiting().count() as i64)
    }

    fn recount(&mut self) {
        self.count = self.commits() + self.packages.found.unwrap_or(0) + self.apps() + self.devices();
        self.available |= self.flatpak.present() || self.firmware.present();
    }
}

#[derive(Debug)]
pub enum Command {
    /// Someone asked: check now, with a new firmware list.
    Refresh,
    /// Look again, after an install.
    Check,
    /// How far the updater's install has got.
    Installing(Option<f32>),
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
    fn flatpak(&self) -> impl Future<Output = Result<Option<flatpak::Report>, String>> + Send;
    /// `refresh`: fetch a new list first.
    fn firmware(&self, refresh: bool) -> impl Future<Output = Result<Option<fwupd::Report>, String>> + Send;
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
                let out = crate::panels::quick::support::out_within(ARCH.into(), ARCH_LIMIT).await;
                Checked::Arch(out.and_then(|o| o.trim().parse::<i64>().ok()))
            }
        }
    }

    async fn flatpak(&self) -> Result<Option<flatpak::Report>, String> {
        flatpak::check().await
    }

    async fn firmware(&self, refresh: bool) -> Result<Option<fwupd::Report>, String> {
        if refresh {
            fwupd::refresh().await;
        }
        fwupd::check().await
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

/// Ask every source at once; each shows as soon as it answers. Whether all of them did.
async fn check_all<M: Machine>(io: &Io<Updates>, machine: &M, way: Option<&Way>, refresh: bool) -> bool {
    io.state.modify(|s| s.checking = true);
    let system = async {
        let Some(way) = way else { return };
        match machine.check(way).await {
            Checked::CakeOS(status) => io.state.modify(|s| fold(s, status)),
            Checked::Arch(count) => io.state.modify(|s| {
                s.packages.take(
                    count
                        .map(Some)
                        .ok_or_else(|| "couldn't read the package list".into()),
                );
                s.recount();
            }),
        }
    };
    let apps = async {
        let found = machine.flatpak().await;
        io.state.modify(|s| {
            s.flatpak.take(found);
            s.recount();
        });
    };
    let firmware = async {
        let found = machine.firmware(refresh).await;
        io.state.modify(|s| {
            s.firmware.take(found);
            s.recount();
        });
    };
    futures::join!(system, apps, firmware);
    io.state.modify(|s| {
        s.checking = false;
        s.checked = now_ms() / 1000;
        !s.failed()
    })
}

async fn look_up<M: Machine>(io: &Io<Updates>, machine: &M, way: &mut Option<Way>) {
    if way.is_none() {
        *way = machine.probe().await;
        io.state.modify(|s| {
            s.available |= way.is_some();
            if let Some(Way::CakeOS(tool)) = way {
                s.tool = tool.clone();
            }
        });
    }
}

async fn serve<M: Machine>(mut io: Io<Updates>, machine: M) {
    let mut way: Option<Way> = None;
    // Whether the next check is the first since the start (or since being switched on).
    let mut first = true;
    let mut failures = 0u32;
    // Whether checking was on the last time round.
    let mut on = true;
    'start: loop {
        let config: std::sync::Arc<Config> = io.config.borrow_and_update().clone();
        if !config.updates.enable_check {
            if on {
                io.state.modify(|s| {
                    *s = State {
                        installing: s.installing,
                        ..State::default()
                    }
                });
                (way, first, failures, on) = (None, true, 0, false);
            }
            // only what is asked for by hand
            tokio::select! {
                c = io.commands.recv() => match c {
                    None => return,
                    Some(Command::Installing(at)) => io.state.modify(|s| s.installing = at),
                    Some(c) => {
                        look_up(&io, &machine, &mut way).await;
                        check_all(&io, &machine, way.as_ref(), matches!(c, Command::Refresh)).await;
                    }
                },
                ch = io.config.changed() => if ch.is_err() { return },
            }
            continue;
        }
        on = true;
        look_up(&io, &machine, &mut way).await;

        // A check is due. The first one holds off a little, and any one waits for the
        // network. A config change doesn't cut that short; "check now" does.
        let hold = match way {
            _ if !first => Duration::ZERO,
            Some(Way::Arch) => Duration::from_secs(60),
            _ => Duration::from_secs(15),
        };
        first = false;
        let mut refresh = false;
        {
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
                        Some(Command::Refresh) => { refresh = true; break }
                        Some(Command::Check) => break,
                        Some(Command::Installing(at)) => io.state.modify(|s| s.installing = at),
                    },
                    ch = io.config.changed() => {
                        if ch.is_err() { return }
                        if !io.config.borrow().updates.enable_check {
                            continue 'start;
                        }
                    }
                }
            }
        }

        // what was asked for while waiting is answered by the check after it
        'check: loop {
            let ok = check_all(&io, &machine, way.as_ref(), std::mem::take(&mut refresh)).await;
            // read again: the interval may have changed during the waits above
            let config = io.config.borrow_and_update().clone();
            let every = Duration::from_secs(config.updates.check_interval.max(1) as u64 * 60);
            failures = if ok { 0 } else { failures.saturating_add(1) };
            let pause = if ok { every } else { retry_after(failures, every) };
            io.state
                .modify(|s| s.retry_at = (!ok).then(|| s.checked + pause.as_secs() as i64));
            let wait = tokio::time::sleep(pause);
            tokio::pin!(wait);
            loop {
                tokio::select! {
                    _ = &mut wait => break 'check,
                    c = io.commands.recv() => match c {
                        None => return,
                        Some(Command::Refresh) => { refresh = true; continue 'check }
                        Some(Command::Check) => continue 'check,
                        Some(Command::Installing(at)) => io.state.modify(|s| s.installing = at),
                    },
                    ch = io.config.changed() => {
                        if ch.is_err() { return }
                        // a new interval or the check switched off
                        let now = io.config.borrow().clone();
                        if !now.updates.enable_check
                            || now.updates.check_interval != config.updates.check_interval
                        {
                            break 'check;
                        }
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

/// A CakeOS check folded into the state: an error keeps the last answer and its count.
fn fold(s: &mut State, status: Status) {
    s.system.take(match status.error.clone() {
        Some(e) => Err(e),
        None => Ok(Some(status)),
    });
    s.recount();
}

/// It fetches the package lists.
const ARCH_LIMIT: Duration = Duration::from_secs(5 * 60);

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
        assert!(s.failed() && s.system.error.is_some());
        assert_eq!(s.system.found.as_ref().and_then(|st| st.behind), Some(3));
        // an unknown installed version counts as one: updating records it
        fold(&mut s, Status::parse(Some(r#"{"behind":null,"commits":[]}"#)));
        assert_eq!(s.count, 1);
        fold(&mut s, Status::parse(Some(r#"{"behind":0,"commits":[]}"#)));
        assert_eq!(s.count, 0);
    }

    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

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
        apps: Arc<Mutex<Option<flatpak::Report>>>,
        refreshed: Arc<AtomicU32>,
    }

    impl Fake {
        fn new() -> Fake {
            Fake {
                started: Instant::now(),
                checks: Default::default(),
                failing: Default::default(),
                down: Default::default(),
                up: Default::default(),
                apps: Default::default(),
                refreshed: Default::default(),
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

        async fn flatpak(&self) -> Result<Option<flatpak::Report>, String> {
            Ok(self.apps.lock().unwrap().clone())
        }

        async fn firmware(&self, refresh: bool) -> Result<Option<fwupd::Report>, String> {
            if refresh {
                self.refreshed.fetch_add(1, Ordering::SeqCst);
            }
            Ok(None)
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

    #[tokio::test(start_paused = true)]
    async fn every_source_adds_to_the_count() {
        let fake = Fake::new();
        let app = flatpak::App {
            id: "org.example.App".into(),
            name: "App".into(),
            from: "1".into(),
            to: "2".into(),
            branch: "stable".into(),
            origin: "flathub".into(),
            reference: "app/org.example.App/x86_64/stable".into(),
            inst: flatpak::Inst::User,
            runtime: false,
            size: 0,
            running: false,
            more: Vec::new(),
            moved: None,
        };
        *fake.apps.lock().unwrap() = Some(flatpak::Report {
            apps: vec![app],
            installed: 1,
            silent: Vec::new(),
        });
        let running = start(fake.clone());
        secs(20).await;
        let state = running.state.borrow().clone();
        assert_eq!((state.count, state.commits(), state.apps()), (3, 2, 1));
        assert!(!state.firmware.present(), "no row for what isn't there");
        assert_eq!(fake.refreshed.load(Ordering::SeqCst), 0);
        running.commands.send(Command::Refresh).unwrap();
        secs(1).await;
        assert_eq!(
            fake.refreshed.load(Ordering::SeqCst),
            1,
            "asked by hand fetches a new list"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn with_checking_off_only_asking_checks() {
        let fake = Fake::new();
        let running = start(fake.clone());
        let mut off = Config::default();
        off.updates.enable_check = false;
        running.config.send(Arc::new(off)).unwrap();
        secs(8000).await;
        assert_eq!(fake.checks(), [] as [u64; 0]);
        running.commands.send(Command::Refresh).unwrap();
        secs(1).await;
        assert_eq!(fake.checks(), [8000]);
        assert_eq!(running.state.borrow().count, 2);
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
