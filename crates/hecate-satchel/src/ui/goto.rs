//! Goto's places panel (`g`, the SatchelGoto board): after the keymap's own `g` chords come the
//! bookmarks Dolphin and GTK share (1 to 9, `b` adds this folder), the drives udisks knows
//! (mount, unlock, `E` ejects the one this folder is on) and the remotes GVfs has mounted or
//! the bookmarks remember. Their keys are given out here, after the keymap's, so a user's own
//! `g` chord always wins over a drive's.
//!
//! The recent files (`g r`) open as a list in a menu: Enter goes to the file's folder with the
//! cursor on it.

use std::path::{Path, PathBuf};

use haiiro_iced::iced::{Point, Task};

use hecate_satchel::core::places::{Place, Places, Target};
use hecate_satchel::core::tasks::{Job, TaskInfo, TaskState};
use hecate_satchel::core::vfs::Loc;
use hecate_satchel::core::vfs::gvfs::GvfsMount;
use hecate_satchel::core::vfs::mounts::Mounts;

use super::hints::Hint;
use super::menu::{Act, Item, Menu};
use super::prompt::{InputFor, Prompt};
use super::{App, Message, fmt};
use crate::dbus::udisks::{self, Drive, Op};

/// Keys drives get, in order; then remotes'. Lower then upper case, as the board pairs them.
const DRIVE_KEYS: &[&str] = &["u", "U", "i", "I", "o", "O", "y", "Y"];
const REMOTE_KEYS: &[&str] = &["s", "S", "w", "W", "x", "X"];

/// What a place's key does.
#[derive(Clone, Debug, PartialEq)]
pub enum Jump {
    /// A bookmarked folder.
    Folder(PathBuf),
    /// Add the current folder to the bookmarks.
    AddBookmark,
    /// Go to a drive: mounted, or mount it, or ask for its passphrase.
    Drive(Drive),
    /// Unmount and power off the drive this folder is on.
    Eject(Drive),
    /// A GVfs mount's folder.
    Mounted(PathBuf),
    /// A remembered address that isn't mounted: mount it.
    Saved(String),
}

/// A drive that goes once the tasks on it are done.
#[derive(Clone, Debug)]
pub struct Ejecting {
    drive: Drive,
    /// Every mount that goes with it.
    points: Vec<PathBuf>,
    /// The tasks it waits for: the ones at the last look and the ones started since.
    pub(super) tasks: Vec<u64>,
}

impl Ejecting {
    /// Whether the drive has to stay until this job is done.
    pub(super) fn waits_for(&self, job: &Job) -> bool {
        job.is_under(&self.points)
    }
}

/// Whether two volumes go together: one volume, or two of one stick.
fn same_drive(a: &Drive, b: &Drive) -> bool {
    a.path == b.path || (!a.drive.is_empty() && a.drive == b.drive)
}

/// Every mount that ejecting (or only unmounting) `d` takes away, mounts inside them too.
fn mounts_of(d: &Drive, all: &[Drive], table: &Mounts) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = d.mount_points.clone();
    if d.can_eject {
        out.extend(
            all.iter()
                .filter(|x| same_drive(x, d))
                .flat_map(|x| x.mount_points.clone()),
        );
    }
    let inside: Vec<PathBuf> = out
        .iter()
        .flat_map(|p| table.below(p))
        .map(|m| m.point.clone())
        .collect();
    out.extend(inside);
    out.sort();
    out.dedup();
    out
}

fn tasks(n: usize) -> String {
    if n == 1 {
        "1 task".into()
    } else {
        format!("{n} tasks")
    }
}

/// The scheme a remote's address starts with.
fn is_remote(uri: &str) -> bool {
    !uri.starts_with("trash:") && !uri.starts_with("recent:") && uri.contains("://")
}

fn size_note(d: &Drive) -> String {
    let mut parts = Vec::new();
    if d.size > 0 {
        parts.push(fmt::size(d.size));
    }
    if d.locked {
        parts.push("locked".into());
    } else if let Some(m) = d.mount_point()
        && !d.removable
    {
        parts.push(fmt::tilde(m));
    }
    parts.join(" · ")
}

/// The panel's groups after the keymap's, and the keys they answer. `taken` are the keys the
/// keymap already uses after `g`; `cwd` is the folder shown, for `E`.
pub fn extras(
    bookmarks: &[Place],
    drives: &[Drive],
    mounts: &[GvfsMount],
    cwd: Option<&Path>,
    taken: &dyn Fn(&str) -> bool,
) -> (Vec<Hint>, Vec<(String, Jump)>) {
    let mut hints = Vec::new();
    let mut keys: Vec<(String, Jump)> = Vec::new();
    let mut add = |hints: &mut Vec<Hint>, key: &str, hint: Hint, jump: Jump| {
        keys.push((key.to_string(), jump));
        hints.push(hint);
    };

    hints.push(Hint::heading("bookmarks · shared with Dolphin and GTK"));
    let mut n = 1;
    let mut remotes_saved: Vec<(String, String)> = Vec::new();
    for b in bookmarks {
        match &b.target {
            Target::Path(p) => {
                if n > 9 {
                    continue;
                }
                let k = n.to_string();
                n += 1;
                if taken(&k) {
                    continue;
                }
                add(
                    &mut hints,
                    &k,
                    Hint::new(&k, &b.label).note(fmt::tilde(p)),
                    Jump::Folder(p.clone()),
                );
            }
            Target::Uri(u) if is_remote(u) => remotes_saved.push((u.clone(), b.label.clone())),
            Target::Uri(_) => {}
        }
    }
    if !taken("b") {
        add(
            &mut hints,
            "b",
            Hint::new("b", "add this folder"),
            Jump::AddBookmark,
        );
    }

    hints.push(Hint::heading("drives"));
    let mut pool = DRIVE_KEYS.iter().filter(|k| !taken(k));
    let here = cwd.and_then(|c| {
        drives
            .iter()
            .filter_map(|d| Some((d, d.mount_point()?)))
            .filter(|(_, m)| c.starts_with(m))
            .max_by_key(|(_, m)| m.as_os_str().len())
            .map(|(d, _)| d.clone())
    });
    for d in drives {
        let Some(k) = pool.next() else { break };
        add(
            &mut hints,
            k,
            Hint::new(*k, &d.label).note(size_note(d)),
            Jump::Drive(d.clone()),
        );
    }
    let eject = here.or_else(|| {
        let mut ejectable = drives
            .iter()
            .filter(|d| d.removable && !d.mount_points.is_empty());
        let one = ejectable.next()?;
        ejectable.next().is_none().then(|| one.clone())
    });
    if let Some(d) = eject
        && (d.can_eject || !d.mount_points.is_empty())
        && !taken("E")
    {
        let verb = if d.can_eject { "eject" } else { "unmount" };
        add(
            &mut hints,
            "E",
            Hint::new("E", format!("{verb} {}", d.label)),
            Jump::Eject(d),
        );
    }

    hints.push(Hint::heading("remotes"));
    let mut pool = REMOTE_KEYS.iter().filter(|k| !taken(k));
    for m in mounts {
        let Some(k) = pool.next() else { break };
        let label = m
            .host
            .clone()
            .unwrap_or_else(|| m.name.to_string_lossy().into_owned());
        add(
            &mut hints,
            k,
            Hint::new(*k, label).note(format!("{} · mounted", m.scheme)),
            Jump::Mounted(m.path.clone()),
        );
    }
    for (uri, label) in remotes_saved {
        let scheme = uri.split("://").next().unwrap_or_default().to_string();
        let host = crate::dbus::keyring::Server::parse(&uri).map(|s| s.server);
        let mounted = mounts
            .iter()
            .any(|m| m.scheme.starts_with(&scheme) && host.is_some() && m.host.as_deref() == host.as_deref());
        if mounted {
            continue;
        }
        let Some(k) = pool.next() else { break };
        add(&mut hints, k, Hint::new(*k, label).note(scheme), Jump::Saved(uri));
    }
    (hints, keys)
}

impl App {
    /// `g` was pressed: the keymap's hints, then the places.
    pub fn goto_hints(&mut self, mut hints: Vec<Hint>) -> Vec<Hint> {
        let places = Places::load(&self.dirs);
        let mounts = hecate_satchel::core::vfs::gvfs::mounts();
        let taken: Vec<String> = hints.iter().map(|h| h.key.clone()).collect();
        let cwd = self.tab().cwd.as_local().map(PathBuf::from);
        let (mut more, keys) = extras(&places.bookmarks(), &self.drives, &mounts, cwd.as_deref(), &|k| {
            taken.iter().any(|t| t == k)
        });
        self.goto_keys = keys;
        for h in &mut more {
            if let Some(e) = self.waiting_eject(&h.key) {
                h.desc = format!("don't eject {}", e.drive.label);
                h.note = format!("waits for {}", tasks(e.tasks.len()));
            }
        }
        // fresh for the next `g` (and for the one after a stick goes in)
        udisks::run(Op::List);
        hints.insert(0, Hint::heading("go to"));
        hints.extend(more);
        hints
    }

    /// The second key of `g` that the keymap doesn't know: a place's, if it is one.
    pub fn goto_key(&mut self, key: &str) -> bool {
        let Some((_, jump)) = self.goto_keys.iter().find(|(k, _)| k == key).cloned() else {
            return false;
        };
        self.goto_keys.clear();
        self.jump(jump);
        true
    }

    fn jump(&mut self, jump: Jump) {
        match jump {
            Jump::Folder(p) | Jump::Mounted(p) => self.cd(Loc::Local(p)),
            Jump::AddBookmark => {
                let Some(p) = self.tab().cwd.as_local().map(PathBuf::from) else {
                    self.say("only a folder on disk can be a bookmark", true);
                    return;
                };
                let mut places = Places::load(&self.dirs);
                places.add_bookmark(&p, None, now());
                match places.save() {
                    Ok(()) => self.say(format!("{} is a bookmark now", fmt::tilde(&p)), false),
                    Err(e) => self.say(format!("saving the bookmarks: {e}"), true),
                }
            }
            Jump::Drive(d) => {
                if let Some(m) = d.mount_point() {
                    self.cd(Loc::Local(m.clone()));
                } else if d.locked {
                    self.prompt = Some(Prompt::input(InputFor::Unlock(d), ""));
                } else {
                    self.say(format!("mounting {}…", d.label), false);
                    udisks::run(Op::Open(d));
                }
            }
            Jump::Eject(d) => self.eject(d),
            Jump::Saved(uri) => self.connect(uri, false, None),
        }
    }

    /// The drive that waits for its tasks and that `key` would take back.
    fn waiting_eject(&self, key: &str) -> Option<&Ejecting> {
        let (_, Jump::Eject(d)) = self.goto_keys.iter().find(|(k, _)| k == key)? else {
            return None;
        };
        self.ejecting.iter().find(|e| same_drive(&e.drive, d))
    }

    /// Ejects a drive, once every task that reads or writes on it is done. Asked again while it
    /// waits, it stays.
    fn eject(&mut self, d: Drive) {
        if let Some(i) = self.ejecting.iter().position(|e| same_drive(&e.drive, &d)) {
            self.ejecting.remove(i);
            self.say(format!("{} stays", d.label), false);
            return;
        }
        let points = mounts_of(&d, &self.drives, &Mounts::current());
        let busy = self.sched.tasks_under(&points);
        if busy.is_empty() {
            self.eject_now(d, &points);
            return;
        }
        let verb = if d.can_eject { "ejects" } else { "is unmounted" };
        let (label, n) = (d.label.clone(), tasks(busy.len()));
        self.ejecting.push(Ejecting {
            drive: d,
            points,
            tasks: busy,
        });
        self.say(format!("{label} {verb} after {n} (g E again keeps it)"), false);
    }

    fn eject_now(&mut self, d: Drive, points: &[PathBuf]) {
        // leave the drive first, so nothing here holds it busy
        let here = match &self.tab().cwd {
            Loc::Archive { archive, .. } => archive.as_local(),
            l => l.as_local(),
        };
        if here.is_some_and(|c| points.iter().any(|m| c.starts_with(m))) {
            self.cd(Loc::Local(self.dirs.home.clone()));
        }
        self.say(format!("ejecting {}…", d.label), false);
        udisks::run(if d.can_eject { Op::Eject(d) } else { Op::Unmount(d) });
    }

    /// A task ended: the drives that waited for it go, unless it failed. Then what it was to
    /// put on the drive (or take off it) isn't there, and the drive is still needed.
    pub fn after_task(&mut self, ended: &TaskInfo) {
        for mut e in std::mem::take(&mut self.ejecting) {
            if ended.state == TaskState::Failed && e.tasks.contains(&ended.id) {
                let why = self.notice.take().map(|n| n.text).unwrap_or_default();
                self.say(format!("{} isn't ejected. {why}", e.drive.label), true);
                continue;
            }
            // One that ended is off the scheduler's list before its end is told here: it counts
            // until then, or its failure would come too late.
            e.tasks.retain(|id| *id != ended.id);
            for id in self.sched.tasks_under(&e.points) {
                if !e.tasks.contains(&id) {
                    e.tasks.push(id);
                }
            }
            if e.tasks.is_empty() {
                self.eject_now(e.drive, &e.points);
            } else {
                self.ejecting.push(e);
            }
        }
    }

    /// The recent files, newest first, in a menu.
    pub fn open_recent(&mut self) {
        let recent = Places::load(&self.dirs).recent();
        let items: Vec<Item> = recent
            .entries()
            .into_iter()
            .filter_map(|r| r.path)
            .filter(|p| p.exists())
            .take(20)
            .enumerate()
            .map(|(i, p)| {
                let key = if i < 9 { (i + 1).to_string() } else { String::new() };
                Item::new(fmt::tilde(&p), key, Act::Reveal(p))
            })
            .collect();
        if items.is_empty() {
            self.say("no recent files", false);
            return;
        }
        let at = Point::new(self.size.width / 4., 48.);
        self.menu = Some(Menu::new("recent files", items, at));
    }

    /// Go to `p`'s folder with the cursor on it.
    pub fn reveal(&mut self, p: &Path) -> Task<Message> {
        if let (Some(dir), Some(name)) = (p.parent(), p.file_name()) {
            let dir = Loc::Local(dir.to_path_buf());
            self.tab_mut().cursors.insert(dir.clone(), name.to_os_string());
            self.cd(dir);
        }
        Task::none()
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::rig::Rig;
    use hecate_satchel::core::ops::{CopyOpts, Reflink};
    use hecate_satchel::core::places::PlaceKind;

    fn place(label: &str, t: Target) -> Place {
        Place {
            label: label.into(),
            target: t,
            kind: PlaceKind::Bookmark,
            icon: None,
        }
    }

    fn drive(label: &str, mount: Option<&str>, removable: bool) -> Drive {
        Drive {
            path: format!("/b/{label}"),
            label: label.into(),
            size: 29 << 30,
            drive: format!("/d/{label}"),
            mount_points: mount.map(PathBuf::from).into_iter().collect(),
            removable,
            can_eject: removable,
            ..Drive::default()
        }
    }

    #[test]
    fn places_get_keys_the_keymap_left_free() {
        let marks = [
            place("src", Target::Path("/home/d/src".into())),
            place("nas", Target::Uri("smb://nas/media".into())),
            place("etc", Target::Path("/etc/cakeos".into())),
        ];
        let drives = [
            drive("SANDISK", Some("/run/media/d/SANDISK"), true),
            drive("games", Some("/mnt/games"), false),
        ];
        let mounts = [GvfsMount {
            path: "/run/user/1000/gvfs/sftp:host=universe.local".into(),
            name: "sftp:host=universe.local".into(),
            scheme: "sftp".into(),
            host: Some("universe.local".into()),
        }];
        // the user bound `g u` themselves
        let (hints, keys) = extras(
            &marks,
            &drives,
            &mounts,
            Some(Path::new("/run/media/d/SANDISK/photos")),
            &|k| k == "u",
        );
        let find = |k: &str| keys.iter().find(|(x, _)| x == k).map(|(_, j)| j.clone());
        assert_eq!(find("1"), Some(Jump::Folder("/home/d/src".into())));
        assert_eq!(find("2"), Some(Jump::Folder("/etc/cakeos".into())));
        assert_eq!(find("b"), Some(Jump::AddBookmark));
        assert!(find("u").is_none());
        assert!(matches!(find("U"), Some(Jump::Drive(d)) if d.label == "SANDISK"));
        assert!(matches!(find("i"), Some(Jump::Drive(d)) if d.label == "games"));
        assert!(matches!(find("E"), Some(Jump::Eject(d)) if d.label == "SANDISK"));
        assert!(matches!(find("s"), Some(Jump::Mounted(_))));
        assert_eq!(find("S"), Some(Jump::Saved("smb://nas/media".into())));
        let headings: Vec<_> = hints
            .iter()
            .filter(|h| h.is_heading())
            .map(|h| h.desc.as_str())
            .collect();
        assert_eq!(headings.len(), 3);
        let games = hints.iter().find(|h| h.desc == "games").unwrap();
        assert_eq!(games.note, "29 GiB · /mnt/games");
    }

    #[test]
    fn a_mounted_bookmark_shows_once_and_eject_needs_a_drive() {
        let marks = [place(
            "box",
            Target::Uri("sftp://cakes@universe.local/srv".into()),
        )];
        let mounts = [GvfsMount {
            path: "/g/sftp:host=universe.local,user=cakes".into(),
            name: "sftp:host=universe.local,user=cakes".into(),
            scheme: "sftp".into(),
            host: Some("universe.local".into()),
        }];
        let (_, keys) = extras(&marks, &[], &mounts, Some(Path::new("/home")), &|_| false);
        assert_eq!(
            keys.iter()
                .filter(|(_, j)| matches!(j, Jump::Saved(_) | Jump::Mounted(_)))
                .count(),
            1
        );
        assert!(!keys.iter().any(|(k, _)| k == "E"));
    }

    /// A rig with a stick mounted at `work/stick`, and a file to copy onto it.
    fn with_stick() -> (Rig, Drive) {
        let mut rig = Rig::new(|at| {
            std::fs::create_dir(at.join("stick")).unwrap();
            std::fs::write(at.join("big"), vec![1u8; 64 << 20]).unwrap();
        });
        let d = Drive {
            mount_points: vec![rig.at("stick")],
            ..drive("SANDISK", None, true)
        };
        rig.app.drives = vec![d.clone()];
        (rig, d)
    }

    /// Starts a copy into a folder and holds it.
    fn held_copy(rig: &mut Rig, to: &str) -> u64 {
        let id = rig.app.submit(Job::Copy {
            sources: vec![rig.at("big")],
            dest: rig.at(to),
            opts: CopyOpts {
                reflink: Reflink::Never,
                ..CopyOpts::default()
            },
        });
        rig.app.sched.pause(id);
        id
    }

    #[test]
    fn ejecting_waits_for_the_tasks_on_the_drive() {
        let (mut rig, _) = with_stick();
        rig.app.cd(Loc::Local(rig.at("stick")));
        let id = held_copy(&mut rig, "stick");
        rig.keys("g E");
        assert!(rig.ejected().is_empty(), "a copy to it is running");
        assert_eq!(rig.notice(), "SANDISK ejects after 1 task (g E again keeps it)");
        assert_eq!(rig.app.tab().cwd, Loc::Local(rig.at("stick")), "still there");
        rig.app.sched.resume(id);
        rig.until("it is ejected", |a| a.ejecting.is_empty());
        assert_eq!(rig.ejected(), ["SANDISK"]);
        assert_eq!(std::fs::read(rig.at("stick/big")).unwrap().len(), 64 << 20);
        assert_eq!(rig.app.tab().cwd, Loc::Local(rig.app.dirs.home.clone()));
    }

    #[test]
    fn ejecting_again_while_it_waits_keeps_the_drive() {
        let (mut rig, _) = with_stick();
        let id = held_copy(&mut rig, "stick");
        rig.keys("g E g");
        let hint = rig.app.hints.iter().find(|h| h.key == "E").unwrap();
        assert_eq!(
            (hint.desc.as_str(), hint.note.as_str()),
            ("don't eject SANDISK", "waits for 1 task")
        );
        rig.keys("E");
        assert_eq!(rig.notice(), "SANDISK stays");
        rig.app.sched.resume(id);
        rig.idle();
        assert!(rig.ejected().is_empty());
    }

    #[test]
    fn a_drive_stays_when_its_copy_fails() {
        let (mut rig, _) = with_stick();
        // both workers have something else in hand, so the copy to the stick waits its turn
        let held: Vec<u64> = ["one", "two"]
            .map(|n| {
                std::fs::create_dir(rig.at(n)).unwrap();
                held_copy(&mut rig, n)
            })
            .to_vec();
        rig.app.submit(Job::Copy {
            sources: vec![rig.at("gone")],
            dest: rig.at("stick"),
            opts: CopyOpts::default(),
        });
        rig.keys("g E");
        assert_eq!(rig.app.ejecting.len(), 1);
        for id in held {
            rig.app.sched.resume(id);
        }
        rig.until("the eject is called off", |a| a.ejecting.is_empty());
        assert!(rig.ejected().is_empty());
        assert!(
            rig.notice().starts_with("SANDISK isn't ejected. copy gone"),
            "{}",
            rig.notice()
        );
    }

    #[test]
    fn a_drive_stays_when_a_copy_started_while_it_waits_fails() {
        let (mut rig, _) = with_stick();
        let id = held_copy(&mut rig, "stick");
        rig.keys("g E");
        // it has a worker of its own and is over before the one that is waited for
        rig.app.submit(Job::Copy {
            sources: vec![rig.at("gone")],
            dest: rig.at("stick"),
            opts: CopyOpts::default(),
        });
        rig.until("the eject is called off", |a| a.ejecting.is_empty());
        rig.app.sched.resume(id);
        rig.idle();
        assert!(rig.ejected().is_empty());
    }

    #[test]
    fn a_quiet_drive_goes_at_once() {
        let (mut rig, _) = with_stick();
        rig.keys("g E");
        assert_eq!(rig.ejected(), ["SANDISK"]);
    }

    #[test]
    fn ejecting_takes_every_mount_of_the_stick() {
        let table = Mounts::parse(
            b"30 1 8:1 / /run/media/d/A rw - vfat /dev/sdc1 rw\n\
              31 1 8:2 / /run/media/d/B rw - ext4 /dev/sdc2 rw\n\
              32 30 0:9 / /run/media/d/A/inner rw - tmpfs none rw\n\
              33 1 8:9 / /mnt/games rw - ext4 /dev/sdd rw\n",
        );
        let mut a = drive("A", Some("/run/media/d/A"), true);
        let mut b = drive("B", Some("/run/media/d/B"), true);
        a.drive = "/d/stick".into();
        b.drive = "/d/stick".into();
        let all = [a.clone(), b, drive("games", Some("/mnt/games"), false)];
        let points = mounts_of(&a, &all, &table);
        assert_eq!(
            points,
            ["/run/media/d/A", "/run/media/d/A/inner", "/run/media/d/B"].map(PathBuf::from)
        );
        // only unmounting it leaves the stick's other volume alone
        a.can_eject = false;
        assert!(!mounts_of(&a, &all, &table).contains(&PathBuf::from("/run/media/d/B")));
    }
}
