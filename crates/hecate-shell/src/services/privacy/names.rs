//! What to call a program that listens or watches: the word its window would carry, never a blank.

use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

/// The daemons that hand the devices out. They hold a microphone or a camera for whoever asked
/// them, and PipeWire's graph says who that is. Nothing else is ever left out.
pub const DAEMONS: [&str; 3] = ["pipewire", "wireplumber", "pipewire-pulse"];

/// Executables that run somebody else's program: their own name says nothing.
fn generic(name: &str) -> bool {
    const RUNNERS: [&str; 14] = [
        "bash",
        "bun",
        "deno",
        "gst-launch-1.0",
        "java",
        "node",
        "pacat",
        "perl",
        "pw-cat",
        "ruby",
        "sh",
        "wine",
        "wine-preloader",
        "wine64-preloader",
    ];
    RUNNERS.contains(&name) || name.starts_with("python") || name.starts_with("electron")
}

/// A program's file name as a word: nixpkgs' wrappers (`.Discord-wrapped`) and hecate's own
/// prefix go, and it is one line in lower case.
pub fn clean(name: &str) -> String {
    let name = name.strip_suffix(" (deleted)").unwrap_or(name);
    let name = name.rsplit('/').next().unwrap_or(name);
    let mut name = name.trim_start_matches('.');
    while let Some(n) = name
        .trim_end_matches('_')
        .strip_suffix("-wrapped")
        .filter(|n| !n.is_empty())
    {
        name = n.trim_start_matches('.');
    }
    let name = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_lowercase();
    match name.strip_prefix("hecate-") {
        Some("shell") => "hecate".into(),
        Some(own) if !own.is_empty() => own.into(),
        _ => name,
    }
}

/// `com.discordapp.Discord` as `discord`.
fn from_app_id(id: &str) -> String {
    let id = id.strip_suffix(".desktop").unwrap_or(id);
    clean(if id.split('.').count() >= 3 {
        id.rsplit('.').next().unwrap_or(id)
    } else {
        id
    })
}

/// What is known about the program behind a stream or an open device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ident {
    /// Its id where the portal or a sandbox vouches for it.
    pub app_id: String,
    /// Its executable: the kernel's answer, or what the sound client says about itself.
    pub binary: String,
    /// What it calls itself (`application.name`, a process's `comm`).
    pub name: String,
    /// The desktop id it was started under, when the launcher started it.
    pub started_as: String,
}

impl Ident {
    pub fn app(&self) -> String {
        let binary = clean(&self.binary);
        let runner = generic(&binary);
        [
            from_app_id(&self.app_id),
            if runner { String::new() } else { binary.clone() },
            // A terminal's children share its scope, so only trust it where the name is useless.
            if binary.starts_with("electron") {
                from_app_id(&self.started_as)
            } else {
                String::new()
            },
            clean(&self.name),
            binary,
        ]
        .into_iter()
        .find(|n| !n.is_empty())
        .unwrap_or_else(|| "an app".into())
    }
}

/// One process, told apart from a later one with the same number by when it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Process {
    pub pid: i32,
    pub started: u64,
}

/// `/proc`, or a stand-in for it.
#[derive(Debug, Clone)]
pub struct Proc {
    pub root: PathBuf,
    /// The user whose files don't vouch for anything.
    pub me: u32,
}

/// Whether a program in a file of `owner`'s may be taken for a daemon by its name. A file of the
/// user's own can have any name.
fn vouched(owner: u32, me: u32) -> bool {
    owner == 0 || owner != me
}

impl Default for Proc {
    fn default() -> Self {
        Proc {
            root: "/proc".into(),
            // SAFETY: only reads the process's own credentials.
            me: unsafe { libc::geteuid() },
        }
    }
}

impl Proc {
    pub fn dir(&self, pid: i32) -> PathBuf {
        self.root.join(pid.to_string())
    }

    fn read(&self, pid: i32, file: &str) -> String {
        std::fs::read(self.dir(pid).join(file))
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default()
    }

    /// The executable's path. `None` for a process of somebody else, or one that is gone.
    pub fn exe(&self, pid: i32) -> Option<String> {
        std::fs::read_link(self.dir(pid).join("exe"))
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    }

    /// Whether it is one of [`DAEMONS`], by its executable rather than what it says, and only
    /// where that isn't a file the user could have put there.
    pub fn is_daemon(&self, pid: i32) -> bool {
        self.exe(pid)
            .is_some_and(|e| DAEMONS.contains(&clean(&e).as_str()))
            && std::fs::metadata(self.dir(pid).join("exe")).is_ok_and(|m| vouched(m.uid(), self.me))
    }

    /// Whether it is the player and recorder this very process started ([`crate::services::audio`]
    /// reads levels and plays sounds with it).
    pub fn is_our_sound(&self, pid: i32) -> bool {
        let parent = self
            .read(pid, "status")
            .lines()
            .find_map(|l| l.strip_prefix("PPid:")?.trim().parse::<u32>().ok());
        parent == Some(std::process::id()) && self.exe(pid).is_some_and(|e| clean(&e) == "pacat")
    }

    pub fn process(&self, pid: i32) -> Option<Process> {
        // The name (2nd field) may hold spaces and brackets; what follows the last one is plain.
        let stat = self.read(pid, "stat");
        let started = stat
            .rsplit(')')
            .next()?
            .split_whitespace()
            .nth(19)?
            .parse()
            .ok()?;
        Some(Process { pid, started })
    }

    /// The process a thread belongs to.
    pub fn leader(&self, tid: i32) -> i32 {
        self.read(tid, "status")
            .lines()
            .find_map(|l| l.strip_prefix("Tgid:"))
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(tid)
    }

    /// The desktop id in the launcher's scope name (`app-hecate_shell-<id>-<stamp>.scope`).
    pub fn started_as(&self, pid: i32) -> String {
        let cgroup = self.read(pid, "cgroup");
        started_as(&cgroup).unwrap_or_default()
    }

    pub fn ident(&self, pid: i32) -> Ident {
        Ident {
            app_id: String::new(),
            binary: self.exe(pid).unwrap_or_default(),
            name: self.read(pid, "comm"),
            started_as: self.started_as(pid),
        }
    }
}

fn started_as(cgroup: &str) -> Option<String> {
    let unit = cgroup
        .split(['/', '\n'])
        .find_map(|p| p.strip_prefix("app-hecate_shell-")?.strip_suffix(".scope"))?;
    let (id, _stamp) = unit.rsplit_once('-')?;
    Some(id.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ident(app_id: &str, binary: &str, name: &str, started_as: &str) -> String {
        Ident {
            app_id: app_id.into(),
            binary: binary.into(),
            name: name.into(),
            started_as: started_as.into(),
        }
        .app()
    }

    #[test]
    fn programs_are_named_as_their_windows_are() {
        assert_eq!(ident("", ".Discord-wrapped", "WEBRTC VoiceEngine", ""), "discord");
        assert_eq!(ident("com.discordapp.Discord", "Discord", "", ""), "discord");
        assert_eq!(ident("", "/nix/store/x/bin/hecate-memento", "", ""), "memento");
        assert_eq!(ident("", "/nix/store/x/bin/hecate-shell", "", ""), "hecate");
        assert_eq!(
            ident("", "/nix/store/x/bin/.obs-wrapped_ (deleted)", "", ""),
            "obs"
        );
        assert_eq!(ident("", "pacat", "parecord", "kitty"), "parecord");
        assert_eq!(ident("", "wine64-preloader", "Game.exe\n", ""), "game.exe");
        assert_eq!(
            ident("", "electron", "Chromium input", "vesktop.desktop"),
            "vesktop"
        );
    }

    #[test]
    fn a_name_is_never_blank() {
        assert_eq!(ident("", "", "", ""), "an app");
        assert_eq!(ident("", "python3.13", "", ""), "python3.13");
        assert_eq!(ident("", "-wrapped", "\u{7}", ""), "-wrapped");
        assert_eq!(ident("", " ", "arecord", ""), "arecord");
    }

    #[test]
    fn the_launchers_scope_names_the_app() {
        assert_eq!(
            started_as("0::/user.slice/user@1000.service/app.slice/app-hecate_shell-vesktop-19b1.scope\n"),
            Some("vesktop".into())
        );
        assert_eq!(started_as("0::/user.slice/kitty.scope\n"), None);
    }

    #[test]
    fn a_file_of_the_users_own_is_no_daemon() {
        assert!(vouched(0, 1000));
        assert!(vouched(65534, 1000), "the store in a sandbox");
        assert!(!vouched(1000, 1000));
        assert!(vouched(0, 0));
    }

    #[test]
    fn a_process_is_told_apart_by_its_start() {
        let me = std::process::id() as i32;
        let proc = Proc::default();
        let p = proc.process(me).unwrap();
        assert!(p.started > 0);
        assert_eq!(proc.process(me), Some(p));
        assert!(proc.process(-1).is_none());
        assert!(!proc.is_daemon(me));
        assert!(!proc.is_our_sound(me));
        assert_eq!(proc.leader(me), me);
    }
}
