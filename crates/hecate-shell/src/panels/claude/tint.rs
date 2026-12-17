//! The gold border on the window of a session that waits for you (`SessionsTint.qml`):
//!
//! ```text
//! hecate msg tint gold --ms 20000 --id <window>   (or --pid <terminal> when the window is not known)
//! hecate msg tint none --id <window>
//! ```
//!
//! The tint is a lease: it runs out after [`LEASE_MS`] unless it is renewed, which happens every
//! [`RENEW_MS`] while the session still waits, so a shell that dies or reloads cannot leave a
//! window gold for good.

use std::collections::BTreeSet;

use hecate_ipc::Selector;
use serde_json::{Value, json};

pub const LEASE_MS: u64 = 20_000;
pub const RENEW_MS: u64 = 8_000;

/// A window to tint: by id when known, else by the terminal's process.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    Id(u64),
    Pid(i32),
}

impl Target {
    pub fn selector(&self) -> Selector {
        match self {
            Target::Id(i) => Selector::Id(*i),
            Target::Pid(p) => Selector::Pid(*p),
        }
    }
}

/// One call to the compositor.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub action: Value,
    pub target: Target,
}

fn gold(t: &Target) -> Call {
    Call {
        action: json!({ "border_tint": { "color": "gold", "ms": LEASE_MS } }),
        target: t.clone(),
    }
}

fn none(t: &Target) -> Call {
    Call {
        action: json!({ "border_tint": "none" }),
        target: t.clone(),
    }
}

#[derive(Debug, Default)]
pub struct Tint {
    tinted: BTreeSet<Target>,
}

impl Tint {
    /// Tint what `want` lists and clear what it no longer does. `enabled` is false off hecate.
    pub fn apply(&mut self, want: BTreeSet<Target>, enabled: bool) -> Vec<Call> {
        let want = if enabled { want } else { BTreeSet::new() };
        let mut calls: Vec<Call> = want.difference(&self.tinted).map(gold).collect();
        calls.extend(self.tinted.difference(&want).map(none));
        self.tinted = want;
        calls
    }

    /// The lease renewals.
    pub fn renew(&self) -> Vec<Call> {
        self.tinted.iter().map(gold).collect()
    }

    pub fn clear(&mut self) -> Vec<Call> {
        let calls = self.tinted.iter().map(none).collect();
        self.tinted.clear();
        calls
    }

    pub fn active(&self) -> bool {
        !self.tinted.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(t: &[Target]) -> BTreeSet<Target> {
        t.iter().cloned().collect()
    }

    #[test]
    fn a_new_target_gets_a_lease_and_a_gone_one_is_cleared() {
        let mut t = Tint::default();
        let calls = t.apply(set(&[Target::Id(7)]), true);
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].action,
            json!({"border_tint": {"color": "gold", "ms": 20000}})
        );
        assert_eq!(calls[0].target, Target::Id(7));
        // the same list again says nothing
        assert!(t.apply(set(&[Target::Id(7)]), true).is_empty());
        let calls = t.apply(set(&[Target::Pid(42)]), true);
        assert_eq!(calls.len(), 2);
        assert!(
            calls
                .iter()
                .any(|c| c.action == json!({"border_tint": "none"}) && c.target == Target::Id(7))
        );
        assert!(
            calls
                .iter()
                .any(|c| c.target == Target::Pid(42) && c.action["border_tint"]["color"] == "gold")
        );
    }

    #[test]
    fn the_lease_is_renewed_while_it_holds() {
        let mut t = Tint::default();
        assert!(t.renew().is_empty() && !t.active());
        t.apply(set(&[Target::Id(1), Target::Id(2)]), true);
        assert_eq!(t.renew().len(), 2);
        const { assert!(RENEW_MS < LEASE_MS) };
    }

    #[test]
    fn off_hecate_nothing_is_tinted_and_shutdown_clears() {
        let mut t = Tint::default();
        assert!(t.apply(set(&[Target::Id(7)]), false).is_empty());
        t.apply(set(&[Target::Id(7)]), true);
        assert_eq!(t.clear().len(), 1);
        assert!(!t.active());
        // a tint that was on goes when hecate is no longer the compositor
        t.apply(set(&[Target::Id(7)]), true);
        assert_eq!(t.apply(set(&[Target::Id(7)]), false).len(), 1);
    }

    #[test]
    fn the_action_parses_as_the_compositors_border_tint() {
        let call = gold(&Target::Id(1));
        let parsed: hecate_ipc::BorderTint =
            serde_json::from_value(call.action["border_tint"].clone()).unwrap();
        assert_eq!(parsed.parts(), ("gold", Some(LEASE_MS)));
    }
}
