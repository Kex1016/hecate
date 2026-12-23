//! Settings › keybinds: every bind in one list with the layer it comes from, its clashes, and
//! the editor. What a bind is and what each change does to the others is worked out in
//! [`crate::panels::keys::binds`]; this is the page around it.
//!
//! A change is written to [`file`], hecate reads it and says whether it could; if not, the last
//! good binds go back. New keys are read by hecate itself (its `chord` request), so a set that
//! already does something can be pressed without it happening. The request lives in the page's
//! subscription: leaving the page, by any way, drops it and gives the keys back.

mod file;
#[cfg(test)]
mod tests;
mod view;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use haiiro_iced::iced;
use hecate_ipc::{Chord, Payload, Request};
use iced::futures::SinkExt;
use iced::keyboard::{self, Key, key::Named};
use iced::{Element, Subscription, Task};
use serde_json::{Value, json};

use super::Settings;
use super::model::{Body, Group, Page};
use super::slot::{Keyed, Slot, SlotId};
use crate::config::schema::section;
use crate::core::panel::Ctx;
use crate::ipc::compositor::request;
use crate::panels::common;
use crate::panels::keys::binds::{Combo, Edits, Holder, Kept, Layer, Layers, Row, Trouble, What, pretty};
use crate::panels::keys::names;
use crate::panels::launcher::apps::{self, App};

section! {
    /// The shell's own settings for this page (`keybinds`).
    pub struct Keybinds {}
}

pub const PAGE: Page = Page {
    id: "keybinds",
    group: Group::Hecate,
    keywords: "binds keys chords cheat sheet conflicts",
    note: "the cheat sheet shows them over any app",
    body: Body::Slot(SlotId::Keybinds),
    hidden: false,
};

/// The search field and the picker's field.
const FIELD: &str = "keybinds-field";
const PICK: &str = "keybinds-pick";
const LIST: &str = "keybinds-list";

/// Which rows are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Show {
    #[default]
    All,
    Yours,
    Apps,
    Clashes,
}

impl Show {
    const ALL: [Show; 4] = [Show::All, Show::Yours, Show::Apps, Show::Clashes];

    fn word(self) -> &'static str {
        match self {
            Show::All => "all",
            Show::Yours => "yours",
            Show::Apps => "apps",
            Show::Clashes => "clashes",
        }
    }

    fn has(self, row: &Row) -> bool {
        match self {
            Show::All => true,
            Show::Yours => row.yours(),
            Show::Apps => row.layer == Layer::App,
            Show::Clashes => row.trouble.is_some(),
        }
    }
}

/// What keys are being asked for.
#[derive(Debug, Clone, PartialEq)]
struct Target {
    name: String,
    value: Value,
    /// The set the new keys replace; none adds one.
    old: Option<String>,
    /// A bind that isn't in the list yet.
    new: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pick {
    Action,
    Command,
    App,
}

/// What stands in place of the row (or over the list, for a new bind and find by key).
#[derive(Debug, Clone, PartialEq)]
enum Editor {
    /// Waiting for keys.
    Wait(Target),
    Free(Target, String),
    Taken(Target, String, Holder),
    /// These keys can't be used, or none came: why.
    Refused(Target, String),
    /// Asked to take the last keys of something that keeps a set.
    Kept(Target, Kept),
    /// The default keys do something else now: (keys, what has them).
    Back(Row, String, String),
    Pick {
        what: Pick,
        query: String,
        at: usize,
    },
    /// Find by key: waiting, or what is on the keys (or why none came).
    Find(Option<Result<(String, Vec<Holder>), String>>),
}

/// What the page says after a change.
#[derive(Debug, Clone, PartialEq)]
struct Said {
    words: String,
    bad: bool,
    /// `u` undoes it.
    undo: bool,
}

/// What a key or a button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Do {
    /// New keys for the row, in place of the picked set.
    Change,
    Add,
    Reset,
    Unbind,
    New,
    Find,
    Clash,
    Undo,
    Search,
    Keep,
    Other,
    Take,
    Cancel,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Loaded(Result<Arc<Layers>, String>),
    /// hecate read the binds as they were at this change.
    Applied(u64, Result<(), String>),
    Chord(u64, Result<Chord, String>),
    Apps(Arc<Vec<App>>),
    Scrolled(f32, f32),
    // from here on, the mouse and the fields
    Query(String),
    /// Enter in the search field.
    QueryDone,
    PickQuery(String),
    Show(usize),
    Row(What),
    Set(usize),
    PickRow(usize),
    PickEnter,
    Do(Do),
}

#[derive(Default)]
pub struct State {
    /// `None` until hecate has answered.
    layers: Option<Arc<Layers>>,
    /// Why there is nothing to show, or nothing can be changed.
    why: Option<String>,
    edits: Edits,
    /// The last edits hecate took.
    good: Edits,
    rows: Vec<Row>,
    /// Runs shown one by one.
    open: BTreeSet<What>,
    query: String,
    typing: bool,
    show: Show,
    /// The row the keys are on.
    at: Option<What>,
    /// The picked set of its keys.
    set: usize,
    editor: Option<Editor>,
    said: Option<Said>,
    undo: Option<Edits>,
    changes: u64,
    /// Which wait for keys is on; a new one asks again.
    waits: u64,
    apps: Arc<Vec<App>>,
    /// The list's scroll offset and height.
    scroll: (f32, f32),
    /// The file, in tests.
    #[cfg(test)]
    test_file: Option<PathBuf>,
}

/// hecate's binds with and without the page's own.
async fn load() -> Result<Layers, String> {
    let ask = async |without: Option<&str>| {
        let without = without.map(str::to_owned);
        match request(Request::BindLayers { without }).await {
            Ok(Payload::BindLayers(b)) => Ok(b),
            Ok(_) => Err("hecate answered something else".to_owned()),
            Err(e) if e.contains("unknown variant") => {
                Err("this hecate is older than the shell: log out and in once".to_owned())
            }
            Err(e) => Err(e),
        }
    };
    let now = ask(None).await?;
    let without = ask(Some(file::NAME)).await.ok();
    let names = super::shortcuts::list().await.unwrap_or_default();
    let edits = file::read(&file::path()).unwrap_or_default();
    Ok(Layers::new(
        &now,
        without.as_ref(),
        &edits,
        |owner, _| {
            let app = names.iter().find(|a| a.app_id == owner);
            Some(match app {
                Some(a) if !a.app_name.is_empty() => a.app_name.clone(),
                _ => owner.rsplit('.').next().unwrap_or(owner).to_owned(),
            })
        },
        |p| std::path::Path::new(p).exists(),
    ))
}

/// Run on the services' runtime (the socket needs its reactor).
async fn there<T: Send + 'static>(f: impl Future<Output = T> + Send + 'static) -> Result<T, String> {
    crate::services::hub::runtime()
        .spawn(f)
        .await
        .map_err(|e| e.to_string())
}

fn fetch() -> Task<Msg> {
    Task::perform(there(load()), |r| {
        Msg::Loaded(r.and_then(|r| r).map(Arc::new))
    })
}

/// Stops its task when the page stops listening, which closes the connection and so ends
/// hecate's wait.
struct Abort(tokio::task::AbortHandle);

impl Drop for Abort {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// One wait for keys: a message with what was pressed, then nothing.
fn chord(wait: &u64) -> impl iced::futures::Stream<Item = Msg> + use<> {
    let wait = *wait;
    iced::stream::channel(1, async move |mut out: iced::futures::channel::mpsc::Sender<Msg>| {
        let task = crate::services::hub::runtime().spawn(request(Request::Chord));
        let _abort = Abort(task.abort_handle());
        let answer = match task.await {
            Ok(Ok(Payload::Chord { chord })) => Ok(chord),
            Ok(Ok(_)) => Err("hecate answered something else".to_owned()),
            Ok(Err(e)) => Err(e),
            Err(e) => Err(e.to_string()),
        };
        let _ = out.send(Msg::Chord(wait, answer)).await;
        iced::futures::future::pending::<()>().await;
    })
}

fn unfocus() -> Task<Msg> {
    iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus())
}

impl State {
    fn file(&self) -> PathBuf {
        #[cfg(test)]
        if let Some(path) = &self.test_file {
            return path.clone();
        }
        file::path()
    }

    fn rebuild(&mut self) {
        if let Some(l) = &self.layers {
            self.rows = l.rows(&self.edits, &self.open);
        }
    }

    fn count(&self, show: Show) -> usize {
        self.rows.iter().filter(|r| show.has(r)).count()
    }

    fn visible(&self) -> Vec<&Row> {
        self.rows
            .iter()
            .filter(|r| self.show.has(r) && r.matches(&self.query))
            .collect()
    }

    fn index(&self) -> usize {
        let at = self.at.as_ref();
        self.visible()
            .iter()
            .position(|r| at == Some(&r.what))
            .unwrap_or(0)
    }

    fn current(&self) -> Option<Row> {
        self.visible().get(self.index()).map(|r| (*r).clone())
    }

    /// The picked set of keys of a row.
    fn picked(&self, row: &Row) -> usize {
        self.set.min(row.sets.len().saturating_sub(1))
    }

    fn step(&mut self, by: isize) -> Task<Msg> {
        let rows = self.visible();
        if rows.is_empty() {
            return Task::none();
        }
        let to = self.index().saturating_add_signed(by).min(rows.len() - 1);
        self.at = Some(rows[to].what.clone());
        self.set = 0;
        self.keep_in_view()
    }

    fn keep_in_view(&self) -> Task<Msg> {
        let top = self.index() as f32 * view::ROW;
        let below = if self.editor.is_some() && !self.on_top() {
            view::EDITOR
        } else {
            view::ROW
        };
        let (offset, height) = self.scroll;
        let to = if top < offset {
            top
        } else if height > 0. && top + below > offset + height {
            top + below - height
        } else {
            return Task::none();
        };
        iced::widget::operation::scroll_to(
            iced::widget::Id::new(LIST),
            iced::widget::scrollable::AbsoluteOffset { x: 0., y: to },
        )
    }

    /// Whether the editor stands over the list rather than in it.
    fn on_top(&self) -> bool {
        match &self.editor {
            Some(Editor::Pick { .. } | Editor::Find(_)) => true,
            Some(Editor::Wait(t) | Editor::Free(t, _) | Editor::Taken(t, ..) | Editor::Refused(t, _)) => t.new,
            _ => false,
        }
    }

    fn say(&mut self, words: impl Into<String>) {
        self.said = Some(Said {
            words: words.into(),
            bad: false,
            undo: false,
        });
    }

    fn complain(&mut self, words: impl Into<String>) {
        self.said = Some(Said {
            words: words.into(),
            bad: true,
            undo: false,
        });
    }

    fn waiting(&self) -> bool {
        matches!(self.editor, Some(Editor::Wait(_) | Editor::Find(None)))
    }

    fn wait(&mut self, editor: Editor) -> Task<Msg> {
        self.waits += 1;
        self.editor = Some(editor);
        // a field would keep the caret, and the page couldn't say what has the keys
        self.typing = false;
        Task::batch([unfocus(), self.keep_in_view()])
    }

    /// The row's bind as something to give keys to, or why its keys can't be set here.
    fn target(&mut self, add: bool) -> Option<Target> {
        let row = self.current()?;
        if let Some(why) = fixed(&row) {
            self.say(why);
            return None;
        }
        let set = row.sets.get(self.picked(&row));
        let from = set.or(row.defaults.first())?;
        Some(Target {
            name: row.name.clone(),
            value: from.value.clone(),
            old: (!add).then(|| set.map(|s| s.keys.clone())).flatten(),
            new: false,
        })
    }

    // ── changes ──────────────────────────────────────────────────────────────────────

    /// Keep `next`: write it and have hecate read it.
    fn change(&mut self, next: Result<Edits, Kept>, said: String) -> Task<Msg> {
        self.editor = None;
        let next = match next {
            Ok(next) => next,
            Err(kept) => {
                self.complain(format!("not done: {} would have no keys left", kept.word()));
                return Task::none();
            }
        };
        if next == self.edits {
            return Task::none();
        }
        if let Err(e) = file::write(&self.file(), &next) {
            self.complain(format!("not saved: {e}"));
            return Task::none();
        }
        self.undo = Some(std::mem::replace(&mut self.edits, next));
        self.said = Some(Said {
            words: said,
            bad: false,
            undo: true,
        });
        self.rebuild();
        self.apply()
    }

    fn apply(&mut self) -> Task<Msg> {
        self.changes += 1;
        let change = self.changes;
        Task::perform(there(request(Request::Reload)), move |r| {
            Msg::Applied(change, r.and_then(|r| r).map(|_| ()))
        })
    }

    fn applied(&mut self, change: u64, result: Result<(), String>) -> Task<Msg> {
        if change != self.changes {
            return Task::none();
        }
        let Err(why) = result else {
            self.good = self.edits.clone();
            return fetch();
        };
        if self.edits == self.good {
            self.complain(format!("hecate can't read its config: {why}"));
            return Task::none();
        }
        // hecate kept the binds it had; the file says the same again
        self.edits = self.good.clone();
        self.undo = None;
        let back = file::write(&self.file(), &self.edits);
        self.rebuild();
        self.complain(match back {
            Ok(()) => format!("not changed, hecate refused it: {why}"),
            Err(e) => format!("hecate refused it ({why}), and the old binds couldn't be put back: {e}"),
        });
        self.apply()
    }

    fn undo(&mut self) -> Task<Msg> {
        let Some(before) = self.undo.take() else {
            return Task::none();
        };
        let task = self.change(Ok(before), "undone".into());
        // one step back; doing it again would only swap
        self.undo = None;
        if let Some(s) = &mut self.said {
            s.undo = false;
        }
        task
    }

    fn act(&mut self, what: Do) -> Task<Msg> {
        let Some(layers) = self.layers.clone() else {
            return Task::none();
        };
        if self.why.is_some() {
            return Task::none();
        }
        if !matches!(what, Do::Undo) {
            self.said = None;
        }
        match what {
            Do::Change => {
                // on the way back from "keeps a set", the row it was about
                if let Some(Editor::Kept(t, _)) = &self.editor {
                    let t = t.clone();
                    return self.wait(Editor::Wait(t));
                }
                if let Some(row) = self.current()
                    && let Some(first) = row.run.first()
                {
                    self.open.insert(first.clone());
                    self.at = Some(first.clone());
                    self.rebuild();
                    return self.keep_in_view();
                }
                match self.target(false) {
                    Some(t) => self.wait(Editor::Wait(t)),
                    None => Task::none(),
                }
            }
            Do::Add => match self.target(true) {
                Some(t) => self.wait(Editor::Wait(t)),
                None => Task::none(),
            },
            Do::Unbind => {
                let Some(t) = self.target(false) else {
                    return Task::none();
                };
                let Some(keys) = t.old.clone() else {
                    return Task::none();
                };
                match layers.take_away(&self.edits, &keys) {
                    Err(kept) => {
                        self.editor = Some(Editor::Kept(t, kept));
                        self.keep_in_view()
                    }
                    next => self.change(next, format!("{} no longer does {}", pretty(&keys), t.name)),
                }
            }
            Do::Reset => {
                let Some(row) = self.current().filter(Row::changed) else {
                    self.say("nothing was changed here");
                    return Task::none();
                };
                // only ever added here: back to nothing, so the row goes
                if !matches!(self.editor, Some(Editor::Back(..)))
                    && let Some((keys, by)) = layers.in_the_way(&self.edits, &row)
                {
                    self.editor = Some(Editor::Back(row, keys, by));
                    return self.keep_in_view();
                }
                self.reset(&layers, &row)
            }
            Do::Take => match self.editor.clone() {
                Some(Editor::Taken(t, keys, by)) => {
                    self.at = Some(What::of(&t.value));
                    let next = layers.give(&self.edits, &t.value, t.old.as_deref(), &keys);
                    let left = format!("{} does {} now, not {}", pretty(&keys), t.name, by.name);
                    self.change(next, left)
                }
                Some(Editor::Back(row, ..)) => self.reset(&layers, &row),
                _ => Task::none(),
            },
            Do::Keep => {
                let Some(Editor::Free(t, keys)) = self.editor.clone() else {
                    return Task::none();
                };
                self.at = Some(What::of(&t.value));
                let next = layers.give(&self.edits, &t.value, t.old.as_deref(), &keys);
                let task = self.change(next, format!("{} does {} now", pretty(&keys), t.name));
                Task::batch([task, self.keep_in_view()])
            }
            Do::Other => match self.editor.clone() {
                Some(Editor::Free(t, _) | Editor::Taken(t, ..) | Editor::Refused(t, _)) => {
                    self.wait(Editor::Wait(t))
                }
                Some(Editor::Find(_)) => self.wait(Editor::Find(None)),
                _ => Task::none(),
            },
            Do::Find => self.wait(Editor::Find(None)),
            Do::New => {
                self.pick(Pick::Action);
                Task::batch([common::focus(PICK), read_apps()])
            }
            Do::Cancel => {
                // a command or an app: back to the list of what a bind can do
                if let Some(Editor::Pick { what, .. }) = &self.editor
                    && *what != Pick::Action
                {
                    self.pick(Pick::Action);
                    return common::focus(PICK);
                }
                self.editor = None;
                unfocus()
            }
            Do::Clash => {
                let clashes: Vec<What> = self
                    .rows
                    .iter()
                    .filter(|r| r.trouble.is_some())
                    .map(|r| r.what.clone())
                    .collect();
                let now = self
                    .at
                    .as_ref()
                    .and_then(|at| clashes.iter().position(|w| w == at));
                let next = now.map_or(0, |i| (i + 1) % clashes.len());
                let Some(to) = clashes.into_iter().nth(next) else {
                    self.say("no clashes");
                    return Task::none();
                };
                self.query.clear();
                self.show = Show::All;
                self.at = Some(to);
                self.set = 0;
                self.keep_in_view()
            }
            Do::Undo => self.undo(),
            Do::Search => {
                self.typing = true;
                common::focus(FIELD)
            }
        }
    }

    fn reset(&mut self, layers: &Layers, row: &Row) -> Task<Msg> {
        let next = layers.reset(&self.edits, row);
        self.change(next, format!("{}: back to the default", row.name))
    }

    // ── the chord ────────────────────────────────────────────────────────────────────

    fn pressed(&mut self, answer: Result<Chord, String>) {
        let keys = match answer {
            Ok(Chord::Keys(keys)) => Ok(keys),
            Ok(Chord::Cancelled) => {
                self.editor = None;
                return;
            }
            Ok(Chord::TimedOut) => Err("nothing was pressed".to_owned()),
            Ok(Chord::Interrupted) => Err("something else took the keyboard".to_owned()),
            Err(e) => Err(e),
        };
        let Some(layers) = self.layers.clone() else {
            return;
        };
        match self.editor.clone() {
            Some(Editor::Find(None)) => {
                self.editor = Some(Editor::Find(Some(keys.map(|k| {
                    let on = layers.holders(&self.edits, &k);
                    (k, on)
                }))));
            }
            Some(Editor::Wait(t)) => {
                self.editor = Some(match keys {
                    Err(why) => Editor::Refused(t, why),
                    Ok(keys) => self.judge(&layers, t, keys),
                });
            }
            _ => {}
        }
    }

    /// What the editor says about the keys that were pressed.
    fn judge(&self, layers: &Layers, t: Target, keys: String) -> Editor {
        if Combo::parse(&keys).types() {
            let why = format!(
                "{} is for typing: every app would lose it. Add mod, ctrl or alt",
                pretty(&keys)
            );
            return Editor::Refused(t, why);
        }
        let own = What::of(&t.value);
        let on = layers.holders(&self.edits, &keys);
        if on.iter().any(|h| h.wins && h.what == own) {
            return Editor::Refused(t, format!("it has {} already", pretty(&keys)));
        }
        match on.into_iter().find(|h| h.wins) {
            None => Editor::Free(t, keys),
            Some(by) => match layers.give(&self.edits, &t.value, t.old.as_deref(), &keys) {
                Ok(_) => Editor::Taken(t, keys, by),
                Err(kept) => Editor::Refused(
                    t,
                    format!(
                        "{} is all {} has. Give it other keys first",
                        pretty(&keys),
                        kept.word()
                    ),
                ),
            },
        }
    }

    // ── a new bind ───────────────────────────────────────────────────────────────────

    fn pick(&mut self, what: Pick) {
        self.editor = Some(Editor::Pick {
            what,
            query: String::new(),
            at: 0,
        });
    }

    /// What the picker lists: a name, where it comes from, and the bind (none for the two that
    /// ask further).
    fn choices(&self) -> Vec<Choice> {
        let Some(Editor::Pick { what, query, .. }) = &self.editor else {
            return Vec::new();
        };
        let query = query.trim().to_lowercase();
        let has = |name: &str| {
            query
                .split_whitespace()
                .all(|w| name.to_lowercase().contains(w))
        };
        match what {
            Pick::Action => {
                let mut out = vec![
                    Choice::more("run a command", Pick::Command),
                    Choice::more("open an app", Pick::App),
                ];
                out.extend(
                    names::all()
                        .iter()
                        .filter(|n| has(n.name) || has(n.group.word()))
                        .map(|n| Choice {
                            name: n.name.to_owned(),
                            meta: n.group.word().to_owned(),
                            to: To::Bind(n.value.clone()),
                        }),
                );
                out
            }
            Pick::Command if query.is_empty() => Vec::new(),
            Pick::Command => {
                let Some(Editor::Pick { query, .. }) = &self.editor else {
                    return Vec::new();
                };
                let command = query.trim();
                vec![Choice {
                    name: command.to_owned(),
                    meta: "run it".into(),
                    to: To::Bind(json!({ "spawn_sh": command })),
                }]
            }
            Pick::App => self
                .apps
                .iter()
                .filter(|a| has(&a.name))
                .map(|a| Choice {
                    name: a.name.to_lowercase(),
                    meta: String::new(),
                    to: To::App(a.clone()),
                })
                .collect(),
        }
    }

    fn picked_choice(&mut self, ctx: &Ctx) -> Task<Msg> {
        let Some(Editor::Pick { at, .. }) = self.editor else {
            return Task::none();
        };
        let Some(choice) = self.choices().into_iter().nth(at) else {
            return Task::none();
        };
        let value = match choice.to {
            To::More(pick) => {
                self.pick(pick);
                return common::focus(PICK);
            }
            To::Bind(value) => value,
            To::App(app) => app_bind(&app, &ctx.config.apps.terminal),
        };
        self.wait(Editor::Wait(Target {
            name: choice.name,
            value,
            old: None,
            new: true,
        }))
    }

    // ── keys ─────────────────────────────────────────────────────────────────────────

    fn editor_key(&mut self, key: &Key, captured: bool, ctx: &Ctx) -> Task<Msg> {
        let editor = self.editor.clone();
        let picking = matches!(editor, Some(Editor::Pick { .. }));
        match key.as_ref() {
            Key::Named(Named::Escape) => self.act(Do::Cancel),
            Key::Named(Named::ArrowDown) if picking => self.pick_step(1),
            Key::Named(Named::ArrowUp) if picking => self.pick_step(-1),
            // Enter in the field is its submit
            Key::Named(Named::Enter) if picking && !captured => self.picked_choice(ctx),
            _ if picking || captured => Task::none(),
            Key::Named(Named::Enter) => match editor {
                Some(Editor::Free(..)) => self.act(Do::Keep),
                Some(Editor::Taken(..) | Editor::Refused(..)) => self.act(Do::Other),
                Some(Editor::Kept(..)) => self.act(Do::Change),
                Some(Editor::Find(Some(_))) => self.act(Do::Other),
                // taking keys back from something else is never the first answer
                Some(Editor::Back(..)) => self.act(Do::Cancel),
                _ => Task::none(),
            },
            Key::Named(Named::Tab) if matches!(editor, Some(Editor::Find(Some(_)))) => self.act(Do::Other),
            Key::Character("r") if !matches!(editor, Some(Editor::Kept(..) | Editor::Back(..))) => {
                self.act(Do::Other)
            }
            Key::Character("t") => self.act(Do::Take),
            _ => Task::none(),
        }
    }

    fn pick_step(&mut self, by: isize) -> Task<Msg> {
        let n = self.choices().len();
        if let Some(Editor::Pick { at, .. }) = &mut self.editor {
            *at = at.saturating_add_signed(by).min(n.saturating_sub(1));
        }
        Task::none()
    }

    /// Out of the search field, with what it found.
    fn typed(&mut self) -> Task<Msg> {
        self.typing = false;
        self.at = self.visible().first().map(|r| r.what.clone());
        Task::batch([unfocus(), self.keep_in_view()])
    }

    /// Everything that isn't a setting any more once the page is left.
    fn settle(&mut self) {
        self.editor = None;
        self.said = None;
        self.undo = None;
        self.typing = false;
        self.open.clear();
    }
}

/// One line of the picker.
#[derive(Debug, Clone)]
struct Choice {
    name: String,
    meta: String,
    to: To,
}

#[derive(Debug, Clone)]
enum To {
    Bind(Value),
    App(App),
    More(Pick),
}

impl Choice {
    fn more(name: &str, pick: Pick) -> Choice {
        Choice {
            name: name.into(),
            meta: "…".into(),
            to: To::More(pick),
        }
    }
}

/// Why a row's keys aren't changed here.
fn fixed(row: &Row) -> Option<&'static str> {
    if row.layer == Layer::App {
        Some("an app asked for these: change them under shortcuts")
    } else if row.held {
        Some("this one works while its key is held; change it in the config")
    } else {
        None
    }
}

/// The bind that opens an app, by the name it has in the launcher.
fn app_bind(app: &App, terminal: &str) -> Value {
    let mut argv: Vec<String> = if app.terminal {
        let words = terminal.split_whitespace().map(str::to_owned);
        words.chain(["-e".to_owned()]).collect()
    } else {
        Vec::new()
    };
    argv.extend(app.argv());
    json!({ "spawn": argv, "description": app.name })
}

fn read_apps() -> Task<Msg> {
    Task::perform(
        async {
            crate::services::hub::runtime()
                .spawn_blocking(|| apps::load(&apps::data_dirs()))
                .await
                .unwrap_or_default()
        },
        |apps| Msg::Apps(Arc::new(apps)),
    )
}

/// What is wrong with a row, in words: (its part before the keys, the keys, after them).
fn trouble(row: &Row) -> Option<(String, String, String)> {
    Some(match row.trouble.as_ref()? {
        Trouble::NoKeys { keys, by } => (
            format!("{} has no keys: ", row.name),
            pretty(keys),
            format!(" does {by} now"),
        ),
        Trouble::Beaten { keys, by } => (
            format!("{} asks for ", row.name),
            pretty(keys),
            format!(", which {by} has"),
        ),
        Trouble::Gone(program) => (
            format!("{} has nothing to run: ", row.name),
            program.clone(),
            " is gone".into(),
        ),
    })
}

impl Slot for State {
    type Msg = Msg;

    const ENTRIES: &'static [(&'static str, &'static str, &'static str)] = &[
        ("keybinds", "change a keybind", "press the new keys"),
        ("keybinds", "add a keybind", "an action, a command or an app"),
        ("keybinds", "find by key", "press keys to see what they do"),
        ("keybinds", "keybind clashes", ""),
    ];

    fn meta(&self, _settings: &Settings) -> Option<String> {
        let yours = self.count(Show::Yours);
        (yours > 0).then(|| format!("{yours} yours"))
    }

    fn draws(&self) -> bool {
        true
    }

    fn shown(&mut self, _settings: &mut Settings, _ctx: &Ctx) -> Task<Msg> {
        self.settle();
        self.query.clear();
        self.show = Show::All;
        self.why = None;
        match file::read(&self.file()) {
            Ok(edits) => {
                self.good = edits.clone();
                self.edits = edits;
            }
            Err(e) => self.why = Some(format!("nothing can be changed until this is mended: {e}")),
        }
        self.rebuild();
        fetch()
    }

    fn hints(&self) -> &'static [(&'static str, &'static str)] {
        match &self.editor {
            None if self.typing => &[("↑↓", "row"), ("enter", "to the list"), ("esc", "clear")],
            None => &[
                ("j k", "row"),
                ("enter", "new keys"),
                ("a", "add"),
                ("x", "back to default"),
                ("d", "unbind"),
                ("n", "new bind"),
                ("/", "search"),
            ],
            Some(Editor::Wait(_) | Editor::Find(None)) => &[("esc", "cancel")],
            Some(Editor::Pick { .. }) => &[("↑↓", "move"), ("enter", "pick"), ("esc", "back")],
            Some(_) => &[("esc", "cancel")],
        }
    }

    fn subscription(&self, _ctx: &Ctx) -> Subscription<Msg> {
        if self.waiting() {
            Subscription::run_with(self.waits, chord)
        } else {
            Subscription::none()
        }
    }

    fn from_pointer(msg: &Msg) -> bool {
        !matches!(
            msg,
            Msg::Loaded(_) | Msg::Applied(..) | Msg::Chord(..) | Msg::Apps(_) | Msg::Scrolled(..)
        )
    }

    fn view<'a>(&'a self, _settings: &'a Settings, _ctx: &'a Ctx) -> Element<'a, Msg> {
        view::view(self)
    }

    fn key(
        &mut self,
        _settings: &mut Settings,
        key: &Key,
        mods: keyboard::Modifiers,
        captured: bool,
        ctx: &Ctx,
    ) -> Keyed<Msg> {
        if self.editor.is_some() {
            return Keyed::Done(self.editor_key(key, captured, ctx));
        }
        if self.typing {
            return Keyed::Done(match key.as_ref() {
                Key::Named(Named::Escape) => {
                    self.query.clear();
                    self.typed()
                }
                Key::Named(Named::ArrowDown) => self.step(1),
                Key::Named(Named::ArrowUp) => self.step(-1),
                Key::Named(Named::Enter) if !captured => self.typed(),
                _ => Task::none(),
            });
        }
        if mods.control() || mods.alt() || mods.logo() {
            return Keyed::Pass;
        }
        let sets = self.current().map_or(0, |r| r.sets.len());
        Keyed::Done(match key.as_ref() {
            Key::Named(Named::Escape) if self.query.is_empty() && self.show == Show::All => {
                self.settle();
                return Keyed::Back;
            }
            Key::Named(Named::Escape) => {
                self.query.clear();
                self.show = Show::All;
                self.keep_in_view()
            }
            Key::Named(Named::ArrowDown) | Key::Character("j") => self.step(1),
            Key::Named(Named::ArrowUp) | Key::Character("k") => self.step(-1),
            Key::Named(Named::PageDown) => self.step(10),
            Key::Named(Named::PageUp) => self.step(-10),
            Key::Named(Named::Home) => self.step(isize::MIN),
            Key::Named(Named::End) => self.step(isize::MAX),
            Key::Named(Named::ArrowRight) => {
                self.set = (self.set + 1).min(sets.saturating_sub(1));
                Task::none()
            }
            Key::Named(Named::ArrowLeft) if self.set > 0 => {
                self.set = self.set.min(sets.saturating_sub(1)).saturating_sub(1);
                Task::none()
            }
            Key::Named(Named::ArrowLeft) => {
                self.settle();
                return Keyed::Back;
            }
            Key::Named(Named::Enter) => self.act(Do::Change),
            Key::Named(Named::Tab) => self.act(Do::Find),
            Key::Character("a") => self.act(Do::Add),
            Key::Character("x") => self.act(Do::Reset),
            Key::Character("d") | Key::Named(Named::Delete) => self.act(Do::Unbind),
            Key::Character("n") => self.act(Do::New),
            Key::Character("c") => self.act(Do::Clash),
            Key::Character("u") => self.act(Do::Undo),
            Key::Character("/") => self.act(Do::Search),
            Key::Character("f") => {
                let i = Show::ALL.iter().position(|s| *s == self.show).unwrap_or(0);
                self.show = Show::ALL[(i + 1) % Show::ALL.len()];
                self.keep_in_view()
            }
            _ => Task::none(),
        })
    }

    fn update(&mut self, _settings: &mut Settings, msg: Msg, ctx: &Ctx) -> Task<Msg> {
        match msg {
            Msg::Loaded(Ok(layers)) => {
                self.layers = Some(layers);
                self.rebuild();
                Task::none()
            }
            Msg::Loaded(Err(why)) => {
                self.why = Some(why);
                Task::none()
            }
            Msg::Applied(change, result) => self.applied(change, result),
            Msg::Chord(wait, answer) => {
                if wait == self.waits && self.waiting() {
                    self.pressed(answer);
                }
                self.keep_in_view()
            }
            Msg::Apps(apps) => {
                self.apps = apps;
                Task::none()
            }
            Msg::Scrolled(y, height) => {
                self.scroll = (y, height);
                Task::none()
            }
            Msg::Query(q) => {
                self.typing = true;
                self.query = q;
                self.at = None;
                self.set = 0;
                self.keep_in_view()
            }
            Msg::QueryDone => self.typed(),
            Msg::PickQuery(q) => {
                if let Some(Editor::Pick { query, at, what }) = &mut self.editor {
                    // the two that ask further come first; a match is what was meant
                    let more = if *what == Pick::Action && !q.trim().is_empty() {
                        2
                    } else {
                        0
                    };
                    *query = q;
                    *at = more;
                }
                self.pick_step(0)
            }
            Msg::Show(i) => {
                self.show = Show::ALL[i.min(Show::ALL.len() - 1)];
                self.keep_in_view()
            }
            Msg::Row(what) => {
                let again = self.at.as_ref() == Some(&what);
                self.editor = None;
                if again {
                    return self.act(Do::Change);
                }
                self.at = Some(what);
                self.set = 0;
                Task::none()
            }
            Msg::Set(i) => {
                self.set = i;
                Task::none()
            }
            Msg::PickRow(i) => {
                if let Some(Editor::Pick { at, .. }) = &mut self.editor {
                    *at = i;
                }
                self.picked_choice(ctx)
            }
            Msg::PickEnter => self.picked_choice(ctx),
            Msg::Do(what) => self.act(what),
        }
    }
}
