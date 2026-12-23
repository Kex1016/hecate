//! `windowList`: the windows in the bar, in place of the focused window's title. Off by default.
//!
//! An icon for each app with a line under it for each of its windows; pinned apps stay, dimmed,
//! while they are not open. The bar gives it the surface, the hover windows and the clicks
//! ([`crate::panels::bar`]); here is what it shows ([`model`]), its icons ([`icons`]) and how it
//! looks ([`view`]).

pub mod icons;
pub mod model;
#[cfg(test)]
mod tests;
pub mod view;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use iced::Task;
use iced::widget::image;
use serde_json::json;

use self::model::{Apps, Entry};
use crate::config::schema::section;
use crate::core::panel::Ctx;
use crate::ipc::compositor;
use crate::panels::common::set_config;
use crate::panels::launcher::apps::{self, App};
use crate::services::notifications;

/// `windowList.from`: only the windows of the workspace on this screen.
pub const THIS_WORKSPACE: &str = "workspace";
pub const EVERY_WORKSPACE: &str = "all";

section! {
    /// The window list in the bar (`windowList`).
    pub struct Config {
        enable: bool = false,
        /// Whose windows it shows: `all` or `workspace`.
        from: String = EVERY_WORKSPACE.to_owned(),
        /// The title beside the app in use.
        title: bool = true,
        /// Apps that stay in the list, by their desktop entry's id without `.desktop`.
        pinned: Vec<String> = Vec::new(),
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Apps(Arc<Vec<App>>),
    /// An entry's icon, in its own colours or not.
    Icon(String, bool, Option<icons::Pixels>),
    Focus(u64),
    Close(u64),
    /// Start the app, or run one of its actions (by id).
    Start(String, Option<String>),
    Pin(String),
    CloseAll(Vec<u64>),
    Done,
}

/// The list's state in the bar.
#[derive(Default)]
pub struct List {
    pub apps: Apps,
    read: bool,
    /// App ids without an app that the installed apps were read again for.
    asked: HashSet<String>,
    /// By entry; None while it loads and for an app without one.
    icons: HashMap<String, Option<image::Handle>>,
    own_colours: bool,
    /// The entries behind `+N` on each bar, as last drawn.
    hidden: RefCell<BTreeMap<Option<String>, Vec<String>>>,
    /// Scrolled on an app, in steps, since the last window it went to.
    turned: f32,
    /// The rows the open hover window has room for.
    pub rows: Cell<usize>,
}

impl List {
    pub fn entries(&self, ctx: &Ctx, output: Option<&str>) -> Vec<Entry> {
        model::of(&ctx.config, &ctx.compositor, &self.apps, output)
    }

    pub fn entry(&self, ctx: &Ctx, output: Option<&str>, key: &str) -> Option<Entry> {
        self.entries(ctx, output).into_iter().find(|e| e.key == key)
    }

    /// The entries behind `+N`.
    pub fn folded(&self, ctx: &Ctx, output: &Option<String>) -> Vec<Entry> {
        let hidden = self.hidden.borrow();
        let keys = hidden.get(output).map(Vec::as_slice).unwrap_or_default();
        let mut list = self.entries(ctx, output.as_deref());
        list.retain(|e| keys.contains(&e.key));
        list
    }

    /// Follows the windows and the settings while `on`: reads the apps and the icons still
    /// missing.
    pub fn sync(&mut self, ctx: &Ctx, on: bool) -> Task<Message> {
        if !on {
            if self.read {
                *self = List::default();
            }
            return Task::none();
        }
        let own = !ctx.config.tray.monochrome_icons;
        if own != self.own_colours {
            self.own_colours = own;
            self.icons.clear();
        }
        if !self.read {
            self.read = true;
            return read_apps();
        }
        if self.apps.list.is_empty() {
            return Task::none();
        }
        let strangers = self.apps.learn(app_ids(ctx));
        let new = strangers
            .into_iter()
            .filter(|id| self.asked.insert(id.clone()))
            .count();
        let again = if new > 0 { read_apps() } else { Task::none() };
        Task::batch([again, self.missing_icons(ctx)])
    }

    fn missing_icons(&mut self, ctx: &Ctx) -> Task<Message> {
        let own = self.own_colours;
        let every = model::entries(
            &ctx.compositor,
            &self.apps,
            &ctx.config.window_list.pinned,
            false,
            None,
        );
        self.icons.retain(|key, _| every.iter().any(|e| e.key == *key));
        let missing: Vec<Entry> = every
            .into_iter()
            .filter(|e| !self.icons.contains_key(&e.key))
            .collect();
        Task::batch(missing.into_iter().map(|e| {
            self.icons.insert(e.key.clone(), None);
            let load = move || {
                (
                    e.key.clone(),
                    icons::load(e.app.as_deref(), &e.app_id, &apps::data_dirs(), own),
                )
            };
            Task::perform(blocking(load), move |got| match got {
                Some((key, icon)) => Message::Icon(key, own, icon),
                None => Message::Done,
            })
        }))
    }

    pub fn update(&mut self, message: Message, ctx: &Ctx) -> Task<Message> {
        match message {
            Message::Apps(list) => {
                self.apps = Apps::new(Arc::unwrap_or_clone(list));
                self.asked.extend(self.apps.learn(app_ids(ctx)));
                // an app that was missing may have come with an icon
                self.icons.retain(|_, icon| icon.is_some());
                self.missing_icons(ctx)
            }
            Message::Icon(key, own, icon) => {
                if own == self.own_colours
                    && let Some(slot) = self.icons.get_mut(&key)
                {
                    *slot = icon.map(|p| image::Handle::from_rgba(p.side, p.side, p.rgba));
                }
                Task::none()
            }
            Message::Focus(id) => window_action("focus", vec![id]),
            Message::Close(id) => window_action("close", vec![id]),
            Message::CloseAll(ids) => window_action("close", ids),
            Message::Pin(key) => {
                let pinned = model::pin(&ctx.config.window_list.pinned, &key);
                set_config("windowList.pinned", json!(pinned));
                Task::none()
            }
            Message::Start(key, action) => start(key, action, ctx.config.apps.terminal.clone()),
            Message::Done => Task::none(),
        }
    }

    /// A click on an app: its window, or the app itself where it has none.
    pub fn clicked(&self, e: &Entry) -> Option<Message> {
        match e.next() {
            Some(w) => Some(Message::Focus(w.id)),
            None => e.app.is_some().then(|| Message::Start(e.key.clone(), None)),
        }
    }

    /// A middle click on an app closes its window, unless the app looks closed: nobody would see
    /// the one on another workspace go.
    pub fn middle_clicked(e: &Entry) -> Option<Message> {
        e.current().filter(|_| e.here).map(|w| Message::Close(w.id))
    }

    /// Scrolling over an app: a window further for every step.
    pub fn turn(&mut self, e: &Entry, steps: f32) -> Option<Message> {
        if self.turned * steps < 0. {
            self.turned = 0.;
        }
        self.turned += steps;
        if self.turned.abs() < 1. {
            return None;
        }
        // down is on, as in every list
        let forward = self.turned < 0.;
        self.turned = 0.;
        let w = e.step(forward).filter(|w| !w.focused)?;
        Some(Message::Focus(w.id))
    }

    /// How many unread notifications each entry's app has.
    pub fn unread(entries: &[Entry], notes: &notifications::State) -> Vec<usize> {
        let of = |e: &Entry| {
            let same = |id: &str| {
                !id.is_empty() && (id.eq_ignore_ascii_case(&e.key) || id.eq_ignore_ascii_case(&e.app_id))
            };
            notes
                .list
                .iter()
                .filter(|n| n.unread)
                .filter(|n| {
                    same(n.desktop_entry.trim_end_matches(".desktop"))
                        || notifications::rules::key(&n.app_name) == e.name
                })
                .count()
        };
        entries.iter().map(of).collect()
    }
}

fn app_ids(ctx: &Ctx) -> impl Iterator<Item = &str> {
    ctx.compositor.windows.iter().filter_map(|w| w.app_id.as_deref())
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    crate::services::hub::runtime().spawn_blocking(work).await.ok()
}

fn read_apps() -> Task<Message> {
    let read = || apps::load_all(&apps::data_dirs());
    Task::perform(blocking(read), |a| Message::Apps(Arc::new(a.unwrap_or_default())))
}

/// Starts an app from its desktop entry as it is now: an update moves the program, and the old
/// one goes with the next clean-up.
fn start(key: String, action: Option<String>, terminal: String) -> Task<Message> {
    let work = move || {
        let list = apps::load_all(&apps::data_dirs());
        let Some(app) = list.iter().find(|a| model::stem(a) == key) else {
            tracing::warn!("window list: {key} is not installed any more");
            return;
        };
        match action {
            None => app.start(None, &terminal),
            Some(id) => match app.actions.iter().position(|a| a.id == id) {
                Some(at) => app.start(Some(at), &terminal),
                None => tracing::warn!("window list: {key} has no action {id} any more"),
            },
        }
    };
    Task::perform(blocking(work), |_| Message::Done)
}

fn window_action(action: &'static str, ids: Vec<u64>) -> Task<Message> {
    Task::perform(
        async move {
            for id in ids {
                let request = hecate_ipc::Request::Action {
                    action: json!(action),
                    target: Some(hecate_ipc::Selector::Id(id)),
                };
                let sent = tokio::time::timeout(Duration::from_secs(5), compositor::request(request));
                match sent.await {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => tracing::warn!("window list: {action} {id}: {e}"),
                    Err(_) => tracing::warn!("window list: {action} {id}: no answer"),
                }
            }
        },
        |_| Message::Done,
    )
}
