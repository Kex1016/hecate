//! The notification list and its rules, with no D-Bus in it (so the rules are tested on their
//! own). Same rules and same file as `services/Notifications.qml`:
//!
//! - Every notification goes to the list (the history). It pops up unless its app's rule says
//!   no ([`super::rules`]), popups are held off (the quick panel is open), it is quiet
//!   ([`Store::hush`]) or it is a Claude permission request (those have their own toast and
//!   only go to the history).
//! - It is quiet while do-not-disturb is on, by its switch or by the clock, while something is
//!   fullscreen and while the screen is seen. What arrives then is `held`; urgent ones, alarms
//!   and calls come through as the config says.
//! - A copy or download that moves its bar is one notification: it stays in its place, makes no
//!   sound and counts as unread once, when it is done.
//! - A popup times out after its own `expire_timeout`, or the config's
//!   `notifications.timeout` when the app left it to the server (-1). 0 never times out.
//!   Urgent ones (critical, the `permission` category, Claude asking to allow something) never
//!   time out, nor does one that is `pinned` (a reply is being typed in it). A timed-out popup stays in the history, except a transient one, which goes.
//! - The history holds the newest [`HISTORY`] closed ones; what is on screen or waits for an
//!   answer is never dropped.
//! - The history is `$XDG_CACHE_HOME/quickshell/notifications/notifications.json`, written on
//!   every add and remove, in the QML shell's format (hecate-mcp reads it too). The picture of
//!   a notification is deleted with it.
//! - What it knows about the apps ([`Seen`]) and the do-not-disturb switch are kept in
//!   `$XDG_STATE_HOME/quickshell/user/notifications.json`.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::rules::{self, Hush, Rules, Switch, Why};
use crate::panels::widgets::time::Local;

/// How many closed notifications the history holds; the oldest ones go first.
const HISTORY: usize = 500;
/// How many apps are remembered; the ones not heard of for longest go first.
const APPS: usize = 100;

/// Why a notification closed (`NotificationClosed`'s reason).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum CloseReason {
    Expired = 1,
    Dismissed = 2,
    /// The app called `CloseNotification`.
    Closed = 3,
    Undefined = 4,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    Critical,
}

impl Urgency {
    pub fn from_byte(b: u8) -> Urgency {
        match b {
            0 => Urgency::Low,
            2 => Urgency::Critical,
            _ => Urgency::Normal,
        }
    }

    /// The file's form. The QML shell wrote whatever Quickshell's enum printed, so reading
    /// takes numbers and names.
    pub fn as_str(self) -> &'static str {
        match self {
            Urgency::Low => "low",
            Urgency::Normal => "normal",
            Urgency::Critical => "critical",
        }
    }

    pub fn parse(s: &str) -> Urgency {
        let s = s.to_ascii_lowercase();
        if s == "0" || s.contains("low") {
            Urgency::Low
        } else if s == "2" || s.contains("critical") {
            Urgency::Critical
        } else {
            Urgency::Normal
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    pub identifier: String,
    pub text: String,
}

/// The reply line an app offers (the `inline-reply` action and its `x-kde-reply-*` hints).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplyLine {
    /// The button that opens it.
    pub label: String,
    pub placeholder: String,
    /// The button that sends it.
    pub submit: String,
}

/// The action that means "I take a reply".
pub const REPLY: &str = "inline-reply";

/// One notification, live (its app can still be told about actions) or from the file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Notification {
    /// The D-Bus id, which is also the shell's id: one counter that starts above every id in
    /// the file.
    pub id: u32,
    pub app_name: String,
    /// An icon name, a path or a `file://` URL, as the app sent it.
    pub app_icon: String,
    pub summary: String,
    /// The body with the app's markup (`<b>`, `<i>`, `<u>`, `<a href>`, `<img>`).
    pub body: String,
    /// A path, `file://` URL or icon name; pixel data is saved as a PNG under the cache and
    /// given here as its path.
    pub image: String,
    pub actions: Vec<Action>,
    pub reply: Option<ReplyLine>,
    /// The `default` action is the notification itself (a click on the card), not a button.
    pub has_default_action: bool,
    pub urgency: Urgency,
    pub category: String,
    pub desktop_entry: String,
    /// When it arrived, ms since the epoch.
    pub time: i64,
    pub popup: bool,
    pub transient: bool,
    /// Stays after an action is invoked.
    pub resident: bool,
    /// A Claude permission request (hint `x-hecate-claude-request`).
    pub claude_request: bool,
    /// The session's request it says it is about, by that hint. Any program can say so.
    pub request_id: String,
    /// Never times out (see [`is_urgent`]).
    pub urgent: bool,
    /// The `value` hint, 0 to 100: how far a copy or download has got.
    pub progress: Option<u8>,
    /// When its popup times out, ms since the epoch.
    pub expires: Option<i64>,
    /// Still tracked by the server: its actions can be invoked. False for ones from the file.
    pub live: bool,
    /// Not looked at yet.
    pub unread: bool,
    /// It was quiet when it came, so it didn't pop up.
    pub held: bool,
    /// Its popup stays: a reply is being typed in it.
    pub pinned: bool,
    /// The app's name on the bus.
    pub sender: String,
    /// Another one for every arrival, a replacement's too, which keeps the id.
    pub serial: u64,
}

impl Notification {
    /// The name its app's rule is under.
    pub fn key(&self) -> String {
        rules::key(&self.app_name)
    }

    /// On screen, or waiting for an answer.
    fn open(&self) -> bool {
        self.popup || (self.live && (self.urgent || self.claude_request))
    }

    /// A copy or download that is still going.
    pub fn in_progress(&self) -> bool {
        self.progress.is_some_and(|p| p < 100)
    }
}

/// What is known about an app that sent something.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Seen {
    /// When it last sent one, ms since the epoch.
    pub last: i64,
    /// The local day of `last` (20261223) and how many came on it.
    pub day: i64,
    pub count: u32,
    /// It offered a reply line once.
    pub replies: bool,
}

/// The local day of an instant, as [`Seen::day`].
pub fn day(ms: i64) -> i64 {
    let t = Local::at(ms);
    i64::from(t.year) * 10_000 + i64::from(t.month + 1) * 100 + i64::from(t.day)
}

/// The state file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    pub switch: Switch,
    /// By [`rules::key`].
    pub apps: BTreeMap<String, Seen>,
}

/// What an app sent, already taken apart.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Incoming {
    pub app_name: String,
    pub replaces_id: u32,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    /// Pairs of (identifier, text).
    pub actions: Vec<Action>,
    pub urgency: Urgency,
    pub category: String,
    pub desktop_entry: String,
    pub image: String,
    pub transient: bool,
    pub resident: bool,
    pub claude_request: bool,
    pub request_id: String,
    /// The `value` hint, 0 to 100.
    pub progress: Option<u8>,
    pub reply: Option<ReplyLine>,
    /// The app plays its own sound, or wants none.
    pub suppress_sound: bool,
    pub sender: String,
    /// ms; -1 the server's choice, 0 never.
    pub expire_timeout: i32,
}

/// Critical, or a request that needs an answer (the `permission` category, or Claude asking
/// whether it may do something). Kept in step with the QML shell's `isUrgent`.
pub fn is_urgent(n: &Incoming) -> bool {
    if n.urgency == Urgency::Critical {
        return true;
    }
    if n.category == "permission" || n.category == "permission.request" {
        return true;
    }
    let app = n.app_name.to_lowercase();
    let summary = n.summary.to_lowercase();
    app.contains("claude")
        && ["permission", "allow", "approve"]
            .iter()
            .any(|w| summary.contains(w))
}

/// What a change means for the apps: signals to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outgoing {
    Closed(u32, CloseReason),
    Action(u32, String),
}

/// Whether a category is one of a kind: `alarm` is, and so is `alarm.ringing`.
fn category_is(category: &str, kind: &str) -> bool {
    category
        .strip_prefix(kind)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Store {
    /// Oldest first.
    pub list: Vec<Notification>,
    pub rules: Rules,
    /// The do-not-disturb switch and the apps, as the state file has them.
    pub kept: Kept,
    /// Popups held off by a panel (the quick panel open).
    pub popups_inhibited: bool,
    /// Something is fullscreen on the focused screen.
    pub fullscreen: bool,
    /// The screen is shared, or something else captures it.
    pub shared: bool,
    /// The recorder records it.
    pub recording: bool,
    /// The recording is over, though the last [`Store::situation`] doesn't know it yet.
    pub recorded: bool,
    /// The quiet of a fullscreen window or a shared screen was ended by hand: it stays so until
    /// that is over.
    ended: bool,
    /// It was quiet when last looked at ([`Store::settle`]).
    was_quiet: bool,
    /// The sound the last [`Store::notify`] asks for.
    ring: Option<String>,
    next_id: u32,
    /// How many arrived.
    serial: u64,
}

impl Store {
    pub fn new(list: Vec<Notification>) -> Store {
        let next_id = list.iter().map(|n| n.id).max().unwrap_or(0).saturating_add(1);
        let mut store = Store {
            list,
            next_id: next_id.max(1),
            ..Default::default()
        };
        store.drop_old();
        store
    }

    fn take_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).unwrap_or(1);
        id
    }

    pub fn get(&self, id: u32) -> Option<&Notification> {
        self.list.iter().find(|n| n.id == id)
    }

    fn get_mut(&mut self, id: u32) -> Option<&mut Notification> {
        self.list.iter_mut().find(|n| n.id == id)
    }

    /// The popups, oldest first.
    pub fn popups(&self) -> impl Iterator<Item = &Notification> {
        self.list.iter().filter(|n| n.popup)
    }

    pub fn unread(&self) -> u32 {
        self.list.iter().filter(|n| n.unread).count() as u32
    }

    // ── quiet ────────────────────────────────────────────────────────────────────────────

    /// Do not disturb, by its switch or by the clock.
    pub fn dnd(&self, now: i64) -> Option<Hush> {
        self.kept.switch.hush(&self.rules.hours, now)
    }

    /// Why nothing pops up at `now`, if so.
    pub fn hush(&self, now: i64) -> Option<Hush> {
        let because = |on: bool, why| (on && !self.ended).then_some(Hush { why, until: None });
        self.dnd(now)
            .or_else(|| because(self.screen_seen(), Why::Shared))
            .or_else(|| because(self.fullscreen && self.rules.in_fullscreen, Why::Fullscreen))
    }

    pub fn set_silent(&mut self, on: bool, now: i64) {
        let hours = self.rules.hours.clone();
        self.kept.switch.set(on, &hours, now);
        self.settle(now);
    }

    /// Ends the quiet, whatever it is for.
    pub fn end_quiet(&mut self, now: i64) {
        if self.dnd(now).is_some() {
            self.set_silent(false, now);
        }
        self.ended = self.watched() || self.fullscreen;
        self.settle(now);
    }

    /// What is on the screen, and who sees it.
    pub fn situation(&mut self, fullscreen: bool, shared: bool, recording: bool, now: i64) {
        let watched = shared || recording;
        // something new to be quiet for
        if (fullscreen && !self.fullscreen) || (watched && !self.watched()) || !(fullscreen || watched) {
            self.ended = false;
        }
        self.fullscreen = fullscreen;
        self.shared = shared;
        self.recording = recording;
        self.recorded = false;
        self.settle(now);
    }

    /// Whether a notification pops up while it is quiet.
    fn comes_through(&self, n: &Notification, rule_through: bool) -> bool {
        let t = &self.rules.through;
        rule_through
            || (t.urgent && n.urgent)
            || (t.alarms && category_is(&n.category, "alarm"))
            || (t.calls && category_is(&n.category, "call"))
    }

    pub fn set_rules(&mut self, rules: Rules, now: i64) {
        if rules.hours.enable != self.rules.hours.enable {
            // off the clock, it stays as it is; onto it, the hours have the say
            let on = !rules.hours.enable && self.dnd(now).is_some();
            self.kept.switch = Switch { on, instead: None };
        }
        self.rules = rules;
        self.settle(now);
    }

    /// The screen is shared or recorded.
    fn watched(&self) -> bool {
        self.shared || (self.recording && !self.recorded)
    }

    /// And that keeps popups away.
    pub fn screen_seen(&self) -> bool {
        self.watched() && self.rules.while_shared && !self.ended
    }

    /// Brings the popups in line after the quiet came or went.
    pub fn settle(&mut self, now: i64) {
        let quiet = self.hush(now).is_some();
        if quiet {
            for i in 0..self.list.len() {
                let n = &self.list[i];
                if !n.popup || n.pinned {
                    continue;
                }
                let through = self.rules.app(&n.key(), now).through;
                if !self.comes_through(n, through) {
                    let n = &mut self.list[i];
                    n.popup = false;
                    n.expires = None;
                    n.held = n.unread;
                }
            }
        } else if self.was_quiet {
            let after = self.rules.after && !self.popups_inhibited;
            let timeout = self.rules.timeout.max(0);
            for n in self.list.iter_mut().filter(|n| n.held) {
                n.held = false;
                if after && n.unread {
                    n.popup = true;
                    n.expires = (!n.urgent).then_some(now + timeout);
                }
            }
        }
        self.was_quiet = quiet;
    }

    /// When the quiet next changes by itself.
    pub fn next_quiet(&self, now: i64) -> Option<i64> {
        self.kept.switch.next(&self.rules.hours, now)
    }

    // ── what arrives ─────────────────────────────────────────────────────────────────────

    /// The live notification that `n` takes the place of. Any program may replace any (a script
    /// run again has another name on the bus), except one that waits for an answer: what is typed
    /// or pressed in it is meant for the program that asked.
    fn replaced(&self, n: &Incoming) -> Option<usize> {
        let i = self
            .list
            .iter()
            .position(|o| n.replaces_id != 0 && o.id == n.replaces_id && o.live)?;
        let old = &self.list[i];
        let waits = old.pinned || old.has_default_action || !old.actions.is_empty();
        (old.sender == n.sender || !waits).then_some(i)
    }

    /// A copy or download moving its bar: the same message, not a new one.
    pub fn is_step(&self, n: &Incoming) -> bool {
        n.progress.is_some_and(|p| p < 100)
            && self.replaced(n).is_some_and(|i| self.list[i].progress.is_some())
    }

    /// A new notification (or a replacement of a live one). Returns its id.
    pub fn notify(&mut self, n: Incoming, now: i64) -> u32 {
        let urgent = is_urgent(&n);
        let moved = self.is_step(&n);
        let replacing = self.replaced(&n);
        let old = replacing.map(|i| self.list.remove(i));
        self.serial += 1;
        let id = old.as_ref().map_or_else(|| self.take_id(), |o| o.id);
        let has_default_action = n.actions.iter().any(|a| a.identifier == "default");
        let mut new = Notification {
            id,
            app_name: n.app_name,
            app_icon: n.app_icon,
            summary: n.summary,
            body: n.body,
            image: n.image,
            actions: n
                .actions
                .into_iter()
                .filter(|a| a.identifier != "default" && a.identifier != REPLY)
                .collect(),
            reply: n.reply,
            has_default_action,
            urgency: n.urgency,
            category: n.category,
            desktop_entry: n.desktop_entry,
            time: now,
            transient: n.transient,
            resident: n.resident,
            claude_request: n.claude_request,
            request_id: n.request_id,
            urgent,
            progress: n.progress,
            live: true,
            pinned: old.as_ref().is_some_and(|o| o.pinned),
            sender: n.sender,
            serial: self.serial,
            ..Default::default()
        };
        let rule = self.rules.app(&new.key(), now);
        let muted = rule.muted.is_some();
        let going = new.in_progress();
        if !moved {
            self.count(&new, now);
        }
        if !rule.reply {
            new.reply = None;
        }

        let quiet = self.hush(now).is_some() && !self.comes_through(&new, rule.through);
        let wanted = !new.claude_request && !muted;
        let was_popup = old.as_ref().is_some_and(|o| o.popup);
        let shown = wanted && rule.popups && !self.popups_inhibited;
        new.held = shown && quiet;
        // one whose toast is gone stays gone until it is done
        new.popup = new.pinned || (shown && !quiet && (was_popup || !moved));
        if new.popup && !urgent && n.expire_timeout != 0 {
            let ms = if n.expire_timeout < 0 {
                self.rules.timeout.max(0)
            } else {
                i64::from(n.expire_timeout)
            };
            new.expires = Some(now + ms);
        }
        new.unread = !self.popups_inhibited && (old.as_ref().is_some_and(|o| o.unread) || (wanted && !going));
        let finished = old.as_ref().is_some_and(Notification::in_progress);
        self.ring = (rule.sound
            && wanted
            && !quiet
            && !going
            && !n.suppress_sound
            // a toast that only changes its words says nothing
            && (!was_popup || finished))
            .then_some(rule.sound_name);

        match (replacing, old) {
            (Some(i), Some(old)) if moved => {
                new.time = old.time;
                self.list.insert(i, new);
            }
            _ => self.list.push(new),
        }
        id
    }

    /// The sound the last notification asks for, once.
    pub fn take_ring(&mut self) -> Option<String> {
        self.ring.take()
    }

    /// Remembers who sent it.
    fn count(&mut self, n: &Notification, now: i64) {
        let today = day(now);
        let apps = &mut self.kept.apps;
        let seen = apps.entry(n.key()).or_default();
        if seen.day != today {
            seen.day = today;
            seen.count = 0;
        }
        seen.count = seen.count.saturating_add(1);
        seen.last = now;
        seen.replies |= n.reply.is_some();
        while apps.len() > APPS {
            let Some(oldest) = apps.iter().min_by_key(|(_, s)| s.last).map(|(k, _)| k.clone()) else {
                break;
            };
            apps.remove(&oldest);
        }
    }

    /// The next popup timeout, if any.
    pub fn next_expiry(&self) -> Option<i64> {
        self.list
            .iter()
            .filter(|n| n.popup && !n.pinned)
            .filter_map(|n| n.expires)
            .min()
    }

    /// The next time something changes by itself.
    pub fn next(&self, now: i64) -> Option<i64> {
        self.next_expiry().into_iter().chain(self.next_quiet(now)).min()
    }

    /// Time popups out.
    pub fn tick(&mut self, now: i64) -> Vec<Outgoing> {
        let mut out = Vec::new();
        for n in &mut self.list {
            if n.popup && !n.pinned && n.expires.is_some_and(|t| t <= now) {
                n.expires = None;
                n.popup = false;
            }
        }
        self.settle(now);
        out.extend(self.drop_spent());
        out
    }

    /// Transient ones leave once they are not shown, nor will be. While popups are held off, the
    /// quick panel is open and shows the list instead.
    pub fn drop_spent(&mut self) -> Vec<Outgoing> {
        let mut out = Vec::new();
        if self.popups_inhibited {
            return out;
        }
        let gone: Vec<u32> = self
            .list
            .iter()
            .filter(|n| n.transient && !n.popup && !n.held)
            .map(|n| n.id)
            .collect();
        for id in gone {
            if let Some(n) = self.remove(id)
                && n.live
            {
                out.push(Outgoing::Closed(id, CloseReason::Expired));
            }
        }
        out
    }

    /// The history has an end: every change goes through all of it. What is still open stays.
    pub fn drop_old(&mut self) -> Vec<Outgoing> {
        let closed = self.list.iter().filter(|n| !n.open()).count();
        let mut over = closed.saturating_sub(HISTORY);
        let mut out = Vec::new();
        self.list.retain(|n| {
            if over == 0 || n.open() {
                return true;
            }
            over -= 1;
            if n.live {
                out.push(Outgoing::Closed(n.id, CloseReason::Expired));
            }
            false
        });
        out
    }

    fn remove(&mut self, id: u32) -> Option<Notification> {
        let i = self.list.iter().position(|n| n.id == id)?;
        Some(self.list.remove(i))
    }

    /// The user dismissed them.
    pub fn discard(&mut self, ids: &[u32]) -> Vec<Outgoing> {
        ids.iter()
            .filter_map(|&id| self.remove(id))
            .filter(|n| n.live)
            .map(|n| Outgoing::Closed(n.id, CloseReason::Dismissed))
            .collect()
    }

    pub fn discard_all(&mut self) -> Vec<Outgoing> {
        let ids: Vec<u32> = self.list.iter().map(|n| n.id).collect();
        self.discard(&ids)
    }

    /// The app closed it. Returns whether it existed.
    pub fn close(&mut self, id: u32) -> bool {
        self.remove(id).is_some()
    }

    /// An action (or `default` for a click on the card). The notification goes unless it is
    /// resident. Nothing happens for one that isn't live or has no such action.
    pub fn invoke(&mut self, id: u32, action: &str) -> Vec<Outgoing> {
        let Some(n) = self.get(id) else {
            return vec![];
        };
        let known = if action == "default" {
            n.has_default_action
        } else {
            n.actions.iter().any(|a| a.identifier == action)
        };
        let mut out = Vec::new();
        if n.live && known {
            out.push(Outgoing::Action(id, action.to_owned()));
        }
        if !n.resident || !n.live {
            out.extend(self.discard(&[id]));
        }
        out
    }

    /// A reply went to the app: the notification is answered, so it goes unless it is resident.
    pub fn replied(&mut self, id: u32) -> Vec<Outgoing> {
        let Some(n) = self.get_mut(id) else {
            return vec![];
        };
        n.pinned = false;
        if n.resident {
            n.unread = false;
            n.held = false;
            self.timeout(id);
            return vec![];
        }
        self.discard(&[id])
    }

    /// Keep a popup up while a reply is typed in it, and let it go after.
    pub fn pin(&mut self, id: u32, on: bool, now: i64) {
        let timeout = self.rules.timeout.max(0);
        if let Some(n) = self.get_mut(id) {
            n.pinned = on;
            if !on && n.popup && n.expires.is_some() {
                n.expires = Some(now + timeout);
            }
        }
        if !on {
            self.settle(now);
        }
    }

    /// Take a popup down now (it stays in the history).
    pub fn timeout(&mut self, id: u32) {
        if let Some(n) = self.get_mut(id) {
            n.popup = false;
            n.expires = None;
        }
    }

    pub fn timeout_all(&mut self) {
        for n in &mut self.list {
            n.popup = false;
            n.expires = None;
        }
    }

    pub fn mark_all_read(&mut self) {
        for n in &mut self.list {
            n.unread = false;
            n.held = false;
        }
    }

    /// The history as the file holds it.
    pub fn to_json(&self) -> String {
        let v: Vec<Saved> = self
            .list
            .iter()
            .filter(|n| !n.transient)
            .map(Saved::from)
            .collect();
        serde_json::to_string_pretty(&v).unwrap_or_else(|_| "[]".into())
    }
}

/// One entry of `notifications.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Saved {
    notification_id: u32,
    actions: Vec<Action>,
    app_icon: String,
    app_name: String,
    body: String,
    image: String,
    summary: String,
    time: f64,
    urgency: Value,
}

impl From<&Notification> for Saved {
    fn from(n: &Notification) -> Saved {
        Saved {
            notification_id: n.id,
            actions: n.actions.clone(),
            app_icon: n.app_icon.clone(),
            app_name: n.app_name.clone(),
            body: n.body.clone(),
            image: n.image.clone(),
            summary: n.summary.clone(),
            time: n.time as f64,
            urgency: Value::String(n.urgency.as_str().into()),
        }
    }
}

/// Read the file. A broken file is an empty history (and is overwritten on the next change),
/// as in the QML shell.
pub fn parse(text: &str) -> Vec<Notification> {
    let saved: Vec<Saved> = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!("notifications: unreadable history, starting empty: {e}");
            return vec![];
        }
    };
    saved
        .into_iter()
        .map(|s| Notification {
            id: s.notification_id,
            app_name: s.app_name,
            app_icon: s.app_icon,
            summary: s.summary,
            body: s.body,
            image: s.image,
            // Actions mean nothing once the sender is gone.
            urgency: match &s.urgency {
                Value::String(u) => Urgency::parse(u),
                Value::Number(n) => Urgency::from_byte(n.as_u64().unwrap_or(1) as u8),
                _ => Urgency::Normal,
            },
            time: s.time as i64,
            ..Default::default()
        })
        .collect()
}

/// `$XDG_CACHE_HOME/quickshell/notifications/notifications.json`.
pub fn path() -> PathBuf {
    cache_dir().join("notifications/notifications.json")
}

/// Where pixel-data images are saved.
pub fn images_dir() -> PathBuf {
    cache_dir().join("notifications/images")
}

/// The pictures in [`images_dir`] that no notification of `list` has.
pub fn stray_images(dir: &Path, list: &[Notification]) -> Vec<PathBuf> {
    let used: HashSet<&str> = list.iter().map(|n| n.image.as_str()).collect();
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "png"))
        .filter(|p| !used.contains(p.to_string_lossy().as_ref()))
        .collect()
}

/// `$XDG_STATE_HOME/quickshell/user/notifications.json`.
pub fn kept_path() -> PathBuf {
    crate::panels::widgets::state::state_dir().join("user/notifications.json")
}

fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("quickshell")
}

/// Write the file atomically (a temp file, then rename).
pub fn save(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path)
}

/// Pixel data (`image-data`, `iiibiiay`) as RGBA8, for the PNG writer.
pub fn to_rgba(
    width: i32,
    height: i32,
    rowstride: i32,
    has_alpha: bool,
    bits: i32,
    channels: i32,
    data: &[u8],
) -> Option<(u32, u32, Vec<u8>)> {
    if width <= 0 || height <= 0 || rowstride <= 0 || bits != 8 || !(3..=4).contains(&channels) {
        return None;
    }
    let (w, h, stride, ch) = (
        width as usize,
        height as usize,
        rowstride as usize,
        channels as usize,
    );
    if has_alpha != (ch == 4) || stride < w * ch || data.len() < stride * (h - 1) + w * ch {
        return None;
    }
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = &data[y * stride..y * stride + w * ch];
        for px in row.chunks_exact(ch) {
            out.extend_from_slice(&px[..3]);
            out.push(if ch == 4 { px[3] } else { 255 });
        }
    }
    Some((w as u32, h as u32, out))
}

/// Encode RGBA8 as a PNG file.
pub fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = png::Encoder::new(file, width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().map_err(std::io::Error::other)?;
    w.write_image_data(rgba).map_err(std::io::Error::other)
}
