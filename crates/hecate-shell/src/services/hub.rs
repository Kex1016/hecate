//! How a service runs and how panels reach it.
//!
//! A service is one async task on the services runtime (its own small tokio runtime, so a
//! slow D-Bus peer never stalls a frame). It publishes one [`Service::State`] value through a
//! `watch` channel and takes [`Service::Command`]s through an unbounded channel.
//!
//! It runs while someone holds a [`Handle`] to it: the first handle starts it, dropping the last
//! one stops it (the task is aborted, which drops its D-Bus connection and so releases any bus
//! name it owned). That ties a service's life to its users: the notification server owns
//! `org.freedesktop.Notifications` only while a native panel shows notifications, so the QML
//! shell keeps the name until then.
//!
//! Panels use [`watch`] in their `subscription`: the stream holds a handle for as long as the
//! subscription lives, which is as long as the panel is switched on.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::fmt::Debug;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use futures::Stream;
use iced::Subscription;
use tokio::sync::{mpsc, watch};

use crate::config::Config;
use crate::core::panel::Ctx;

/// One service.
pub trait Service: Sized + 'static {
    /// For logs and as the subscription's identity.
    const NAME: &'static str;
    type State: Clone + Debug + Default + PartialEq + Send + Sync + 'static;
    type Command: Debug + Send + 'static;

    /// The service's whole life. Aborted when the last handle drops.
    fn run(io: Io<Self>) -> impl Future<Output = ()> + Send + 'static;
}

/// What a running service gets.
pub struct Io<S: Service> {
    pub state: Publisher<S::State>,
    pub commands: mpsc::UnboundedReceiver<S::Command>,
    /// The shell's config, as the panels last saw it.
    pub config: watch::Receiver<Arc<Config>>,
}

/// The sending half of a service's state. Sends only when the value really changed, so an
/// unchanged poll never wakes a panel (and never redraws).
pub struct Publisher<T> {
    tx: Arc<watch::Sender<Arc<T>>>,
}

impl<T> Clone for Publisher<T> {
    fn clone(&self) -> Self {
        Publisher { tx: self.tx.clone() }
    }
}

impl<T: Clone + PartialEq> Publisher<T> {
    pub fn new(tx: watch::Sender<Arc<T>>) -> Publisher<T> {
        Publisher { tx: Arc::new(tx) }
    }

    /// The value now.
    pub fn get(&self) -> Arc<T> {
        self.tx.borrow().clone()
    }

    /// Change the value; panels hear about it only if it differs afterwards.
    pub fn modify<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let mut next = (**self.tx.borrow()).clone();
        let r = f(&mut next);
        self.tx.send_if_modified(|cur| {
            if **cur == next {
                false
            } else {
                *cur = Arc::new(next);
                true
            }
        });
        r
    }

    pub fn set(&self, value: T) {
        self.modify(|v| *v = value);
    }
}

struct Running<S: Service> {
    state: watch::Receiver<Arc<S::State>>,
    commands: mpsc::UnboundedSender<S::Command>,
    task: tokio::task::AbortHandle,
}

impl<S: Service> Drop for Running<S> {
    fn drop(&mut self) {
        tracing::debug!("services: {} stopped", S::NAME);
        self.task.abort();
    }
}

/// A lease on a running service: it runs while any handle exists.
pub struct Handle<S: Service>(Arc<Running<S>>);

impl<S: Service> Clone for Handle<S> {
    fn clone(&self) -> Self {
        Handle(self.0.clone())
    }
}

impl<S: Service> Debug for Handle<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Handle<{}>", S::NAME)
    }
}

type Registry = Mutex<HashMap<TypeId, Box<dyn Any + Send>>>;

fn registry() -> &'static Registry {
    static R: OnceLock<Registry> = OnceLock::new();
    R.get_or_init(Default::default)
}

impl<S: Service> Handle<S>
where
    S::Command: Send,
{
    /// The running service, started if nothing holds it.
    pub fn get() -> Handle<S> {
        let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(weak) = map
            .get(&TypeId::of::<S>())
            .and_then(|w| w.downcast_ref::<Weak<Running<S>>>())
            && let Some(running) = weak.upgrade()
        {
            return Handle(running);
        }
        let (state_tx, state_rx) = watch::channel(Arc::new(S::State::default()));
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let io = Io {
            state: Publisher::new(state_tx),
            commands: cmd_rx,
            config: config_rx(),
        };
        tracing::debug!("services: {} started", S::NAME);
        let task = runtime().spawn(S::run(io)).abort_handle();
        let running = Arc::new(Running {
            state: state_rx,
            commands: cmd_tx,
            task,
        });
        map.insert(TypeId::of::<S>(), Box::new(Arc::downgrade(&running)));
        Handle(running)
    }

    /// Whether it is running (someone holds a handle), without starting it.
    pub fn is_running() -> bool {
        let map = registry().lock().unwrap_or_else(|e| e.into_inner());
        map.get(&TypeId::of::<S>())
            .and_then(|w| w.downcast_ref::<Weak<Running<S>>>())
            .is_some_and(|w| w.strong_count() > 0)
    }

    /// The state now.
    pub fn state(&self) -> Arc<S::State> {
        self.0.state.borrow().clone()
    }

    /// Queue a command. Commands run in order.
    pub fn send(&self, command: S::Command) {
        if self.0.commands.send(command).is_err() {
            tracing::warn!("services: {} is not running, command dropped", S::NAME);
        }
    }

    /// Every state from now on, the current one first.
    pub fn changes(&self) -> impl Stream<Item = Arc<S::State>> + Send + use<S> {
        let rx = self.0.state.clone();
        futures::stream::unfold((self.clone(), rx, true), |(handle, mut rx, first)| async move {
            if !first {
                rx.changed().await.ok()?;
            }
            let v = rx.borrow_and_update().clone();
            Some((v, (handle, rx, false)))
        })
    }

    /// Wait until the state passes `f` (for tests and one-shot callers), up to `timeout`.
    pub async fn wait_for(
        &self,
        timeout: Duration,
        f: impl Fn(&S::State) -> bool,
    ) -> Option<Arc<S::State>> {
        let mut rx = self.0.state.clone();
        tokio::time::timeout(timeout, async {
            loop {
                let v = rx.borrow_and_update().clone();
                if f(&v) {
                    return v;
                }
                if rx.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        })
        .await
        .ok()
    }
}

/// A panel's view of a service: its state as a subscription. The stream holds a handle, so the
/// service runs while the panel is switched on. Also passes the panel's config on.
pub fn watch<S: Service>(ctx: &Ctx) -> Subscription<Arc<S::State>>
where
    S::Command: Send,
{
    configure(&ctx.config);
    Subscription::run_with(S::NAME, |_| Handle::<S>::get().changes())
}

/// The runtime every service runs on: two worker threads, separate from the UI's.
pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("hecate-services")
            .enable_all()
            .build()
            .expect("services runtime")
    })
}

fn config_tx() -> &'static watch::Sender<Arc<Config>> {
    static TX: OnceLock<watch::Sender<Arc<Config>>> = OnceLock::new();
    TX.get_or_init(|| watch::channel(Arc::new(Config::default())).0)
}

fn config_rx() -> watch::Receiver<Arc<Config>> {
    config_tx().subscribe()
}

/// Hand the services the config the panels see. Cheap when it is the same `Arc`.
pub fn configure(config: &Arc<Config>) {
    config_tx().send_if_modified(|cur| {
        if Arc::ptr_eq(cur, config) || **cur == **config {
            false
        } else {
            *cur = config.clone();
            true
        }
    });
}

/// Retry delays for a service whose peer went away: 1 s doubling to 30 s, back to 1 s after a
/// run that lasted a minute.
pub struct Backoff {
    next: Duration,
    started: tokio::time::Instant,
}

impl Default for Backoff {
    fn default() -> Self {
        Backoff {
            next: Duration::from_secs(1),
            started: tokio::time::Instant::now(),
        }
    }
}

impl Backoff {
    /// Call when a run starts.
    pub fn started(&mut self) {
        self.started = tokio::time::Instant::now();
    }

    /// Call when a run ended; sleeps the right time.
    pub async fn wait(&mut self) {
        if self.started.elapsed() > Duration::from_secs(60) {
            self.next = Duration::from_secs(1);
        }
        tokio::time::sleep(self.next).await;
        self.next = (self.next * 2).min(Duration::from_secs(30));
    }
}

/// Is the service's peer there, and if not why. Every service state carries one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Status {
    /// Starting, nothing known yet.
    #[default]
    Starting,
    Ready,
    /// The bus, daemon or tool isn't there (the reason, for settings and logs). Retried.
    Unavailable(String),
}

impl Status {
    pub fn is_ready(&self) -> bool {
        matches!(self, Status::Ready)
    }
}

/// The D-Bus connections clients share. Services that own a name open their own instead, so
/// stopping them releases it.
pub mod bus {
    use tokio::sync::OnceCell;
    use zbus::Connection;

    static SESSION: OnceCell<Connection> = OnceCell::const_new();
    static SYSTEM: OnceCell<Connection> = OnceCell::const_new();

    pub async fn session() -> zbus::Result<Connection> {
        SESSION.get_or_try_init(Connection::session).await.cloned()
    }

    pub async fn system() -> zbus::Result<Connection> {
        SYSTEM.get_or_try_init(Connection::system).await.cloned()
    }
}
