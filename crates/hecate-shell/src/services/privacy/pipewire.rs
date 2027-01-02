//! Follows PipeWire's graph on a thread of its own (its loop sleeps until something changes) and
//! hands on who hears or sees you ([`graph`](super::graph)).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use pipewire as pw;
use pw::proxy::{Listener, ProxyT};
use pw::spa::utils::dict::DictRef;
use pw::types::ObjectType;
use tokio::sync::mpsc;

use super::graph::{Client, Graph, Link, Node, Stream};
use super::names::{Ident, Proc};

pub enum Ask {
    /// End a stream, by its node's serial. Its number may be another object's by now.
    Destroy(u32),
    Quit,
}

/// The thread, ended when this drops.
pub struct Follower {
    ask: pw::channel::Sender<Ask>,
    pub streams: mpsc::UnboundedReceiver<Vec<Stream>>,
}

impl Follower {
    pub fn start() -> std::io::Result<Follower> {
        let (ask, asked) = pw::channel::channel();
        let (tx, streams) = mpsc::unbounded_channel();
        std::thread::Builder::new()
            .name("hecate-privacy".into())
            .spawn(move || {
                // the receiver sees the sender go, which is the end of this run
                if let Err(e) = follow(asked, tx) {
                    tracing::debug!("privacy: PipeWire: {e}");
                }
            })?;
        Ok(Follower { ask, streams })
    }

    pub fn end_stream(&self, serial: u32) {
        let _ = self.ask.send(Ask::Destroy(serial));
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        let _ = self.ask.send(Ask::Quit);
    }
}

fn get(d: Option<&DictRef>, key: &str) -> String {
    d.and_then(|d| d.get(key)).unwrap_or_default().to_owned()
}

fn first(d: Option<&DictRef>, keys: &[&str]) -> String {
    keys.iter()
        .map(|k| get(d, k))
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

const PULSE: &str = "pipewire-pulse";

fn client(d: Option<&DictRef>) -> Client {
    let proc = Proc::default();
    let pulse = get(d, "client.api") == PULSE;
    // the socket's peer, from the kernel; for a PulseAudio client that is the server
    let pid: Option<i32> = get(d, "pipewire.sec.pid").parse().ok().filter(|_| !pulse);
    Client {
        ident: Ident {
            app_id: get(d, "pipewire.access.portal.app_id"),
            binary: pid
                .and_then(|p| proc.exe(p))
                .unwrap_or_else(|| get(d, "application.process.binary")),
            name: get(d, "application.name"),
            started_as: pid
                .or_else(|| get(d, "application.process.id").parse().ok())
                .map(|p| proc.started_as(p))
                .unwrap_or_default(),
        },
        daemon: pid.is_some_and(|p| proc.is_daemon(p)),
    }
}

fn node(d: Option<&DictRef>, running: bool) -> Node {
    Node {
        serial: get(d, "object.serial").parse().unwrap_or(0),
        name: get(d, "node.name"),
        label: first(d, &["node.nick", "node.description"]),
        class: get(d, "media.class"),
        role: get(d, "media.role"),
        group: get(d, "node.link-group"),
        client: get(d, "client.id").parse().ok(),
        pulse: get(d, "client.api") == PULSE,
        ident: Ident {
            app_id: String::new(),
            binary: get(d, "application.process.binary"),
            name: get(d, "application.name"),
            started_as: String::new(),
        },
        running,
        // the property is only a claim, the process behind it isn't
        own: !get(d, crate::services::audio::MARK).is_empty()
            && get(d, "application.process.id")
                .parse()
                .is_ok_and(|p| Proc::default().is_our_sound(p)),
    }
}

/// A bound object and its listener, the listener first so it goes first.
type Bound = (Box<dyn Listener>, Box<dyn ProxyT>);

struct Shared {
    graph: RefCell<Graph>,
    bound: RefCell<HashMap<u32, Bound>>,
    /// A round trip is under way: a burst of changes is looked at once, when it is over, so a
    /// link never shows before the name of who is at its end.
    waiting: Cell<bool>,
    core: pw::core::CoreRc,
    last: RefCell<Option<Vec<Stream>>>,
    tx: mpsc::UnboundedSender<Vec<Stream>>,
}

impl Shared {
    fn changed(&self) {
        if !self.waiting.replace(true) && self.core.sync(0).is_err() {
            self.waiting.set(false);
        }
    }

    fn settled(&self) {
        if !self.waiting.replace(false) {
            return;
        }
        let now = self.graph.borrow().streams();
        let mut last = self.last.borrow_mut();
        if last.as_ref() != Some(&now) {
            let _ = self.tx.send(now.clone());
            *last = Some(now);
        }
    }
}

fn follow(
    asked: pw::channel::Receiver<Ask>,
    tx: mpsc::UnboundedSender<Vec<Stream>>,
) -> Result<(), pw::Error> {
    pw::init();
    let main = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main, None)?;
    let core = context.connect_rc(None)?;
    let registry = core.get_registry_rc()?;
    let shared = Rc::new(Shared {
        graph: Default::default(),
        bound: Default::default(),
        waiting: Cell::new(false),
        core: core.clone(),
        last: Default::default(),
        tx,
    });

    let _core = core
        .add_listener_local()
        .done({
            let shared = Rc::downgrade(&shared);
            move |_, _| {
                if let Some(s) = shared.upgrade() {
                    s.settled();
                }
            }
        })
        .error({
            let main = main.downgrade();
            move |id, _, res, message| {
                // Only a broken pipe is the end: the core also reports requests about objects
                // that went away before the server read them.
                if id == pw::core::PW_ID_CORE && res == -libc::EPIPE {
                    tracing::debug!("privacy: PipeWire: {message} ({res})");
                    if let Some(main) = main.upgrade() {
                        main.quit();
                    }
                }
            }
        })
        .register();

    let _asked = asked.attach(main.loop_(), {
        let (main, registry) = (main.downgrade(), registry.downgrade());
        let shared = Rc::downgrade(&shared);
        move |ask| match ask {
            Ask::Destroy(serial) => {
                let node = shared
                    .upgrade()
                    .and_then(|s| s.graph.borrow().with_serial(serial));
                if let (Some(r), Some(id)) = (registry.upgrade(), node) {
                    let _ = r.destroy_global(id);
                }
            }
            Ask::Quit => {
                if let Some(main) = main.upgrade() {
                    main.quit();
                }
            }
        }
    });

    let _registry = registry
        .add_listener_local()
        .global({
            let (registry, shared) = (registry.downgrade(), Rc::downgrade(&shared));
            move |object| {
                let (Some(registry), Some(s)) = (registry.upgrade(), shared.upgrade()) else {
                    return;
                };
                let id = object.id;
                let weak = shared.clone();
                let bound: Option<Bound> = match object.type_ {
                    ObjectType::Client => registry.bind::<pw::client::Client, _>(object).ok().map(|p| {
                        let l = p
                            .add_listener_local()
                            .info(move |i| {
                                if let Some(s) = weak.upgrade()
                                    && i.change_mask().contains(pw::client::ClientChangeMask::PROPS)
                                {
                                    s.graph.borrow_mut().clients.insert(id, client(i.props()));
                                    s.changed();
                                }
                            })
                            .register();
                        (Box::new(l) as _, Box::new(p) as _)
                    }),
                    ObjectType::Node => registry.bind::<pw::node::Node, _>(object).ok().map(|p| {
                        let l = p
                            .add_listener_local()
                            .info(move |i| {
                                let Some(s) = weak.upgrade() else { return };
                                let running = matches!(i.state(), pw::node::NodeState::Running);
                                {
                                    let mut g = s.graph.borrow_mut();
                                    if i.change_mask().contains(pw::node::NodeChangeMask::PROPS) {
                                        g.nodes.insert(id, node(i.props(), running));
                                    } else if let Some(n) = g.nodes.get_mut(&id) {
                                        n.running = running;
                                    }
                                }
                                s.changed();
                            })
                            .register();
                        (Box::new(l) as _, Box::new(p) as _)
                    }),
                    ObjectType::Link => registry.bind::<pw::link::Link, _>(object).ok().map(|p| {
                        let l = p
                            .add_listener_local()
                            .info(move |i| {
                                if let Some(s) = weak.upgrade() {
                                    s.graph.borrow_mut().links.insert(
                                        id,
                                        Link {
                                            from: i.output_node_id(),
                                            to: i.input_node_id(),
                                            active: matches!(i.state(), pw::link::LinkState::Active),
                                        },
                                    );
                                    s.changed();
                                }
                            })
                            .register();
                        (Box::new(l) as _, Box::new(p) as _)
                    }),
                    _ => None,
                };
                if let Some(b) = bound {
                    s.bound.borrow_mut().insert(id, b);
                }
            }
        })
        .global_remove({
            let shared = Rc::downgrade(&shared);
            move |id| {
                if let Some(s) = shared.upgrade()
                    && s.bound.borrow_mut().remove(&id).is_some()
                {
                    s.graph.borrow_mut().remove(id);
                    s.changed();
                }
            }
        })
        .register();

    shared.changed();
    main.run();
    // proxies before the connection they are on
    shared.bound.borrow_mut().clear();
    Ok(())
}
