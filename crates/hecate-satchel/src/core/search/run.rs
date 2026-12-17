//! The walk both searches share: parallel, cancellable, with a bounded queue of results.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::Duration;

use ignore::{WalkBuilder, WalkState};

use super::content::ContentQuery;
use super::name::{Kind, NameQuery};

/// Results queued before the walk waits for the UI to catch up.
const QUEUE: usize = 4096;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum QueryError {
    #[error("the pattern is empty")]
    Empty,
    #[error("{0}")]
    Pattern(String),
}

#[derive(Clone, Debug)]
pub struct Options {
    /// Look into hidden files and folders.
    pub hidden: bool,
    /// Obey `.gitignore`, `.ignore` and git's own exclude files (only inside a git
    /// repository, as fd and rg do).
    pub respect_ignore: bool,
    pub same_file_system: bool,
    pub max_depth: Option<usize>,
    /// Stop after this many hits (the summary says so).
    pub max_results: usize,
    /// Walker threads; 0 picks half the cores, 1 to 8.
    pub threads: usize,
    /// Paths not to enter, such as GVfs's FUSE mount.
    pub skip: Vec<PathBuf>,
    /// Files bigger than this are not read for content.
    pub max_file_size: u64,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            hidden: false,
            respect_ignore: true,
            same_file_system: true,
            max_depth: None,
            max_results: 100_000,
            threads: 0,
            skip: default_skips(),
            max_file_size: 64 << 20,
        }
    }
}

/// Mounts that a walk must not enter: GVfs's FUSE directory, where `readdir` can stall for
/// seconds and a stalled server blocks the mount root (F0).
fn default_skips() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR") {
        v.push(Path::new(&d).join("gvfs"));
    }
    v
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub path: PathBuf,
    pub kind: HitKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HitKind {
    Name {
        is_dir: bool,
    },
    /// A matching line: its number from 1, its text (cut when long) and the byte ranges of
    /// the matches in that text.
    Line {
        line: u64,
        text: String,
        ranges: Vec<Range<usize>>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub scanned: u64,
    pub matched: u64,
    /// Entries or files that could not be read (permissions, vanished files).
    pub errors: u64,
    pub cancelled: bool,
    /// `max_results` stopped the search.
    pub truncated: bool,
}

#[derive(Debug)]
pub enum Event {
    Hit(Hit),
    /// Always the last event, unless the search was dropped.
    Done(Summary),
}

/// Counters the walk updates as it goes, for the "searching... 12,340 files" line.
#[derive(Debug, Default)]
pub struct Progress {
    scanned: AtomicU64,
    matched: AtomicU64,
    errors: AtomicU64,
    cancelled: AtomicBool,
    truncated: AtomicBool,
    done: AtomicBool,
}

impl Progress {
    pub fn scanned(&self) -> u64 {
        self.scanned.load(Relaxed)
    }
    pub fn matched(&self) -> u64 {
        self.matched.load(Relaxed)
    }
    pub fn is_done(&self) -> bool {
        self.done.load(Relaxed)
    }
    fn summary(&self) -> Summary {
        Summary {
            scanned: self.scanned(),
            matched: self.matched(),
            errors: self.errors.load(Relaxed),
            cancelled: self.cancelled.load(Relaxed) && !self.truncated.load(Relaxed),
            truncated: self.truncated.load(Relaxed),
        }
    }
}

/// A running search. Poll it from the UI's tick; dropping it cancels the walk.
pub struct Search {
    rx: Receiver<Event>,
    progress: Arc<Progress>,
}

impl Search {
    pub fn progress(&self) -> &Progress {
        &self.progress
    }

    /// Stops the walk; the hits already queued can still be read, and `Done` follows.
    pub fn cancel(&self) {
        self.progress.cancelled.store(true, Relaxed);
    }

    /// The next event if one is ready; `None` when none is ready, or after `Done`.
    pub fn try_recv(&self) -> Option<Event> {
        self.rx.try_recv().ok()
    }

    /// Waits for the next event; `None` once the search is over.
    pub fn recv(&self) -> Option<Event> {
        self.rx.recv().ok()
    }

    pub fn recv_timeout(&self, d: Duration) -> Option<Event> {
        self.rx.recv_timeout(d).ok()
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        // The walkers notice the flag, or the closed channel, and stop by themselves.
        self.cancel();
    }
}

pub(super) enum Job {
    Names(NameQuery),
    Content(ContentQuery),
}

pub(super) fn start(root: &Path, opts: Options, job: Job) -> Search {
    let (tx, rx) = mpsc::sync_channel(QUEUE);
    let progress = Arc::new(Progress::default());
    let p = progress.clone();
    let root = root.to_path_buf();
    let spawned = std::thread::Builder::new()
        .name("satchel-search".into())
        .spawn(move || {
            walk(&root, &opts, &job, &tx, &p);
            p.done.store(true, Relaxed);
            let _ = tx.send(Event::Done(p.summary()));
        });
    if spawned.is_err() {
        progress.done.store(true, Relaxed);
    }
    Search { rx, progress }
}

fn walk(root: &Path, opts: &Options, job: &Job, tx: &SyncSender<Event>, p: &Arc<Progress>) {
    let threads = if opts.threads > 0 {
        opts.threads
    } else {
        std::thread::available_parallelism()
            .map_or(2, |n| n.get() / 2)
            .clamp(1, 8)
    };
    let mut b = WalkBuilder::new(root);
    b.hidden(!opts.hidden)
        .ignore(opts.respect_ignore)
        .git_ignore(opts.respect_ignore)
        .git_global(opts.respect_ignore)
        .git_exclude(opts.respect_ignore)
        .parents(opts.respect_ignore)
        .require_git(true)
        .same_file_system(opts.same_file_system)
        .max_depth(opts.max_depth)
        .threads(threads);
    if matches!(job, Job::Content(_)) {
        b.max_filesize(Some(opts.max_file_size));
    }
    let skip = opts.skip.clone();
    b.filter_entry(move |e| !skip.iter().any(|s| e.path() == s));
    let max = opts.max_results as u64;

    b.build_parallel().run(|| {
        let tx = tx.clone();
        let p = p.clone();
        let mut searcher = ContentQuery::searcher();
        Box::new(move |res| {
            if p.cancelled.load(Relaxed) {
                return WalkState::Quit;
            }
            let ent = match res {
                Ok(e) => e,
                Err(_) => {
                    p.errors.fetch_add(1, Relaxed);
                    return WalkState::Continue;
                }
            };
            // Reserves a slot for a hit; false when the cap is reached.
            let reserve = || {
                if p.matched.fetch_add(1, Relaxed) >= max {
                    p.matched.fetch_sub(1, Relaxed);
                    p.truncated.store(true, Relaxed);
                    p.cancelled.store(true, Relaxed);
                    false
                } else {
                    true
                }
            };
            let send = |h: Hit| {
                if tx.send(Event::Hit(h)).is_err() {
                    p.cancelled.store(true, Relaxed);
                    false
                } else {
                    true
                }
            };
            let is_dir = ent.file_type().is_some_and(|t| t.is_dir());
            match job {
                Job::Names(q) => {
                    if ent.depth() == 0 {
                        return WalkState::Continue;
                    }
                    p.scanned.fetch_add(1, Relaxed);
                    let kind_ok = match q.kind {
                        Kind::Any => true,
                        Kind::Dir => is_dir,
                        Kind::File => !is_dir,
                    };
                    if !kind_ok {
                        return WalkState::Continue;
                    }
                    let path = ent.path();
                    let rel = path.strip_prefix(root).unwrap_or(path);
                    use std::os::unix::ffi::OsStrExt;
                    if q.is_match(ent.file_name().as_bytes(), rel) {
                        if !reserve() {
                            return WalkState::Quit;
                        }
                        if !send(Hit {
                            path: path.to_path_buf(),
                            kind: HitKind::Name { is_dir },
                        }) {
                            return WalkState::Quit;
                        }
                    }
                }
                Job::Content(q) => {
                    if !ent.file_type().is_some_and(|t| t.is_file()) {
                        return WalkState::Continue;
                    }
                    p.scanned.fetch_add(1, Relaxed);
                    let mut stop = false;
                    let r = q.search_file(&mut searcher, ent.path(), &mut |h| {
                        if !reserve() || !send(h) {
                            stop = true;
                        }
                        !stop
                    });
                    if r.is_err() {
                        p.errors.fetch_add(1, Relaxed);
                    }
                    if stop {
                        return WalkState::Quit;
                    }
                }
            }
            WalkState::Continue
        })
    });
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;
    use crate::core::search::{search_content, search_names};
    use std::fs;

    fn write(root: &Path, rel: &str, body: &[u8]) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }

    /// A tree shaped like a checkout: git repo, ignored build output, hidden file, binary.
    fn tree() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        fs::create_dir_all(r.join(".git")).unwrap();
        write(r, ".gitignore", b"target/\n*.log\n");
        write(r, "src/main.rs", b"fn main() {\n    println!(\"Hello\");\n}\n");
        write(r, "src/lib.rs", b"pub fn hello() {}\n");
        write(r, "target/debug/out.rs", b"fn main() {}\n");
        write(r, "run.log", b"fn main\n");
        write(r, ".hidden/notes.txt", b"fn secret\n");
        write(r, "bin.dat", b"fn main\0\0\0fn main\n");
        write(r, "docs/readme.md", b"nothing here\n");
        d
    }

    fn collect(s: Search) -> (Vec<Hit>, Summary) {
        let mut hits = Vec::new();
        loop {
            match s.recv() {
                Some(Event::Hit(h)) => hits.push(h),
                Some(Event::Done(sum)) => return (hits, sum),
                None => panic!("no Done"),
            }
        }
    }

    fn rels(root: &Path, hits: &[Hit]) -> Vec<String> {
        let mut v: Vec<String> = hits
            .iter()
            .map(|h| h.path.strip_prefix(root).unwrap().display().to_string())
            .collect();
        v.sort();
        v
    }

    fn opts() -> Options {
        Options {
            skip: vec![],
            threads: 2,
            ..Options::default()
        }
    }

    #[test]
    fn names_follow_fds_rules() {
        let d = tree();
        let q = NameQuery::parse("\\.rs$", Kind::Any).unwrap();
        let (hits, sum) = collect(search_names(d.path(), q, opts()));
        assert_eq!(
            rels(d.path(), &hits),
            ["src/lib.rs", "src/main.rs"],
            "target/ is ignored"
        );
        assert_eq!(sum.matched, 2);
        assert!(sum.scanned >= 6 && !sum.cancelled && !sum.truncated);

        let q = NameQuery::parse("notes", Kind::Any).unwrap();
        assert!(
            collect(search_names(d.path(), q.clone(), opts())).0.is_empty(),
            "hidden"
        );
        let (hits, _) = collect(search_names(
            d.path(),
            q,
            Options {
                hidden: true,
                ..opts()
            },
        ));
        assert_eq!(rels(d.path(), &hits), [".hidden/notes.txt"]);

        let q = NameQuery::parse("out", Kind::Any).unwrap();
        let (hits, _) = collect(search_names(
            d.path(),
            q,
            Options {
                respect_ignore: false,
                ..opts()
            },
        ));
        assert_eq!(rels(d.path(), &hits), ["target/debug/out.rs"]);
    }

    #[test]
    fn kinds_and_depth() {
        let d = tree();
        let q = NameQuery::parse("", Kind::Dir).unwrap();
        let (hits, _) = collect(search_names(d.path(), q, opts()));
        assert_eq!(rels(d.path(), &hits), ["docs", "src"]);
        assert!(hits.iter().all(|h| h.kind == HitKind::Name { is_dir: true }));
        let q = NameQuery::parse("", Kind::File).unwrap();
        let (hits, _) = collect(search_names(
            d.path(),
            q,
            Options {
                max_depth: Some(1),
                ..opts()
            },
        ));
        assert_eq!(rels(d.path(), &hits), ["bin.dat"]);
    }

    #[test]
    fn without_a_git_repo_gitignore_is_not_read() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), ".gitignore", b"*.log\n");
        write(d.path(), "a.log", b"x");
        let q = NameQuery::parse("log", Kind::Any).unwrap();
        let (hits, _) = collect(search_names(d.path(), q, opts()));
        assert_eq!(rels(d.path(), &hits), ["a.log"]);
    }

    #[test]
    fn content_search_reports_lines_and_skips_binaries() {
        let d = tree();
        let q = ContentQuery::parse("fn (main|hello)").unwrap();
        let (hits, sum) = collect(search_content(d.path(), q, opts()));
        let mut got: Vec<(String, u64, String, Vec<Range<usize>>)> = hits
            .iter()
            .map(|h| match &h.kind {
                HitKind::Line { line, text, ranges } => (
                    h.path.strip_prefix(d.path()).unwrap().display().to_string(),
                    *line,
                    text.clone(),
                    ranges.clone(),
                ),
                other => panic!("{other:?}"),
            })
            .collect();
        got.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
        // bin.dat has a NUL: nothing from it; target/ and run.log are ignored.
        assert_eq!(
            got,
            [
                (
                    "src/lib.rs".to_string(),
                    1,
                    "pub fn hello() {}".to_string(),
                    vec![4..12]
                ),
                (
                    "src/main.rs".to_string(),
                    1,
                    "fn main() {".to_string(),
                    vec![0..7]
                ),
            ]
        );
        assert_eq!(sum.matched, 2);
    }

    #[test]
    fn content_search_of_one_file() {
        let d = tree();
        let q = ContentQuery::parse("Hello").unwrap();
        let (hits, _) = collect(search_content(&d.path().join("src/main.rs"), q, opts()));
        assert_eq!(hits.len(), 1);
        match &hits[0].kind {
            HitKind::Line { line, .. } => assert_eq!(*line, 2),
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn per_file_cap_and_max_results() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "a.txt", "x\n".repeat(50).as_bytes());
        let mut q = ContentQuery::parse("x").unwrap();
        q.max_per_file = 5;
        let (hits, sum) = collect(search_content(d.path(), q.clone(), opts()));
        assert_eq!((hits.len(), sum.truncated), (5, false));
        q.max_per_file = 1000;
        let (hits, sum) = collect(search_content(
            d.path(),
            q,
            Options {
                max_results: 7,
                ..opts()
            },
        ));
        assert_eq!(
            (hits.len(), sum.matched, sum.truncated, sum.cancelled),
            (7, 7, true, false)
        );

        for i in 0..30 {
            write(d.path(), &format!("f{i}"), b"");
        }
        let q = NameQuery::parse("^f", Kind::Any).unwrap();
        let (hits, sum) = collect(search_names(
            d.path(),
            q,
            Options {
                max_results: 10,
                ..opts()
            },
        ));
        assert_eq!((hits.len(), sum.truncated), (10, true));
    }

    #[test]
    fn skipped_paths_are_not_entered() {
        let d = tree();
        let q = NameQuery::parse("\\.rs$", Kind::Any).unwrap();
        let o = Options {
            skip: vec![d.path().join("src")],
            ..opts()
        };
        assert!(collect(search_names(d.path(), q, o)).0.is_empty());
    }

    #[test]
    fn cancelling_and_dropping_stop_the_walk() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..2000 {
            write(d.path(), &format!("d{}/f{i}", i % 20), b"");
        }
        let q = NameQuery::parse("", Kind::Any).unwrap();
        let s = search_names(d.path(), q.clone(), opts());
        s.cancel();
        let (hits, sum) = collect(s);
        assert!(sum.cancelled && hits.len() < 2000);

        // A search nobody reads (the queue fills) ends when it is dropped.
        let s = search_names(d.path(), q, opts());
        let p = Arc::clone(&s.progress);
        drop(s);
        let t = std::time::Instant::now();
        while !p.is_done() && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(p.is_done());
    }

    #[test]
    fn try_recv_does_not_block_and_collect_paths_gathers() {
        let d = tree();
        let all = crate::core::search::collect_paths(d.path(), opts(), 100);
        assert!(all.iter().any(|p| p.ends_with("src/main.rs")));
        assert!(!all.iter().any(|p| p.starts_with(d.path().join("target"))));
        let few = crate::core::search::collect_paths(d.path(), opts(), 2);
        assert_eq!(few.len(), 2);
        let q = NameQuery::parse("zzz", Kind::Any).unwrap();
        let s = search_names(d.path(), q, opts());
        let t = std::time::Instant::now();
        loop {
            match s.try_recv() {
                Some(Event::Done(_)) => break,
                Some(Event::Hit(_)) => panic!(),
                None => {
                    assert!(t.elapsed() < Duration::from_secs(10));
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }
}
