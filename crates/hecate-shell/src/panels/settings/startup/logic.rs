//! XDG autostart entries as systemd's generator reads them: what starts at login, and the
//! writes that turn one off, on, add it or take it away.
//!
//! A file in `~/.config/autostart` stands in for the system's file of the same name. systemd
//! reads it only if it is, or leads to, a regular file: a link to `/dev/null` or to nothing is
//! skipped, an empty file turns the entry off.
//!
//! An added app is a link to its desktop file in a profile, so it follows updates: a copy
//! would keep naming the program of the day it was made by its store path. Turned off, the
//! link becomes a small file that remembers where it led. Nothing is written over a link into
//! the Nix store.

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use hecate_mimeapps::ini::Ini;
use hecate_mimeapps::{WriteError, write_atomic, write_target};

use crate::panels::launcher::apps::exec_argv;
use crate::panels::settings::defaults::entries::{
    ADDED_KEY, APP_KEY, Entry, Env, GROUP, OVERRIDE_KEY, read_text,
};
use crate::panels::settings::source::Mark;

/// Who put an entry there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// A package or the system's config.
    System,
    /// Added on the page.
    Added,
    /// A file in your own autostart directory.
    Own,
    /// Home Manager: a link into the store.
    Nix,
}

/// Why an entry can't be turned off or on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stuck {
    /// Its program is not there, so nothing starts.
    NoProgram,
    /// An added app that is no longer installed.
    Gone,
    /// Shipped turned off, and a copy turned on would go stale: it names a store path.
    ShippedOff,
}

/// One program that starts at login, or would if it were on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// The file's name, `blueman.desktop`.
    pub id: String,
    pub name: String,
    /// The command, shortened.
    pub command: String,
    pub on: bool,
    pub origin: Origin,
    pub stuck: Option<Stuck>,
    pub mark: Option<Mark>,
    /// Whether deleting your file puts the system's entry back.
    pub resettable: bool,
}

/// The files of one name: yours and the system's.
struct Files {
    /// Where yours is, or would be.
    path: PathBuf,
    /// Yours is one systemd reads, or the page's own link.
    mine: bool,
    /// The page's link to an installed app: where it leads.
    link: Option<PathBuf>,
    user: Option<Entry>,
    system: Option<Entry>,
    /// The installed app an added entry that is off stands for.
    app: Option<Entry>,
}

/// Where the link at `path` leads, if it is one the page makes: to the desktop file of this id
/// in an `applications` directory outside the store.
fn page_link(env: &Env, path: &Path, id: &str) -> Option<PathBuf> {
    let target = std::fs::read_link(path).ok()?;
    if !target.is_absolute() || target.starts_with(&env.store) {
        return None;
    }
    let names_it = target.ancestors().any(|dir| {
        dir.file_name().is_some_and(|n| n == "applications")
            && target
                .strip_prefix(dir)
                .is_ok_and(|rel| rel.to_string_lossy().replace('/', "-") == id)
    });
    names_it.then_some(target)
}

/// Where your own link at `path` leads, if that is an installed app's desktop file.
fn own_link(path: &Path) -> Option<PathBuf> {
    let target = path.parent()?.join(std::fs::read_link(path).ok()?);
    target
        .ancestors()
        .any(|dir| dir.file_name().is_some_and(|n| n == "applications"))
        .then_some(target)
}

impl Files {
    fn read(env: &Env, id: &str) -> Files {
        let path = env.xdg.config_home.join("autostart").join(id);
        let system = env
            .xdg
            .config_dirs
            .iter()
            .map(|d| d.join("autostart").join(id))
            .find(|p| p.is_file())
            .and_then(|p| Entry::read(env, id, &p));
        let link = page_link(env, &path, id);
        // a link of the page's to an app that is gone is skipped: the system's decides then
        let mine = path.is_file() || (link.is_some() && system.is_none());
        let user = Entry::read(env, id, &path);
        let app = user
            .as_ref()
            .filter(|u| u.added && u.exec.is_empty() && !u.app.is_empty())
            .and_then(|u| Entry::read(env, id, Path::new(&u.app)));
        Files {
            path,
            mine,
            link,
            user,
            system,
            app,
        }
    }

    /// The entry that decides: yours stands in for the system's.
    fn winner(&self) -> Option<&Entry> {
        if self.mine {
            self.user.as_ref()
        } else {
            self.system.as_ref()
        }
    }

    /// The page added it.
    fn added(&self) -> bool {
        (self.mine && self.link.is_some()) || self.user.as_ref().is_some_and(|u| u.added)
    }

    /// The entry that says what the program is: yours, unless it only turns another off.
    fn subject(&self) -> Option<&Entry> {
        match &self.user {
            Some(u) if !u.exec.is_empty() => Some(u),
            Some(u) if u.added && !u.app.is_empty() => self.app.as_ref(),
            _ => self.system.as_ref(),
        }
    }

    fn on(&self, env: &Env) -> bool {
        self.winner().is_some_and(|e| !e.hidden && starts(env, e))
    }

    fn system_on(&self, env: &Env) -> bool {
        self.system.as_ref().is_some_and(|e| !e.hidden && starts(env, e))
    }

    /// Yours only says "off" (or "on") about the system's.
    fn only_overrides(&self) -> bool {
        self.system.is_some() && self.user.as_ref().is_some_and(|u| u.over || u.exec.is_empty())
    }

    /// Home Manager's, or anything else that leads into the store and is not the page's link.
    fn is_nix(&self, env: &Env) -> bool {
        self.link.is_none() && env.in_store(&self.path)
    }

    /// Whether adding an app here would lose a file that is not the page's.
    fn taken(&self, env: &Env) -> bool {
        if self.link.is_some() || !self.path.exists() || !self.path.is_file() {
            return false;
        }
        self.is_nix(env) || self.user.as_ref().is_none_or(|u| !u.added && !u.exec.is_empty())
    }

    fn item(&self, env: &Env, id: &str) -> Option<Item> {
        let from_nix = self.mine && self.is_nix(env);
        let Some(subject) = self.subject() else {
            // an added app that was uninstalled stays listed, so it can be taken away
            return (self.added() && self.mine).then(|| Item {
                id: id.to_owned(),
                name: self
                    .user
                    .as_ref()
                    .map_or(id.trim_end_matches(".desktop"), Entry::title)
                    .to_owned(),
                command: String::new(),
                on: false,
                origin: Origin::Added,
                stuck: Some(Stuck::Gone),
                mark: None,
                resettable: false,
            });
        };
        if !startable(env, subject) {
            return None;
        }
        let on = self.on(env);
        let system_from_nix = self.system.as_ref().is_some_and(|s| env.in_store(&s.path));
        let origin = if from_nix {
            Origin::Nix
        } else if self.added() {
            Origin::Added
        } else if self.mine && !self.only_overrides() {
            Origin::Own
        } else {
            Origin::System
        };
        let mark = if from_nix {
            Some(Mark::NixOnly)
        } else if !system_from_nix {
            None
        } else if self.mine && on != self.system_on(env) {
            Some(Mark::Yours)
        } else {
            Some(Mark::Nix)
        };
        let stuck = if !program_exists(env, subject) {
            Some(Stuck::NoProgram)
        } else if !self.mine && subject.hidden && names_store(env, subject) {
            Some(Stuck::ShippedOff)
        } else {
            None
        };
        Some(Item {
            id: id.to_owned(),
            name: subject.title().to_owned(),
            command: command(subject),
            on,
            origin,
            stuck,
            resettable: mark == Some(Mark::Yours) && self.only_overrides() && !self.added(),
            mark,
        })
    }
}

/// Whether systemd would make a unit of it for this session, `Hidden` and its program aside.
fn startable(env: &Env, e: &Entry) -> bool {
    e.kind == "Application"
        && !e.exec.is_empty()
        && !e.skip
        && e.shown_here(env)
        && (e.try_exec.is_empty() || runnable(env, &e.try_exec))
}

/// Whether the program `Exec` names is there: systemd makes no unit without it.
fn program_exists(env: &Env, e: &Entry) -> bool {
    exec_argv(&e.exec, &e.name, "", &e.path)
        .first()
        .is_some_and(|p| runnable(env, p))
}

/// `Hidden` aside, whether it would start.
fn starts(env: &Env, e: &Entry) -> bool {
    startable(env, e) && program_exists(env, e)
}

fn names_store(env: &Env, e: &Entry) -> bool {
    e.exec.contains(&*env.store.to_string_lossy())
}

fn runnable(env: &Env, program: &str) -> bool {
    let executable =
        |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if program.contains('/') {
        return executable(Path::new(program));
    }
    env.path
        .as_ref()
        .is_some_and(|path| std::env::split_paths(path).any(|d| executable(&d.join(program))))
}

/// The command as a row shows it: no field codes, no store path, not too long.
fn command(e: &Entry) -> String {
    const MOST: usize = 48;
    let mut argv = exec_argv(&e.exec, &e.name, "", &e.path);
    if let Some(first) = argv.first_mut()
        && first.starts_with("/nix/store/")
        && let Some(name) = first.rsplit('/').next()
    {
        *first = name.to_owned();
    }
    let line = argv.join(" ");
    match line.char_indices().nth(MOST) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line,
    }
}

/// The names of every autostart file, yours and the system's.
fn names(env: &Env) -> BTreeSet<String> {
    std::iter::once(&env.xdg.config_home)
        .chain(&env.xdg.config_dirs)
        .filter_map(|d| std::fs::read_dir(d.join("autostart")).ok())
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".desktop"))
        .collect()
}

/// What starts at login on this desktop, and what could, by name.
pub fn list(env: &Env) -> Vec<Item> {
    let mut out: Vec<Item> = names(env)
        .iter()
        .filter_map(|id| Files::read(env, id).item(env, id))
        .collect();
    out.sort_by_cached_key(|i| (i.name.to_lowercase(), i.id.clone()));
    out
}

/// What does start at login: each entry's file name and command line.
pub(crate) fn at_login(env: &Env) -> Vec<(String, Vec<String>)> {
    let command = |id: &String| {
        let files = Files::read(env, id);
        let e = files.winner().filter(|_| files.on(env))?;
        Some((id.clone(), exec_argv(&e.exec, &e.name, "", &e.path)))
    };
    names(env).iter().filter_map(command).collect()
}

fn io(path: &Path, source: std::io::Error) -> WriteError {
    WriteError::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn refused(path: &Path, why: &str) -> WriteError {
    io(path, std::io::Error::other(why.to_owned()))
}

/// Writes your file. The page's own link, and a link systemd skips, are replaced; any other
/// link is written through, and one into the store is left alone.
fn save(env: &Env, path: &Path, text: &str) -> Result<(), WriteError> {
    let link = path.symlink_metadata().is_ok_and(|m| m.is_symlink());
    let replace = link
        && (!path.is_file()
            || path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|id| page_link(env, path, id).is_some()));
    let target = if replace {
        path.to_path_buf()
    } else {
        write_target(path, &env.store)?
    };
    write_atomic(&target, text.as_bytes()).map_err(|e| io(&target, e))
}

/// Puts a link to `target` at `path`, over a file of the page's or one systemd skips.
fn link(path: &Path, target: &Path) -> Result<(), WriteError> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| io(dir, e))?;
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".tmp{}", std::process::id()));
    let tmp = path.with_file_name(name);
    let _ = std::fs::remove_file(&tmp);
    std::os::unix::fs::symlink(target, &tmp)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            io(path, e)
        })
}

fn delete(env: &Env, path: &Path) -> Result<(), WriteError> {
    if env.in_store(path) {
        return Err(WriteError::Managed(path.to_path_buf()));
    }
    std::fs::remove_file(path).map_err(|e| io(path, e))
}

/// `source`'s text with the keys in `set` set to `true` and those in `drop` gone.
fn edited(source: &Path, set: &[&str], drop: &[&str]) -> Result<String, WriteError> {
    let text = read_text(source).ok_or_else(|| refused(source, "can't be read"))?;
    let mut ini = Ini::parse(&text);
    let group = ini.group_mut(GROUP);
    for key in drop {
        group.remove(key);
    }
    for key in set {
        group.set(key, "true".to_owned());
    }
    Ok(ini.write())
}

/// A file that only turns an entry off.
fn off_file(name: &str, extra: &str) -> String {
    let name = name.replace('\n', " ");
    format!("[{GROUP}]\nType=Application\nName={name}\nHidden=true\n{extra}")
}

/// A copy of the system's entry, turned on.
fn copy_on(env: &Env, path: &Path, system: &Entry) -> Result<(), WriteError> {
    if names_store(env, system) {
        return Err(refused(
            &system.path,
            "ships turned off and names a store path, so turn it on in your Nix config",
        ));
    }
    let text = edited(&system.path, &[OVERRIDE_KEY], &["Hidden"])?;
    save(env, path, &text)
}

/// Turns the program on or off for the next login.
pub fn set_on(env: &Env, id: &str, on: bool) -> Result<(), WriteError> {
    let files = Files::read(env, id);
    if files.on(env) == on {
        return Ok(());
    }
    if files.mine && files.is_nix(env) {
        return Err(WriteError::Managed(files.path));
    }
    let name = files.subject().map_or(id, Entry::title).to_owned();
    if !on {
        if files.mine
            && files.link.is_none()
            && let Some(target) = own_link(&files.path)
        {
            let text = off_file(
                &name,
                &format!("{ADDED_KEY}=true\n{APP_KEY}={}\n", target.display()),
            );
            // over the link: writing through it would turn the app itself off
            return write_atomic(&files.path, text.as_bytes()).map_err(|e| io(&files.path, e));
        }
        if files.mine
            && let Some(target) = &files.link
        {
            let text = off_file(
                &name,
                &format!("{ADDED_KEY}=true\n{APP_KEY}={}\n", target.display()),
            );
            return save(env, &files.path, &text);
        }
        let text = match &files.user {
            Some(_) if files.mine => edited(&files.path, &["Hidden"], &[])?,
            _ => off_file(&name, &format!("{OVERRIDE_KEY}=true\n")),
        };
        return save(env, &files.path, &text);
    }
    if let Some(user) = files
        .user
        .as_ref()
        .filter(|u| u.exec.is_empty() && !u.app.is_empty())
        && user.added
    {
        if files.app.is_none() {
            return Err(refused(&files.path, "the app is no longer installed"));
        }
        return link(&files.path, Path::new(&user.app));
    }
    if let Some(system) = &files.system
        && (!files.mine || files.only_overrides())
    {
        if files.mine {
            delete(env, &files.path)?;
        }
        if system.hidden {
            copy_on(env, &files.path, system)?;
        }
        return Ok(());
    }
    let text = edited(&files.path, &[], &["Hidden"])?;
    save(env, &files.path, &text)
}

/// The path to `file` that follows updates: itself, unless it is in the store, then the same
/// desktop file in a data directory that isn't.
fn lasting(env: &Env, file: &Path) -> Option<PathBuf> {
    if !file.starts_with(&env.store) {
        return Some(file.to_path_buf());
    }
    let apps = file
        .ancestors()
        .find(|d| d.file_name().is_some_and(|n| n == "applications"))?;
    let rel = file.strip_prefix(apps).ok()?;
    std::iter::once(&env.xdg.data_home)
        .chain(&env.xdg.data_dirs)
        .map(|d| d.join("applications").join(rel))
        .find(|p| !p.starts_with(&env.store) && p.is_file())
}

/// Makes an installed app start at login: a link to its desktop file.
pub fn add(env: &Env, app: &Entry) -> Result<(), WriteError> {
    let files = Files::read(env, &app.id);
    if files.item(env, &app.id).is_some_and(|i| i.stuck.is_none()) {
        return set_on(env, &app.id, true);
    }
    if files.taken(env) {
        return Err(refused(&files.path, "you already have a file of that name"));
    }
    if let Some(target) = lasting(env, &app.path) {
        return link(&files.path, &target);
    }
    if names_store(env, app) {
        return Err(refused(
            &app.path,
            "is only in the store, so a copy would go stale",
        ));
    }
    let text = edited(&app.path, &[ADDED_KEY], &["Hidden", "NoDisplay"])?;
    save(env, &files.path, &text)
}

/// Takes away an entry the page added.
pub fn remove(env: &Env, id: &str) -> Result<(), WriteError> {
    let files = Files::read(env, id);
    if files.link.is_some() {
        // the link goes, never what it leads to
        std::fs::remove_file(&files.path).map_err(|e| io(&files.path, e))?;
    } else if files.added() {
        delete(env, &files.path)?;
    }
    Ok(())
}

/// Takes your change to a system entry back.
pub fn reset(env: &Env, id: &str) -> Result<(), WriteError> {
    let files = Files::read(env, id);
    if files.mine && !files.added() && files.only_overrides() {
        delete(env, &files.path)?;
    }
    Ok(())
}

/// The installed apps that could be added and match `query`: no more than `most`.
pub fn matches<'a>(
    env: &Env,
    apps: &'a [Entry],
    listed: &[Item],
    query: &str,
    most: usize,
) -> Vec<&'a Entry> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    apps.iter()
        .filter(|a| !a.no_display && !a.terminal && starts(env, a))
        .filter(|a| !listed.iter().any(|i| i.id == a.id))
        .filter(|a| a.title().to_lowercase().contains(&query) || a.id.to_lowercase().contains(&query))
        .filter(|a| !Files::read(env, &a.id).taken(env))
        .take(most)
        .collect()
}

#[cfg(test)]
#[path = "logic/tests.rs"]
mod tests;
