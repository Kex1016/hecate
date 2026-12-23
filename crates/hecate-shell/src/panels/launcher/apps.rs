//! Desktop entries, as Quickshell's `DesktopEntries` gave them to the QML launcher: every
//! `applications/*.desktop` under `$XDG_DATA_HOME` and `$XDG_DATA_DIRS`, the first one of an
//! id winning, hidden and `NoDisplay` entries left out.
//!
//! Also how the launcher starts things: [`spawn`] runs a program detached from the shell (its
//! own systemd scope and session, reaped by a thread), so it outlives the shell.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::matching::Searchable;

/// One application.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct App {
    /// `org.kde.dolphin.desktop`.
    pub id: String,
    pub name: String,
    pub generic_name: String,
    pub keywords: Vec<String>,
    pub categories: Vec<String>,
    pub exec: String,
    pub icon: String,
    pub terminal: bool,
    pub path: PathBuf,
}

impl App {
    pub fn searchable(&self) -> Searchable {
        Searchable {
            id: self.id.clone(),
            name: self.name.clone(),
            generic_name: self.generic_name.clone(),
            keywords: self.keywords.clone(),
        }
    }

    /// The row's meta: the generic name, else a word for its first known category.
    pub fn meta(&self) -> String {
        if !self.generic_name.is_empty() {
            return self.generic_name.to_lowercase();
        }
        const CATS: &[(&str, &str)] = &[
            ("AudioVideo", "audio"),
            ("Audio", "audio"),
            ("Video", "video"),
            ("Development", "development"),
            ("Education", "education"),
            ("Game", "game"),
            ("Graphics", "graphics"),
            ("Network", "internet"),
            ("Office", "office"),
            ("Science", "science"),
            ("Settings", "settings"),
            ("System", "system"),
            ("Utility", "utility"),
        ];
        self.categories
            .iter()
            .find_map(|c| CATS.iter().find(|(k, _)| k == c).map(|(_, v)| (*v).to_owned()))
            .unwrap_or_default()
    }

    /// The command line, field codes expanded as the spec says for a launch with no files.
    pub fn argv(&self) -> Vec<String> {
        exec_argv(&self.exec, &self.name, &self.icon, &self.path)
    }
}

/// Where desktop entries live, most important first.
pub fn data_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    std::iter::once(data_home)
        .chain(dirs.split(':').filter(|d| !d.is_empty()).map(PathBuf::from))
        .collect()
}

/// Every application in `dirs` (each searched in `applications/`), sorted by name.
pub fn load(dirs: &[PathBuf]) -> Vec<App> {
    let lang = locale();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for dir in dirs {
        let root = dir.join("applications");
        let mut files = Vec::new();
        walk(&root, &mut files, 0);
        files.sort();
        for file in files {
            let Ok(rel) = file.strip_prefix(&root) else {
                continue;
            };
            let id = rel.to_string_lossy().replace('/', "-");
            if !seen.insert(id.clone()) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            if let Some(app) = parse(&id, &text, &lang, &file) {
                out.push(app);
            }
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out, depth + 1);
        } else if p.extension().is_some_and(|x| x == "desktop") {
            out.push(p);
        }
    }
}

/// `de_DE.UTF-8` -> (`de_DE`, `de`).
fn locale() -> (String, String) {
    let raw = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default();
    let full = raw.split(['.', '@']).next().unwrap_or("").to_owned();
    let short = full.split('_').next().unwrap_or("").to_owned();
    (full, short)
}

/// One entry's `[Desktop Entry]` group, or `None` when it isn't a shown application.
pub fn parse(id: &str, text: &str, lang: &(String, String), path: &Path) -> Option<App> {
    let mut keys: BTreeMap<String, String> = BTreeMap::new();
    let mut in_group = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_group = line == "[Desktop Entry]";
            continue;
        }
        if !in_group || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            keys.entry(k.trim().to_owned())
                .or_insert_with(|| unescape(v.trim()));
        }
    }
    let get = |k: &str| -> String {
        for l in [&lang.0, &lang.1] {
            if !l.is_empty()
                && let Some(v) = keys.get(&format!("{k}[{l}]"))
            {
                return v.clone();
            }
        }
        keys.get(k).cloned().unwrap_or_default()
    };
    let truthy = |k: &str| keys.get(k).is_some_and(|v| v == "true");
    if keys.get("Type").map(String::as_str) != Some("Application")
        || truthy("NoDisplay")
        || truthy("Hidden")
        || keys.get("Exec").is_none_or(|e| e.is_empty())
    {
        return None;
    }
    let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let ours: Vec<&str> = desktops.split(':').filter(|d| !d.is_empty()).collect();
    let list = |k: &str| -> Vec<String> {
        get(k)
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let only = list("OnlyShowIn");
    if !only.is_empty() && !only.iter().any(|d| ours.contains(&d.as_str())) {
        return None;
    }
    if list("NotShowIn").iter().any(|d| ours.contains(&d.as_str())) {
        return None;
    }
    Some(App {
        id: id.to_owned(),
        name: get("Name"),
        generic_name: get("GenericName"),
        keywords: list("Keywords"),
        categories: list("Categories"),
        exec: keys.get("Exec").cloned().unwrap_or_default(),
        icon: get("Icon"),
        terminal: truthy("Terminal"),
        path: path.to_owned(),
    })
}

/// `\s \n \t \r \\` of the spec's string values.
fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(o) => {
                // `\;` and the like stay escaped for list splitting
                if o == ';' {
                    out.push('\\');
                }
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Splits `Exec` into arguments (the spec's quoting) and expands its field codes: files and
/// URLs drop out, `%c` is the name, `%k` the entry's path, `%i` `--icon <icon>`, `%%` a `%`.
pub fn exec_argv(exec: &str, name: &str, icon: &str, path: &Path) -> Vec<String> {
    let mut words: Vec<(String, bool)> = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    let mut was_quoted = false;
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
                was_quoted = true;
            }
            '\\' if quoted => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            c if c.is_whitespace() && !quoted => {
                if any || !cur.is_empty() {
                    words.push((std::mem::take(&mut cur), was_quoted));
                }
                any = false;
                was_quoted = false;
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any || !cur.is_empty() {
        words.push((cur, was_quoted));
    }
    let mut out = Vec::new();
    for (w, _) in words {
        match w.as_str() {
            "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => continue,
            "%i" => {
                if !icon.is_empty() {
                    out.push("--icon".to_owned());
                    out.push(icon.to_owned());
                }
                continue;
            }
            _ => {}
        }
        let mut s = String::new();
        let mut cs = w.chars();
        while let Some(c) = cs.next() {
            if c != '%' {
                s.push(c);
                continue;
            }
            match cs.next() {
                Some('%') => s.push('%'),
                Some('c') => s.push_str(name),
                Some('k') => s.push_str(&path.to_string_lossy()),
                Some(_) | None => {}
            }
        }
        out.push(s);
    }
    out
}

/// Runs `argv` detached from the shell, so it outlives a crash or restart of the shell:
/// in a transient scope of the user's systemd where there is one ([`scoped`]), in a session of
/// its own (`setsid`), with no stdin/stdout, reaped by a thread so it never lingers as a zombie.
pub fn spawn(argv: &[String]) {
    let name = argv
        .first()
        .map(|p| {
            Path::new(p)
                .file_name()
                .map_or(p.clone(), |n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    spawn_named(argv, &name);
}

/// [`spawn`], with `name` (a desktop id, say) in the scope's unit name.
pub fn spawn_named(argv: &[String], name: &str) {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    if let Some(scoped) = scoped(argv, name, runtime.as_deref()) {
        match spawn_detached(&scoped, name) {
            Ok(_) => return,
            // no systemd-run on PATH: start it as it is
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                tracing::warn!("launcher: systemd-run {}: {e}", argv[0]);
                return;
            }
        }
    }
    if let Err(e) = spawn_detached(argv, name) {
        tracing::warn!("launcher: {}: {e}", argv.first().map_or("", |s| s));
    }
}

/// `argv` in a transient scope of the user's systemd (`systemd-run --user --scope`), so it lives
/// in a cgroup of its own: started straight from the shell it would sit in the shell unit's
/// cgroup, which systemd kills whole when the shell dies or restarts (`KillMode=control-group`),
/// whatever its session or process group. `--scope` execs the command itself, so nothing waits
/// in between. `None` when there is no user manager to ask (the headless harness, a shell run
/// by hand outside systemd): it is then started as it is.
pub fn scoped(argv: &[String], name: &str, runtime_dir: Option<&Path>) -> Option<Vec<String>> {
    if argv.is_empty() || !runtime_dir?.join("systemd/private").exists() {
        return None;
    }
    let name = name.strip_suffix(".desktop").unwrap_or(name);
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let mut scoped = vec![
        "systemd-run".to_owned(),
        "--user".into(),
        "--scope".into(),
        "--collect".into(),
        "--quiet".into(),
        format!("--unit=app-hecate_shell-{name}-{stamp:x}"),
        "--".into(),
    ];
    scoped.extend(argv.iter().cloned());
    Some(scoped)
}

/// What to log about how `name` ended. `systemd-run` that can't make the scope ends like
/// this too, and nothing else would say why an app never appeared.
fn exit_report(name: &str, status: std::process::ExitStatus) -> Option<String> {
    (!status.success()).then(|| format!("launcher: {name}: {status}"))
}

/// Starts `argv` in a session of its own and returns its pid. `name` is for the log.
fn spawn_detached(argv: &[String], name: &str) -> std::io::Result<u32> {
    use std::os::unix::process::CommandExt;
    let Some((program, args)) = argv.split_first() else {
        return Err(std::io::ErrorKind::InvalidInput.into());
    };
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Only a HOME that exists: a missing one (the Nix build sandbox's /homeless-shelter)
    // would fail the spawn itself with NotFound.
    if let Some(home) = std::env::var_os("HOME").filter(|h| std::path::Path::new(h).is_dir()) {
        cmd.current_dir(home);
    }
    // A session of its own (and so its own process group): no SIGHUP or group signal from
    // whatever started the shell reaches it.
    // SAFETY: setsid is async-signal-safe and touches no memory of the parent.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    let pid = child.id();
    let name = name.to_owned();
    std::thread::spawn(move || match child.wait() {
        Ok(status) => {
            if let Some(report) = exit_report(&name, status) {
                tracing::warn!("{report}");
            }
        }
        Err(e) => tracing::warn!("launcher: {name}: {e}"),
    });
    Ok(pid)
}

/// `bash -c <command>`, detached.
pub fn sh(command: &str) {
    spawn(&["bash".into(), "-c".into(), command.into()]);
}

/// `bash -c <command> _ <args...>`: the args reach the script as `$1`.. without any quoting.
pub fn sh_args(command: &str, args: &[&str]) {
    let mut argv = vec!["bash".to_owned(), "-c".into(), command.into(), "_".into()];
    argv.extend(args.iter().map(|s| (*s).to_owned()));
    spawn(&argv);
}

/// Single-quotes a word for bash.
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `terminal -e bash -c '<command>; exec bash'`, as the QML launcher's `runInTerminal`.
pub fn in_terminal(terminal: &str, command: &str) {
    let inner = format!("{command}; exec bash");
    sh(&format!("{terminal} -e bash -c {}", quote(&inner)));
}

/// Opens a URL or file with the user's default app.
pub fn open(target: &str) {
    spawn(&["xdg-open".into(), target.into()]);
}

#[cfg(test)]
mod tests {
    use super::*;

    const LANG: (&str, &str) = ("de_DE", "de");

    fn lang() -> (String, String) {
        (LANG.0.into(), LANG.1.into())
    }

    #[test]
    fn parses_an_entry() {
        let text = "[Desktop Entry]\nType=Application\nName=Files\nName[de]=Dateien\nGenericName=File Manager\nKeywords=files;fm;\nCategories=System;Utility;\nExec=nautilus --new-window %U\nIcon=org.gnome.Nautilus\n[Desktop Action new]\nName=Other\n";
        let app = parse("org.gnome.Nautilus.desktop", text, &lang(), Path::new("/x")).unwrap();
        assert_eq!(app.name, "Dateien");
        assert_eq!(app.keywords, ["files", "fm"]);
        assert_eq!(app.argv(), ["nautilus", "--new-window"]);
        assert_eq!(app.meta(), "file manager");
    }

    #[test]
    fn hidden_entries_and_other_types_drop_out() {
        let p = Path::new("/x");
        assert!(
            parse(
                "a",
                "[Desktop Entry]\nType=Application\nName=A\nExec=a\nNoDisplay=true",
                &lang(),
                p
            )
            .is_none()
        );
        assert!(parse("a", "[Desktop Entry]\nType=Link\nName=A\nURL=x", &lang(), p).is_none());
        assert!(parse("a", "[Desktop Entry]\nType=Application\nName=A", &lang(), p).is_none());
    }

    #[test]
    fn exec_quoting_and_field_codes() {
        let p = Path::new("/apps/x.desktop");
        assert_eq!(
            exec_argv(
                r#""/opt/My App/run" --name "%c" %i %F 100%%"#,
                "My App",
                "myapp",
                p
            ),
            ["/opt/My App/run", "--name", "My App", "--icon", "myapp", "100%"]
        );
        assert_eq!(
            exec_argv(r#"sh -c "echo \"hi\"""#, "", "", p),
            ["sh", "-c", "echo \"hi\""]
        );
        assert_eq!(
            exec_argv("kitty -e %k", "", "", p),
            ["kitty", "-e", "/apps/x.desktop"]
        );
    }

    #[test]
    fn loads_in_precedence_order() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a/applications/sub");
        let b = tmp.path().join("b/applications");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(
            a.join("x.desktop"),
            "[Desktop Entry]\nType=Application\nName=First\nExec=x",
        )
        .unwrap();
        std::fs::write(
            b.join("sub-x.desktop"),
            "[Desktop Entry]\nType=Application\nName=Second\nExec=x",
        )
        .unwrap();
        std::fs::write(
            b.join("y.desktop"),
            "[Desktop Entry]\nType=Application\nName=Y\nExec=y",
        )
        .unwrap();
        let apps = load(&[tmp.path().join("a"), tmp.path().join("b")]);
        let names: Vec<_> = apps.iter().map(|a| (a.id.as_str(), a.name.as_str())).collect();
        assert_eq!(names, [("sub-x.desktop", "First"), ("y.desktop", "Y")]);
    }

    #[test]
    fn quoting_for_bash() {
        assert_eq!(quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn launches_get_their_own_scope() {
        let dir = std::env::temp_dir().join(format!("launcher-scope-{}", std::process::id()));
        let argv = vec!["dolphin".to_owned(), "/home/alice".into()];
        // no user manager: started as it is
        assert_eq!(scoped(&argv, "org.kde.dolphin.desktop", None), None);
        assert_eq!(scoped(&argv, "org.kde.dolphin.desktop", Some(&dir)), None);
        std::fs::create_dir_all(dir.join("systemd")).unwrap();
        std::fs::write(dir.join("systemd/private"), "").unwrap();
        let s = scoped(&argv, "org.kde.dolphin.desktop", Some(&dir)).unwrap();
        let odd = scoped(&argv, "my app-2 ü", Some(&dir)).unwrap();
        assert_eq!(scoped(&[], "x", Some(&dir)), None);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            &s[..5],
            ["systemd-run", "--user", "--scope", "--collect", "--quiet"]
        );
        assert!(
            s[5].starts_with("--unit=app-hecate_shell-org.kde.dolphin-"),
            "{}",
            s[5]
        );
        assert!(
            odd[5].starts_with("--unit=app-hecate_shell-my_app_2__-"),
            "{}",
            odd[5]
        );
        assert_eq!(s[6], "--");
        assert_eq!(&s[7..], &argv[..]);
    }

    #[test]
    fn a_launch_that_fails_is_reported() {
        let run = |program: &str| Command::new(program).status().unwrap();
        assert_eq!(exit_report("x", run("true")), None);
        assert_eq!(
            exit_report("x", run("false")).unwrap(),
            "launcher: x: exit status: 1"
        );
    }

    #[test]
    fn spawned_apps_lead_a_session_of_their_own() {
        let pid = spawn_detached(&["sleep".into(), "30".into()], "sleep").unwrap() as libc::pid_t;
        // SAFETY: plain syscalls on a pid we started.
        let (sid, pgid) = unsafe { (libc::getsid(pid), libc::getpgid(pid)) };
        unsafe { libc::kill(pid, libc::SIGKILL) };
        assert_eq!(sid, pid, "not the leader of its own session");
        assert_eq!(pgid, pid, "not the leader of its own process group");
        // SAFETY: as above, for the test process itself.
        assert_ne!(sid, unsafe { libc::getsid(0) });
    }
}
