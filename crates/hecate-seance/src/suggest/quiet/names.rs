//! The names in a git repository, read from its files. No git is started and no setting is obeyed, so
//! whatever the folder holds, it is only text here.
//!
//! The folder can be somebody else's, made to keep a reader busy. Only plain files are read, no link in
//! the repository is followed, and everything has an end.

use std::ffi::OsStr;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, fstat, openat, statat};

use crate::suggest::{Suggestion, Words};

/// How long the names are waited for. Tests share the machine with many others.
pub const LIMIT: Duration = Duration::from_millis(if cfg!(test) { 8000 } else { 500 });
/// Files and folders looked at in one of `heads`, `remotes` and `tags`.
pub const MOST_ENTRIES: usize = 20_000;
/// Folders in folders, as in `a/b/c`.
const DEEPEST: usize = 20;
/// Bytes of `packed-refs`, which has room for some 250 000 names then.
const MOST_PACKED: usize = 16 << 20;
const MOST_CONFIG: usize = 1 << 20;
const MOST_POINTER: usize = 8 << 10;

const FILE: OFlags = OFlags::RDONLY
    .union(OFlags::NONBLOCK)
    .union(OFlags::NOCTTY)
    .union(OFlags::CLOEXEC);

/// Every list is in order.
#[derive(Debug, Default)]
pub struct Names {
    /// The branch that is checked out.
    pub current: Option<String>,
    pub branches: Vec<String>,
    /// Branches as last seen on a remote, with its name.
    pub away: Vec<(String, String)>,
    pub tags: Vec<String>,
    pub remotes: Vec<String>,
    /// Not everything was read.
    pub more: bool,
    /// The names are kept in a way that isn't read here.
    pub elsewhere: bool,
}

/// The names of the repository that `folder` is in, or of `git_dir` if that is given.
pub fn read(folder: &Path, git_dir: Option<&Path>, given_up: &AtomicBool) -> Option<Names> {
    // git goes by the real place too, whatever link led there
    let folder = folder.canonicalize().ok()?;
    let own = match git_dir {
        Some(dir) => Some(folder.join(dir)).filter(|dir| is_repository(dir))?,
        None => folder.ancestors().find_map(|dir| {
            let inside = dir.join(".git");
            repository_at(&inside).or_else(|| is_bare(dir).then(|| dir.to_owned()))
        })?,
    };
    // a linked work tree has its own HEAD, and shares the rest
    let shared = match pointer(&own.join("commondir")) {
        Some(path) => own.join(path),
        None => own.clone(),
    };
    let mut names = Names {
        elsewhere: shared.join("reftable").is_dir(),
        ..Names::default()
    };
    names.current = text(&own.join("HEAD"), MOST_POINTER)
        .and_then(|head| Some(head.strip_prefix("ref: refs/heads/")?.trim_end().to_owned()));
    if let Some((config, whole)) = content(&shared.join("config"), MOST_CONFIG, given_up) {
        names.remotes = remotes(&config);
        names.more |= !whole;
    }
    let mut all = Refs::default();
    if let Some((packed, whole)) = content(&shared.join("packed-refs"), MOST_PACKED, given_up) {
        names.more |= !whole;
        // the last line of a file that was cut is no whole name
        let end = packed.iter().rposition(|b| *b == b'\n').map_or(0, |at| at + 1);
        for line in packed[..end].split(|b| *b == b'\n') {
            if given_up.load(Relaxed) {
                return None;
            }
            if let Some(space) = line.iter().position(|b| *b == b' ')
                && !matches!(line[0], b'#' | b'^')
            {
                all.add(&line[space + 1..]);
            }
        }
    }
    if let Some(refs) = open_folder(CWD, shared.join("refs").as_os_str()) {
        for kind in ["heads", "remotes", "tags"] {
            let Some(folder) = open_folder(&refs, OsStr::new(kind)) else {
                continue;
            };
            let mut left = MOST_ENTRIES;
            let mut path = format!("refs/{kind}/").into_bytes();
            names.more |= !walk(folder, &mut path, DEEPEST, &mut left, &mut all, given_up);
        }
    }
    if given_up.load(Relaxed) {
        return None;
    }
    let [branches, away, tags] = all.sorted();
    names.branches = branches;
    names.tags = tags;
    names.away = away
        .into_iter()
        .take_while(|_| !given_up.load(Relaxed))
        .filter_map(|name| {
            // a remote's name can have a slash in it, so the longest that is known counts
            let known = |at: &usize| {
                names
                    .remotes
                    .binary_search_by(|r| (**r).cmp(&name[..*at]))
                    .is_ok()
            };
            let mut slashes = name.match_indices('/').map(|(at, _)| at);
            let at = slashes.clone().rev().find(known).or_else(|| slashes.next())?;
            let (remote, branch) = (&name[..at], &name[at + 1..]);
            // by itself it can be an option, which it wasn't behind the remote
            is_name(branch).then(|| (remote.to_owned(), branch.to_owned()))
        })
        .collect();
    Some(names)
}

#[derive(Default)]
struct Refs {
    heads: Vec<String>,
    remotes: Vec<String>,
    tags: Vec<String>,
}

impl Refs {
    /// `name` is a whole one, such as `refs/heads/main`.
    fn add(&mut self, name: &[u8]) {
        let Some((kind, name)) = std::str::from_utf8(name)
            .ok()
            .and_then(|name| name.strip_prefix("refs/")?.split_once('/'))
        else {
            return;
        };
        let list = match kind {
            "heads" => &mut self.heads,
            "remotes" => &mut self.remotes,
            "tags" => &mut self.tags,
            _ => return,
        };
        if is_name(name) {
            list.push(name.to_owned());
        }
    }

    fn sorted(self) -> [Vec<String>; 3] {
        [self.heads, self.remotes, self.tags].map(|mut list| {
            list.sort_unstable();
            list.dedup();
            list
        })
    }
}

/// Whether `name` can be a branch, a tag or a remote, by git's rules. On top of them it is no option and
/// no order to force something, and it is seen just as it is.
fn is_name(name: &str) -> bool {
    !name.starts_with(['-', '+'])
        && !matches!(name, "@" | "HEAD")
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains(|c: char| c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c))
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
        && *Words::new(name, Suggestion::LABEL) == *name
}

/// The names of the sections of remotes. Nothing else in a config is looked at, and no other file that it
/// names.
fn remotes(config: &[u8]) -> Vec<String> {
    let mut found: Vec<String> = config
        .split(|b| *b == b'\n')
        .filter_map(|line| {
            let rest = std::str::from_utf8(line).ok()?.trim_start().strip_prefix('[')?;
            let (section, rest) = rest.split_at_checked("remote".len())?;
            let name = rest.trim_start().strip_prefix('"')?.split_once('"')?.0;
            (section.eq_ignore_ascii_case("remote") && is_name(name)).then(|| name.to_owned())
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// What `.git` leads to: itself, or the folder that it names as a file.
fn repository_at(inside: &Path) -> Option<PathBuf> {
    let kind = statat(CWD, inside, AtFlags::empty()).ok()?;
    let dir = match FileType::from_raw_mode(kind.st_mode) {
        FileType::Directory => inside.to_owned(),
        FileType::RegularFile => inside.parent()?.join(pointer_after(inside, "gitdir: ")?),
        _ => return None,
    };
    is_repository(&dir).then_some(dir)
}

fn is_repository(dir: &Path) -> bool {
    statat(CWD, dir.join("HEAD"), AtFlags::SYMLINK_NOFOLLOW)
        .is_ok_and(|head| FileType::from_raw_mode(head.st_mode) == FileType::RegularFile)
}

fn is_bare(dir: &Path) -> bool {
    is_repository(dir) && dir.join("refs").is_dir() && dir.join("objects").is_dir()
}

fn pointer(file: &Path) -> Option<PathBuf> {
    pointer_after(file, "")
}

/// The path in a file that only holds that.
fn pointer_after(file: &Path, word: &str) -> Option<PathBuf> {
    Some(
        text(file, MOST_POINTER)?
            .strip_prefix(word)?
            .trim_end_matches(['\n', '\r'])
            .into(),
    )
}

fn text(file: &Path, most: usize) -> Option<String> {
    String::from_utf8(content(file, most, &AtomicBool::new(false))?.0).ok()
}

/// What is in a plain file, and whether that is all of it.
fn content(file: &Path, most: usize, given_up: &AtomicBool) -> Option<(Vec<u8>, bool)> {
    let file = openat(CWD, file, FILE | OFlags::NOFOLLOW, Mode::empty()).ok()?;
    if FileType::from_raw_mode(fstat(&file).ok()?.st_mode) != FileType::RegularFile {
        return None;
    }
    let mut file = std::fs::File::from(file);
    let mut read = vec![];
    while read.len() < most && !given_up.load(Relaxed) {
        let part = (most - read.len()).min(256 << 10) as u64;
        if file.by_ref().take(part).read_to_end(&mut read).ok()? == 0 {
            return Some((read, true));
        }
    }
    Some((read, false))
}

fn open_folder(at: impl std::os::fd::AsFd, name: &OsStr) -> Option<OwnedFd> {
    openat(
        at,
        name,
        FILE | OFlags::DIRECTORY | OFlags::NOFOLLOW,
        Mode::empty(),
    )
    .ok()
}

/// Adds the files below `folder`, which is `path`. Says whether those were all.
fn walk(
    folder: OwnedFd,
    path: &mut Vec<u8>,
    deeper: usize,
    left: &mut usize,
    all: &mut Refs,
    given_up: &AtomicBool,
) -> bool {
    let Ok(entries) = Dir::read_from(&folder) else {
        return true;
    };
    let mut whole = true;
    let length = path.len();
    for entry in entries {
        let Ok(entry) = entry else { break };
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        if *left == 0 || given_up.load(Relaxed) {
            return false;
        }
        *left -= 1;
        let kind = match entry.file_type() {
            // not every file system says
            FileType::Unknown => statat(&folder, name, AtFlags::SYMLINK_NOFOLLOW)
                .map_or(FileType::Unknown, |stat| FileType::from_raw_mode(stat.st_mode)),
            kind => kind,
        };
        path.extend(name.to_bytes());
        match kind {
            FileType::RegularFile => all.add(path),
            FileType::Directory if deeper == 0 => whole = false,
            FileType::Directory => {
                if let Some(below) = open_folder(&folder, OsStr::from_bytes(name.to_bytes())) {
                    path.push(b'/');
                    whole &= walk(below, path, deeper - 1, left, all, given_up);
                }
            }
            _ => {}
        }
        path.truncate(length);
    }
    whole
}
