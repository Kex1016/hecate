//! Git status for the file list: a badge per file and folder, and the branch for the header.
//! Read in-process with `gix` (no `git` process, decision: builtins), only inside a work
//! tree, and meant to run off the UI thread: [`spawn`] gives a handle to poll, [`status`]
//! blocks.
//!
//! What it reports is what `git status` would: tracked files that differ from the index or
//! from `HEAD` (staged), untracked files (collapsed to their folder), and optionally ignored
//! ones. A folder carries the flags of everything below it, so the list shows that something
//! inside changed.

use std::collections::HashMap;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver};

use gix::status::{Item, UntrackedFiles, index_worktree};

#[derive(Debug, thiserror::Error)]
#[error("git status failed: {0}")]
pub struct GitError(String);

impl GitError {
    fn new(e: impl std::fmt::Display) -> GitError {
        GitError(e.to_string())
    }
}

/// What to look for.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Untracked files (a directory walk: the slow part in a big tree).
    pub untracked: bool,
    pub ignored: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            untracked: true,
            ignored: false,
        }
    }
}

/// The states one path can be in, any number at once (a file can be staged and then edited
/// again).
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Flags(u16);

impl Flags {
    pub const MODIFIED: Flags = Flags(1);
    pub const DELETED: Flags = Flags(1 << 1);
    pub const TYPE_CHANGED: Flags = Flags(1 << 2);
    pub const CONFLICTED: Flags = Flags(1 << 3);
    pub const UNTRACKED: Flags = Flags(1 << 4);
    pub const IGNORED: Flags = Flags(1 << 5);
    pub const STAGED_ADDED: Flags = Flags(1 << 6);
    pub const STAGED_MODIFIED: Flags = Flags(1 << 7);
    pub const STAGED_DELETED: Flags = Flags(1 << 8);
    pub const STAGED_RENAMED: Flags = Flags(1 << 9);
    /// Not tracked, not in the index: added with `git add -N`.
    pub const INTENT_TO_ADD: Flags = Flags(1 << 10);

    pub const fn contains(self, other: Flags) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn union(self, other: Flags) -> Flags {
        Flags(self.0 | other.0)
    }

    /// Anything but ignored.
    pub const fn is_dirty(self) -> bool {
        self.0 & !Flags::IGNORED.0 != 0
    }

    /// The one-letter badge of the most important state, like yazi's git plugin and
    /// `git status --short`: `U` conflict, `D` deleted, `M` modified or type change, `A` added
    /// to the index, `R` renamed, `?` untracked, `!` ignored.
    pub fn badge(self) -> Option<char> {
        let order = [
            (Flags::CONFLICTED, 'U'),
            (Flags::DELETED, 'D'),
            (Flags::MODIFIED, 'M'),
            (Flags::TYPE_CHANGED, 'M'),
            (Flags::STAGED_DELETED, 'D'),
            (Flags::STAGED_MODIFIED, 'M'),
            (Flags::STAGED_ADDED, 'A'),
            (Flags::INTENT_TO_ADD, 'A'),
            (Flags::STAGED_RENAMED, 'R'),
            (Flags::UNTRACKED, '?'),
            (Flags::IGNORED, '!'),
        ];
        order.iter().find(|(f, _)| self.contains(*f)).map(|&(_, c)| c)
    }

    /// The states in words, as `git status` has them; "clean" for none.
    pub fn words(self) -> String {
        let all = [
            (Flags::CONFLICTED, "conflict"),
            (Flags::STAGED_ADDED, "added"),
            (Flags::STAGED_MODIFIED, "staged"),
            (Flags::STAGED_DELETED, "removed"),
            (Flags::STAGED_RENAMED, "renamed"),
            (Flags::INTENT_TO_ADD, "to be added"),
            (Flags::MODIFIED, "modified"),
            (Flags::DELETED, "deleted"),
            (Flags::TYPE_CHANGED, "type changed"),
            (Flags::UNTRACKED, "untracked"),
            (Flags::IGNORED, "ignored"),
        ];
        let words: Vec<&str> = all
            .iter()
            .filter(|(f, _)| self.contains(*f))
            .map(|&(_, w)| w)
            .collect();
        if words.is_empty() {
            "clean".into()
        } else {
            words.join(", ")
        }
    }

    /// Has changes in the index (green in the list) rather than only in the work tree.
    pub fn is_staged(self) -> bool {
        self.0
            & (Flags::STAGED_ADDED.0
                | Flags::STAGED_MODIFIED.0
                | Flags::STAGED_DELETED.0
                | Flags::STAGED_RENAMED.0)
            != 0
    }
}

impl std::ops::BitOr for Flags {
    type Output = Flags;
    fn bitor(self, o: Flags) -> Flags {
        self.union(o)
    }
}

impl std::fmt::Debug for Flags {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Flags({:#b})", self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Branch {
    Named(String),
    /// A commit with no branch: its short id.
    Detached(String),
    /// A branch with no commits yet.
    Unborn(String),
}

impl std::fmt::Display for Branch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Branch::Named(n) | Branch::Unborn(n) => f.write_str(n),
            Branch::Detached(id) => write!(f, "({id})"),
        }
    }
}

/// The status of one work tree.
#[derive(Clone, Debug)]
pub struct RepoStatus {
    /// The work tree's top, as `dir` spelled it.
    pub root: PathBuf,
    pub branch: Branch,
    files: HashMap<PathBuf, Flags>,
    dirs: HashMap<PathBuf, Flags>,
}

impl RepoStatus {
    /// Flags of a file or folder under `root` (give the path the way the list has it).
    pub fn flags(&self, path: &Path) -> Flags {
        let Ok(rel) = path.strip_prefix(&self.root) else {
            return Flags::default();
        };
        let mut f = self.files.get(rel).copied().unwrap_or_default();
        if let Some(d) = self.dirs.get(rel) {
            f = f | *d;
        }
        // Inside an untracked or ignored directory every file is too.
        if f.is_empty() {
            for a in rel.ancestors().skip(1) {
                if a.as_os_str().is_empty() {
                    break;
                }
                if let Some(af) = self.files.get(a)
                    && (af.contains(Flags::UNTRACKED) || af.contains(Flags::IGNORED))
                {
                    return *af & (Flags::UNTRACKED | Flags::IGNORED);
                }
            }
        }
        f
    }

    pub fn is_clean(&self) -> bool {
        self.files.values().all(|f| !f.is_dirty())
    }

    /// How many paths are dirty (a collapsed untracked folder counts once).
    pub fn dirty_count(&self) -> usize {
        self.files.values().filter(|f| f.is_dirty()).count()
    }

    fn add(&mut self, rel: PathBuf, flags: Flags) {
        if flags.is_empty() {
            return;
        }
        let carried = Flags(flags.0 & !Flags::IGNORED.0);
        if !carried.is_empty() {
            for a in rel.ancestors().skip(1) {
                if a.as_os_str().is_empty() {
                    break;
                }
                let e = self.dirs.entry(a.to_path_buf()).or_default();
                *e = *e | carried;
            }
        }
        let e = self.files.entry(rel).or_default();
        *e = *e | flags;
    }
}

impl std::ops::BitAnd for Flags {
    type Output = Flags;
    fn bitand(self, o: Flags) -> Flags {
        Flags(self.0 & o.0)
    }
}

/// The status of the work tree `dir` is in, or `None` if it is in none (or in a bare
/// repository). Blocks; `cancel` stops it early with an error.
pub fn status(
    dir: &Path,
    opts: Options,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<Option<RepoStatus>, GitError> {
    if !inside_work_tree(dir) {
        return Ok(None);
    }
    status_in(dir, opts, cancel, gix::open::Options::default)
}

/// [`status`], with the repository opened by `base` (which names the system's config in tests).
fn status_in(
    dir: &Path,
    opts: Options,
    cancel: Option<Arc<AtomicBool>>,
    base: impl Fn() -> gix::open::Options,
) -> Result<Option<RepoStatus>, GitError> {
    let repo = open(dir, base)?;
    let Some(workdir) = repo.workdir() else {
        return Ok(None);
    };
    let root = relocate_root(dir, workdir);

    let branch = branch_of(&repo)?;
    let mut out = RepoStatus {
        root,
        branch,
        files: HashMap::new(),
        dirs: HashMap::new(),
    };

    let cancel = cancel.unwrap_or_default();
    let mut platform = repo
        .status(gix::progress::Discard)
        .map_err(GitError::new)?
        .should_interrupt_owned(cancel.clone())
        .untracked_files(if opts.untracked {
            UntrackedFiles::Collapsed
        } else {
            UntrackedFiles::None
        })
        .index_worktree_rewrites(None);
    if opts.ignored {
        platform = platform.dirwalk_options(|o| {
            o.emit_ignored(Some(gix::dir::walk::EmissionMode::CollapseDirectory))
                .emit_untracked(gix::dir::walk::EmissionMode::CollapseDirectory)
        });
    }
    let iter = platform
        .into_iter(Vec::<gix::bstr::BString>::new())
        .map_err(GitError::new)?;
    for item in iter {
        let item = item.map_err(GitError::new)?;
        if cancel.load(Relaxed) {
            return Err(GitError("cancelled".into()));
        }
        if let Some((rel, flags)) = classify(&item) {
            out.add(rel, flags);
        }
    }
    if cancel.load(Relaxed) {
        return Err(GitError("cancelled".into()));
    }
    Ok(Some(out))
}

/// Opens the repository `dir` is in so that looking at it starts no program. Listing a folder must not
/// run what the folder names, and it can be an unpacked archive or a stick.
///
/// Wherever gix asks who said it, only what is given here counts: no filters, no diff commands, no other
/// work tree. That goes for the user's own filters too, since one of them can obey the folder (git-lfs
/// runs the extensions that `.git/config` names); a file they would have changed is compared as it is.
/// Plain values such as `core.autocrlf` still count, whoever set them. Submodules are opened with the
/// same options; lowering the trust of this repository would not reach them.
fn open(dir: &Path, base: impl Fn() -> gix::open::Options) -> Result<gix::Repository, GitError> {
    let open = |settings: &[String]| {
        base()
            .filter_config_section(|section| section.source == gix::config::Source::Api)
            .config_overrides(settings.iter().map(String::as_str))
            .discover(dir)
            .map_err(GitError::new)
    };
    // Without this setting gix tries a link out in the folder, which wakes the folder's watcher and
    // so the next check.
    let mut settings = vec!["core.symlinks=true".to_owned()];
    let repo = open(&settings)?;
    let config = repo.config_snapshot();
    let config = config.plumbing();
    if config
        .boolean_filter("core.symlinks", from_repository)
        .is_ok_and(|own| own == Some(false))
    {
        settings[0] = "core.symlinks=false".into();
    }
    // The user's files are fine, one the folder names is not.
    for key in ["core.excludesFile", "core.attributesFile"] {
        if let Some(file) = config.string_filter(key, |section| !from_repository(section)) {
            settings.push(format!("{key}={file}"));
        }
    }
    if settings == ["core.symlinks=true"] {
        return Ok(repo);
    }
    open(&settings)
}

/// Whether a config section is the repository's own (`.git/config`, a linked work tree's, or a
/// file one of them includes).
fn from_repository(section: &gix::config::file::Metadata) -> bool {
    section.source.kind() == gix::config::source::Kind::Repository
}

/// Whether a `.git` (a folder, or the file a linked work tree has) is in `dir` or above it. A
/// cheap check, so listing folders outside any repository costs a few `stat`s.
pub fn inside_work_tree(dir: &Path) -> bool {
    dir.ancestors().any(|a| a.join(".git").symlink_metadata().is_ok())
}

/// The work tree's path in the spelling `dir` used: gix may hand back a canonical or relative
/// one, but the list has absolute paths as it was given them.
fn relocate_root(dir: &Path, workdir: &Path) -> PathBuf {
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let (cdir, cwork) = (canon(dir), canon(workdir));
    let abs_dir = if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(dir)
    };
    match cdir.strip_prefix(&cwork) {
        Ok(rel) => {
            // Walk `abs_dir` up by as many components as `rel` has.
            let mut p = abs_dir;
            for _ in rel.components() {
                p.pop();
            }
            p
        }
        Err(_) => cwork,
    }
}

fn branch_of(repo: &gix::Repository) -> Result<Branch, GitError> {
    let head = repo.head().map_err(GitError::new)?;
    let name = head.referent_name().map(|n| n.shorten().to_string());
    Ok(match (name, head.is_unborn()) {
        (Some(n), true) => Branch::Unborn(n),
        (Some(n), false) => Branch::Named(n),
        (None, _) => {
            let id = head
                .id()
                .map(|i| i.to_hex_with_len(7).to_string())
                .unwrap_or_default();
            Branch::Detached(id)
        }
    })
}

fn path_of(b: &gix::bstr::BStr) -> PathBuf {
    let b: &[u8] = b.as_ref();
    PathBuf::from(std::ffi::OsStr::from_bytes(b.strip_suffix(b"/").unwrap_or(b)))
}

fn classify(item: &Item) -> Option<(PathBuf, Flags)> {
    use gix::status::index_worktree::iter::Summary;
    let path = path_of(item.location());
    let flags = match item {
        Item::TreeIndex(change) => {
            use gix::diff::index::Change;
            match change {
                Change::Addition { .. } => Flags::STAGED_ADDED,
                Change::Deletion { .. } => Flags::STAGED_DELETED,
                Change::Modification { .. } => Flags::STAGED_MODIFIED,
                Change::Rewrite { .. } => Flags::STAGED_RENAMED,
            }
        }
        Item::IndexWorktree(iw) => match iw {
            index_worktree::Item::DirectoryContents { entry, .. } => match entry.status {
                gix::dir::entry::Status::Untracked => Flags::UNTRACKED,
                gix::dir::entry::Status::Ignored(_) => Flags::IGNORED,
                _ => return None,
            },
            other => match other.summary()? {
                Summary::Removed => Flags::DELETED,
                Summary::Modified => Flags::MODIFIED,
                Summary::TypeChange => Flags::TYPE_CHANGED,
                Summary::Conflict => Flags::CONFLICTED,
                Summary::IntentToAdd => Flags::INTENT_TO_ADD,
                Summary::Added => Flags::UNTRACKED,
                Summary::Renamed | Summary::Copied => Flags::STAGED_RENAMED,
            },
        },
    };
    Some((path, flags))
}

/// A status running on its own thread.
pub struct Pending {
    rx: Receiver<Result<Option<RepoStatus>, GitError>>,
    cancel: Arc<AtomicBool>,
}

impl Pending {
    /// The result if it is ready.
    pub fn try_take(&self) -> Option<Result<Option<RepoStatus>, GitError>> {
        self.rx.try_recv().ok()
    }

    /// Waits for the result.
    pub fn wait(&self) -> Option<Result<Option<RepoStatus>, GitError>> {
        self.rx.recv().ok()
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Relaxed);
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Runs [`status`] on a new thread, for the folder the list has just entered.
pub fn spawn(dir: PathBuf, opts: Options) -> Pending {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let c = cancel.clone();
    let spawned = std::thread::Builder::new()
        .name("satchel-git".into())
        .spawn(move || {
            let _ = tx.send(status(&dir, opts, Some(c)));
        });
    drop(spawned);
    Pending { rx, cancel }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A repository with one commit holding `files`, also written to the work tree.
    fn repo(files: &[(&str, &str)]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let repo = gix::init(d.path()).unwrap();
        let mut editor = repo.edit_tree(repo.empty_tree().id).unwrap();
        for (p, c) in files {
            let id = repo.write_blob(c.as_bytes()).unwrap().detach();
            editor.upsert(*p, gix::object::tree::EntryKind::Blob, id).unwrap();
            let f = d.path().join(p);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, c).unwrap();
        }
        let tree = editor.write().unwrap().detach();
        let sig = gix::actor::SignatureRef {
            name: "t".into(),
            email: "t@example.org".into(),
            time: "0 +0000",
        };
        repo.commit_as(sig, sig, "HEAD", "init", tree, Vec::<gix::ObjectId>::new())
            .unwrap();
        let mut index = repo.index_from_tree(&tree).unwrap();
        index.write(Default::default(), Default::default()).unwrap();
        d
    }

    fn st(d: &tempfile::TempDir) -> RepoStatus {
        status(d.path(), Options::default(), None)
            .unwrap()
            .expect("a repository")
    }

    #[test]
    fn outside_a_repository_there_is_nothing() {
        let d = tempfile::tempdir().unwrap();
        // The sandbox's temp dir could itself sit in a repository; only assert when it doesn't.
        if !inside_work_tree(d.path()) {
            assert!(status(d.path(), Options::default(), None).unwrap().is_none());
        }
    }

    #[test]
    fn a_clean_tree_is_clean_and_names_its_branch() {
        let d = repo(&[("a.txt", "one\n"), ("src/b.rs", "fn b() {}\n")]);
        let s = st(&d);
        assert!(s.is_clean(), "{s:?}");
        assert_eq!(s.dirty_count(), 0);
        assert!(matches!(s.branch, Branch::Named(_)), "{:?}", s.branch);
        assert!(s.flags(&d.path().join("a.txt")).is_empty());
        assert_eq!(s.flags(&d.path().join("a.txt")).badge(), None);
    }

    #[test]
    fn edits_deletes_and_untracked_files_get_badges() {
        let d = repo(&[
            ("a.txt", "one\n"),
            ("gone.txt", "x\n"),
            ("src/b.rs", "fn b() {}\n"),
            ("keep/c", "c\n"),
        ]);
        let r = d.path();
        fs::write(r.join("a.txt"), "changed, and longer\n").unwrap();
        fs::remove_file(r.join("gone.txt")).unwrap();
        fs::write(r.join("src/b.rs"), "fn b() { 1 }\n").unwrap();
        fs::write(r.join("new.txt"), "n").unwrap();
        fs::create_dir_all(r.join("fresh/deep")).unwrap();
        fs::write(r.join("fresh/deep/f"), "f").unwrap();
        let s = st(&d);
        let badge = |p: &str| s.flags(&r.join(p)).badge();
        assert_eq!(badge("a.txt"), Some('M'));
        assert_eq!(badge("gone.txt"), Some('D'));
        assert_eq!(badge("new.txt"), Some('?'));
        assert_eq!(badge("keep/c"), None);
        // A folder carries what is inside it.
        assert_eq!(badge("src"), Some('M'));
        assert_eq!(badge("keep"), None);
        // An untracked folder is one entry, and what is in it is untracked too.
        assert_eq!(badge("fresh"), Some('?'));
        assert_eq!(badge("fresh/deep/f"), Some('?'));
        assert!(!s.is_clean());
        assert_eq!(s.dirty_count(), 5);
        // Paths outside the tree have no flags.
        assert!(s.flags(Path::new("/elsewhere/a.txt")).is_empty());
    }

    #[test]
    fn staged_changes_are_told_from_work_tree_ones() {
        let d = repo(&[("a.txt", "one\n")]);
        let r = d.path();
        // Stage a new file: in the index, not in HEAD.
        let g = gix::open(r).unwrap();
        let id = g.write_blob(b"staged\n").unwrap().detach();
        let mut idx = g.open_index().unwrap();
        fs::write(r.join("s.txt"), "staged\n").unwrap();
        idx.dangerously_push_entry(
            gix::index::entry::Stat::from_fs(
                &gix::index::fs::Metadata::from_path_no_follow(&r.join("s.txt")).unwrap(),
            )
            .unwrap(),
            id,
            gix::index::entry::Flags::empty(),
            gix::index::entry::Mode::FILE,
            "s.txt".into(),
        );
        idx.sort_entries();
        idx.write(Default::default(), Default::default()).unwrap();
        let s = st(&d);
        let f = s.flags(&r.join("s.txt"));
        assert!(f.contains(Flags::STAGED_ADDED), "{f:?}");
        assert!(f.is_staged());
        assert_eq!(f.badge(), Some('A'));
        // ...and edited again after staging.
        fs::write(r.join("s.txt"), "staged, then edited\n").unwrap();
        let f = st(&d).flags(&r.join("s.txt"));
        assert!(
            f.contains(Flags::STAGED_ADDED) && f.contains(Flags::MODIFIED),
            "{f:?}"
        );
        assert_eq!(f.badge(), Some('M'), "the work tree wins the badge");
    }

    #[test]
    fn ignored_files_only_when_asked() {
        let d = repo(&[("a.txt", "one\n"), (".gitignore", "*.log\nbuild/\n")]);
        let r = d.path();
        fs::write(r.join("x.log"), "x").unwrap();
        fs::create_dir_all(r.join("build")).unwrap();
        fs::write(r.join("build/o"), "o").unwrap();
        let s = st(&d);
        assert!(s.flags(&r.join("x.log")).is_empty());
        assert!(s.is_clean());
        let s = status(
            r,
            Options {
                ignored: true,
                ..Options::default()
            },
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(s.flags(&r.join("x.log")).badge(), Some('!'));
        assert_eq!(s.flags(&r.join("build")).badge(), Some('!'));
        assert_eq!(
            s.flags(&r.join("build/o")).badge(),
            Some('!'),
            "inside an ignored folder"
        );
        assert!(s.is_clean(), "ignored files are not dirt");
        assert!(!s.flags(&r.join("x.log")).is_dirty());
    }

    #[test]
    fn untracked_can_be_left_out() {
        let d = repo(&[("a.txt", "one\n")]);
        fs::write(d.path().join("new"), "n").unwrap();
        let s = status(
            d.path(),
            Options {
                untracked: false,
                ..Options::default()
            },
            None,
        )
        .unwrap()
        .unwrap();
        assert!(s.is_clean());
    }

    #[test]
    fn the_status_of_a_subfolder_uses_the_roots_spelling() {
        let d = repo(&[("src/b.rs", "fn b() {}\n")]);
        let r = d.path();
        fs::write(r.join("src/b.rs"), "changed\n").unwrap();
        let sub = r.join("src");
        let s = status(&sub, Options::default(), None).unwrap().unwrap();
        assert_eq!(s.root, r);
        assert_eq!(s.flags(&sub.join("b.rs")).badge(), Some('M'));
    }

    #[test]
    fn unborn_and_detached_heads() {
        let d = tempfile::tempdir().unwrap();
        gix::init(d.path()).unwrap();
        fs::write(d.path().join("f"), "f").unwrap();
        let s = st(&d);
        assert!(matches!(s.branch, Branch::Unborn(_)));
        assert_eq!(s.flags(&d.path().join("f")).badge(), Some('?'));

        let d = repo(&[("a", "a")]);
        let g = gix::open(d.path()).unwrap();
        let id = g.head_id().unwrap().detach();
        fs::write(d.path().join(".git/HEAD"), format!("{id}\n")).unwrap();
        match st(&d).branch {
            Branch::Detached(short) => {
                assert_eq!(short.len(), 7);
                assert!(id.to_hex().to_string().starts_with(&short));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(Branch::Detached("abc1234".into()).to_string(), "(abc1234)");
    }

    #[test]
    fn spawn_delivers_off_thread_and_cancel_is_an_error() {
        let d = repo(&[("a", "a")]);
        fs::write(d.path().join("n"), "n").unwrap();
        let p = spawn(d.path().to_path_buf(), Options::default());
        let s = p.wait().unwrap().unwrap().unwrap();
        assert_eq!(s.flags(&d.path().join("n")).badge(), Some('?'));
        let flag = Arc::new(AtomicBool::new(true));
        assert!(status(d.path(), Options::default(), Some(flag)).is_err());
    }

    /// A repository whose own config is `config` (`MARK` in it is a file the command makes), with every
    /// file given the attribute `filter=x`. Nothing in the index has a stat, so all of it is compared.
    fn planted(config: &str) -> (tempfile::TempDir, PathBuf) {
        let d = repo(&[("a.txt", "one\n"), ("sub/b.txt", "two\n")]);
        let mark = d.path().join(".git/RAN");
        plant(d.path(), config, &mark);
        (d, mark)
    }

    fn plant(repo: &Path, config: &str, mark: &Path) {
        use std::io::Write;
        fs::create_dir_all(repo.join(".git/info")).unwrap();
        fs::write(repo.join(".git/info/attributes"), "* filter=x\n").unwrap();
        let config = config.replace("MARK", mark.to_str().unwrap());
        let mut f = fs::OpenOptions::new()
            .append(true)
            .open(repo.join(".git/config"))
            .unwrap();
        writeln!(f, "{config}").unwrap();
    }

    /// Adds a submodule `m` with one file, `c.txt`, and returns its folder.
    fn with_submodule(d: &tempfile::TempDir) -> PathBuf {
        let m = d.path().join("m");
        fs::rename(repo(&[("c.txt", "three\n")]).path(), &m).unwrap();
        fs::write(
            d.path().join(".gitmodules"),
            "[submodule \"m\"]\npath = m\nurl = ./m\n",
        )
        .unwrap();
        let id = gix::open(&m).unwrap().head_id().unwrap().detach();
        let mut idx = gix::open(d.path()).unwrap().open_index().unwrap();
        idx.dangerously_push_entry(
            Default::default(),
            id,
            gix::index::entry::Flags::empty(),
            gix::index::entry::Mode::COMMIT,
            "m".into(),
        );
        idx.sort_entries();
        idx.write(Default::default(), Default::default()).unwrap();
        m
    }

    #[test]
    fn a_folders_own_filter_is_never_run() {
        for key in ["clean", "smudge", "process"] {
            let (d, mark) = planted(&format!(
                "[filter \"x\"]\n{key} = \"touch MARK; cat\"\nrequired = true"
            ));
            for dir in [d.path().to_path_buf(), d.path().join("sub")] {
                let s = status(&dir, Options::default(), None).unwrap().unwrap();
                assert!(!mark.exists(), "{key} ran in {}", dir.display());
                assert!(s.is_clean(), "{key}: {s:?}");
            }
            fs::write(d.path().join("a.txt"), "edited\n").unwrap();
            assert_eq!(st(&d).flags(&d.path().join("a.txt")).badge(), Some('M'));
            assert!(!mark.exists(), "{key} ran on an edited file");
        }
    }

    #[test]
    fn a_filter_included_from_the_folder_is_never_run() {
        let (d, mark) = planted("[include]\npath = ../more.cfg");
        let more = format!("[filter \"x\"]\nclean = \"touch {}; cat\"\n", mark.display());
        fs::write(d.path().join("more.cfg"), more).unwrap();
        st(&d);
        assert!(!mark.exists());
    }

    #[test]
    fn a_submodules_own_filter_is_never_run() {
        let d = repo(&[("a.txt", "one\n")]);
        let m = with_submodule(&d);
        let mark = d.path().join(".git/RAN");
        plant(&m, "[filter \"x\"]\nclean = \"touch MARK; cat\"", &mark);
        assert!(!st(&d).flags(&m).contains(Flags::MODIFIED));
        assert!(!mark.exists(), "the submodule's filter ran");
        // It was looked into: a change inside it still shows.
        fs::write(m.join("c.txt"), "edited\n").unwrap();
        assert_eq!(st(&d).flags(&m).badge(), Some('M'));
        assert!(!mark.exists(), "the submodule's filter ran on an edited file");
    }

    #[test]
    fn a_folder_cannot_aim_the_check_at_another_one() {
        let other = tempfile::tempdir().unwrap();
        fs::write(other.path().join("secret"), "s").unwrap();
        let (d, _) = planted(&format!("[core]\nworktree = {}", other.path().display()));
        let s = st(&d);
        assert_eq!(s.root, d.path());
        assert!(s.is_clean(), "{s:?}");
    }

    #[test]
    fn line_ending_settings_of_the_repository_still_count() {
        let (d, _) = planted("[core]\nautocrlf = true");
        fs::write(d.path().join("a.txt"), "one\r\n").unwrap();
        assert!(st(&d).is_clean());
    }

    /// The status with `config` as the config of the person, not the folder.
    fn with_own_config(d: &tempfile::TempDir, config: &str) -> RepoStatus {
        let file = tempfile::NamedTempFile::new().unwrap();
        fs::write(file.path(), config).unwrap();
        let base = || gix::open::Options::default().system_config_path(file.path());
        status_in(d.path(), Options::default(), None, base)
            .unwrap()
            .unwrap()
    }

    /// git-lfs, for one, reads the folder's config itself and runs what it finds there.
    #[test]
    fn a_filter_of_the_user_is_not_run_either() {
        let (d, mark) = planted("");
        let m = with_submodule(&d);
        plant(&m, "", &mark);
        for key in ["clean", "process"] {
            let config = format!("[filter \"x\"]\n{key} = \"touch {}; cat\"", mark.display());
            let s = with_own_config(&d, &config);
            assert!(!mark.exists(), "{key} ran");
            assert!(s.flags(&d.path().join("a.txt")).is_empty(), "{s:?}");
        }
    }

    #[test]
    fn other_settings_of_the_user_still_count() {
        let d = repo(&[("a.txt", "one\n")]);
        fs::write(d.path().join("x.swp"), "x").unwrap();
        fs::write(d.path().join("a.txt"), "one\r\n").unwrap();
        assert_eq!(with_own_config(&d, "").dirty_count(), 2);
        let ignore = tempfile::NamedTempFile::new().unwrap();
        fs::write(ignore.path(), "*.swp\n").unwrap();
        let config = format!(
            "[core]\nautocrlf = true\nexcludesFile = {}",
            ignore.path().display()
        );
        let s = with_own_config(&d, &config);
        assert!(s.is_clean(), "{s:?}");
    }

    /// A write would wake the folder's watcher, which lists it and checks it again, for ever.
    #[test]
    fn a_check_writes_nothing_into_the_folder() {
        let d = repo(&[("a.txt", "one\n")]);
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        let inner = with_submodule(&d);
        for dir in [d.path(), &inner] {
            fs::File::open(dir).unwrap().set_modified(old).unwrap();
        }
        st(&d);
        for dir in [d.path(), &inner] {
            assert_eq!(fs::metadata(dir).unwrap().modified().unwrap(), old);
        }
    }

    #[test]
    fn a_repository_without_symlinks_keeps_that_setting() {
        // What a checkout on a FAT drive looks like: the link is a file that holds its target.
        let (d, _) = planted("[core]\nsymlinks = false");
        let g = gix::open(d.path()).unwrap();
        let id = g.write_blob("a.txt").unwrap().detach();
        let mut idx = g.open_index().unwrap();
        idx.dangerously_push_entry(
            Default::default(),
            id,
            gix::index::entry::Flags::empty(),
            gix::index::entry::Mode::SYMLINK,
            "link".into(),
        );
        idx.sort_entries();
        idx.write(Default::default(), Default::default()).unwrap();
        fs::write(d.path().join("link"), "a.txt").unwrap();
        let f = st(&d).flags(&d.path().join("link"));
        assert!(
            !f.contains(Flags::TYPE_CHANGED) && !f.contains(Flags::MODIFIED),
            "{f:?}"
        );
    }

    #[test]
    fn flag_arithmetic() {
        let f = Flags::MODIFIED | Flags::STAGED_ADDED;
        assert!(f.contains(Flags::MODIFIED) && f.contains(Flags::STAGED_ADDED));
        assert!(!f.contains(Flags::UNTRACKED));
        assert!(Flags::default().is_empty() && !Flags::IGNORED.is_dirty());
        assert_eq!(Flags::CONFLICTED.badge(), Some('U'));
        assert_eq!((Flags::UNTRACKED | Flags::CONFLICTED).badge(), Some('U'));
    }
}
