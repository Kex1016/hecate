//! The task scheduler (yazi's idea, ported): every file operation is a task on a worker thread,
//! with progress, speed and ETA, pause, resume and cancel, and conflict questions that wait for
//! an answer without blocking anything else.
//!
//! The UI submits a [`Job`] and gets [`TaskEvent`]s through the callback it gave
//! [`Scheduler::new`] (from worker threads: forward them into the UI's own channel). A finished
//! task that changed something pushes its [`Record`] onto the undo log.
//!
//! The archive explorer (F1c) adds extract, compress and in-place changes as [`CustomJob`]s.

use std::collections::{BinaryHeap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::core::ops::{
    self, Choice, Conflict, CopyOpts, Ctx, Mode, ModeSpec, PauseGate, Progress, Resolution, Transfer, measure,
};
use crate::core::trash::{self, Trashed};
use crate::core::undo::{self, Record, UndoLog};
use crate::core::vfs::mounts::Mounts;
use crate::core::vfs::{Cancel, Entry, Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    /// `-`: a symlink with the absolute path.
    Absolute,
    /// `_`: a symlink with a path relative to the link's folder.
    Relative,
    /// `Ctrl+-`: a hard link.
    Hard,
}

/// Something a task can do that the engine doesn't know about (extract, compress, change an
/// archive in place: F1c).
pub trait CustomJob: Send {
    fn title(&self) -> String;
    /// Paths it reads or writes (eject waits for tasks touching a drive).
    fn paths(&self) -> Vec<PathBuf>;
    fn run(&mut self, task: &TaskCtx) -> Outcome;
    /// Runs through the admin helper: the task list says "as root".
    fn as_root(&self) -> bool {
        false
    }
}

pub enum Job {
    /// `p`: copy each source into `dest`.
    Copy {
        sources: Vec<PathBuf>,
        dest: PathBuf,
        opts: CopyOpts,
    },
    /// `p` after `x`: move each source into `dest`.
    Move {
        sources: Vec<PathBuf>,
        dest: PathBuf,
        opts: CopyOpts,
    },
    /// Copy or move to exact destinations.
    Pairs {
        mode: Mode,
        pairs: Vec<(PathBuf, PathBuf)>,
        opts: CopyOpts,
    },
    /// A link in `dest` for each source.
    Link {
        sources: Vec<PathBuf>,
        dest: PathBuf,
        kind: LinkKind,
    },
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    Mkdir {
        path: PathBuf,
    },
    /// A new file with these bytes (`a`, paste as file, a template's content).
    CreateFile {
        path: PathBuf,
        data: Vec<u8>,
    },
    Trash {
        paths: Vec<PathBuf>,
    },
    /// For good: no undo.
    Delete {
        paths: Vec<PathBuf>,
    },
    Chmod {
        paths: Vec<PathBuf>,
        spec: ModeSpec,
        recursive: bool,
    },
    Chown {
        paths: Vec<PathBuf>,
        uid: Option<u32>,
        gid: Option<u32>,
        recursive: bool,
    },
    /// Restore from the trash (to the original places).
    Restore {
        items: Vec<Trashed>,
    },
    /// Delete these trashed items for good.
    DeleteFromTrash {
        items: Vec<Trashed>,
    },
    EmptyTrash,
    Undo,
    Redo,
    Custom(Box<dyn CustomJob>),
}

impl Job {
    pub fn title(&self) -> String {
        fn name(p: &Path) -> String {
            crate::core::ops::names::title(p)
        }
        // One item goes by its name, more by their number: every job that takes a list says
        // it through here.
        fn named<T>(v: &[T], of: impl Fn(&T) -> &Path) -> String {
            match v {
                [one] => name(of(one)),
                _ => format!("{} items", v.len()),
            }
        }
        fn items(v: &[PathBuf]) -> String {
            named(v, PathBuf::as_path)
        }
        match self {
            Job::Copy { sources, dest, .. } => format!("copy {} to {}", items(sources), name(dest)),
            Job::Move { sources, dest, .. } => format!("move {} to {}", items(sources), name(dest)),
            Job::Pairs { mode, pairs, .. } => {
                let verb = if *mode == Mode::Copy { "copy" } else { "move" };
                format!("{verb} {}", named(pairs, |(from, _)| from))
            }
            Job::Link { sources, .. } => format!("link {}", items(sources)),
            Job::Rename { from, to } => format!("rename {} to {}", name(from), name(to)),
            Job::Mkdir { path } => format!("create {}", name(path)),
            Job::CreateFile { path, .. } => format!("create {}", name(path)),
            Job::Trash { paths } => format!("trash {}", items(paths)),
            Job::Delete { paths } => format!("delete {}", items(paths)),
            Job::Chmod { paths, .. } => format!("change the permissions of {}", items(paths)),
            Job::Chown { paths, .. } => format!("change the owner of {}", items(paths)),
            Job::Restore { items: i } => format!("restore {}", named(i, |t| &t.original)),
            Job::DeleteFromTrash { items: i } => {
                format!("delete {} from the trash", named(i, |t| &t.original))
            }
            Job::EmptyTrash => "empty the trash".into(),
            Job::Undo => "undo".into(),
            Job::Redo => "redo".into(),
            Job::Custom(c) => c.title(),
        }
    }

    /// Whether it runs as root (through the admin helper).
    pub fn as_root(&self) -> bool {
        matches!(self, Job::Custom(c) if c.as_root())
    }

    /// Whether only running it tells which paths it touches: undo and redo take the step on top
    /// of the log then, and emptying the trash goes through every drive's.
    fn touches_anything(&self) -> bool {
        matches!(self, Job::EmptyTrash | Job::Undo | Job::Redo)
    }

    /// Whether it touches anything under these folders, as [`Scheduler::tasks_under`] tells it.
    pub fn is_under(&self, dirs: &[PathBuf]) -> bool {
        self.touches_anything() || any_under(&self.paths(), dirs, &Mounts::current())
    }

    /// The paths a job reads or writes.
    pub fn paths(&self) -> Vec<PathBuf> {
        match self {
            Job::Copy { sources, dest, .. }
            | Job::Move { sources, dest, .. }
            | Job::Link { sources, dest, .. } => sources.iter().cloned().chain([dest.clone()]).collect(),
            Job::Pairs { pairs, .. } => pairs.iter().flat_map(|(a, b)| [a.clone(), b.clone()]).collect(),
            Job::Rename { from, to } => vec![from.clone(), to.clone()],
            Job::Mkdir { path } | Job::CreateFile { path, .. } => vec![path.clone()],
            Job::Trash { paths }
            | Job::Delete { paths }
            | Job::Chmod { paths, .. }
            | Job::Chown { paths, .. } => paths.clone(),
            Job::Restore { items } | Job::DeleteFromTrash { items } => items
                .iter()
                .flat_map(|t| [t.file(), t.original.clone()])
                .collect(),
            Job::EmptyTrash | Job::Undo | Job::Redo => Vec::new(),
            Job::Custom(c) => c.paths(),
        }
    }

    /// Quick metadata jobs jump the queue.
    fn priority(&self) -> Priority {
        match self {
            Job::Rename { .. } | Job::Mkdir { .. } | Job::CreateFile { .. } | Job::Undo | Job::Redo => {
                Priority::High
            }
            Job::Chmod { recursive: false, .. } | Job::Chown { recursive: false, .. } => Priority::High,
            _ => Priority::Normal,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Low,
    Normal,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Queued,
    /// Walking the sources for the totals.
    Counting,
    Running,
    Paused,
    /// Waiting for a conflict answer.
    Asking,
    /// Flushing a removable drive before saying "done".
    Syncing,
    Done,
    /// Ended with an error (see the report: some of it may be done).
    Failed,
    Cancelled,
}

/// A snapshot of a task, for the task list (`w`) and the status line.
#[derive(Debug, Clone)]
pub struct TaskInfo {
    pub id: u64,
    pub title: String,
    pub state: TaskState,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub files_done: u64,
    pub files_total: u64,
    /// Bytes missing at the destination, as counted before it starts writing: it goes on, and
    /// ends in "no space left" unless room is made (or the filesystem compresses). 0 when it fits.
    pub short_of: u64,
    pub current: PathBuf,
    /// Bytes per second, smoothed.
    pub speed: f64,
    pub eta: Option<Duration>,
    /// Running as root through the admin helper.
    pub as_root: bool,
}

/// What a task ended with.
#[derive(Debug, Default)]
pub struct Outcome {
    /// What it did, for undo.
    pub record: Option<Record>,
    /// Files that failed while the rest went on.
    pub failed: Vec<Error>,
    /// The error that ended it early.
    pub fatal: Option<Error>,
    pub skipped: usize,
}

impl Outcome {
    fn from_result(r: Result<Option<Record>>) -> Self {
        match r {
            Ok(record) => Self {
                record,
                ..Self::default()
            },
            Err(e) => Self {
                fatal: Some(e),
                ..Self::default()
            },
        }
    }
}

/// The end of a task, as the UI sees it.
#[derive(Debug)]
pub struct Finished {
    pub info: TaskInfo,
    pub failed: Vec<Error>,
    pub fatal: Option<Error>,
    pub skipped: usize,
    /// The undo step it added.
    pub undo_step: Option<u64>,
}

/// Where a conflict answer goes.
pub struct Reply(mpsc::SyncSender<Resolution>);

impl Reply {
    pub fn send(self, r: Resolution) {
        let _ = self.0.send(r);
    }
}

impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Reply")
    }
}

#[derive(Debug)]
pub enum TaskEvent {
    Added(TaskInfo),
    /// About four times a second while a task runs, and on every state change.
    Progress(TaskInfo),
    /// A name exists at the destination: answer through `reply` (dropping it cancels the task).
    Ask {
        id: u64,
        conflict: Box<Conflict>,
        reply: Reply,
    },
    Finished(Box<Finished>),
}

type Callback = Arc<dyn Fn(TaskEvent) + Send + Sync>;

struct Handle {
    title: String,
    state: TaskState,
    cancel: Cancel,
    pause: Arc<PauseGate>,
    progress: Arc<Progress>,
    paths: Vec<PathBuf>,
    /// [`Job::touches_anything`]: it counts as busy everywhere.
    anywhere: bool,
    speed: f64,
    last: (u64, Instant),
    as_root: bool,
}

impl Handle {
    /// `state` is the worker's phase; the pause gate decides whether that phase shows as paused,
    /// so the worker moving Counting -> Running under a pause can't hide it.
    fn shown_state(&self) -> TaskState {
        match self.state {
            TaskState::Queued | TaskState::Counting | TaskState::Running if self.pause.is_paused() => {
                TaskState::Paused
            }
            s => s,
        }
    }

    fn info(&self, id: u64) -> TaskInfo {
        let p = &self.progress;
        let bytes_done = p.bytes_done.load(Ordering::Relaxed);
        let bytes_total = p.bytes_total.load(Ordering::Relaxed);
        let eta = (self.speed > 1.0 && bytes_total > bytes_done)
            .then(|| Duration::from_secs_f64((bytes_total - bytes_done) as f64 / self.speed));
        TaskInfo {
            id,
            title: self.title.clone(),
            state: self.shown_state(),
            bytes_done,
            bytes_total,
            files_done: p.files_done.load(Ordering::Relaxed),
            files_total: p.files_total.load(Ordering::Relaxed),
            short_of: p.short_of.load(Ordering::Relaxed),
            current: p.current(),
            speed: self.speed,
            eta,
            as_root: self.as_root,
        }
    }
}

struct Queued {
    prio: Priority,
    seq: u64,
    id: u64,
    job: Job,
}

impl PartialEq for Queued {
    fn eq(&self, o: &Self) -> bool {
        (self.prio, self.seq) == (o.prio, o.seq)
    }
}
impl Eq for Queued {}
impl PartialOrd for Queued {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Queued {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        // higher priority first, then oldest first
        self.prio.cmp(&o.prio).then(o.seq.cmp(&self.seq))
    }
}

struct Inner {
    queue: Mutex<(BinaryHeap<Queued>, bool)>,
    cv: Condvar,
    tasks: Mutex<HashMap<u64, Handle>>,
    undo: Mutex<UndoLog>,
    on_event: Callback,
    /// Held from taking a task's snapshot until its event is sent, so a snapshot the ticker took
    /// before a pause, resume or state change can't arrive after it (and stick, since a paused
    /// task gets no more ticks). Taken before `tasks`, never inside the callback.
    emit: Mutex<()>,
    next: AtomicU64,
    /// Undo and redo run one at a time, in order.
    undo_lock: Mutex<()>,
    /// How much is free where a folder is ([`free_space`]; tests have their own).
    free: fn(&Path) -> Option<u64>,
}

/// What a running task gets.
pub struct TaskCtx {
    pub id: u64,
    pub ctx: Ctx,
    inner: Arc<Inner>,
}

impl TaskCtx {
    fn set_state(&self, state: TaskState) {
        let _order = self.inner.emit.lock().unwrap();
        let info = {
            let mut tasks = self.inner.tasks.lock().unwrap();
            let Some(h) = tasks.get_mut(&self.id) else { return };
            h.state = state;
            h.info(self.id)
        };
        (self.inner.on_event)(TaskEvent::Progress(info));
    }

    /// Asks the UI about a conflict and waits for the answer (or a cancel).
    pub fn ask(&self, conflict: &Conflict) -> Resolution {
        let (tx, rx) = mpsc::sync_channel(1);
        self.set_state(TaskState::Asking);
        (self.inner.on_event)(TaskEvent::Ask {
            id: self.id,
            conflict: Box::new(conflict.clone()),
            reply: Reply(tx),
        });
        let answer = loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(r) => break r,
                Err(mpsc::RecvTimeoutError::Timeout) if !self.ctx.cancel.is_cancelled() => continue,
                _ => break Resolution::once(Choice::Cancel),
            }
        };
        self.set_state(TaskState::Running);
        answer
    }

    pub fn progress(&self) -> &Progress {
        &self.ctx.progress
    }
}

/// Runs jobs on worker threads.
#[derive(Clone)]
pub struct Scheduler {
    inner: Arc<Inner>,
}

impl Scheduler {
    /// `workers` jobs run at once (2 or 3 is right for one disk). `on_event` only hands the
    /// event on: it must not call back into the scheduler (events are sent in order under a lock).
    pub fn new(workers: usize, on_event: impl Fn(TaskEvent) + Send + Sync + 'static) -> Self {
        Self::with_free(workers, on_event, free_space)
    }

    fn with_free(
        workers: usize,
        on_event: impl Fn(TaskEvent) + Send + Sync + 'static,
        free: fn(&Path) -> Option<u64>,
    ) -> Self {
        let inner = Arc::new(Inner {
            queue: Mutex::new((BinaryHeap::new(), false)),
            cv: Condvar::new(),
            tasks: Mutex::new(HashMap::new()),
            undo: Mutex::new(UndoLog::new()),
            on_event: Arc::new(on_event),
            next: AtomicU64::new(1),
            undo_lock: Mutex::new(()),
            emit: Mutex::new(()),
            free,
        });
        for i in 0..workers.max(1) {
            let inner = inner.clone();
            thread::Builder::new()
                .name(format!("satchel-task-{i}"))
                // copying and deleting folders goes one call deeper per level
                .stack_size(16 * 1024 * 1024)
                .spawn(move || worker(inner))
                .expect("spawn worker");
        }
        {
            let inner = Arc::downgrade(&inner);
            thread::Builder::new()
                .name("satchel-task-tick".into())
                .spawn(move || {
                    while let Some(inner) = inner.upgrade() {
                        if inner.queue.lock().unwrap().1 {
                            return;
                        }
                        tick(&inner);
                        drop(inner);
                        thread::sleep(Duration::from_millis(250));
                    }
                })
                .expect("spawn ticker");
        }
        Self { inner }
    }

    pub fn submit(&self, job: Job) -> u64 {
        let prio = job.priority();
        self.submit_with(job, prio)
    }

    pub fn submit_with(&self, job: Job, prio: Priority) -> u64 {
        let id = self.inner.next.fetch_add(1, Ordering::Relaxed);
        let handle = Handle {
            title: job.title(),
            state: TaskState::Queued,
            cancel: Cancel::new(),
            pause: Arc::default(),
            progress: Arc::default(),
            paths: job.paths(),
            anywhere: job.touches_anything(),
            speed: 0.0,
            last: (0, Instant::now()),
            as_root: job.as_root(),
        };
        let info = handle.info(id);
        self.inner.tasks.lock().unwrap().insert(id, handle);
        (self.inner.on_event)(TaskEvent::Added(info));
        self.inner.queue.lock().unwrap().0.push(Queued {
            prio,
            seq: id,
            id,
            job,
        });
        self.inner.cv.notify_one();
        id
    }

    fn with_handle(&self, id: u64, f: impl FnOnce(&mut Handle)) {
        if let Some(h) = self.inner.tasks.lock().unwrap().get_mut(&id) {
            f(h);
        }
    }

    /// Pauses a task at its next checkpoint (a queued one starts paused). Sends the new state.
    pub fn pause(&self, id: u64) {
        self.set_paused(id, |_| true);
    }

    /// Lets a paused task go on. Sends the new state.
    pub fn resume(&self, id: u64) {
        self.set_paused(id, |_| false);
    }

    /// Pauses a running task or resumes a paused one, deciding on the scheduler's own state
    /// (not a snapshot the caller kept). Returns whether it is paused now; `None` once it ended.
    pub fn toggle_pause(&self, id: u64) -> Option<bool> {
        self.set_paused(id, |paused| !paused)
    }

    fn set_paused(&self, id: u64, f: impl FnOnce(bool) -> bool) -> Option<bool> {
        let _order = self.inner.emit.lock().unwrap();
        let (paused, info) = {
            let mut tasks = self.inner.tasks.lock().unwrap();
            let h = tasks.get_mut(&id)?;
            let was = h.pause.is_paused();
            let paused = f(was);
            if paused == was {
                return Some(paused);
            }
            h.pause.set(paused);
            if !paused {
                // the speed restarts from here, not averaged over the pause
                h.last = (h.progress.bytes_done.load(Ordering::Relaxed), Instant::now());
            }
            (paused, h.info(id))
        };
        (self.inner.on_event)(TaskEvent::Progress(info));
        Some(paused)
    }

    /// Cancels a task: a queued one never starts, a running one stops at its next checkpoint
    /// and removes its partial file.
    pub fn cancel(&self, id: u64) {
        self.with_handle(id, |h| h.cancel.cancel());
    }

    pub fn cancel_all(&self) {
        for h in self.inner.tasks.lock().unwrap().values() {
            h.cancel.cancel();
        }
    }

    /// Snapshots of every task not finished yet.
    pub fn tasks(&self) -> Vec<TaskInfo> {
        let tasks = self.inner.tasks.lock().unwrap();
        let mut v: Vec<TaskInfo> = tasks.iter().map(|(id, h)| h.info(*id)).collect();
        v.sort_by_key(|t| t.id);
        v
    }

    /// The queued and running tasks that touch anything under these paths (eject waits for
    /// them), oldest first.
    pub fn tasks_under(&self, dirs: &[PathBuf]) -> Vec<u64> {
        let tasks: Vec<(u64, bool, Vec<PathBuf>)> = {
            let tasks = self.inner.tasks.lock().unwrap();
            tasks
                .iter()
                .map(|(id, h)| (*id, h.anywhere, h.paths.clone()))
                .collect()
        };
        if tasks.is_empty() {
            return Vec::new();
        }
        let mounts = Mounts::current();
        let mut ids: Vec<u64> = tasks
            .into_iter()
            .filter(|(_, anywhere, at)| *anywhere || any_under(at, dirs, &mounts))
            .map(|(id, ..)| id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// What `u` would undo, described.
    pub fn undo_hint(&self) -> Option<String> {
        self.inner
            .undo
            .lock()
            .unwrap()
            .peek_undo()
            .map(|s| s.record.describe())
    }

    pub fn redo_hint(&self) -> Option<String> {
        self.inner
            .undo
            .lock()
            .unwrap()
            .peek_redo()
            .map(|s| s.record.describe())
    }

    /// Stops the workers once the queue is empty (the app is closing; running tasks finish).
    pub fn shutdown(&self) {
        self.inner.queue.lock().unwrap().1 = true;
        self.inner.cv.notify_all();
    }

    /// Adds a record for something done outside a task (the admin helper's operations).
    pub fn record(&self, record: Record) -> Option<u64> {
        self.inner.undo.lock().unwrap().push(record)
    }
}

fn tick(inner: &Inner) {
    let _order = inner.emit.lock().unwrap();
    let infos: Vec<TaskInfo> = {
        let mut tasks = inner.tasks.lock().unwrap();
        tasks
            .iter_mut()
            .filter(|(_, h)| matches!(h.shown_state(), TaskState::Running | TaskState::Counting))
            .map(|(id, h)| {
                let now = Instant::now();
                let done = h.progress.bytes_done.load(Ordering::Relaxed);
                let dt = now.duration_since(h.last.1).as_secs_f64();
                if dt > 0.05 {
                    let inst = done.saturating_sub(h.last.0) as f64 / dt;
                    h.speed = if h.speed == 0.0 {
                        inst
                    } else {
                        0.3 * inst + 0.7 * h.speed
                    };
                    h.last = (done, now);
                }
                h.info(*id)
            })
            .collect()
    };
    for info in infos {
        (inner.on_event)(TaskEvent::Progress(info));
    }
}

fn worker(inner: Arc<Inner>) {
    loop {
        let next = {
            let mut q = inner.queue.lock().unwrap();
            loop {
                if let Some(item) = q.0.pop() {
                    break Some(item);
                }
                if q.1 {
                    break None;
                }
                q = inner.cv.wait(q).unwrap();
            }
        };
        let Some(Queued { id, job, .. }) = next else {
            return;
        };
        let ctx = {
            let tasks = inner.tasks.lock().unwrap();
            let Some(h) = tasks.get(&id) else { continue };
            Ctx::with(h.cancel.clone(), h.pause.clone(), h.progress.clone())
        };
        let task = TaskCtx {
            id,
            ctx,
            inner: inner.clone(),
        };
        let outcome = if task.ctx.cancel.is_cancelled() {
            Outcome {
                fatal: Some(Error::Cancelled),
                ..Outcome::default()
            }
        } else {
            task.set_state(TaskState::Running);
            let dest_for_sync = sync_target(&job);
            // a bug in one job ends that job, not the worker and with it every later task
            let run = std::panic::AssertUnwindSafe(|| run(&task, job));
            let mut out = std::panic::catch_unwind(run).unwrap_or_else(|why| {
                let why = why
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| why.downcast_ref::<&str>().copied())
                    .unwrap_or("no reason given");
                Outcome {
                    fatal: Some(Error::Other(format!("Satchel failed: {why}"))),
                    ..Outcome::default()
                }
            });
            if let Some(dest) = dest_for_sync
                && out.fatal.is_none()
            {
                task.set_state(TaskState::Syncing);
                if let Err(e) = sync_fs(&dest) {
                    out.failed.push(e);
                }
            }
            out
        };
        finish(&inner, id, outcome);
    }
}

fn finish(inner: &Inner, id: u64, outcome: Outcome) {
    let _order = inner.emit.lock().unwrap();
    let Some(handle) = inner.tasks.lock().unwrap().remove(&id) else {
        return;
    };
    let undo_step = outcome.record.and_then(|r| inner.undo.lock().unwrap().push(r));
    let mut info = handle.info(id);
    info.state = match &outcome.fatal {
        Some(e) if e.is_cancelled() => TaskState::Cancelled,
        Some(_) => TaskState::Failed,
        None if !outcome.failed.is_empty() => TaskState::Failed,
        None => TaskState::Done,
    };
    (inner.on_event)(TaskEvent::Finished(Box::new(Finished {
        info,
        failed: outcome.failed,
        fatal: outcome.fatal,
        skipped: outcome.skipped,
        undo_step,
    })));
}

/// The destination folder of a job that writes, when it's on a removable drive.
fn sync_target(job: &Job) -> Option<PathBuf> {
    let dest = match job {
        Job::Copy { dest, .. } | Job::Move { dest, .. } => dest.clone(),
        Job::Pairs { pairs, .. } => pairs.first()?.1.parent()?.to_path_buf(),
        Job::CreateFile { path, .. } => path.parent()?.to_path_buf(),
        _ => return None,
    };
    let mounts = Mounts::current();
    mounts.mount_for(&dest).filter(|m| m.is_removable()).map(|_| dest)
}

fn sync_fs(dir: &Path) -> Result<()> {
    let f = std::fs::File::open(dir).map_err(|e| Error::io(crate::core::vfs::Op::Sync, dir, e))?;
    rustix::fs::syncfs(&f).map_err(|e| Error::errno(crate::core::vfs::Op::Sync, dir, e))
}

fn transfer_outcome(report: ops::TransferReport) -> Outcome {
    Outcome {
        record: Record::from_transfer(&report),
        skipped: report.skipped.len(),
        failed: report.failed,
        fatal: report.fatal,
    }
}

fn set_totals(task: &TaskCtx, files: u64, bytes: u64) {
    task.ctx.progress.files_total.store(files, Ordering::Relaxed);
    task.ctx.progress.bytes_total.store(bytes, Ordering::Relaxed);
}

fn any_under(paths: &[PathBuf], dirs: &[PathBuf], mounts: &Mounts) -> bool {
    let under = |p: &Path| dirs.iter().any(|dir| p.starts_with(dir));
    // a folder reached through a symlink is on the drive all the same
    let through_a_link = |p: &Path| {
        !mounts.mount_for(p).is_some_and(|m| m.is_remote()) && resolved(p).is_some_and(|p| under(&p))
    };
    paths.iter().any(|p| under(p)) || paths.iter().any(|p| through_a_link(p))
}

/// Where `p` really is; for one that isn't there yet, by the nearest folder that is.
fn resolved(p: &Path) -> Option<PathBuf> {
    p.ancestors().find_map(|a| {
        let real = std::fs::canonicalize(a).ok()?;
        Some(real.join(p.strip_prefix(a).ok()?))
    })
}

/// What is free for this user on the filesystem `dir` is on.
fn free_space(dir: &Path) -> Option<u64> {
    let s = rustix::fs::statvfs(dir).ok()?;
    // some network and FUSE filesystems don't know, and say 0 of 0
    (s.f_blocks > 0).then(|| s.f_bavail.saturating_mul(s.f_frsize))
}

/// Filesystems where a copy on the same mount shares its blocks with the original.
const CLONES: &[&str] = &["btrfs", "xfs", "bcachefs", "ocfs2"];

/// Counts the sources unless every one is a rename away (same filesystem, a move), and notes how
/// much `dest` is short of when they won't fit. It only warns: a compressing filesystem may still
/// take them, and room can be made while it runs.
fn count(task: &TaskCtx, mode: Mode, opts: &CopyOpts, sources: &[PathBuf], dest: &Path) -> Result<()> {
    let mounts = Mounts::current();
    let (here, there): (Vec<PathBuf>, Vec<PathBuf>) =
        sources.iter().cloned().partition(|s| mounts.same_mount(s, dest));
    if mode == Mode::Move && there.is_empty() {
        set_totals(task, sources.len() as u64, 0);
        return Ok(());
    }
    task.set_state(TaskState::Counting);
    let here = measure(&task.ctx, &here)?;
    let there = measure(&task.ctx, &there)?;
    set_totals(task, here.files + there.files, here.bytes + there.bytes);
    let free_here = mode == Mode::Move
        || (opts.reflink == ops::Reflink::Auto
            && mounts
                .mount_for(dest)
                .is_some_and(|m| CLONES.contains(&m.fstype.as_str())));
    let needed = there.on_disk + if free_here { 0 } else { here.on_disk };
    if needed > 0
        && let Some(free) = (task.inner.free)(dest)
    {
        task.ctx
            .progress
            .short_of
            .store(needed.saturating_sub(free), Ordering::Relaxed);
    }
    task.set_state(TaskState::Running);
    Ok(())
}

/// Each path, then (when `recursive`) everything below it, symlinks not followed.
fn walk_all(
    ctx: &Ctx,
    paths: &[PathBuf],
    recursive: bool,
    f: &mut dyn FnMut(&Path) -> Result<()>,
) -> Result<()> {
    for p in paths {
        ctx.checkpoint()?;
        f(p)?;
        if recursive && p.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            let children: Vec<PathBuf> = std::fs::read_dir(p)
                .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
                .unwrap_or_default();
            walk_all(ctx, &children, true, f)?;
        }
    }
    Ok(())
}

fn run(task: &TaskCtx, job: Job) -> Outcome {
    let ctx = &task.ctx;
    let mut ask = |c: &Conflict| task.ask(c);
    match job {
        Job::Copy { sources, dest, opts } | Job::Move { sources, dest, opts }
            if sources.is_empty() || dest.as_os_str().is_empty() =>
        {
            let _ = (sources, dest, opts);
            Outcome::default()
        }
        Job::Copy { sources, dest, opts } => {
            if let Err(e) = count(task, Mode::Copy, &opts, &sources, &dest) {
                return Outcome {
                    fatal: Some(e),
                    ..Outcome::default()
                };
            }
            transfer_outcome(Transfer::new(ctx, Mode::Copy, opts, &mut ask).into_dir(&sources, &dest))
        }
        Job::Move { sources, dest, opts } => {
            if let Err(e) = count(task, Mode::Move, &opts, &sources, &dest) {
                return Outcome {
                    fatal: Some(e),
                    ..Outcome::default()
                };
            }
            transfer_outcome(Transfer::new(ctx, Mode::Move, opts, &mut ask).into_dir(&sources, &dest))
        }
        Job::Pairs { mode, pairs, opts } => {
            let sources: Vec<PathBuf> = pairs.iter().map(|(s, _)| s.clone()).collect();
            if let Some((_, d)) = pairs.first()
                && let Err(e) = count(task, mode, &opts, &sources, d.parent().unwrap_or(Path::new("/")))
            {
                return Outcome {
                    fatal: Some(e),
                    ..Outcome::default()
                };
            }
            transfer_outcome(Transfer::new(ctx, mode, opts, &mut ask).pairs(&pairs))
        }
        Job::Link { sources, dest, kind } => link(task, &sources, &dest, kind),
        Job::Rename { from, to } => match ops::rename(ctx, &from, &to) {
            Ok(()) => Outcome {
                record: Some(Record::Rename { from, to }),
                ..Outcome::default()
            },
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
                let report =
                    Transfer::new(ctx, Mode::Move, CopyOpts::default(), &mut ask).pairs(&[(from, to)]);
                transfer_outcome(report)
            }
            Err(e) => Outcome {
                fatal: Some(e),
                ..Outcome::default()
            },
        },
        Job::Mkdir { path } => {
            Outcome::from_result(ops::mkdir(ctx, &path, 0o777).map(|()| Some(Record::Create { path })))
        }
        Job::CreateFile { path, data } => Outcome::from_result(
            ops::write_new_file(ctx, &path, &data).map(|()| Some(Record::Create { path })),
        ),
        Job::Trash { paths } => {
            set_totals(task, paths.len() as u64, 0);
            let mut out = Outcome::default();
            let mut items = Vec::new();
            for p in &paths {
                match trash::trash(ctx, p) {
                    Ok(t) => items.push(t),
                    Err(e) if e.is_cancelled() => {
                        out.fatal = Some(e);
                        break;
                    }
                    Err(e) => out.failed.push(e),
                }
            }
            out.record = (!items.is_empty()).then_some(Record::Trash { items });
            out
        }
        Job::Delete { paths } => {
            if let Ok(m) = measure(ctx, &paths) {
                set_totals(task, m.files, 0);
            }
            let mut out = Outcome::default();
            for p in &paths {
                if let Err(e) = ops::remove_tree(ctx, p) {
                    if ops::is_fatal(&e) {
                        out.fatal = Some(e);
                        break;
                    }
                    out.failed.push(e);
                }
            }
            out
        }
        Job::Chmod {
            paths,
            spec,
            recursive,
        } => {
            let mut items = Vec::new();
            let mut failed = Vec::new();
            let r = walk_all(ctx, &paths, recursive, &mut |p| {
                match ops::chmod(ctx, p, spec) {
                    Ok(Some((old, new))) => items.push((p.to_path_buf(), old, new)),
                    Ok(None) => {}
                    Err(e) => failed.push(e),
                }
                Ok(())
            });
            Outcome {
                record: (!items.is_empty()).then_some(Record::Chmod { items }),
                failed,
                fatal: r.err(),
                skipped: 0,
            }
        }
        Job::Chown {
            paths,
            uid,
            gid,
            recursive,
        } => {
            let mut items = Vec::new();
            let mut failed = Vec::new();
            let r = walk_all(ctx, &paths, recursive, &mut |p| {
                match ops::chown(ctx, p, uid, gid) {
                    Ok(old) => {
                        let new = (uid.unwrap_or(old.0), gid.unwrap_or(old.1));
                        if new != old {
                            items.push((p.to_path_buf(), old, new));
                        }
                    }
                    Err(e) => failed.push(e),
                }
                Ok(())
            });
            Outcome {
                record: (!items.is_empty()).then_some(Record::Chown { items }),
                failed,
                fatal: r.err(),
                skipped: 0,
            }
        }
        Job::Restore { items } => {
            let report = undo::undo(ctx, &Record::Trash { items }, &mut ask);
            split_failed(report.inverse, report.failed)
        }
        Job::DeleteFromTrash { items } => {
            let mut out = Outcome::default();
            for item in &items {
                if let Err(e) = trash::delete(ctx, item) {
                    out.failed.push(e);
                }
            }
            out
        }
        Job::EmptyTrash => Outcome::from_result(trash::empty(ctx).map(|()| None)),
        Job::Undo | Job::Redo => {
            let redo = matches!(job, Job::Redo);
            let _serial = task.inner.undo_lock.lock().unwrap();
            let step = {
                let mut log = task.inner.undo.lock().unwrap();
                if redo { log.take_redo() } else { log.take_undo() }
            };
            let Some(step) = step else {
                return Outcome::default();
            };
            let report = undo::undo(ctx, &step.record, &mut ask);
            {
                let mut log = task.inner.undo.lock().unwrap();
                if redo {
                    log.redone(report.inverse);
                } else {
                    log.undone(report.inverse);
                }
            }
            // the log already has it: nothing more to push
            split_failed(None, report.failed)
        }
        Job::Custom(mut c) => c.run(task),
    }
}

fn split_failed(record: Option<Record>, failed: Vec<Error>) -> Outcome {
    let (cancelled, failed): (Vec<Error>, Vec<Error>) = failed.into_iter().partition(Error::is_cancelled);
    Outcome {
        record,
        failed,
        fatal: cancelled.into_iter().next(),
        skipped: 0,
    }
}

fn link(task: &TaskCtx, sources: &[PathBuf], dest: &Path, kind: LinkKind) -> Outcome {
    let ctx = &task.ctx;
    let mut out = Outcome::default();
    let mut records = Vec::new();
    for src in sources {
        let Some(name) = src.file_name() else { continue };
        let mut link = dest.join(name);
        if let Ok(existing) = Entry::from_path(&link) {
            let Ok(src_entry) = Entry::from_path(src) else {
                continue;
            };
            let conflict = Conflict {
                src: src.clone(),
                dst: link.clone(),
                src_entry,
                dst_entry: existing,
            };
            match task.ask(&conflict).choice {
                Choice::Skip => {
                    out.skipped += 1;
                    continue;
                }
                Choice::Cancel => {
                    out.fatal = Some(Error::Cancelled);
                    break;
                }
                // a link never replaces anything
                _ => link = ops::names::keep_both_on_disk(dest, name, false),
            }
        }
        let made = match kind {
            LinkKind::Absolute => ops::symlink(ctx, src, &link),
            LinkKind::Relative => ops::symlink(ctx, &ops::names::relative(dest, src), &link),
            LinkKind::Hard => ops::hardlink(ctx, src, &link),
        };
        match made {
            Ok(()) => records.push(Record::Link { path: link }),
            Err(e) => out.failed.push(e),
        }
    }
    out.record = match records.len() {
        0 => None,
        1 => records.pop(),
        _ => Some(Record::Batch(records)),
    };
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::trash::tests::with_home_trash;

    /// A scheduler whose events land in a channel; conflicts are answered by `answer`.
    fn scheduler(answer: Option<Resolution>) -> (Scheduler, mpsc::Receiver<TaskEvent>) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let s = Scheduler::new(2, move |ev| match ev {
            TaskEvent::Ask { reply, .. } if answer.is_some() => reply.send(answer.unwrap()),
            other => {
                let _ = tx.lock().unwrap().send(other);
            }
        });
        (s, rx)
    }

    fn wait_finished(rx: &mpsc::Receiver<TaskEvent>, id: u64) -> Finished {
        loop {
            match rx
                .recv_timeout(Duration::from_secs(20))
                .expect("task didn't finish")
            {
                TaskEvent::Finished(f) if f.info.id == id => return *f,
                _ => {}
            }
        }
    }

    #[test]
    fn copy_then_undo_then_redo() {
        with_home_trash(|data| {
            let src = data.join("src");
            std::fs::create_dir_all(src.join("d")).unwrap();
            std::fs::write(src.join("d/f"), b"hello").unwrap();
            let dst = data.join("dst");
            std::fs::create_dir(&dst).unwrap();
            let (s, rx) = scheduler(None);
            let id = s.submit(Job::Copy {
                sources: vec![src.join("d")],
                dest: dst.clone(),
                opts: CopyOpts::default(),
            });
            let f = wait_finished(&rx, id);
            assert_eq!(f.info.state, TaskState::Done);
            assert_eq!(f.info.files_total, 2);
            assert_eq!(f.info.bytes_done, 5);
            assert!(f.undo_step.is_some());
            assert_eq!(s.undo_hint().as_deref(), Some("copy d"));
            assert_eq!(std::fs::read(dst.join("d/f")).unwrap(), b"hello");

            let id = s.submit(Job::Undo);
            assert_eq!(wait_finished(&rx, id).info.state, TaskState::Done);
            assert!(!dst.join("d").exists(), "undo should trash the copy");
            assert!(
                crate::core::trash::list()
                    .iter()
                    .any(|e| e.item.original == dst.join("d"))
            );
            assert_eq!(s.redo_hint().as_deref(), Some("trash d"));

            let id = s.submit(Job::Redo);
            assert_eq!(wait_finished(&rx, id).info.state, TaskState::Done);
            assert_eq!(
                std::fs::read(dst.join("d/f")).unwrap(),
                b"hello",
                "redo brings the copy back"
            );
            assert_eq!(s.undo_hint().as_deref(), Some("restore d"));
            s.shutdown();
        });
    }

    /// A job that panics, once.
    struct Panics;

    impl CustomJob for Panics {
        fn title(&self) -> String {
            "panics".into()
        }
        fn paths(&self) -> Vec<PathBuf> {
            vec![]
        }
        fn run(&mut self, _: &TaskCtx) -> Outcome {
            panic!("a bug in a job")
        }
    }

    #[test]
    fn a_job_that_panics_fails_and_the_next_one_runs() {
        let dir = tempfile::tempdir().unwrap();
        let (s, rx) = scheduler(None);
        let finished = || loop {
            if let TaskEvent::Finished(f) = rx.recv_timeout(Duration::from_secs(10)).expect("it hangs") {
                break f;
            }
        };
        // more of them than there are workers
        for _ in 0..3 {
            s.submit(Job::Custom(Box::new(Panics)));
            let f = finished();
            assert_eq!(f.info.state, TaskState::Failed);
            assert!(f.fatal.unwrap().to_string().contains("a bug in a job"));
        }
        s.submit(Job::Mkdir {
            path: dir.path().join("d"),
        });
        assert_eq!(finished().info.state, TaskState::Done);
        assert!(dir.path().join("d").is_dir() && s.tasks().is_empty());
        s.shutdown();
    }

    #[test]
    fn conflicts_go_to_the_ui_and_wait() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        std::fs::write(src.join("f"), b"new").unwrap();
        std::fs::write(dst.join("f"), b"old").unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let s = Scheduler::new(1, move |ev| {
            let _ = tx.lock().unwrap().send(ev);
        });
        let id = s.submit(Job::Copy {
            sources: vec![src.join("f")],
            dest: dst.clone(),
            opts: CopyOpts::default(),
        });
        // the question arrives; the task waits for it
        let reply = loop {
            if let TaskEvent::Ask { conflict, reply, .. } = rx.recv_timeout(Duration::from_secs(10)).unwrap()
            {
                assert_eq!(conflict.dst, dst.join("f"));
                break reply;
            }
        };
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(s.tasks()[0].state, TaskState::Asking);
        reply.send(Resolution::once(Choice::KeepBoth));
        let f = loop {
            if let TaskEvent::Finished(f) = rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                break f;
            }
        };
        assert_eq!(f.info.id, id);
        assert_eq!(std::fs::read(dst.join("f (1)")).unwrap(), b"new");
        assert_eq!(std::fs::read(dst.join("f")).unwrap(), b"old");
        s.shutdown();
    }

    #[test]
    fn a_title_names_one_item_and_counts_more() {
        let item = |n: &str| Trashed {
            trash_dir: "/t".into(),
            name: format!("{n}.2").into(),
            original: Path::new("/home/d").join(n),
        };
        let one = || vec![item("a.txt")];
        let two = || vec![item("a.txt"), item("b.txt")];
        let paths = |n: usize| -> Vec<PathBuf> { (0..n).map(|i| format!("/x/{i}").into()).collect() };
        let pairs = |n: usize| paths(n).into_iter().map(|p| (p, "/y/z".into())).collect();
        let title = |j: Job| j.title();
        assert_eq!(title(Job::Restore { items: one() }), "restore a.txt");
        assert_eq!(title(Job::Restore { items: two() }), "restore 2 items");
        assert_eq!(
            title(Job::DeleteFromTrash { items: one() }),
            "delete a.txt from the trash"
        );
        assert_eq!(
            title(Job::DeleteFromTrash { items: two() }),
            "delete 2 items from the trash"
        );
        let move_pairs = |n| Job::Pairs {
            mode: Mode::Move,
            pairs: pairs(n),
            opts: CopyOpts::default(),
        };
        assert_eq!(title(move_pairs(1)), "move 0");
        assert_eq!(title(move_pairs(3)), "move 3 items");
        assert_eq!(title(Job::Trash { paths: paths(1) }), "trash 0");
        assert_eq!(title(Job::Trash { paths: paths(2) }), "trash 2 items");
        // a name can't turn the title around, and two odd names stay apart
        let odd = |n: &[u8]| {
            use std::os::unix::ffi::OsStrExt;
            vec![Path::new("/x").join(std::ffi::OsStr::from_bytes(n))]
        };
        assert_eq!(
            title(Job::Delete {
                paths: odd("a\u{202e}gpj.exe".as_bytes())
            }),
            "delete a\\u{202e}gpj.exe"
        );
        assert_eq!(
            title(Job::Trash {
                paths: odd(b"caf\xe9")
            }),
            "trash caf\\xe9"
        );
    }

    /// The next state event of task `id`, skipping others, with what came on the way.
    fn next_progress(rx: &mpsc::Receiver<TaskEvent>, id: u64, want: TaskState) -> TaskInfo {
        loop {
            match rx.recv_timeout(Duration::from_secs(20)).expect("no event") {
                TaskEvent::Progress(i) if i.id == id && i.state == want => return i,
                TaskEvent::Finished(f) if f.info.id == id => panic!("finished before {want:?}"),
                _ => {}
            }
        }
    }

    #[test]
    fn a_running_copy_pauses_and_resumes_with_events() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("big");
        let size = 128u64 << 20;
        std::fs::write(&src, vec![5u8; size as usize]).unwrap();
        let dst = dir.path().join("out");
        std::fs::create_dir(&dst).unwrap();
        let (s, rx) = scheduler(None);
        let id = s.submit(Job::Copy {
            sources: vec![src],
            dest: dst.clone(),
            opts: CopyOpts {
                reflink: ops::Reflink::Never,
                ..CopyOpts::default()
            },
        });
        // counted, copying
        while next_progress(&rx, id, TaskState::Running).bytes_total < size {}
        // decided by the scheduler, from its own state
        assert_eq!(s.toggle_pause(id), Some(true));
        let paused = next_progress(&rx, id, TaskState::Paused);
        assert!(paused.bytes_done < size, "the copy ended before the pause");
        // nothing says "running" while it's paused, the ticker included, and no byte moves
        let until = Instant::now() + Duration::from_millis(700);
        let mut last = None;
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(TaskEvent::Progress(i)) if i.id == id && i.state != TaskState::Paused => {
                    panic!("{:?} while paused", i.state)
                }
                Ok(TaskEvent::Finished(f)) if f.info.id == id => panic!("finished while paused"),
                _ => {}
            }
            last = s.tasks().into_iter().find(|t| t.id == id);
        }
        let last = last.unwrap();
        assert_eq!(last.state, TaskState::Paused);
        let stuck = last.bytes_done;
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(s.tasks()[0].bytes_done, stuck, "a paused copy kept copying");
        // a second press resumes (the bug: it paused again)
        assert_eq!(s.toggle_pause(id), Some(false));
        next_progress(&rx, id, TaskState::Running);
        let f = wait_finished(&rx, id);
        assert_eq!(f.info.state, TaskState::Done);
        assert_eq!(std::fs::metadata(dst.join("big")).unwrap().len(), size);
        assert_eq!(s.toggle_pause(id), None, "an ended task can't be paused");
        s.shutdown();
    }

    #[test]
    fn pause_resume_and_cancel_mid_copy() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("big");
        std::fs::write(&src, vec![3u8; 64 << 20]).unwrap();
        let dst = dir.path().join("out");
        std::fs::create_dir(&dst).unwrap();
        let (s, rx) = scheduler(None);
        let opts = CopyOpts {
            reflink: ops::Reflink::Never,
            ..CopyOpts::default()
        };
        let id = s.submit(Job::Copy {
            sources: vec![src.clone()],
            dest: dst.clone(),
            opts,
        });
        s.pause(id);
        std::thread::sleep(Duration::from_millis(300));
        let paused_at = s
            .tasks()
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.bytes_done)
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let still = s
            .tasks()
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.bytes_done)
            .unwrap();
        assert_eq!(paused_at, still, "a paused task kept copying");
        // paused before it started: it shows paused after the worker moved it on, too
        assert_eq!(
            s.tasks().iter().find(|t| t.id == id).map(|t| t.state),
            Some(TaskState::Paused)
        );
        s.cancel(id);
        let f = wait_finished(&rx, id);
        assert_eq!(f.info.state, TaskState::Cancelled);
        assert!(!dst.join("big").exists());
        assert!(crate::core::ops::temp_files_in(dir.path()).is_empty());
        assert!(f.undo_step.is_none());
        s.shutdown();
    }

    #[test]
    fn trash_delete_chmod_link_rename() {
        with_home_trash(|data| {
            let d = data.join("w");
            std::fs::create_dir(&d).unwrap();
            for n in ["a", "b", "c"] {
                std::fs::write(d.join(n), n).unwrap();
            }
            let (s, rx) = scheduler(None);
            let id = s.submit(Job::Trash {
                paths: vec![d.join("a")],
            });
            assert!(wait_finished(&rx, id).undo_step.is_some());
            assert!(!d.join("a").exists());
            let id = s.submit(Job::Undo);
            wait_finished(&rx, id);
            assert!(d.join("a").exists(), "undo restores from the trash");

            let id = s.submit(Job::Delete {
                paths: vec![d.join("b")],
            });
            let f = wait_finished(&rx, id);
            assert!(f.undo_step.is_none() && !d.join("b").exists());

            let id = s.submit(Job::Chmod {
                paths: vec![d.join("c")],
                spec: ModeSpec::Set(0o600),
                recursive: false,
            });
            wait_finished(&rx, id);
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(d.join("c")).unwrap().permissions().mode() & 0o777,
                0o600
            );
            let id = s.submit(Job::Undo);
            wait_finished(&rx, id);
            assert_ne!(
                std::fs::metadata(d.join("c")).unwrap().permissions().mode() & 0o777,
                0o600
            );

            let sub = d.join("sub");
            std::fs::create_dir(&sub).unwrap();
            let id = s.submit(Job::Link {
                sources: vec![d.join("c")],
                dest: sub.clone(),
                kind: LinkKind::Relative,
            });
            wait_finished(&rx, id);
            assert_eq!(std::fs::read_link(sub.join("c")).unwrap(), Path::new("../c"));
            assert_eq!(std::fs::read(sub.join("c")).unwrap(), b"c");

            let id = s.submit(Job::Rename {
                from: d.join("c"),
                to: d.join("renamed"),
            });
            wait_finished(&rx, id);
            assert!(d.join("renamed").exists());
            let id = s.submit(Job::Undo);
            wait_finished(&rx, id);
            assert!(d.join("c").exists() && !d.join("renamed").exists());
            s.shutdown();
        });
    }

    #[test]
    fn busy_under_a_drive() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("big");
        std::fs::write(&src, vec![1u8; 32 << 20]).unwrap();
        std::fs::create_dir(dir.path().join("x")).unwrap();
        let (s, rx) = scheduler(None);
        let opts = CopyOpts {
            reflink: ops::Reflink::Never,
            ..CopyOpts::default()
        };
        // the drive is reached through a link, as from a folder of shortcuts
        let real = std::fs::canonicalize(dir.path()).unwrap();
        let link = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(real.join("x"), link.path().join("stick")).unwrap();
        let id = s.submit(Job::Copy {
            sources: vec![src],
            dest: link.path().join("stick"),
            opts,
        });
        s.pause(id);
        let under = |p: &Path| s.tasks_under(&[p.to_path_buf()]);
        assert_eq!(under(dir.path()), [id]);
        assert_eq!(under(&real.join("x")), [id]);
        assert!(under(Path::new("/nonexistent")).is_empty());
        assert_eq!(resolved(&link.path().join("stick/y/z")), Some(real.join("x/y/z")));
        s.cancel(id);
        wait_finished(&rx, id);
        // gone from the list before its end is told, so whoever hears it can eject
        assert!(under(dir.path()).is_empty());
        s.shutdown();
    }

    #[test]
    fn a_copy_that_cannot_fit_says_so_and_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("big");
        std::fs::write(&src, vec![1u8; 3 << 20]).unwrap();
        let shorts = |to: &str, free: fn(&Path) -> Option<u64>| {
            let dest = dir.path().join(to);
            std::fs::create_dir(&dest).unwrap();
            let (tx, rx) = mpsc::channel();
            let tx = Mutex::new(tx);
            let s = Scheduler::with_free(1, move |ev| drop(tx.lock().unwrap().send(ev)), free);
            let id = s.submit(Job::Copy {
                sources: vec![src.clone()],
                dest,
                opts: CopyOpts {
                    reflink: ops::Reflink::Never,
                    ..CopyOpts::default()
                },
            });
            let f = wait_finished(&rx, id);
            s.shutdown();
            assert_eq!(f.info.state, TaskState::Done, "{:?}", f.fatal);
            f.info.short_of
        };
        assert_eq!(shorts("a", |_| Some(1 << 20)), 2 << 20);
        assert_eq!(shorts("b", |_| Some(1 << 30)), 0);
        assert_eq!(shorts("c", |_| None), 0, "nobody knows what is free there");
    }

    #[test]
    fn holes_need_no_room() {
        let dir = tempfile::tempdir().unwrap();
        let f = std::fs::File::create(dir.path().join("sparse")).unwrap();
        f.set_len(1 << 40).unwrap();
        let m = measure(&Ctx::new(), &[dir.path().join("sparse")]).unwrap();
        assert_eq!((m.files, m.bytes), (1, 1 << 40));
        assert!(m.on_disk < 1 << 20, "{}", m.on_disk);
    }
}
