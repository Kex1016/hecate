//! Claude's own toast layer (`SessionsToasts.qml`). Permission requests and done notices are
//! drawn from the session list, not through the notification service, so do-not-disturb has
//! no say over a request that is waiting for you:
//!
//! - permission toasts are always shown and stay until answered. Nothing answers them for
//!   you: no timeout, no default.
//! - done toasts follow do-not-disturb, go after 8 seconds or a click, and are only shown for
//!   a session that finished just now.
//!
//! A fullscreen window on the focused output hides the layer (the bar's badge counts what
//! waits); the requests stay where they are and show again afterwards.

use std::collections::HashSet;

use super::format;
use crate::services::claude::bridge::{Request, Session};

pub const MAX_SHOWN: usize = 3;
/// A done notice goes by itself after this long.
pub const DONE_MS: i64 = 8000;
/// A session counts as just finished for this long after it says so.
pub const FRESH_MS: i64 = 15_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Permission,
    Done,
}

/// A toast holds a snapshot of the session, so the close frames still have something to draw
/// after the session has moved on.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub key: String,
    pub kind: Kind,
    pub shown: bool,
    pub session_id: String,
    pub request_id: String,
    pub repo: String,
    pub verb: String,
    pub subject: String,
    pub command: String,
    /// The command was cut before it got here.
    pub command_cut: bool,
    pub summary: String,
    pub error: String,
    pub can_always: bool,
    pub always_label: String,
    pub always_where: String,
    /// Epoch ms, 0 for none.
    pub expire_at: i64,
}

/// The key of a request's toast.
pub fn request_key(id: &str) -> String {
    format!("p:{id}")
}

#[derive(Debug, Default)]
pub struct Toasts {
    pub entries: Vec<Entry>,
    /// Done notices already considered, so a session is toasted once per finish.
    seen: HashSet<String>,
}

impl Toasts {
    /// Bring the entries in line with the lists (`sync`).
    pub fn sync(&mut self, sessions: &[Session], requests: &[Request], silent: bool, now: i64) {
        let mut live: HashSet<String> = HashSet::new();
        for r in requests {
            let key = request_key(&r.id);
            live.insert(key.clone());
            if !self.entries.iter().any(|e| e.key == key) {
                // above the done notices, under the requests already there: a click on its way
                // to one of those must not meet this one
                let at = self
                    .entries
                    .iter()
                    .position(|e| e.kind != Kind::Permission)
                    .unwrap_or(self.entries.len());
                self.entries.insert(
                    at,
                    Entry {
                        key,
                        kind: Kind::Permission,
                        shown: true,
                        session_id: r.session_id.clone(),
                        request_id: r.id.clone(),
                        repo: format::repo(&r.dir, &r.cwd),
                        verb: format::does(r),
                        subject: if r.subject.is_empty() {
                            r.tool.clone()
                        } else {
                            r.subject.clone()
                        },
                        command: r.detail.clone(),
                        command_cut: r.detail_cut,
                        summary: String::new(),
                        error: String::new(),
                        can_always: r.can_always,
                        always_label: r.always_label.clone(),
                        always_where: r.always_where.clone(),
                        expire_at: 0,
                    },
                );
            }
        }
        for s in sessions {
            if s.state != "done" || s.done_at <= 0 {
                continue;
            }
            let key = format!("d:{}:{}", s.id, s.done_at);
            live.insert(key.clone());
            if !self.seen.insert(key.clone()) {
                continue;
            }
            if silent || now - s.done_at >= FRESH_MS {
                continue;
            }
            self.entries.push(Entry {
                key,
                kind: Kind::Done,
                shown: true,
                session_id: s.id.clone(),
                request_id: String::new(),
                repo: format::repo(&s.dir, &s.cwd),
                verb: String::new(),
                subject: String::new(),
                command: String::new(),
                command_cut: false,
                summary: format::first_line(&s.summary, 90),
                error: s.error.clone(),
                can_always: false,
                always_label: String::new(),
                always_where: String::new(),
                expire_at: now + DONE_MS,
            });
        }
        // what is no longer true (answered, dismissed, started again) closes
        for e in &mut self.entries {
            if !live.contains(&e.key) {
                e.shown = false;
            }
        }
        self.seen.retain(|k| live.contains(k));
    }

    /// Done notices end themselves.
    pub fn expire(&mut self, now: i64) {
        for e in &mut self.entries {
            if e.shown && e.kind == Kind::Done && e.expire_at > 0 && now >= e.expire_at {
                e.shown = false;
            }
        }
    }

    /// Do-not-disturb pulls a done notice that has not been dismissed yet.
    pub fn silence(&mut self) {
        for e in &mut self.entries {
            if e.kind == Kind::Done {
                e.shown = false;
            }
        }
    }

    pub fn close(&mut self, key: &str) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.key == key) {
            e.shown = false;
        }
    }

    /// The close frames have played.
    pub fn drop_entry(&mut self, key: &str) {
        self.entries.retain(|e| e.key != key || e.shown);
    }

    /// Whether anything is on screen or still closing.
    pub fn any(&self) -> bool {
        !self.entries.is_empty()
    }

    /// Whether a done notice is waiting to expire (so the clock must tick).
    pub fn ticking(&self) -> bool {
        self.entries
            .iter()
            .any(|e| e.shown && e.kind == Kind::Done && e.expire_at > 0)
    }

    /// What the stack shows: permissions first, at most [`MAX_SHOWN`] of the shown ones; the
    /// closing ones stay for their frames. Returns the entries to draw.
    pub fn visible(&self) -> Vec<&Entry> {
        let mut shown = 0;
        self.entries
            .iter()
            .filter(|e| {
                if !e.shown {
                    return true;
                }
                shown += 1;
                shown <= MAX_SHOWN
            })
            .collect()
    }

    /// How many shown toasts the stack leaves out.
    pub fn more(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.shown)
            .count()
            .saturating_sub(MAX_SHOWN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(id: &str, session: &str) -> Request {
        Request {
            id: id.into(),
            session_id: session.into(),
            dir: "~/src/cakeos".into(),
            verb: "run".into(),
            subject: "nix build".into(),
            detail: "nix build .#x".into(),
            can_always: true,
            ..Request::default()
        }
    }

    fn done(id: &str, at: i64) -> Session {
        Session {
            id: id.into(),
            state: "done".into(),
            done_at: at,
            dir: "~/src/hecate".into(),
            summary: "Fixed it.\nMore.".into(),
            ..Session::default()
        }
    }

    #[test]
    fn a_toast_says_how_long_a_written_file_is() {
        let mut r = request("a", "s");
        r.verb = "write".into();
        r.text_length = Some(5000);
        let mut t = Toasts::default();
        t.sync(&[], &[r], false, 0);
        assert_eq!(t.entries[0].verb, "write 5000 characters to");
    }

    #[test]
    fn a_request_toasts_until_answered_and_does_not_time_out() {
        let mut t = Toasts::default();
        t.sync(&[], &[request("r1", "s1")], false, 0);
        assert_eq!(t.entries.len(), 1);
        let e = &t.entries[0];
        assert_eq!(
            (e.kind, e.verb.as_str(), e.subject.as_str(), e.expire_at),
            (Kind::Permission, "run", "nix build", 0)
        );
        // a long wait changes nothing, and do-not-disturb has no say
        t.sync(&[], &[request("r1", "s1")], true, 10_000_000);
        t.expire(10_000_000);
        assert!(t.entries[0].shown);
        // answered: it closes, then the frames drop it
        t.sync(&[], &[], false, 0);
        assert!(!t.entries[0].shown);
        t.drop_entry("p:r1");
        assert!(t.entries.is_empty());
    }

    #[test]
    fn a_done_notice_comes_once_for_a_fresh_finish() {
        let mut t = Toasts::default();
        let s = [done("a", 1_000)];
        t.sync(&s, &[], false, 2_000);
        assert_eq!(t.entries.len(), 1);
        assert_eq!(t.entries[0].summary, "Fixed it.");
        assert_eq!(t.entries[0].expire_at, 2_000 + DONE_MS);
        // clicked away; the same finish never comes back
        t.close("d:a:1000");
        t.drop_entry("d:a:1000");
        t.sync(&s, &[], false, 3_000);
        assert!(t.entries.is_empty());
        // a later finish of the same session does
        t.sync(&[done("a", 20_000)], &[], false, 21_000);
        assert_eq!(t.entries.len(), 1);
    }

    #[test]
    fn old_finishes_and_do_not_disturb_make_no_toast() {
        let mut t = Toasts::default();
        t.sync(&[done("a", 1_000)], &[], false, 1_000 + FRESH_MS);
        assert!(t.entries.is_empty());
        t.sync(&[done("b", 1_000)], &[], true, 2_000);
        assert!(t.entries.is_empty());
    }

    #[test]
    fn done_notices_end_themselves_and_dnd_pulls_them() {
        let mut t = Toasts::default();
        t.sync(&[done("a", 500), done("b", 500)], &[], false, 1_000);
        assert_eq!(t.entries.len(), 2);
        assert!(t.ticking());
        t.expire(1_000 + DONE_MS - 1);
        assert!(t.entries.iter().all(|e| e.shown));
        t.expire(1_000 + DONE_MS);
        assert!(t.entries.iter().all(|e| !e.shown));
        let mut t = Toasts::default();
        t.sync(&[done("a", 500)], &[request("r", "s")], false, 1_000);
        t.silence();
        let kinds: Vec<(Kind, bool)> = t.entries.iter().map(|e| (e.kind, e.shown)).collect();
        assert_eq!(kinds, [(Kind::Permission, true), (Kind::Done, false)]);
    }

    #[test]
    fn permission_goes_above_done_and_the_stack_holds_three() {
        let mut t = Toasts::default();
        t.sync(&[done("a", 500), done("b", 500)], &[], false, 1_000);
        t.sync(
            &[done("a", 500), done("b", 500)],
            &[request("r1", "s"), request("r2", "s")],
            false,
            1_000,
        );
        assert_eq!(t.entries[0].kind, Kind::Permission);
        assert_eq!(t.entries[1].kind, Kind::Permission);
        assert_eq!(t.visible().len(), 3);
        assert_eq!(t.more(), 1);
    }

    /// A click on its way to a toast meets the same toast when another request comes in.
    #[test]
    fn a_new_request_goes_under_the_ones_already_shown() {
        let mut t = Toasts::default();
        t.sync(
            &[done("a", 500), done("b", 500)],
            &[request("r1", "s")],
            false,
            1_000,
        );
        t.sync(
            &[done("a", 500), done("b", 500)],
            &[request("r1", "s"), request("r2", "s")],
            false,
            1_000,
        );
        let keys: Vec<&str> = t.entries.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["p:r1", "p:r2", "d:a:500", "d:b:500"]);
    }
}
