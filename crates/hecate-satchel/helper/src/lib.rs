//! `hecate-satchel-helper`: what Satchel, the file manager, can't do as the user it runs as.
//!
//! Copy or move into a root-owned folder, rename or delete root's files, chmod and chown
//! (decided 2026-12-12: admin operations, through a polkit helper that asks for the password).
//! A small service on the system bus, started by the bus on the first call and gone half a
//! minute after the last. One polkit action per verb (`dist/org.hecate.satchel.policy`), one
//! password per task (`task`); a
//! source file comes as an open descriptor the caller opened with its own rights; every
//! destination is reached without following a symlink and Nix-managed paths are refused
//! (`safe`).

pub mod client;
pub mod message;
pub mod names;
pub mod polkit;
pub mod safe;
pub mod service;
pub mod task;
#[cfg(feature = "testing")]
pub mod testing;

pub use service::{Error, Helper, Idle, serve};

/// The polkit policy the helper's actions are declared in, for the packaging and its test.
pub const POLICY: &str = include_str!("../dist/org.hecate.satchel.policy");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_policy_declares_every_action_once() {
        for a in names::ACTIONS {
            let tag = format!("<action id=\"{a}\">");
            assert_eq!(POLICY.matches(&tag).count(), 1, "{a}");
        }
        assert_eq!(POLICY.matches("<action ").count(), names::ACTIONS.len());
    }

    #[test]
    fn every_action_asks_for_an_admin() {
        assert!(!POLICY.contains(">yes<"));
        // a kept answer would let other programs of the user ride along
        assert!(!POLICY.contains("_keep<"));
        for defaults in POLICY.split("<defaults>").skip(1) {
            let d = defaults.split("</defaults>").next().unwrap();
            assert_eq!(d.matches("auth_admin").count(), 3, "{d}");
        }
    }
}
