//! Desktop entries, as Quickshell's `DesktopEntries` gave them to the QML launcher: every
//! `applications/*.desktop` under `$XDG_DATA_HOME` and `$XDG_DATA_DIRS`, the first one of an
//! id winning, hidden and `NoDisplay` entries left out.
//!
//! Also how the shell starts things the user keeps: [`launch`] runs a program detached from the shell (its
//! own systemd scope and session, reaped by a thread), so it outlives the shell.

use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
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
    /// `StartupWMClass`: the app id its windows have, where that isn't the entry's own.
    pub wm_class: String,
    /// Left out of menus (`NoDisplay`, or another desktop's): only its windows need it.
    pub hidden: bool,
    /// What it offers besides opening it, in the entry's order.
    pub actions: Vec<Action>,
}

/// One of an app's own actions (`[Desktop Action new-window]`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Action {
    pub id: String,
    pub name: String,
    pub exec: String,
    /// Empty: the app's.
    pub icon: String,
}

impl App {
    pub fn searchable(&self) -> Searchable {
        Searchable {
            id: self.id.clone(),
            name: self.name.clone(),
            generic_name: self.generic_name.clone(),
            keywords: self.keywords.clone(),
            actions: self.actions.iter().map(|a| a.name.clone()).collect(),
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

    /// The command line of the action at `index`.
    pub fn action_argv(&self, index: usize) -> Option<Vec<String>> {
        let a = self.actions.get(index)?;
        let icon = if a.icon.is_empty() { &self.icon } else { &a.icon };
        Some(exec_argv(&a.exec, &self.name, icon, &self.path))
    }

    /// Starts the app, or runs one of its actions; in `terminal` when it is a terminal program.
    pub fn start(&self, action: Option<usize>, terminal: &str) {
        let argv = match action {
            None => self.argv(),
            Some(i) => match self.action_argv(i) {
                Some(argv) => argv,
                None => return,
            },
        };
        if self.terminal {
            in_terminal(terminal, &command_line(&argv));
        } else {
            spawn_named(&argv, &self.id);
        }
    }
}

/// `argv` as a line for bash, its words whole.
fn command_line(argv: &[String]) -> String {
    argv.iter().map(|w| quote(w)).collect::<Vec<_>>().join(" ")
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

/// Every application in `dirs` that menus show, sorted by name.
pub fn load(dirs: &[PathBuf]) -> Vec<App> {
    let mut apps = load_all(dirs);
    apps.retain(|a| !a.hidden);
    apps
}

/// Every application in `dirs` (each searched in `applications/`), the hidden ones too, sorted by
/// name.
pub fn load_all(dirs: &[PathBuf]) -> Vec<App> {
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
            let Some(text) = read_entry(&file) else {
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

/// The most of a desktop entry that is read; one with every language is a few tens of kilobytes.
const MOST_ENTRY: u64 = 1024 * 1024;

/// A desktop entry's text. `None` for anything but a file of a sensible size: a pipe would be
/// waited on for ever.
fn read_entry(path: &Path) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MOST_ENTRY {
        return None;
    }
    let mut text = String::new();
    file.take(MOST_ENTRY).read_to_string(&mut text).ok()?;
    Some(text)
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

/// The keys of one group.
type Keys = BTreeMap<String, String>;

/// `key` in the user's language, else as it is without one.
fn localised(keys: &Keys, key: &str, lang: &(String, String)) -> String {
    [&lang.0, &lang.1]
        .into_iter()
        .filter(|l| !l.is_empty())
        .find_map(|l| keys.get(&format!("{key}[{l}]")))
        .or_else(|| keys.get(key))
        .cloned()
        .unwrap_or_default()
}

/// One entry, or `None` when it isn't an application that can be started.
pub fn parse(id: &str, text: &str, lang: &(String, String), path: &Path) -> Option<App> {
    let mut groups: BTreeMap<String, Keys> = BTreeMap::new();
    let mut group = String::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[') {
            group = name.trim_end_matches(']').to_owned();
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let keys = groups.entry(group.clone()).or_default();
            keys.entry(k.trim().to_owned())
                .or_insert_with(|| unescape(v.trim()));
        }
    }
    let keys = groups.get("Desktop Entry")?;
    let get = |k: &str| localised(keys, k, lang);
    let truthy = |k: &str| keys.get(k).is_some_and(|v| v == "true");
    if keys.get("Type").map(String::as_str) != Some("Application")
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
    let elsewhere = (!only.is_empty() && !only.iter().any(|d| ours.contains(&d.as_str())))
        || list("NotShowIn").iter().any(|d| ours.contains(&d.as_str()));
    // one with no command of its own is started over D-Bus only, which the shell doesn't do
    let action = |id: String| {
        let keys = groups.get(&format!("Desktop Action {id}"))?;
        let name = localised(keys, "Name", lang);
        let exec = keys.get("Exec").cloned().unwrap_or_default();
        (!name.is_empty() && !exec.is_empty()).then(|| Action {
            id,
            name,
            exec,
            icon: localised(keys, "Icon", lang),
        })
    };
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
        wm_class: get("StartupWMClass"),
        hidden: elsewhere || truthy("NoDisplay"),
        actions: list("Actions").into_iter().filter_map(action).collect(),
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

/// Starts `argv` as an app of the user's, as [`launch`] does, in `$HOME`.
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
    launch(argv, name, None);
}

/// The one way to start something the user keeps (an app, a terminal, a game). It runs detached
/// from the shell, so it outlives a crash or restart of the shell: in a transient scope of the
/// user's systemd where there is one ([`scoped`]), in a session of its own (`setsid`), with no
/// stdin/stdout, reaped by a thread so it never lingers as a zombie. It gets the user's own
/// `PATH`, without the shell's tools ([`USER_PATH`]).
///
/// `name` goes into the scope's unit name and the log. It starts in `cwd`, or in `$HOME` when
/// that is `None` or no folder. Returns its pid (`--scope` execs the command, so it is the
/// command's own), or `None` when it couldn't start, which is logged.
pub fn launch(argv: &[String], name: &str, cwd: Option<&Path>) -> Option<i32> {
    start(argv, name, cwd, user_path().as_deref())
}

/// What the package's wrapper keeps the `PATH` in that the shell was started with
/// (`nix/shell-package.nix` puts the shell's tools before it).
const USER_PATH: &str = "HECATE_SHELL_USER_PATH";

fn user_path() -> Option<OsString> {
    std::env::var_os(USER_PATH).filter(|p| !p.is_empty())
}

/// [`launch`] with the `PATH` to give it (`None`: the shell's).
fn start(argv: &[String], name: &str, cwd: Option<&Path>, path: Option<&OsStr>) -> Option<i32> {
    let program = argv.first()?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    if let Some(scoped) = scoped(argv, name, runtime.as_deref()) {
        match spawn_detached(&scoped, name, cwd, path) {
            Ok(pid) => return Some(pid as i32),
            // no systemd-run on PATH: start it as it is
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                tracing::warn!("launcher: systemd-run {program}: {e}");
                return None;
            }
        }
    }
    match spawn_detached(argv, name, cwd, path) {
        Ok(pid) => Some(pid as i32),
        Err(e) => {
            tracing::warn!("launcher: {program}: {e}");
            None
        }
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
fn spawn_detached(
    argv: &[String],
    name: &str,
    cwd: Option<&Path>,
    path: Option<&OsStr>,
) -> std::io::Result<u32> {
    use std::os::unix::process::CommandExt;
    let Some((program, args)) = argv.split_first() else {
        return Err(std::io::ErrorKind::InvalidInput.into());
    };
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_remove(USER_PATH);
    if let Some(path) = path {
        cmd.env("PATH", path);
    }
    // Only a folder that exists: a missing one (the Nix build sandbox's /homeless-shelter)
    // would fail the spawn itself with NotFound.
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let dirs = [cwd.map(Path::to_owned), home];
    if let Some(dir) = dirs.into_iter().flatten().find(|d| d.is_dir()) {
        cmd.current_dir(dir);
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

/// `bash -c <command>`, detached, for the shell's own helpers: with the shell's tools.
pub fn sh(command: &str) {
    helper(&["bash".into(), "-c".into(), command.into()]);
}

/// `bash -c <command> _ <args...>`: the args reach the script as `$1`.. without any quoting.
pub fn sh_args(command: &str, args: &[&str]) {
    let mut argv = vec!["bash".to_owned(), "-c".into(), command.into(), "_".into()];
    argv.extend(args.iter().map(|s| (*s).to_owned()));
    helper(&argv);
}

fn helper(argv: &[String]) {
    start(argv, "bash", None, None);
}

/// A command line of the user's own: [`sh`] as they would run it, without the shell's tools.
pub fn user_sh(command: &str) {
    spawn(&["bash".into(), "-c".into(), command.into()]);
}

/// Where the program `name` is on the shell's `PATH`.
pub(super) fn find(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
}

/// Single-quotes a word for bash.
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `terminal -e bash -c '<command>; exec bash'`, as the QML launcher's `runInTerminal`.
pub fn in_terminal(terminal: &str, command: &str) {
    let inner = format!("{command}; exec bash");
    user_sh(&format!("{terminal} -e bash -c {}", quote(&inner)));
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
        assert!(app.actions.is_empty(), "a group the entry doesn't list");
    }

    #[test]
    fn an_apps_own_actions() {
        let text = "[Desktop Entry]\nType=Application\nName=Zen\nExec=zen %u\nIcon=zen\n\
            Actions=private;gone;bus;window;\nStartupWMClass=zen-beta\n\
            [Desktop Action window]\nName=New Window\nExec=zen --new-window %u\n\
            [Desktop Action private]\nName=New Private Window\nName[de]=Privates Fenster\n\
            Icon=zen-private\nExec=zen %i --private-window \"%c\"\n\
            [Desktop Action bus]\nName=Over D-Bus\n";
        let app = parse("zen.desktop", text, &lang(), Path::new("/x")).unwrap();
        let names: Vec<_> = app.actions.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Privates Fenster", "New Window"]);
        assert_eq!(
            app.action_argv(0).unwrap(),
            ["zen", "--icon", "zen-private", "--private-window", "Zen"]
        );
        assert_eq!(app.action_argv(1).unwrap(), ["zen", "--new-window"]);
        assert_eq!(app.action_argv(2), None);
        assert_eq!((app.exec.as_str(), app.wm_class.as_str()), ("zen %u", "zen-beta"));
    }

    #[test]
    fn a_terminal_programs_words_stay_whole() {
        let argv = ["nvim", "+set list", "it's"].map(str::to_owned);
        assert_eq!(command_line(&argv), r"'nvim' '+set list' 'it'\''s'");
    }

    #[test]
    fn hidden_entries_and_other_types_drop_out() {
        let p = Path::new("/x");
        let entry = |more: &str| {
            let text = format!("[Desktop Entry]\nType=Application\nName=A\nExec=a\n{more}");
            parse("a", &text, &lang(), p)
        };
        assert!(!entry("").unwrap().hidden);
        // its windows still have a name and an icon
        assert!(entry("NoDisplay=true").unwrap().hidden);
        assert!(entry("OnlyShowIn=Elsewhere;").unwrap().hidden);
        assert!(entry("Hidden=true").is_none());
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
        std::fs::write(
            b.join("z.desktop"),
            "[Desktop Entry]\nType=Application\nName=Z\nExec=z\nNoDisplay=true",
        )
        .unwrap();
        let apps = load(&[tmp.path().join("a"), tmp.path().join("b")]);
        let names: Vec<_> = apps.iter().map(|a| (a.id.as_str(), a.name.as_str())).collect();
        assert_eq!(names, [("sub-x.desktop", "First"), ("y.desktop", "Y")]);
        let all = load_all(&[tmp.path().join("a"), tmp.path().join("b")]);
        assert_eq!(all.last().map(|a| a.id.as_str()), Some("z.desktop"));
    }

    #[test]
    fn a_pipe_or_an_endless_entry_is_no_app() {
        let tmp = tempfile::tempdir().unwrap();
        let apps = tmp.path().join("applications");
        std::fs::create_dir_all(&apps).unwrap();
        let text = "[Desktop Entry]\nType=Application\nName=Fine\nExec=fine\n";
        std::fs::write(apps.join("fine.desktop"), text).unwrap();
        let big = std::fs::File::create(apps.join("big.desktop")).unwrap();
        big.set_len(1 << 40).unwrap();
        let pipe = std::ffi::CString::new(apps.join("pipe.desktop").to_str().unwrap()).unwrap();
        // SAFETY: a path of our own.
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        let dirs = [tmp.path().to_owned()];
        let (said, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || said.send(load_all(&dirs)));
        let all = heard
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("no waiting");
        assert_eq!(all.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Fine"]);
    }

    #[test]
    fn quoting_for_bash() {
        assert_eq!(quote("it's"), r"'it'\''s'");
    }

    /// The wrapper's variable counts for [`launch`] itself. It is the process's, so the test runs
    /// itself once more with it set.
    #[test]
    fn a_launched_app_gets_the_path_the_wrapper_kept() {
        const NAME: &str = "panels::launcher::apps::tests::a_launched_app_gets_the_path_the_wrapper_kept";
        const OUT: &str = "HECATE_TEST_LAUNCH_OUT";
        if let Some(out) = std::env::var_os(OUT) {
            let script = "echo \"$PATH\" > \"$1\"";
            let sh = find("sh").unwrap().display().to_string();
            let out = PathBuf::from(out).display().to_string();
            let pid = launch(
                &[sh, "-c".into(), script.into(), "sh".into(), out.clone()],
                "sh",
                None,
            );
            assert!(pid.is_some());
            for _ in 0..500 {
                if std::fs::read_to_string(&out).is_ok_and(|s| s.ends_with('\n')) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("it never ran");
        }
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("out");
        let again = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME])
            .env(OUT, &out)
            .env(USER_PATH, "/the/users/own")
            .env_remove("XDG_RUNTIME_DIR")
            .output()
            .unwrap();
        assert!(again.status.success(), "{again:?}");
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "/the/users/own\n");
    }

    /// The shell's own tools aren't on the user's `PATH`, so they don't start as apps do.
    #[test]
    fn no_tool_of_the_shells_is_started_as_an_app() {
        const TOOLS: &[&str] = &[
            "notify-send",
            "wl-copy",
            "wl-paste",
            "grim",
            "magick",
            "swappy",
            "gio",
            "jq",
            "curl",
            "fd",
            "trans",
            "qalc",
            "pactl",
            "paplay",
            "ddcutil",
            "wtype",
            "ydotool",
            "nmcli",
            "wlsunset",
            "hecate-ocr",
            "hecate-memento",
        ];
        let mut files = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut seen = 0;
        while let Some(at) = files.pop() {
            if at.is_dir() {
                files.extend(std::fs::read_dir(at).unwrap().map(|e| e.unwrap().path()));
                continue;
            }
            let text = std::fs::read_to_string(&at).unwrap_or_default();
            for start in ["spawn(&[", "spawn_named(&[", "launch(&["] {
                for call in text.split(start).skip(1) {
                    let Some(name) = call
                        .trim_start()
                        .strip_prefix('"')
                        .and_then(|c| c.split('"').next())
                    else {
                        continue;
                    };
                    seen += 1;
                    assert!(!TOOLS.contains(&name), "{}: {name} needs sh_args", at.display());
                }
            }
        }
        assert!(seen > 5, "the calls look different now");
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
        let pid = spawn_detached(&["sleep".into(), "30".into()], "sleep", None, None).unwrap() as libc::pid_t;
        // SAFETY: plain syscalls on a pid we started.
        let (sid, pgid) = unsafe { (libc::getsid(pid), libc::getpgid(pid)) };
        unsafe { libc::kill(pid, libc::SIGKILL) };
        assert_eq!(sid, pid, "not the leader of its own session");
        assert_eq!(pgid, pid, "not the leader of its own process group");
        // SAFETY: as above, for the test process itself.
        assert_ne!(sid, unsafe { libc::getsid(0) });
    }

    /// Runs `script` the way apps are started and returns what it wrote to `$1`.
    fn started(cwd: Option<&Path>, path: Option<&OsStr>) -> String {
        let tmp = tempfile::tempdir().unwrap();
        let (part, out) = (tmp.path().join("part"), tmp.path().join("out"));
        let script =
            format!("echo \"$PWD $PATH ${{{USER_PATH}-none}}\" > \"$1\" && exec \"$3\" \"$1\" \"$2\"");
        let argv = [
            find("sh").unwrap().display().to_string(),
            "-c".into(),
            script,
            "sh".into(),
            part.display().to_string(),
            out.display().to_string(),
            find("mv").unwrap().display().to_string(),
        ];
        let pid = spawn_detached(&argv, "sh", cwd, path).unwrap();
        assert!(pid > 0);
        for _ in 0..500 {
            if let Ok(said) = std::fs::read_to_string(&out) {
                return said.trim().to_owned();
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("it never ran");
    }

    #[test]
    fn an_app_gets_the_users_own_path_and_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().canonicalize().unwrap();
        assert_eq!(
            started(Some(&dir), Some(OsStr::new("/the/users/own"))),
            format!("{} /the/users/own none", dir.display())
        );
        // a helper keeps the shell's, and a folder that is gone doesn't stop the start
        let shells = std::env::var("PATH").unwrap();
        let said = started(Some(Path::new("/no/such/folder")), None);
        assert!(said.ends_with(&format!(" {shells} none")), "{said}");
    }

    #[test]
    fn a_launch_says_its_pid_or_that_there_is_none() {
        let pid = start(&["sleep".into(), "30".into()], "sleep", None, None).unwrap();
        // SAFETY: a signal to the process started above.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
        assert_eq!(start(&["/no/such/program".into()], "x", None, None), None);
        assert_eq!(start(&[], "x", None, None), None);
    }
}
