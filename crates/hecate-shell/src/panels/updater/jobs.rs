//! The installs the updater runs and the yes it asks for first, without any drawing or I/O.

use std::collections::HashMap;

use haiiro_iced::iced::keyboard::key::Physical;

use crate::core::arm::Arm;
use crate::services::updates::flatpak::{self, App, Compared};
use crate::services::updates::fwupd;

/// A yes that can't be typed by accident: it wakes after [`crate::core::arm::DELAY`], and
/// answers when the key comes up after being pressed exactly once.
///
/// The toolkit reports a held key's repeats as fresh presses, so a key that is down sends
/// many presses and one release.
#[derive(Debug, Default)]
pub struct Consent {
    pub arm: Arm,
    /// Per key that is down: how many presses, and whether the first could answer.
    down: HashMap<Physical, (u32, bool)>,
}

impl Consent {
    pub fn start(&mut self) {
        self.arm.start();
    }

    pub fn press(&mut self, key: Physical) {
        let ok = self.arm.press(&key, false);
        let entry = self.down.entry(key).or_insert((0, ok));
        entry.0 += 1;
    }

    /// Whether this release is a yes (when the key is the one that says yes).
    pub fn release(&mut self, key: &Physical) -> bool {
        let pressed = self.down.remove(key);
        self.arm.release(key);
        pressed == Some((1, true))
    }
}

/// What the person is asked.
#[derive(Debug, Clone, PartialEq)]
pub enum Question {
    /// An app whose new version may do more.
    App(Box<App>),
    Firmware(Box<fwupd::Device>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemState {
    Waiting,
    /// Comparing what it asks for now with what was agreed to.
    Checking,
    Running(f32),
    Done,
    Skipped(&'static str),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub app: App,
    pub state: ItemState,
}

/// Updating a list of refs, one after another.
#[derive(Debug, Default)]
pub struct AppsJob {
    pub items: Vec<Item>,
    /// The item being worked on.
    pub current: Option<usize>,
    /// Finish the current one, leave the rest.
    pub stop_after: bool,
    /// `4.2 MB/s 00:06`, while flatpak says.
    pub speed: Option<String>,
    /// What the items printed.
    pub lines: Vec<String>,
    /// Where the current item's lines start.
    from: usize,
    /// The ids flatpak may name as the current item's replacements.
    expected: Vec<String>,
    pub finished: bool,
    /// The disk was full.
    pub disk_full: bool,
}

const LINES: usize = 400;
pub const NOT_STARTED: &str = "not started";
pub const BY_YOU: &str = "skipped by you";
pub const ASKS_NEW: &str = "asks for more now";
pub const MOVED: &str = "replaced since the check";
pub const NOTHING: &str = "nothing to update";

impl AppsJob {
    /// `skip`: the refs the person said no to.
    pub fn new(apps: Vec<App>, skip: &[String]) -> AppsJob {
        let items = apps
            .into_iter()
            .map(|app| {
                let state = if skip.contains(&app.reference) {
                    ItemState::Skipped(BY_YOU)
                } else {
                    ItemState::Waiting
                };
                Item { app, state }
            })
            .collect();
        AppsJob {
            items,
            ..AppsJob::default()
        }
    }

    pub fn running(&self) -> bool {
        !self.finished && !self.items.is_empty()
    }

    /// The next item to start, now the current one; `None` when the job is over.
    pub fn next(&mut self) -> Option<&App> {
        if self.stop_after {
            for i in &mut self.items {
                if i.state == ItemState::Waiting {
                    i.state = ItemState::Skipped(NOT_STARTED);
                }
            }
        }
        self.speed = None;
        self.current = self.items.iter().position(|i| i.state == ItemState::Waiting);
        let Some(at) = self.current else {
            self.finished = true;
            return None;
        };
        self.from = self.lines.len();
        self.expected.clear();
        self.items[at].state = ItemState::Checking;
        Some(&self.items[at].app)
    }

    /// The arguments that update the current item, given what it asks for now: its commit is
    /// pinned where flatpak allows it, so what is installed is what was compared. `None`: it
    /// is not to be installed (and is marked so).
    pub fn allowed(&mut self, found: Compared) -> Option<Vec<String>> {
        let item = &mut self.items[self.current?];
        let app = &item.app;
        let Compared {
            commit,
            asks,
            moved,
            via,
        } = found;
        if !app.runtime {
            if commit.is_none() {
                item.state = ItemState::Failed(format!("{} didn't answer", app.origin));
                return None;
            }
            if moved != app.moved.as_ref().map(|m| m.reference.clone()) {
                item.state = ItemState::Skipped(MOVED);
                return None;
            }
            if asks.iter().any(|a| !app.more.contains(a)) {
                item.state = ItemState::Skipped(ASKS_NEW);
                return None;
            }
        }
        let mut args = vec!["update".to_owned(), app.inst.flag().to_owned(), "-y".to_owned()];
        // the system helper refuses a named commit to anyone but root, and a replaced app's
        // commit belongs to the other ref
        let pin = app.inst == flatpak::Inst::User && !app.runtime && app.moved.is_none();
        if let Some(commit) = commit.filter(|_| pin) {
            args.push(format!("--commit={commit}"));
        }
        args.push(app.reference.clone());
        self.expected = via;
        item.state = ItemState::Running(0.);
        Some(args)
    }

    pub fn line(&mut self, line: String) {
        if let Some(Item {
            state: ItemState::Running(at),
            ..
        }) = self.current.and_then(|i| self.items.get_mut(i))
        {
            if let Some(p) = flatpak::progress(&line) {
                *at = p.max(*at);
            }
            if let Some(s) = flatpak::speed(&line) {
                self.speed = Some(s);
            }
        }
        self.lines.push(line);
        if self.lines.len() > LINES {
            let over = self.lines.len() - LINES;
            self.lines.drain(..over);
            self.from = self.from.saturating_sub(over);
        }
    }

    /// The current item's command ended.
    pub fn exit(&mut self, code: i32) {
        let Some(at) = self.current else { return };
        let said = &self.lines[self.from.min(self.lines.len())..];
        let nothing = said
            .iter()
            .any(|l| matches!(l.trim(), "Nothing to update." | "Nothing to do."));
        // what flatpak replaced on the way, held against what was asked about
        let item = &self.items[at].app;
        let mut parts = item
            .reference
            .strip_prefix("app/")
            .unwrap_or(&item.reference)
            .split('/');
        let (id, branch) = (parts.next().unwrap_or_default(), parts.nth(1).unwrap_or_default());
        let mut ids = vec![id.to_owned()];
        ids.extend(self.expected.iter().cloned());
        let said = said.join("\n");
        let unasked = ids
            .iter()
            .flat_map(|id| flatpak::favored(&said, id, branch))
            .map(|(new, _)| new)
            .find(|new| !self.expected.contains(new));
        self.items[at].state = if let Some(new) = unasked.filter(|_| !item.runtime) {
            ItemState::Failed(format!(
                "flatpak put {new} in its place, which you weren't asked about"
            ))
        } else if code == 0 && nothing {
            ItemState::Skipped(NOTHING)
        } else if code == 0 {
            ItemState::Done
        } else {
            let (why, disk) = flatpak::failure(&self.lines[self.from.min(self.lines.len())..]);
            self.disk_full |= disk;
            ItemState::Failed(why)
        };
    }

    /// How far the whole job is, by size.
    pub fn fraction(&self) -> f32 {
        let weigh = |i: &Item| i.app.size.max(1) as f32;
        let counted = self
            .items
            .iter()
            .filter(|i| !matches!(i.state, ItemState::Skipped(_)));
        let total: f32 = counted.clone().map(weigh).sum();
        if total == 0. {
            return 1.;
        }
        counted
            .map(|i| {
                weigh(i)
                    * match i.state {
                        ItemState::Running(f) => f,
                        ItemState::Done | ItemState::Failed(_) => 1.,
                        _ => 0.,
                    }
            })
            .sum::<f32>()
            / total
    }

    /// Bytes: fetched so far (as far as the percentages tell), and in all.
    pub fn fetched(&self) -> (u64, u64) {
        let mut done = 0.;
        let mut all = 0;
        for i in &self.items {
            if matches!(i.state, ItemState::Skipped(_)) {
                continue;
            }
            all += i.app.size;
            done += i.app.size as f32
                * match i.state {
                    ItemState::Running(f) => f,
                    ItemState::Done => 1.,
                    _ => 0.,
                };
        }
        (done as u64, all)
    }

    pub fn failed(&self) -> impl Iterator<Item = (&App, &str)> {
        self.items.iter().filter_map(|i| match &i.state {
            ItemState::Failed(why) => Some((&i.app, why.as_str())),
            _ => None,
        })
    }

    pub fn done(&self) -> impl Iterator<Item = &App> {
        self.items
            .iter()
            .filter(|i| i.state == ItemState::Done)
            .map(|i| &i.app)
    }

    /// The end, in words: what was updated, then what wasn't and why.
    pub fn summary(&self) -> Vec<String> {
        let mut said = Vec::new();
        let apps = self.done().filter(|a| !a.runtime).count();
        let runtimes = self.done().filter(|a| a.runtime).count();
        let count = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        match (apps, runtimes) {
            (0, 0) => said.push("Nothing was updated.".into()),
            (a, 0) => said.push(format!("{} updated.", count(a, "app"))),
            (0, r) => said.push(format!("{} updated.", count(r, "runtime"))),
            (a, r) => said.push(format!(
                "{} and {} updated.",
                count(a, "app"),
                count(r, "runtime")
            )),
        }
        for i in &self.items {
            match &i.state {
                ItemState::Failed(why) => said.push(format!("{} was not: {why}.", i.app.name)),
                ItemState::Skipped(why) if *why == ASKS_NEW => {
                    said.push(format!("{} asks for more now than you saw.", i.app.name))
                }
                ItemState::Skipped(why) if *why == MOVED => {
                    said.push(format!("{} has been replaced since you looked.", i.app.name))
                }
                ItemState::Skipped(why) if *why == NOTHING => {
                    said.push(format!("{} was not: flatpak had nothing to update.", i.app.name))
                }
                ItemState::Skipped(why) if *why == BY_YOU => {
                    said.push(format!("{} stays on {}.", i.app.name, i.app.from))
                }
                _ => {}
            }
        }
        said
    }
}

/// Installing firmware on one device.
#[derive(Debug, Default)]
pub struct FwJob {
    pub device: fwupd::Device,
    /// What fwupd says it is doing.
    pub stage: String,
    pub fraction: f32,
    /// What the device asks the person to do while it is written.
    pub request: Option<String>,
    pub lines: Vec<String>,
    /// `None` while it runs.
    pub result: Option<Result<(), String>>,
}

impl FwJob {
    pub fn new(device: fwupd::Device) -> FwJob {
        FwJob {
            device,
            stage: "starting".into(),
            ..FwJob::default()
        }
    }

    pub fn running(&self) -> bool {
        self.result.is_none()
    }

    pub fn line(&mut self, line: String) {
        match fwupd::progress(&line) {
            Some((stage, at)) => {
                self.stage = stage.to_lowercase();
                self.fraction = at;
            }
            None => {
                self.lines.push(super::logic::said(&line));
                if self.lines.len() > LINES {
                    self.lines.remove(0);
                }
            }
        }
    }

    pub fn exit(&mut self, code: i32) {
        self.result = Some(if code == 0 {
            Ok(())
        } else {
            Err(self
                .lines
                .iter()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map_or_else(
                    || format!("fwupd failed (exit code {code})"),
                    |l| l.trim().to_owned(),
                ))
        });
    }

    /// The new version takes over at a restart.
    pub fn waits_for_restart(&self) -> bool {
        self.device.reboot || self.device.capsule
    }
}
