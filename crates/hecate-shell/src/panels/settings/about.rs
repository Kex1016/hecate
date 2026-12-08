//! What the about page and the home tiles say about the machine (`SystemInfo.qml`) and about
//! CakeOS (`Updates.cakeosStatus`), and the few things a row does outside the shell.

use std::process::Command;

use serde_json::Value;

use crate::panels::launcher::apps;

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

fn out(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .ok()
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
    let found = Command::new("sh")
        .args([
            "-c",
            "command -v update-cakeos || echo \"$HOME/.local/bin/update-cakeos\"",
        ])
        .env("PATH", &path)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|p| !p.is_empty())?;
    std::path::Path::new(&found).exists().then_some(found)
}

/// `update-cakeos check --json`: `{ branch, installed, behind, commits: [{sha, subject}], error }`.
pub fn cakeos_status() -> Option<Value> {
    let updater = cakeos_updater()?;
    let o = Command::new(&updater).args(["check", "--json"]).output().ok()?;
    serde_json::from_slice(&o.stdout)
        .ok()
        .or_else(|| Some(serde_json::json!({ "error": "Couldn't read the update check" })))
}

/// A script the QML shell ships: `$HECATE_SHELL_SCRIPTS`, the linked config, next to the QML
/// IPC wrapper of the package, else the checkout.
pub fn script(rel: &str) -> String {
    let mut candidates = Vec::new();
    if let Ok(dir) = std::env::var("HECATE_SHELL_SCRIPTS") {
        candidates.push(format!("{dir}/{rel}"));
    }
    let config = std::env::var("XDG_CONFIG_HOME")
        .unwrap_or_else(|_| format!("{}/.config", std::env::var("HOME").unwrap_or_default()));
    candidates.push(format!("{config}/quickshell/end4-pC/scripts/{rel}"));
    if let Ok(ipc) = std::env::var(crate::ipc::client::QML_IPC_ENV)
        && let Some(bin) = std::path::Path::new(&ipc).parent()
    {
        candidates.push(format!(
            "{}/share/hecate-shell/end4-pC/scripts/{rel}",
            bin.parent().unwrap_or(bin).display()
        ));
    }
    candidates.push(format!(
        "{}/../../shell/end4-pC/scripts/{rel}",
        env!("CARGO_MANIFEST_DIR")
    ));
    candidates
        .iter()
        .find(|c| std::path::Path::new(c).exists())
        .cloned()
        .unwrap_or_else(|| candidates[0].clone())
}

/// `Photos.openTerminal`: xdg-terminal-exec when there is one, else `apps.terminal` with the
/// command after it.
pub fn open_terminal(terminal: &str, script: &str) {
    let terminal = if terminal.is_empty() { "kitty -1" } else { terminal };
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
}
