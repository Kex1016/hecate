//! What the about page and the home tiles say about the machine (`SystemInfo.qml`) and about
//! CakeOS (`Updates.cakeosStatus`), and the few things a row does outside the shell.

use std::process::{Command, Output, Stdio};
use std::time::Duration;

use serde_json::Value;

use crate::panels::launcher::apps;

/// How long one fact about the machine may take, and the updater's check, which asks GitHub and
/// may fetch the newest updater first.
const FACT_FOR: Duration = Duration::from_secs(20);
const CHECK_FOR: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SystemInfo {
    pub username: String,
    pub hostname: String,
    pub distro: String,
    pub kernel: String,
    pub cpu: String,
    pub gpu: String,
    pub memory: String,
    pub shell: String,
    pub packages: String,
    pub install_age: String,
}

/// What a command says, or nothing.
/// It and its children are killed when it takes longer than `within`.
fn output(cmd: &mut Command, within: Duration) -> Option<Output> {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let mut pipe = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut stdout = Vec::new();
        let _ = pipe.read_to_end(&mut stdout);
        let _ = tx.send(stdout);
    });
    let until = std::time::Instant::now() + within;
    let said = rx.recv_timeout(within).ok();
    // one that has said all it will can still be running
    let mut ended = false;
    while said.is_some() && !ended {
        ended = child.try_wait().ok()?.is_some();
        if std::time::Instant::now() >= until {
            break;
        }
        if !ended {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    if !ended {
        tracing::warn!("about: {:?} took too long", cmd.get_program());
        // SAFETY: the group of our own child, which has not been waited for, so its pid is still its.
        unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
    }
    let status = child.wait().ok().filter(|_| ended)?;
    Some(Output {
        status,
        stdout: said?,
        stderr: Vec::new(),
    })
}

fn out(program: &str, args: &[&str]) -> String {
    output(Command::new(program).args(args), FACT_FOR)
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default()
}

fn bash(script: &str) -> String {
    out("bash", &["-c", script])
}

/// `PRETTY_NAME`, else `NAME` without "Linux".
pub fn distro_name(os_release: &str) -> String {
    let get = |key: &str| {
        os_release
            .lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(|v| v.trim().trim_matches('"').to_owned())
    };
    get("PRETTY_NAME")
        .or_else(|| get("NAME").map(|n| n.replace("Linux", "").trim().to_owned()))
        .unwrap_or_else(|| "Unknown".into())
}

/// The CPU's name from `/proc/cpuinfo`, tidied as the QML did.
pub fn cpu_name(cpuinfo: &str) -> String {
    let line = cpuinfo
        .lines()
        .find(|l| l.starts_with("model name"))
        .unwrap_or("");
    let name = line.split_once(':').map_or("", |(_, n)| n.trim());
    let name = name
        .replace("Intel(R)", "Intel®")
        .replace("Core(TM)", "Core™")
        .replace("CPU ", "");
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(" @ ", " @")
}

/// The slow part of [`SystemInfo`], run off the UI thread.
pub fn gather() -> SystemInfo {
    let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let cpuinfo = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let gpu = bash(
        "lspci 2>/dev/null | grep -iE 'vga|3d|display' | head -1 | sed -E 's/.*: //; s/\\(rev [0-9a-f]+\\)//; s/Advanced Micro Devices, Inc\\. \\[AMD\\/ATI\\]//; s/NVIDIA Corporation//; s/Intel Corporation//; s/.*\\[([^]]+)\\]$/\\1/; s/^ *//; s/ *$//'",
    );
    let memory = bash("LC_ALL=C free -h | awk '/^Mem:/ {print $3 \" / \" $2}'");
    let packages = bash(
        "if command -v pacman >/dev/null; then n=$(pacman -Q | wc -l); echo \"$n pacman\"; \
         elif [ -e /run/current-system ]; then n=$(nix-store -q --requisites /run/current-system 2>/dev/null | wc -l); echo \"$n nix\"; fi; \
         f=$(flatpak list 2>/dev/null | wc -l); [ \"$f\" -gt 0 ] && echo \"$f fp\"; true",
    )
    .replace('\n', ", ");
    let install_age = bash(
        "s=$(stat -c %W /); if [ \"$s\" -le 0 ]; then s=$(stat -c %Y /); fi; echo \"$(( ($(date +%s) - s) / 86400 )) days\"",
    );
    SystemInfo {
        username: out("whoami", &[]),
        hostname: std::fs::read_to_string("/etc/hostname")
            .map(|h| h.trim().to_owned())
            .unwrap_or_default(),
        distro: distro_name(&os),
        kernel: out("uname", &["-r"]),
        cpu: cpu_name(&cpuinfo),
        gpu,
        memory,
        shell: std::env::var("SHELL")
            .ok()
            .and_then(|s| s.rsplit('/').next().map(str::to_owned))
            .unwrap_or_default(),
        packages,
        install_age,
    }
}

/// Where CakeOS's updater is, when this is a CakeOS install (`Updates.cakeosUpdater`).
pub fn cakeos_updater() -> Option<String> {
    if !std::path::Path::new("/etc/cakeos/flake.nix").exists() {
        return None;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let path = format!(
        "{}:/run/current-system/sw/bin:/etc/profiles/per-user/{}/bin:{home}/.nix-profile/bin",
        std::env::var("PATH").unwrap_or_default(),
        std::env::var("USER").unwrap_or_default()
    );
    let mut found = Command::new("sh");
    found
        .args([
            "-c",
            "command -v update-cakeos || echo \"$HOME/.local/bin/update-cakeos\"",
        ])
        .env("PATH", &path);
    let found = output(&mut found, FACT_FOR)
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|p| !p.is_empty())?;
    std::path::Path::new(&found).exists().then_some(found)
}

/// `update-cakeos check --json`: `{ branch, installed, behind, commits: [{sha, subject}], error }`.
pub fn cakeos_status() -> Option<Value> {
    let updater = cakeos_updater()?;
    let o = output(Command::new(&updater).args(["check", "--json"]), CHECK_FOR);
    o.and_then(|o| serde_json::from_slice(&o.stdout).ok())
        .or_else(|| Some(serde_json::json!({ "error": "Couldn't read the update check" })))
}

/// `scripts/<rel>` (see [`crate::scripts`]).
pub fn script(rel: &str) -> String {
    crate::scripts::path(rel).display().to_string()
}

/// `Photos.openTerminal`: xdg-terminal-exec when there is one, else `apps.terminal` with the
/// command after it.
pub fn open_terminal(terminal: &str, script: &str) {
    let terminal = if terminal.is_empty() {
        crate::config::TERMINAL
    } else {
        terminal
    };
    apps::sh_args(
        "if command -v xdg-terminal-exec >/dev/null; then exec xdg-terminal-exec sh -c \"$1\"; else exec $2 sh -c \"$1\"; fi",
        &[script, terminal],
    );
}

fn state_user_dir() -> std::path::PathBuf {
    super::calendars::state_dir()
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default()
}

/// `Photos.signIn`: icloudpd asks for the password and the two-factor code in a terminal.
pub fn sign_in_photos(apple_id: &str, terminal: &str) {
    if apple_id.is_empty() {
        return;
    }
    let cookies = state_user_dir().join("icloudpd");
    let cookies = cookies.to_string_lossy();
    let q = apps::quote;
    let inner = [
        "icloudpd",
        "--auth-only",
        "--password-provider",
        "keyring",
        "--password-provider",
        "console",
        "--mfa-provider",
        "console",
        "-u",
        apple_id,
        "--cookie-directory",
        &cookies,
    ]
    .iter()
    .map(|a| q(a))
    .collect::<Vec<_>>()
    .join(" ");
    let marker = q(&format!("{cookies}/.signed-in"));
    let script = format!(
        "mkdir -p {}; {inner}; date +%s > {marker}; echo; echo \"done, you can close this window\"; read -r _",
        q(&cookies)
    );
    open_terminal(terminal, &script);
}

/// `Drive.signIn`: `icloud-drive-signin.sh <remote> <apple id>` in a terminal, with the shell's
/// PATH along.
pub fn sign_in_drive(remote: &str, apple_id: &str, terminal: &str) {
    let q = apps::quote;
    let remote = if remote.is_empty() { "icloud" } else { remote };
    let script = format!(
        "export PATH={}; bash {} {} {}",
        q(&std::env::var("PATH").unwrap_or_default()),
        q(&script("apple/icloud-drive-signin.sh")),
        q(remote),
        q(apple_id)
    );
    open_terminal(terminal, &script);
}

/// Asks the QML shell (or the native one) to do something through the shell's IPC.
pub fn msg(target: &str, function: &str) {
    apps::spawn(&[
        "hecate-shell".into(),
        "msg".into(),
        target.into(),
        function.into(),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_that_says_all_and_lives_on_is_stopped() {
        let began = std::time::Instant::now();
        let mut cmd = Command::new("bash");
        cmd.args(["-c", "echo hi; exec >&-; sleep 20"]);
        assert!(output(&mut cmd, Duration::from_millis(300)).is_none());
        assert!(began.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn distro_and_cpu_names() {
        assert_eq!(
            distro_name("NAME=\"NixOS\"\nPRETTY_NAME=\"NixOS 26.11 (Zorn)\"\n"),
            "NixOS 26.11 (Zorn)"
        );
        assert_eq!(distro_name("NAME=\"Arch Linux\"\n"), "Arch");
        assert_eq!(distro_name(""), "Unknown");
        assert_eq!(
            cpu_name("processor : 0\nmodel name\t: Intel(R) Core(TM) i7-8700 CPU @ 3.20GHz\n"),
            "Intel® Core™ i7-8700 @3.20GHz"
        );
    }

    /// Opening the page starts these each time, so one that hangs must not stay.
    #[test]
    fn a_command_that_hangs_is_ended_with_its_children() {
        let dir = tempfile::tempdir().unwrap();
        let late = dir.path().join("late");
        let started = std::time::Instant::now();
        let script = format!("(sleep 3; touch {}) | cat; echo done", late.display());
        let said = output(
            Command::new("sh").args(["-c", &script]),
            Duration::from_millis(300),
        );
        assert!(said.is_none());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        std::thread::sleep(Duration::from_millis(3200));
        assert!(!late.exists(), "a child went on");
        let said = output(
            Command::new("sh").args(["-c", "head -c 300000 /dev/zero; exit 3"]),
            Duration::from_secs(20),
        )
        .unwrap();
        assert_eq!((said.stdout.len(), said.status.code()), (300_000, Some(3)));
    }
}
