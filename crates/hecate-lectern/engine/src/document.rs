//! An open document: a queue of requests, and up to [`Limits::processes`](crate::Limits) helpers
//! that work it off, each driven by a thread of its own that sleeps while there is nothing to do.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::ops::Range;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use futures_core::Stream;
use rustix::fs::OFlags;
use zeroize::Zeroizing;

use crate::fields::*;
use crate::model::*;
use crate::process::Helper;
use crate::proto::{Fault, MAX_ADDED, MAX_SIZES, Request, Response};
use crate::reply::{Answerer, Cancel, Reply, lock, reply};
use crate::search::{Query, SearchOptions};
use crate::text::PageText;
use crate::{Error, Limits, Stop};

/// How long the second helper stays without work.
const LINGER: Duration = Duration::from_secs(20);
/// A page that stopped the reader this often isn't tried again.
const TRIES: u8 = 2;
/// A document that stopped the reader this often in a row isn't read any further.
const GIVE_UP: u8 = 20;
/// The most text kept for searching again, in bytes: about 10,000 book pages.
const MAX_KEPT_TEXT: usize = 32 << 20;
/// Pages a search asks for ahead of the one it is at.
const SEARCH_AHEAD: usize = 4;
/// Time to write a copy. All of the file goes through the helper once.
const SAVE: Duration = Duration::from_secs(60);
/// And for each megabyte of highlights in it.
const SAVE_MARKS: Duration = Duration::from_secs(10);
/// How much of a copy is moved at once, in bytes.
const PIECE: u64 = 4 << 20;
/// Highlights are handed over in parts of about this size, in bytes.
const MARKS: usize = 1 << 20;
/// The format's own limit is 127 bytes.
const MAX_PASSWORD: usize = 1024;

/// Where the document comes from.
#[derive(Debug)]
pub enum Source {
    Path(PathBuf),
    /// An open regular file, as the file chooser portal gives.
    File(File),
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Never kept beyond the open document, never logged, never on a command line.
    pub password: Option<Zeroizing<String>>,
    pub limits: Limits,
}

/// What goes first when there is more to do than helpers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// On screen now.
    Now,
    /// Next to what is on screen.
    Soon,
    /// Thumbnails and the like. Keeps out of the way of the other two.
    Idle,
}

/// An open document. Clones are the same document; the last one to go closes it.
///
/// It keeps reading the file it opened. When the file is replaced on disk (LaTeX does so on
/// every run), open it again.
#[derive(Clone)]
pub struct Document(Arc<Handle>);

/// Closes the queue when the app lets go; the threads only hold [`Shared`].
struct Handle {
    shared: Arc<Shared>,
    info: Info,
}

struct Shared {
    file: File,
    password: Option<Zeroizing<String>>,
    limits: Limits,
    queue: Mutex<Queue>,
    work: Condvar,
    /// What a search read, for the next search.
    texts: Mutex<Texts>,
    edits: Mutex<Edits>,
}

/// What was filled in, in order. Every helper has a copy of the document of its own, so each
/// gets the new ones before the next thing it is asked, and one that is started later gets all.
#[derive(Default)]
struct Edits {
    all: Vec<Edit>,
}

#[derive(Clone)]
struct Edit {
    page: u32,
    field: u32,
    /// `None` when there is nothing to do any more: a later one took its place, or it failed.
    fill: Option<Fill>,
    /// A helper took it, so whoever asked was told that it is in.
    taken: bool,
    /// What the field was called then.
    name: Option<String>,
    /// How often it stopped a helper.
    stops: u8,
    error: Option<Error>,
}

#[derive(Default)]
struct Texts {
    pages: HashMap<u32, Kept>,
    bytes: usize,
}

#[derive(Clone)]
struct Kept {
    text: Arc<str>,
    searched: Searched,
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    next: u64,
    closed: bool,
    /// Whether the first helper is at work on something. It isn't any more by the time an answer
    /// is given out, so whoever asks one thing after the other never starts a second helper.
    first_works: bool,
    /// The helpers beyond the first: how many there are, and how many of them are at work.
    others: usize,
    others_work: usize,
    /// How often a request about a page stopped the reader.
    failures: HashMap<Key, (u8, Stop)>,
    in_a_row: u8,
}

impl Queue {
    fn set_working(&mut self, first: bool, works: bool) {
        match (first, works) {
            (true, _) => self.first_works = works,
            (false, true) => self.others_work += 1,
            (false, false) => self.others_work -= 1,
        }
    }
}

type Key = (Kind, u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Sizes,
    Outline,
    Items,
    Text,
    Locate,
    Render,
    Fields,
}

struct Job {
    request: Request,
    priority: Priority,
    order: u64,
    /// The picture's size for [`Request::Render`].
    bytes: usize,
    cancel: Arc<Cancel>,
    done: Done,
}

type Done = Box<dyn FnOnce(Result<Output, Error>) + Send>;

enum Output {
    Response(Response),
    Pixels(Vec<u8>),
}

impl Job {
    fn key(&self) -> Key {
        match &self.request {
            Request::Sizes { from, .. } => (Kind::Sizes, *from),
            Request::Items { page } => (Kind::Items, *page),
            Request::Text { page } => (Kind::Text, *page),
            Request::Locate(dest) => (Kind::Locate, dest.page),
            Request::Render(request) => (Kind::Render, request.page),
            Request::Fields { page } | Request::Fill { page, .. } => (Kind::Fields, *page),
            Request::Outline
            | Request::Init { .. }
            | Request::Open { .. }
            | Request::Mark(_)
            | Request::Save { .. }
            | Request::Take { .. }
            | Request::Cancel => (Kind::Outline, 0),
        }
    }
}

impl Document {
    /// Opens a document. The file itself is opened on another thread too, so a slow network
    /// folder doesn't hold up the caller.
    pub fn open(source: Source, options: Options) -> Reply<Document> {
        let (answerer, reply) = reply();
        let cancel = reply.cancel_handle();
        spawn("lectern-1", move || {
            let shared = match Shared::new(source, options) {
                Ok(shared) => Arc::new(shared),
                Err(e) => return answerer.answer(Err(e)),
            };
            if cancel.is_cancelled() {
                return;
            }
            match shared.connect(&cancel) {
                Ok((helper, info)) => {
                    let handle = Handle {
                        shared: shared.clone(),
                        info,
                    };
                    answerer.answer(Ok(Document(Arc::new(handle))));
                    shared.run(Some(helper), true);
                }
                Err(e) => answerer.answer(Err(e)),
            }
        });
        reply
    }

    /// Opens another file, or this one again after it changed, with the password and the limits
    /// this one was opened with.
    pub fn open_again(&self, source: Source) -> Reply<Document> {
        let options = Options {
            password: self.0.shared.password.clone(),
            limits: self.0.shared.limits.clone(),
        };
        Document::open(source, options)
    }

    /// Forgets that a page stopped the reader, so that it is tried again when it is next asked for.
    pub fn try_again(&self, page: u32) {
        let mut queue = lock(&self.0.shared.queue);
        queue.failures.retain(|(_, failed), _| *failed != page);
        queue.in_a_row = 0;
    }

    pub fn info(&self) -> &Info {
        &self.0.info
    }

    pub fn page_count(&self) -> u32 {
        self.0.info.pages
    }

    /// The sizes and labels of some pages, at most 1024 at a time. A page that can't be read
    /// has the size of a letter.
    pub fn sizes(&self, pages: Range<u32>) -> Reply<Vec<PageInfo>> {
        let end = pages.end.min(self.page_count());
        let count = end.saturating_sub(pages.start).min(MAX_SIZES);
        let request = Request::Sizes {
            from: pages.start,
            count,
        };
        self.ask(request, Priority::Now, move |response| match response {
            Response::Sizes(sizes) if sizes.len() == count as usize => {
                Some(sizes.into_iter().map(sane_size).collect())
            }
            _ => None,
        })
    }

    /// The contents, in reading order. Empty when the file has none.
    pub fn outline(&self) -> Reply<Vec<OutlineItem>> {
        let pages = self.page_count();
        self.ask(Request::Outline, Priority::Soon, move |response| match response {
            Response::Outline(items) => Some(
                items
                    .into_iter()
                    .map(|i| OutlineItem {
                        title: one_line(&i.title, 500),
                        target: i.target.sane(pages),
                        ..i
                    })
                    .collect(),
            ),
            _ => None,
        })
    }

    /// The links, pictures and fonts of a page.
    pub fn items(&self, page: u32, priority: Priority) -> Reply<PageItems> {
        let pages = self.page_count();
        self.ask(
            Request::Items { page },
            priority,
            move |response| match response {
                Response::Items(items) => Some(PageItems {
                    links: items
                        .links
                        .into_iter()
                        .filter_map(|l| sane_link(l, pages))
                        .collect(),
                    images: items.images.into_iter().filter_map(shown).collect(),
                    fonts: items.fonts.iter().take(1000).map(|f| one_line(f, 200)).collect(),
                }),
                _ => None,
            },
        )
    }

    pub fn text(&self, page: u32, priority: Priority) -> Reply<Arc<PageText>> {
        self.ask(Request::Text { page }, priority, |response| match response {
            Response::Text(raw) => Some(Arc::new(PageText::new(raw))),
            _ => None,
        })
    }

    /// Where on its page a link or a line of the contents leads.
    pub fn locate(&self, dest: Dest) -> Reply<Place> {
        self.ask(
            Request::Locate(dest),
            Priority::Now,
            move |response| match response {
                Response::Located { x, y } => {
                    let sane = |v: Option<f32>| v.filter(|v| v.is_finite()).map(|v| v.clamp(0.0, MAX_SIDE));
                    Some(Place {
                        page: dest.page,
                        x: sane(x),
                        y: sane(y),
                    })
                }
                _ => None,
            },
        )
    }

    pub fn render(&self, request: RenderRequest, priority: Priority) -> Reply<Image> {
        let (answerer, reply) = reply();
        let Some(bytes) = request.bytes(self.0.shared.limits.max_pixels) else {
            answerer.answer(Err(Error::TooLarge));
            return reply;
        };
        let (width, height) = request.output();
        let done = move |output| {
            answerer.answer(match output {
                Ok(Output::Pixels(pixels)) => Ok(Image {
                    width,
                    height,
                    pixels,
                }),
                Ok(Output::Response(_)) => Err(Error::Stopped(Stop::Crashed)),
                Err(e) => Err(e),
            })
        };
        self.push(
            Request::Render(request),
            priority,
            bytes,
            reply.cancel_handle(),
            Box::new(done),
        );
        reply
    }

    /// The fields of the form on a page, with what is in them now.
    pub fn fields(&self, page: u32, priority: Priority) -> Reply<Vec<Field>> {
        self.ask(Request::Fields { page }, priority, take_fields)
    }

    /// Fills in a field and gives the page's fields as they are then. Pages drawn before have to
    /// be drawn again: fields with the same name on other pages change too. The file stays as it
    /// is; see [`Document::save`].
    pub fn fill(&self, page: u32, field: u32, fill: Fill) -> Reply<Vec<Field>> {
        let shared = &self.0.shared;
        let mut edits = lock(&shared.edits);
        let number = edits.all.len();
        edits.all.push(Edit {
            page,
            field,
            fill: Some(fill.sane()),
            taken: false,
            name: None,
            stops: 0,
            error: None,
        });
        drop(edits);
        let (answerer, reply): (Answerer<Vec<Field>>, _) = reply();
        let of = shared.clone();
        let done = move |output| {
            let mut edits = lock(&of.edits);
            let edit = &mut edits.all[number];
            let answer = match (edit.error.clone(), output) {
                (Some(e), _) | (None, Err(e)) => Err(e),
                (None, Ok(Output::Response(response))) => {
                    take_fields(response).ok_or(Error::Stopped(Stop::Crashed))
                }
                (None, Ok(Output::Pixels(_))) => Err(Error::Stopped(Stop::Crashed)),
            };
            if let Ok(fields) = &answer {
                let this = fields.iter().find(|f| f.id == field);
                edit.name = this.map(|f| f.name.clone());
            }
            drop(edits);
            answerer.answer(answer)
        };
        let request = Request::Fields { page };
        self.push(request, Priority::Now, 0, reply.cancel_handle(), Box::new(done));
        reply
    }

    /// Whether something was filled in since the document was opened.
    pub fn is_filled(&self) -> bool {
        lock(&self.0.shared.edits).all.iter().any(|e| e.fill.is_some())
    }

    /// Writes a copy of the document into `to`, an empty file: what was filled in is in it, and
    /// `marks` as annotations. It is read back before this succeeds, and what was filled in has to be
    /// in it as [`Document::fields`] shows it.
    ///
    /// A helper of its own does it and goes, so the others never have the marks. The beginning,
    /// as far as it is the same, is copied from the file and not taken from the helper.
    pub fn save(&self, marks: Vec<Highlight>, to: File) -> Reply<()> {
        let (answerer, reply) = reply();
        let cancel = reply.cancel_handle();
        let doc = self.clone();
        spawn("lectern-save", move || {
            answerer.answer(doc.save_now(marks, to, &cancel));
        });
        reply
    }

    fn save_now(&self, marks: Vec<Highlight>, to: File, cancel: &Cancel) -> Result<(), Error> {
        let pages = self.page_count();
        if marks.len() > MAX_MARKS {
            return Err(Error::TooLarge);
        }
        let marks = marks.into_iter().filter(|m| m.page < pages);
        let mut marks: Vec<Highlight> = marks.filter_map(Highlight::sane).collect();
        if marks.iter().map(Highlight::weight).sum::<usize>() > MAX_ALL_MARKS {
            return Err(Error::TooLarge);
        }
        marks.sort_by_key(|m| m.page);
        let filled = self.filled_now()?;
        let shared = &self.0.shared;
        // What is new goes after the file as it is, which keeps it small, and signatures valid.
        // Nothing can be added so to a file whose table of contents had to be put right.
        shared.write_copy(&marks, false, &to, cancel)?;
        let result = match shared.check_copy(&to, pages, &filled, cancel) {
            Err(Error::NotPdf | Error::Password { .. } | Error::Stopped(_) | Error::NotInCopy(_)) => {
                to.set_len(0)?;
                shared.write_copy(&marks, true, &to, cancel)?;
                shared.check_copy(&to, pages, &filled, cancel)
            }
            result => result,
        };
        result.and_then(|()| Ok(to.sync_all()?))
    }

    /// The fields that were filled in, as they are shown now.
    fn filled_now(&self) -> Result<Vec<(u32, Field)>, Error> {
        let mut edits = lock(&self.0.shared.edits).all.clone();
        edits.retain(|e| e.taken && e.fill.is_some());
        edits.sort_by_key(|e| (e.page, e.field));
        let mut out: Vec<(u32, Field)> = Vec::new();
        for edits in edits.chunk_by(|a, b| a.page == b.page) {
            let page = edits[0].page;
            let fields = self.fields(page, Priority::Now).wait()?;
            for edit in edits {
                // filling in one field can hide another, which stays filled in
                let Some(field) = fields.iter().find(|f| f.id == edit.field) else {
                    continue;
                };
                match &edit.name {
                    Some(name) if *name != field.name => return Err(Error::NotInCopy(name.clone())),
                    _ => out.push((page, field.clone())),
                }
            }
        }
        Ok(out)
    }

    /// Searches every page, beginning at `from` and going around the end. Gives the pages one
    /// by one, those without a match too, so the app can show how far it is.
    pub fn search(&self, text: &str, options: SearchOptions, from: u32) -> Search {
        let pages = self.page_count();
        let from = from.min(pages);
        let query = Query::new(text, options).map(Arc::new);
        let order = if query.is_some() {
            (from..pages).chain(0..from)
        } else {
            (0..0).chain(0..0)
        };
        Search {
            doc: self.clone(),
            query,
            order,
            ahead: VecDeque::new(),
        }
    }

    /// Asks for something about the document; `take` checks the answer and `None` counts as a
    /// crash, for a helper that says what it wasn't asked has gone wrong.
    fn ask<T: Send + 'static>(
        &self,
        request: Request,
        priority: Priority,
        take: impl FnOnce(Response) -> Option<T> + Send + 'static,
    ) -> Reply<T> {
        let (answerer, reply): (Answerer<T>, _) = reply();
        let done = move |output| {
            answerer.answer(match output {
                Ok(Output::Response(response)) => take(response).ok_or(Error::Stopped(Stop::Crashed)),
                Ok(Output::Pixels(_)) => Err(Error::Stopped(Stop::Crashed)),
                Err(e) => Err(e),
            })
        };
        self.push(request, priority, 0, reply.cancel_handle(), Box::new(done));
        reply
    }

    fn push(&self, request: Request, priority: Priority, bytes: usize, cancel: Arc<Cancel>, done: Done) {
        let shared = &self.0.shared;
        let mut queue = lock(&shared.queue);
        let order = queue.next;
        queue.next += 1;
        queue.jobs.push(Job {
            request,
            priority,
            order,
            bytes,
            cancel,
            done,
        });
        let idle = queue.jobs.iter().filter(|j| j.priority == Priority::Idle).count();
        let others_free = queue.others - queue.others_work;
        let short = idle > others_free || queue.jobs.len() > others_free + usize::from(!queue.first_works);
        if short && queue.others + 1 < shared.limits.processes {
            queue.others += 1;
            let worker = shared.clone();
            if !spawn("lectern-2", move || worker.run(None, false)) {
                // the first one does everything, then
                queue.others -= 1;
            }
        }
        drop(queue);
        shared.work.notify_all();
    }
}

fn take_fields(response: Response) -> Option<Vec<Field>> {
    match response {
        Response::Fields(fields) => {
            let fields = fields.into_iter().map(Field::sane);
            // one without a place can't be seen, so nothing may be typed into it
            Some(fields.filter(|f| !f.rect.is_empty()).collect())
        }
        _ => None,
    }
}

impl std::fmt::Debug for Document {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Document({} pages)", self.page_count())
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let mut queue = lock(&self.shared.queue);
        queue.closed = true;
        let jobs = std::mem::take(&mut queue.jobs);
        drop(queue);
        self.shared.work.notify_all();
        // answers "closed" to whoever still waits, outside the lock
        drop(jobs);
    }
}

/// False if the thread can't be started. What it was given is dropped then, which answers the
/// requests in it.
fn spawn(name: &str, run: impl FnOnce() + Send + 'static) -> bool {
    let started = std::thread::Builder::new().name(name.into()).spawn(run);
    started
        .inspect_err(|e| tracing::error!("starting {name}: {e}"))
        .is_ok()
}

impl Shared {
    fn new(source: Source, options: Options) -> Result<Shared, Error> {
        let file = match source {
            // a pipe must not hang the open; the check below refuses it
            Source::Path(path) => File::options()
                .read(true)
                .custom_flags(NONBLOCK_NOCTTY)
                .open(path)?,
            Source::File(file) => file,
        };
        if !file.metadata()?.is_file() {
            return Err(Error::NotAFile);
        }
        let file = read_only(file)?;
        if options.password.as_ref().is_some_and(|p| p.len() > MAX_PASSWORD) {
            return Err(Error::Password { wrong: true });
        }
        Ok(Shared {
            file,
            password: options.password,
            limits: options.limits,
            queue: Mutex::default(),
            work: Condvar::new(),
            texts: Mutex::default(),
            edits: Mutex::default(),
        })
    }

    /// Starts a helper and has it open the document.
    fn connect(&self, cancel: &Cancel) -> Result<(Helper, Info), Error> {
        let mut helper = Helper::start(&self.file, &self.limits)?;
        let id = helper.next_id();
        let request = Request::Open {
            password: self.password.as_ref().map(|p| p.to_string()),
        };
        let answer = helper.ask(id, &request, self.limits.open, cancel);
        if let Request::Open {
            password: Some(mut password),
        } = request
        {
            zeroize::Zeroize::zeroize(&mut password);
        }
        helper.served = 0;
        match answer {
            Ok(Ok(Response::Opened(info))) => Ok((helper, sane_info(info))),
            Ok(Ok(_)) => Err(Error::Stopped(Stop::Crashed)),
            Ok(Err(fault)) => Err(self.error(fault)),
            Err(stop) => Err(Error::Stopped(stop)),
        }
    }

    fn error(&self, fault: Fault) -> Error {
        match fault {
            Fault::Password => Error::Password {
                wrong: self.password.is_some(),
            },
            Fault::UnknownLock => Error::UnknownLock,
            Fault::NotPdf => Error::NotPdf,
            Fault::NoSuchPage => Error::NoSuchPage,
            Fault::BrokenPage => Error::BrokenPage,
            Fault::TooLarge => Error::TooLarge,
            Fault::NotAField => Error::NotAField,
            Fault::Cancelled => Error::Cancelled,
            Fault::Sandbox(why) => Error::Helper(one_line(&why, 200)),
        }
    }

    /// A worker's whole life. The first one lives as long as the document.
    fn run(&self, mut helper: Option<Helper>, first: bool) {
        while let Some(job) = self.next(first) {
            let result = self.work(&mut helper, &job);
            job.cancel.finish();
            lock(&self.queue).set_working(first, false);
            (job.done)(result);
        }
    }

    fn next(&self, first: bool) -> Option<Job> {
        let mut queue = lock(&self.queue);
        let until = Instant::now() + LINGER;
        loop {
            if queue.closed {
                return None;
            }
            // thumbnails and searches are left to the others, if there are any
            let mine = |j: &Job| !first || queue.others == 0 || j.priority != Priority::Idle;
            let best = queue.jobs.iter().enumerate().filter(|(_, j)| mine(j));
            if let Some((i, _)) = best.min_by_key(|(_, j)| (j.priority, j.order)) {
                queue.set_working(first, true);
                return Some(queue.jobs.swap_remove(i));
            }
            if first {
                queue = self.work.wait(queue).unwrap_or_else(PoisonError::into_inner);
            } else {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    queue.others -= 1;
                    return None;
                }
                queue = self
                    .work
                    .wait_timeout(queue, left)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
        }
    }

    /// Fills in what this helper doesn't have yet. After an `Err` it is of no use any more.
    fn fill_in(&self, helper: &mut Helper, cancel: &Cancel) -> Result<(), Stop> {
        loop {
            let number = helper.filled;
            let Some(edit) = lock(&self.edits).all.get(number).cloned() else {
                return Ok(());
            };
            helper.filled += 1;
            let Some(fill) = edit.fill else { continue };
            if edit.taken && edit.stops >= TRIES {
                helper.missed.push(number);
                continue;
            }
            let id = helper.next_id();
            let request = Request::Fill {
                page: edit.page,
                field: edit.field,
                fill,
            };
            // not to be cancelled: the next request needs it too
            let answer = helper.ask(id, &request, self.limits.page, &Cancel::default());
            let mut edits = lock(&self.edits);
            match answer {
                Ok(Ok(Response::Filled)) => {
                    let same = |e: &&mut Edit| (e.page, e.field) == (edit.page, edit.field);
                    for old in edits.all[..number].iter_mut().filter(same) {
                        old.fill = None;
                    }
                    helper.missed.retain(|n| edits.all[*n].fill.is_some());
                    (edits.all[number].taken, edits.all[number].stops) = (true, 0);
                }
                // it was in once, and whoever asked was told so: that doesn't become untrue in silence
                Ok(Err(_)) if edits.all[number].taken => helper.missed.push(number),
                Ok(Err(fault)) => {
                    let edit = &mut edits.all[number];
                    edit.fill = None;
                    edit.error.get_or_insert(self.error(fault));
                }
                Ok(Ok(_)) | Err(_) => {
                    let stop = answer.err().unwrap_or(Stop::Crashed);
                    let edit = &mut edits.all[number];
                    edit.stops += 1;
                    if edit.stops >= TRIES && !edit.taken {
                        tracing::warn!("field {} of page {}: {stop}", edit.field, edit.page + 1);
                        edit.fill = None;
                        edit.error.get_or_insert(Error::Stopped(stop));
                    }
                    return Err(stop);
                }
            }
            if cancel.is_cancelled() {
                return Ok(());
            }
        }
    }

    fn write_copy(&self, marks: &[Highlight], anew: bool, to: &File, cancel: &Cancel) -> Result<(), Error> {
        let mut helper = loop {
            let (mut helper, _) = self.connect(cancel)?;
            match self.fill_in(&mut helper, cancel) {
                Ok(()) => break helper,
                // an edit is given up after a while, so this ends
                Err(_) if !cancel.is_cancelled() => {}
                Err(_) => return Err(Error::Cancelled),
            }
        };
        if let Some(number) = helper.missed.first() {
            let name = lock(&self.edits).all[*number].name.clone();
            return Err(Error::NotInCopy(name.unwrap_or_else(|| "a field".into())));
        }
        let all: usize = marks.iter().map(Highlight::weight).sum();
        let limit = SAVE + SAVE_MARKS * (all >> 20) as u32;
        let mut weight = 0;
        let mut part = vec![];
        for (i, mark) in marks.iter().enumerate() {
            weight += mark.weight();
            part.push(mark.clone());
            if weight < MARKS && i + 1 < marks.len() {
                continue;
            }
            weight = 0;
            let id = helper.next_id();
            match helper.ask_much(id, &Request::Mark(std::mem::take(&mut part)), limit, cancel) {
                Ok(Ok(Response::Marked)) => {}
                Ok(Ok(_)) => return Err(Error::Stopped(Stop::Crashed)),
                Ok(Err(fault)) => return Err(self.error(fault)),
                Err(stop) => return Err(Error::Stopped(stop)),
            }
        }
        let id = helper.next_id();
        let answer = helper.ask(id, &Request::Save { anew }, limit, cancel);
        let length = self.file.metadata()?.len();
        let (same, more) = match answer.map_err(Error::Stopped)? {
            Ok(Response::Saved { same, more })
                if same <= length && more <= length.saturating_add(MAX_ADDED) =>
            {
                (same, more)
            }
            Ok(_) => return Err(Error::Stopped(Stop::Crashed)),
            Err(fault) => return Err(self.error(fault)),
        };
        let mut at = 0;
        let mut buffer = vec![0; PIECE.min(same) as usize];
        while at < same {
            let piece = PIECE.min(same - at) as usize;
            self.file.read_exact_at(&mut buffer[..piece], at)?;
            to.write_all_at(&buffer[..piece], at)?;
            at += piece as u64;
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
        }
        let mut from = 0;
        while from < more {
            let length = PIECE.min(more - from);
            let request = Request::Take {
                from,
                length: length as u32,
            };
            let id = helper.next_id();
            let piece = helper
                .draw(id, &request, length as usize, self.limits.page, cancel)
                .map_err(Error::Stopped)?
                .map_err(|fault| self.error(fault))?;
            to.write_all_at(&piece, same + from)?;
            from += length;
        }
        Ok(())
    }

    /// Whether a copy opens as this document did and has what was filled in.
    fn check_copy(
        &self,
        copy: &File,
        pages: u32,
        filled: &[(u32, Field)],
        cancel: &Cancel,
    ) -> Result<(), Error> {
        let copy = Shared {
            file: read_only(copy.try_clone()?)?,
            password: self.password.clone(),
            limits: self.limits.clone(),
            queue: Mutex::default(),
            work: Condvar::new(),
            texts: Mutex::default(),
            edits: Mutex::default(),
        };
        let (mut helper, info) = copy.connect(cancel)?;
        if info.pages != pages {
            return Err(Error::NotPdf);
        }
        // Adobe's programs would show the form in XML, where nothing is filled in
        if !filled.is_empty() && info.form != Form::Fields {
            return Err(Error::NotInCopy("the form".into()));
        }
        for wanted in filled.chunk_by(|a, b| a.0 == b.0) {
            let id = helper.next_id();
            let request = Request::Fields { page: wanted[0].0 };
            let answer = helper.ask(id, &request, self.limits.page, cancel);
            let fields = match answer.map_err(Error::Stopped)? {
                Ok(response) => take_fields(response).ok_or(Error::Stopped(Stop::Crashed))?,
                Err(fault) => return Err(self.error(fault)),
            };
            for (_, field) in wanted {
                let same = |f: &Field| (f.id, &f.name, &f.kind) == (field.id, &field.name, &field.kind);
                if !fields.iter().any(same) {
                    return Err(Error::NotInCopy(field.title().into()));
                }
            }
        }
        Ok(())
    }

    fn work(&self, slot: &mut Option<Helper>, job: &Job) -> Result<Output, Error> {
        let key = job.key();
        loop {
            if job.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            {
                let queue = lock(&self.queue);
                let failed = queue
                    .failures
                    .get(&key)
                    .filter(|(times, _)| *times >= TRIES)
                    .map(|(_, s)| *s);
                if let Some(stop) = failed.or((queue.in_a_row >= GIVE_UP).then_some(Stop::Crashed)) {
                    return Err(Error::Stopped(stop));
                }
            }
            let helper = match slot {
                Some(helper) => helper,
                None => {
                    let connected = self.connect(&job.cancel);
                    if connected.is_err() && !job.cancel.is_cancelled() {
                        let mut queue = lock(&self.queue);
                        queue.in_a_row = queue.in_a_row.saturating_add(1);
                    }
                    slot.insert(connected?.0)
                }
            };
            if self.fill_in(helper, &job.cancel).is_err() {
                *slot = None;
                continue;
            }
            let used = helper.served > 0;
            let id = helper.next_id();
            if !job.cancel.start(helper.sender(), id) {
                return Err(Error::Cancelled);
            }
            let answer = if job.bytes > 0 {
                helper
                    .draw(id, &job.request, job.bytes, self.limits.page, &job.cancel)
                    .map(|r| r.map(Output::Pixels))
            } else {
                helper
                    .ask(id, &job.request, self.limits.page, &job.cancel)
                    .map(|r| r.map(Output::Response))
            };
            job.cancel.finish();
            let mut queue = lock(&self.queue);
            match answer {
                Ok(result) => {
                    queue.failures.remove(&key);
                    queue.in_a_row = 0;
                    return result.map_err(|fault| self.error(fault));
                }
                Err(stop) => {
                    drop(queue);
                    *slot = None;
                    if stop == Stop::TooSlow && job.cancel.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    // earlier pages may have used up its memory, so a new one gets the same page
                    if used && stop == Stop::Crashed {
                        continue;
                    }
                    let mut queue = lock(&self.queue);
                    let failure = queue.failures.entry(key).or_insert((0, stop));
                    *failure = (failure.0.saturating_add(1), stop);
                    queue.in_a_row = queue.in_a_row.saturating_add(1);
                    tracing::warn!("page {} ({:?}): {stop}", key.1 + 1, key.0);
                    return Err(Error::Stopped(stop));
                }
            }
        }
    }

    fn keep_text(&self, page: u32, kept: &Kept) {
        let mut texts = lock(&self.texts);
        if texts.bytes + kept.text.len() <= MAX_KEPT_TEXT && !texts.pages.contains_key(&page) {
            texts.bytes += kept.text.len();
            texts.pages.insert(page, kept.clone());
        }
    }
}

/// The same file, open for nothing but reading. A descriptor takes its rights with it into the
/// helper's sandbox, and shared memory over a writable one changes the file without any call
/// that writes.
fn read_only(file: File) -> Result<File, Error> {
    let path = format!("/proc/self/fd/{}", file.as_raw_fd());
    let opened = File::options()
        .read(true)
        .custom_flags(NONBLOCK_NOCTTY)
        .open(path);
    match opened {
        Ok(opened) => Ok(opened),
        // a file that only its opener may open is still fine when it was opened for reading
        Err(e) => match rustix::fs::fcntl_getfl(&file) {
            Ok(flags) if flags & OFlags::ACCMODE == OFlags::RDONLY => Ok(file),
            _ => Err(e.into()),
        },
    }
}

/// `O_NONBLOCK | O_NOCTTY`
const NONBLOCK_NOCTTY: i32 = (OFlags::NONBLOCK.bits() | OFlags::NOCTTY.bits()) as i32;

fn sane_info(info: Info) -> Info {
    let line = |text: Option<String>| text.map(|t| one_line(&t, 1000)).filter(|t| !t.is_empty());
    Info {
        pages: info.pages.min(MAX_PAGES),
        title: line(info.title),
        author: line(info.author),
        subject: line(info.subject),
        keywords: line(info.keywords),
        creator: line(info.creator),
        producer: line(info.producer),
        created: line(info.created),
        modified: line(info.modified),
        ..info
    }
}

fn sane_size(info: PageInfo) -> PageInfo {
    let (w, h) = (info.width, info.height);
    let ok = |side: f32| side.is_finite() && side > 0.0;
    let (width, height) = if ok(w) && ok(h) {
        (w.clamp(1.0, MAX_SIDE), h.clamp(1.0, MAX_SIDE))
    } else {
        (612.0, 792.0)
    };
    PageInfo {
        width,
        height,
        label: info.label.map(|l| one_line(&l, 40)).filter(|l| !l.is_empty()),
    }
}

fn sane_link(link: Link, pages: u32) -> Option<Link> {
    let rects: Vec<Rect> = link.rects.into_iter().take(1000).filter_map(shown).collect();
    (!rects.is_empty()).then(|| Link {
        rects,
        target: link.target.sane(pages),
    })
}

fn shown(rect: Rect) -> Option<Rect> {
    Some(rect.sane()).filter(|r| !r.is_empty())
}

/// A running search: a [`Stream`] of pages, or an [`Iterator`] for a thread that may block.
/// Dropping it stops it.
pub struct Search {
    doc: Document,
    query: Option<Arc<Query>>,
    order: std::iter::Chain<Range<u32>, Range<u32>>,
    ahead: VecDeque<(u32, Fetch)>,
}

enum Fetch {
    Kept(Kept),
    Asked(Reply<Arc<PageText>>),
}

impl Search {
    fn look_ahead(&mut self) {
        while self.ahead.len() < SEARCH_AHEAD {
            let Some(page) = self.order.next() else { return };
            let kept = lock(&self.doc.0.shared.texts).pages.get(&page).cloned();
            let fetch = match kept {
                Some(kept) => Fetch::Kept(kept),
                None => Fetch::Asked(self.doc.text(page, Priority::Idle)),
            };
            self.ahead.push_back((page, fetch));
        }
    }

    fn found(&self, page: u32, text: Result<Kept, Error>) -> PageMatches {
        match (text, &self.query) {
            (Ok(kept), Some(query)) => PageMatches {
                page,
                matches: query.find(&kept.text),
                searched: kept.searched,
            },
            (Err(e), _) => PageMatches {
                page,
                matches: vec![],
                searched: Searched::Failed(e),
            },
            (Ok(kept), None) => PageMatches {
                page,
                matches: vec![],
                searched: kept.searched,
            },
        }
    }

    fn keep(&self, page: u32, text: Result<Arc<PageText>, Error>) -> Result<Kept, Error> {
        let text = text?;
        let searched = match (text.is_empty(), text.is_cut()) {
            (true, _) => Searched::NoText,
            (false, true) => Searched::Partly,
            (false, false) => Searched::Yes,
        };
        let kept = Kept {
            text: text.plain().into(),
            searched,
        };
        self.doc.0.shared.keep_text(page, &kept);
        Ok(kept)
    }
}

impl Iterator for Search {
    type Item = PageMatches;

    fn next(&mut self) -> Option<PageMatches> {
        self.look_ahead();
        let (page, fetch) = self.ahead.pop_front()?;
        let text = match fetch {
            Fetch::Kept(kept) => Ok(kept),
            Fetch::Asked(reply) => self.keep(page, reply.wait()),
        };
        Some(self.found(page, text))
    }
}

impl Stream for Search {
    type Item = PageMatches;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<PageMatches>> {
        self.look_ahead();
        let Some((page, fetch)) = self.ahead.front_mut() else {
            return Poll::Ready(None);
        };
        let page = *page;
        let text = match fetch {
            Fetch::Kept(kept) => Ok(kept.clone()),
            Fetch::Asked(reply) => match std::future::Future::poll(Pin::new(reply), cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(text) => self.keep(page, text),
            },
        };
        self.ahead.pop_front();
        Poll::Ready(Some(self.found(page, text)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_facts_from_the_file_are_bounded() {
        let size = |width, height| {
            let s = sane_size(PageInfo {
                width,
                height,
                label: Some("\u{202e}iv\n".into()),
            });
            assert_eq!(s.label.as_deref(), Some("iv"));
            (s.width, s.height)
        };
        assert_eq!(size(100.0, 200.0), (100.0, 200.0));
        assert_eq!(size(1e9, 0.001), (MAX_SIDE, 1.0));
        assert_eq!(size(f32::NAN, 5.0), (612.0, 792.0));
        assert_eq!(size(-5.0, 5.0), (612.0, 792.0));
        let info = sane_info(Info {
            pages: u32::MAX,
            title: Some("\u{0} \n".into()),
            ..Info::default()
        });
        assert_eq!((info.pages, info.title), (MAX_PAGES, None));
    }

    #[test]
    fn what_is_not_a_file_is_refused_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("pipe.pdf");
        rustix::fs::mkfifoat(
            rustix::fs::CWD,
            &pipe,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        )
        .unwrap();
        for path in [pipe, dir.path().into(), "/dev/zero".into()] {
            let result = Document::open(Source::Path(path.clone()), Options::default()).wait();
            assert_eq!(result.unwrap_err(), Error::NotAFile, "{path:?}");
        }
        let missing = Document::open(Source::Path(dir.path().join("no.pdf")), Options::default()).wait();
        assert!(matches!(
            missing.unwrap_err(),
            Error::Io {
                kind: std::io::ErrorKind::NotFound,
                ..
            }
        ));
    }
}
