//! The default terminal, for "terminal here", `Terminal=true` applications and "run in
//! terminal". `xdg-terminal-exec` (the default-terminal spec; cakeos lists Seance first), then
//! `$TERMINAL`, then the first well-known terminal on `PATH`. No terminal panel and no linked
//! terminal (decided 2026-12-12).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

use hecate_keys::action::split_words;

/// Looks `name` up on `path` (a `PATH`-style list), or takes it as is when it has a `/`.
pub fn which(name: &OsStr, path: Option<&OsStr>) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let runnable = |p: &Path| {
        p.metadata()
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    };
    let as_path = Path::new(name);
    if as_path.components().count() > 1 {
        return runnable(as_path).then(|| as_path.to_path_buf());
    }
    std::env::split_paths(path?)
        .map(|d| d.join(name))
        .find(|p| runnable(p))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terminal {
    /// The program and the arguments that come before the command to run.
    prefix: Vec<OsString>,
}

const PROBE: &[&str] = &[
    "hecate-seance",
    "kitty",
    "foot",
    "ghostty",
    "alacritty",
    "wezterm",
    "xterm",
];

impl Terminal {
    pub fn detect(env: &dyn Fn(&str) -> Option<OsString>) -> Option<Terminal> {
        let path = env("PATH");
        let path = path.as_deref();
        if let Some(p) = which(OsStr::new("xdg-terminal-exec"), path) {
            return Some(Terminal {
                prefix: vec![p.into_os_string()],
            });
        }
        if let Some(t) = env("TERMINAL") {
            let t = t.to_string_lossy().into_owned();
            let words = split_words(&t).unwrap_or_default();
            if let Some(first) = words.first()
                && let Some(p) = which(OsStr::new(first), path)
            {
                let mut prefix = vec![p.into_os_string()];
                prefix.extend(words[1..].iter().map(OsString::from));
                return Some(Terminal::with_exec_flag(prefix));
            }
        }
        PROBE.iter().find_map(|n| {
            which(OsStr::new(n), path).map(|p| Terminal::with_exec_flag(vec![p.into_os_string()]))
        })
    }

    /// Adds what this terminal wants before a command: nothing for kitty and foot, `-e` for
    /// most others, `start --` for wezterm.
    fn with_exec_flag(mut prefix: Vec<OsString>) -> Terminal {
        let name = Path::new(&prefix[0])
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match name.as_str() {
            "kitty" | "foot" | "footclient" | "xdg-terminal-exec" => {}
            "wezterm" => {
                prefix.push("start".into());
                prefix.push("--".into());
            }
            _ => prefix.push("-e".into()),
        }
        Terminal { prefix }
    }

    /// A terminal in `cwd`, running `run` if given, else the shell.
    pub fn command(&self, cwd: Option<&Path>, run: Option<&[OsString]>) -> Command {
        let mut c = Command::new(&self.prefix[0]);
        c.args(&self.prefix[1..]);
        if let Some(run) = run {
            c.args(run);
        }
        if let Some(cwd) = cwd {
            c.current_dir(cwd);
        }
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn tool(dir: &Path, name: &str) {
        let p = dir.join(name);
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn env_with(path: &Path, extra: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let path = path.as_os_str().to_owned();
        let extra: Vec<(String, String)> = extra
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        move |k| {
            if k == "PATH" {
                return Some(path.clone());
            }
            extra.iter().find(|(a, _)| a == k).map(|(_, b)| OsString::from(b))
        }
    }

    fn args(c: &Command) -> Vec<String> {
        std::iter::once(c.get_program())
            .chain(c.get_args())
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn xdg_terminal_exec_comes_first() {
        let t = tempfile::tempdir().unwrap();
        tool(t.path(), "xdg-terminal-exec");
        tool(t.path(), "kitty");
        let term = Terminal::detect(&env_with(t.path(), &[("TERMINAL", "kitty")])).unwrap();
        let c = term.command(Some(Path::new("/tmp")), Some(&["ls".into(), "-l".into()]));
        let a = args(&c);
        assert!(a[0].ends_with("xdg-terminal-exec"));
        assert_eq!(&a[1..], ["ls", "-l"]);
        assert_eq!(c.get_current_dir(), Some(Path::new("/tmp")));
    }

    #[test]
    fn terminal_variable_then_the_probe_list() {
        let t = tempfile::tempdir().unwrap();
        tool(t.path(), "alacritty");
        tool(t.path(), "xterm");
        let term = Terminal::detect(&env_with(t.path(), &[("TERMINAL", "alacritty --class x")])).unwrap();
        let a = args(&term.command(None, Some(&["vim".into()])));
        assert_eq!(&a[1..], ["--class", "x", "-e", "vim"]);
        // $TERMINAL naming something that isn't there: the probe list decides.
        let term = Terminal::detect(&env_with(t.path(), &[("TERMINAL", "nope")])).unwrap();
        assert!(args(&term.command(None, None))[0].ends_with("alacritty"));
    }

    #[test]
    fn seance_is_the_first_to_be_found() {
        let t = tempfile::tempdir().unwrap();
        tool(t.path(), "kitty");
        tool(t.path(), "hecate-seance");
        let term = Terminal::detect(&env_with(t.path(), &[])).unwrap();
        let a = args(&term.command(None, Some(&["htop".into()])));
        assert!(a[0].ends_with("hecate-seance"));
        assert_eq!(&a[1..], ["-e", "htop"]);
    }

    #[test]
    fn kitty_and_wezterm_take_their_own_forms() {
        let t = tempfile::tempdir().unwrap();
        tool(t.path(), "kitty");
        let a = args(
            &Terminal::detect(&env_with(t.path(), &[]))
                .unwrap()
                .command(None, Some(&["htop".into()])),
        );
        assert_eq!(&a[1..], ["htop"]);
        let t = tempfile::tempdir().unwrap();
        tool(t.path(), "wezterm");
        let a = args(
            &Terminal::detect(&env_with(t.path(), &[]))
                .unwrap()
                .command(None, Some(&["htop".into()])),
        );
        assert_eq!(&a[1..], ["start", "--", "htop"]);
    }

    #[test]
    fn no_terminal_is_none() {
        let t = tempfile::tempdir().unwrap();
        assert!(Terminal::detect(&env_with(t.path(), &[])).is_none());
    }

    #[test]
    fn which_ignores_non_executables_and_takes_absolute_paths() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join("plain"), "x").unwrap();
        tool(t.path(), "tool");
        let path = t.path().as_os_str();
        assert!(which(OsStr::new("plain"), Some(path)).is_none());
        assert!(which(OsStr::new("tool"), Some(path)).is_some());
        assert!(which(t.path().join("tool").as_os_str(), None).is_some());
        assert!(which(OsStr::new("tool"), None).is_none());
    }
}
