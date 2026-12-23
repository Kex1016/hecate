//! Session integration: activation environment and the systemd user target.

use std::process::{Command, Stdio};

use crate::state::State;

const IMPORTED_VARS: &[&str] = &[
    "WAYLAND_DISPLAY",
    "DISPLAY",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_TYPE",
    "HECATE_SOCKET",
    "XCURSOR_THEME",
    "XCURSOR_SIZE",
];

fn run_quiet(argv: &[&str]) -> bool {
    Command::new(argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Start `hecate-session.target`, where it is installed. `run` runs one command and says
/// whether it succeeded.
fn start_units(mut run: impl FnMut(&[&str]) -> bool) {
    if !run(&["systemctl", "--user", "cat", "hecate-session.target"]) {
        return;
    }
    // A previous session that ended uncleanly leaves its units restarting against a
    // display that's gone until systemd gives up (start-limit-hit), and then refuses
    // to start them again: the shell would never come up in this session.
    run(&["systemctl", "--user", "reset-failed"]);
    // XDG autostart entries become units when the user manager reads them. A manager that
    // outlives logins (lingering) would otherwise start the list it read the first time.
    run(&["systemctl", "--user", "daemon-reload"]);
    // After a crash the autostart target is still up, and starting an active target does
    // not run its entries again.
    run(&["systemctl", "--user", "stop", "xdg-desktop-autostart.target"]);
    run(&["systemctl", "--user", "start", "hecate-session.target"]);
}

impl State {
    /// Export our environment to dbus/systemd activation and start `hecate-session.target`.
    pub fn start_session(&mut self) {
        if std::env::var_os("HECATE_NO_SESSION").is_some() {
            return;
        }
        let mut vars: Vec<String> = IMPORTED_VARS.iter().map(|s| s.to_string()).collect();
        vars.extend(self.hecate.config.environment.keys().cloned());
        vars.extend(self.hecate.config.session_variables.iter().cloned());
        let env = crate::utils::child_env();
        std::thread::spawn(move || {
            let assignments: Vec<String> = vars
                .iter()
                .filter_map(|k| {
                    env.iter()
                        .find(|(n, _)| n == k)
                        .and_then(|(_, v)| v.clone())
                        .or_else(|| std::env::var(k).ok())
                        .map(|v| format!("{k}={v}"))
                })
                .collect();
            let mut argv = vec!["dbus-update-activation-environment", "--systemd"];
            argv.extend(assignments.iter().map(String::as_str));
            if !run_quiet(&argv) {
                let mut argv = vec!["systemctl", "--user", "set-environment"];
                argv.extend(assignments.iter().map(String::as_str));
                run_quiet(&argv);
            }
            // Portals started before this import (D-Bus activation by an early client) have no
            // WAYLAND_DISPLAY or XDG_CURRENT_DESKTOP, so they never pick hecate's backends.
            // Restart the ones that are already running.
            run_quiet(&[
                "systemctl",
                "--user",
                "try-restart",
                "xdg-desktop-portal.service",
                "hecate-crossroads.service",
            ]);
            start_units(run_quiet);
        });
    }

    /// Stop the session's units: `graphical-session.target` takes `hecate-session.target`
    /// (bound to it) and everything `PartOf` it (the shell, portals) down with it. Stopping
    /// only `hecate-session.target` left those running against the display that was gone,
    /// restarting and crashing until systemd gave up.
    pub fn end_session(&mut self) {
        if std::env::var_os("HECATE_NO_SESSION").is_some() {
            return;
        }
        if run_quiet(&["systemctl", "--user", "cat", "hecate-session.target"]) {
            run_quiet(&[
                "systemctl",
                "--user",
                "stop",
                "graphical-session.target",
                "hecate-session.target",
            ]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::start_units;

    fn calls(installed: bool) -> Vec<String> {
        let mut calls = Vec::new();
        start_units(|argv| {
            calls.push(argv[2..].join(" "));
            installed
        });
        calls
    }

    #[test]
    fn autostart_entries_are_read_again_before_the_session_starts() {
        assert_eq!(
            calls(true),
            [
                "cat hecate-session.target",
                "reset-failed",
                "daemon-reload",
                "stop xdg-desktop-autostart.target",
                "start hecate-session.target"
            ]
        );
        assert_eq!(calls(false), ["cat hecate-session.target"]);
    }
}
