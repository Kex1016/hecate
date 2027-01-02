//! The scripts the shell runs (`crates/hecate-shell/scripts/`): the Claude hook and bridge, the
//! keyring unlock, the equalizer backend and the iCloud Drive sign-in.
//!
//! Looked up in this order: `$HECATE_SHELL_SCRIPTS`, the directory a Nix build baked in (the
//! build's `HECATE_SHELL_SCRIPTS`), the checkout the binary was built from.

use std::path::{Path, PathBuf};

/// The environment variable that overrides where the scripts are.
pub const ENV: &str = "HECATE_SHELL_SCRIPTS";

/// The directories searched, in order.
fn dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = std::env::var_os(ENV).filter(|v| !v.is_empty()) {
        out.push(PathBuf::from(dir));
    }
    if let Some(dir) = option_env!("HECATE_SHELL_SCRIPTS").filter(|v| !v.is_empty()) {
        out.push(PathBuf::from(dir));
    }
    out.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts"));
    out
}

/// `scripts/<rel>`: the first directory that has it, else the first directory's path (so an
/// error names where it looked first).
pub fn path(rel: &str) -> PathBuf {
    let dirs = dirs();
    dirs.iter()
        .map(|d| d.join(rel))
        .find(|p| p.exists())
        .unwrap_or_else(|| dirs[0].join(rel))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checkout_has_the_scripts_the_shell_runs() {
        for rel in [
            "claude/bridge.py",
            "claude/hook.py",
            "claude/sessions.py",
            "keyring/unlock.sh",
            "keyring/is_unlocked.sh",
            "keyring/control.py",
            "updater/start.sh",
            "eq/equalizer.sh",
            "apple/icloud-drive-signin.sh",
            "pam/fprintd.conf",
        ] {
            assert!(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("scripts")
                    .join(rel)
                    .exists(),
                "scripts/{rel} is missing"
            );
        }
    }
}
