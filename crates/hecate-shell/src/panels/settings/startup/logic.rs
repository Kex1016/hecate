//! XDG autostart entries as systemd's generator reads them: what starts at login, and the
//! writes that turn one off, on, add it or take it away.
//!
//! A file in `~/.config/autostart` stands in for the system's file of the same name. It is
//! never written over a link into the Nix store.

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use hecate_mimeapps::ini::Ini;
use hecate_mimeapps::{WriteError, write_atomic, write_target};

use crate::panels::launcher::apps::exec_argv;
use crate::panels::settings::defaults::entries::{ADDED_KEY, Entry, Env, GROUP, OVERRIDE_KEY, read_text};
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
    pub mark: Option<Mark>,
    /// Whether deleting your file puts the system's entry back.
    pub resettable: bool,
}

/// The files of one name: yours and the system's.
struct Files {
    /// Where yours is, or would be.
    path: PathBuf,
    mine: bool,
    /// Yours, if it can be read; a link to `/dev/null` can't, and masks the system's.
    user: Option<Entry>,
    system: Option<Entry>,
}

impl Files {
    fn read(env: &Env, id: &str) -> Files {
        let path = env.xdg.config_home.join("autostart").join(id);
        let mine = path.symlink_metadata().is_ok();
        let system = env
            .xdg
            .config_dirs
            .iter()
            .map(|d| d.join("autostart").join(id))
            .find(|p| p.symlink_metadata().is_ok())
            .and_then(|p| Entry::read(env, id, &p));
        Files {
            user: Entry::read(env, id, &path),
            path,
            mine,
            system,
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

    /// The entry that says what the program is: yours, unless it only turns the other off.
    fn subject(&self) -> Option<&Entry> {
        match &self.user {
            Some(u) if !u.exec.is_empty() => Some(u),
            _ => self.system.as_ref(),
        }
    }

    fn on(&self, env: &Env) -> bool {
        self.winner().is_some_and(|e| !e.hidden && startable(env, e))
    }

    fn system_on(&self, env: &Env) -> bool {
        self.system
            .as_ref()
            .is_some_and(|e| !e.hidden && startable(env, e))
    }

    /// Yours only says "off" (or "on") about the system's.
    fn only_overrides(&self) -> bool {
        self.system.is_some() && self.user.as_ref().is_some_and(|u| u.over || u.exec.is_empty())
    }

    fn item(&self, env: &Env, id: &str) -> Option<Item> {
        let subject = self.subject().filter(|e| startable(env, e))?;
        let on = self.on(env);
        let from_nix = self.mine && env.in_store(&self.path);
        let system_from_nix = self.system.as_ref().is_some_and(|s| env.in_store(&s.path));
        let origin = if from_nix {
            Origin::Nix
        } else if self.user.as_ref().is_some_and(|u| u.added) {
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
        } else if !self.mine {
            Some(Mark::Nix)
        } else if on != self.system_on(env) {
            Some(Mark::Yours)
        } else {
            Some(Mark::Nix)
        };
        Some(Item {
            id: id.to_owned(),
            name: subject.title().to_owned(),
            command: command(subject),
            on,
            origin,
            resettable: mark == Some(Mark::Yours) && self.only_overrides(),
            mark,
        })
    }
}

/// Whether systemd would make a unit of it for this session, `Hidden` aside.
fn startable(env: &Env, e: &Entry) -> bool {
    e.kind == "Application"
        && !e.exec.is_empty()
        && !e.skip
        && e.shown_here(env)
        && (e.try_exec.is_empty() || runnable(env, &e.try_exec))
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

fn save(env: &Env, path: &Path, text: &str) -> Result<(), WriteError> {
    let target = write_target(path, &env.store)?;
    write_atomic(&target, text.as_bytes()).map_err(|source| WriteError::Io {
        path: target.clone(),
        source,
    })
}

fn delete(env: &Env, path: &Path) -> Result<(), WriteError> {
    if env.in_store(path) {
        return Err(WriteError::Managed(path.to_path_buf()));
    }
    std::fs::remove_file(path).map_err(|source| WriteError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// `source`'s text with the keys in `set` set to `true` and those in `drop` gone.
fn edited(source: &Path, set: &[&str], drop: &[&str]) -> Result<String, WriteError> {
    let text = read_text(source).ok_or_else(|| WriteError::Io {
        path: source.to_path_buf(),
        source: std::io::Error::other("can't be read"),
    })?;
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

/// Turns the program on or off for the next login.
pub fn set_on(env: &Env, id: &str, on: bool) -> Result<(), WriteError> {
    let files = Files::read(env, id);
    if files.on(env) == on {
        return Ok(());
    }
    if files.mine && env.in_store(&files.path) {
        return Err(WriteError::Managed(files.path));
    }
    if !on {
        let text = match &files.user {
            Some(_) => edited(&files.path, &["Hidden"], &[])?,
            None => {
                let name = files.subject().map(|e| e.title().replace('\n', " "));
                format!(
                    "[{GROUP}]\nType=Application\nName={}\nHidden=true\n{OVERRIDE_KEY}=true\n",
                    name.unwrap_or_default()
                )
            }
        };
        return save(env, &files.path, &text);
    }
    if let Some(system) = &files.system
        && (!files.mine || files.only_overrides())
    {
        if files.mine {
            delete(env, &files.path)?;
        }
        if system.hidden {
            let text = edited(&system.path, &[OVERRIDE_KEY], &["Hidden"])?;
            save(env, &files.path, &text)?;
        }
        return Ok(());
    }
    let text = edited(&files.path, &[], &["Hidden"])?;
    save(env, &files.path, &text)
}

/// Makes an installed app start at login: a copy of its desktop file.
pub fn add(env: &Env, app: &Entry) -> Result<(), WriteError> {
    let files = Files::read(env, &app.id);
    if files.item(env, &app.id).is_some() {
        return set_on(env, &app.id, true);
    }
    if files.mine && env.in_store(&files.path) {
        return Err(WriteError::Managed(files.path));
    }
    let text = edited(&app.path, &[ADDED_KEY], &["Hidden", "NoDisplay"])?;
    save(env, &files.path, &text)
}

/// Takes away an entry the page added.
pub fn remove(env: &Env, id: &str) -> Result<(), WriteError> {
    let files = Files::read(env, id);
    if files.user.as_ref().is_some_and(|u| u.added) {
        delete(env, &files.path)?;
    }
    Ok(())
}

/// Takes your change to a system entry back.
pub fn reset(env: &Env, id: &str) -> Result<(), WriteError> {
    let files = Files::read(env, id);
    if files.mine && files.only_overrides() {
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
        .filter(|a| !a.no_display && !a.terminal && startable(env, a))
        .filter(|a| !listed.iter().any(|i| i.id == a.id))
        .filter(|a| a.title().to_lowercase().contains(&query) || a.id.to_lowercase().contains(&query))
        .take(most)
        .collect()
}

#[cfg(test)]
#[path = "logic/tests.rs"]
mod tests;
