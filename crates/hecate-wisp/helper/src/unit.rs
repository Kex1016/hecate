//! systemd units: the checks on a unit name before it is handed to systemd, and the calls.

use zbus::proxy;
use zbus::zvariant::{OwnedObjectPath, Value};

/// A unit name the helper will hand to systemd: a service or a scope, in the characters unit
/// names use, and not the ones that would take the helper or the machine down with it.
pub fn check_name(name: &str) -> Result<(), String> {
    const NEVER: [&str; 2] = ["init.scope", "hecate-wisp-helper.service"];
    if name.is_empty() || name.len() > 255 {
        return Err("a unit name is 1 to 255 characters".into());
    }
    if !(name.ends_with(".service") || name.ends_with(".scope")) {
        return Err(format!("{name} is not a service or a scope"));
    }
    if name.starts_with('.') || name.starts_with('-') {
        return Err(format!("{name} is not a unit name"));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'.' | b'\\' | b'@' | b'-'))
    {
        return Err(format!("{name} has characters a unit name can't have"));
    }
    if NEVER.contains(&name) {
        return Err(format!("{name} is not offered"));
    }
    Ok(())
}

/// `CPUWeight` and `IOWeight` run from 1 to 10000.
pub fn check_weight(w: u64) -> Result<(), String> {
    if (1..=10_000).contains(&w) {
        Ok(())
    } else {
        Err(format!("a weight is 1 to 10000, not {w}"))
    }
}

#[proxy(
    interface = "org.freedesktop.systemd1.Manager",
    default_service = "org.freedesktop.systemd1",
    default_path = "/org/freedesktop/systemd1"
)]
pub trait Manager {
    fn stop_unit(&self, name: &str, mode: &str) -> zbus::Result<OwnedObjectPath>;
    fn kill_unit(&self, name: &str, whom: &str, signal: i32) -> zbus::Result<()>;
    fn set_unit_properties(
        &self,
        name: &str,
        runtime: bool,
        properties: &[(&str, Value<'_>)],
    ) -> zbus::Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for ok in [
            "foo.service",
            "app-hecate-launcher-kitty-4242.scope",
            "getty@tty1.service",
            "dev-disk-by\\x2did.service",
        ] {
            assert_eq!(check_name(ok), Ok(()), "{ok}");
        }
        for bad in [
            "",
            "foo",
            "foo.slice",
            "foo.service/../x",
            "../foo.service",
            ".hidden.service",
            "-.service",
            "foo bar.service",
            "foo;rm.service",
            "init.scope",
            "hecate-wisp-helper.service",
            "foo.target",
        ] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
        assert!(check_name(&format!("{}.service", "a".repeat(260))).is_err());
    }

    #[test]
    fn weights() {
        assert!(check_weight(1).is_ok() && check_weight(10_000).is_ok());
        assert!(check_weight(0).is_err() && check_weight(10_001).is_err());
    }
}
