//! `hecate-wisp-helper`: what Wisp, the process monitor, can't do as the user it runs as.
//!
//! Wisp lists every process on the machine (`hecate-sysinfo`) and may send a signal to, renice
//! or change the I/O priority of any of them, other users' and root's included, after a password
//! (decided 2026-12-12). Those need root, so they go through this small service on the system
//! bus. One polkit action per verb (`dist/org.hecate.wisp.policy`); the process is named by pid
//! and start time so a reused pid is refused (`target`); and the helper leaves when it has been
//! idle for half a minute, the bus starting it again at the next call.

pub mod client;
mod message;
pub mod names;
pub mod polkit;
pub mod service;
pub mod target;
pub mod unit;

pub use service::{Error, Helper, Idle, Outcome, serve};
pub use target::{Target, TargetError, Verified};

/// The polkit policy the helper's actions are declared in, for the packaging and its test.
pub const POLICY: &str = include_str!("../dist/org.hecate.wisp.policy");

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
        // no action may be open to an unprivileged user
        assert!(!POLICY.contains(">yes<"));
        assert!(!POLICY.contains(">no<") || POLICY.contains("auth_admin"));
        for defaults in POLICY.split("<defaults>").skip(1) {
            let d = defaults.split("</defaults>").next().unwrap();
            assert_eq!(d.matches("auth_admin").count(), 3, "{d}");
        }
    }
}
