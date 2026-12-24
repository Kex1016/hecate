//! Runs the engine over folders of PDF files and prints what doesn't work and how long it takes.
//!
//!     cargo run --release -p hecate-lectern-helper --example check-set -- [--damage N] FOLDER...
//!
//! It reads the first, middle and last page of each file in every way the engine offers, with
//! the helper next to it or in `$HECATE_LECTERN_HELPER`. With `--damage N` it reads N damaged
//! copies of the files instead: the same ones each time for the same `$SEED`.
//!
//! Each file is filled in where it can be, saved with a highlight, and the copy is read back.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hecate_lectern_engine::{
    Document, Error, Field, FieldKind, Fill, Form, Highlight, Image, Options, Priority, Rect, RenderRequest,
    Rotation, Source,
};

/// What a person waits for: the plan's budgets are 200 ms for the first page and 100 ms for a
/// sharp one.
const SCALE: f32 = 2.0;

#[derive(Default)]
struct Found {
    /// How each file or request ended, and one file it happened with.
    ends: BTreeMap<String, (usize, String)>,
    first_page: Vec<(Duration, String)>,
    /// The same for files of 200 pages and more.
    book: Vec<Duration>,
    page: Vec<Duration>,
    text: Vec<Duration>,
    save: Vec<Duration>,
    slowest: Duration,
    /// The most address space and the most memory a helper used, in MiB.
    space: u64,
    memory: u64,
}

impl Found {
    fn end(&mut self, what: String, file: &str) {
        let end = self.ends.entry(what).or_insert_with(|| (0, file.into()));
        end.0 += 1;
    }
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let damage: Option<usize> = (args.first().map(String::as_str) == Some("--damage")).then(|| {
        args.remove(0);
        args.remove(0).parse().expect("--damage takes a number")
    });
    let mut files: Vec<PathBuf> = Vec::new();
    for folder in &args {
        let entries = std::fs::read_dir(folder).expect("read the folder");
        files.extend(entries.map(|e| e.expect("read the folder").path()));
    }
    files.retain(|f| f.extension().is_some_and(|e| e == "pdf"));
    files.sort();
    assert!(!files.is_empty(), "no PDF files");
    let files = Arc::new(files);
    let found = Arc::new(Mutex::new(Found::default()));
    let next = Arc::new(AtomicUsize::new(0));
    let total = damage.unwrap_or(files.len());
    // times are only worth something one file at a time
    let threads = if damage.is_some() {
        std::thread::available_parallelism().map_or(2, |n| n.get())
    } else {
        1
    };
    let started = Instant::now();
    let workers: Vec<_> = (0..threads)
        .map(|_| {
            let (files, found, next) = (files.clone(), found.clone(), next.clone());
            std::thread::spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= total {
                        return;
                    }
                    let path = &files[i % files.len()];
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    match damage {
                        Some(_) => check(
                            Source::File(damaged(path, i)),
                            &format!("#{i} {name}"),
                            &found,
                            damage,
                        ),
                        None => check(Source::Path(path.clone()), &name, &found, damage),
                    }
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().expect("a check panicked");
    }
    let mut found = found.lock().expect("the workers are done");
    println!("{total} files in {:.0?}", started.elapsed());
    for (what, (count, example)) in &found.ends {
        println!("{count:6}  {what}  (such as {example})");
    }
    found.first_page.sort();
    let over: Vec<_> = found
        .first_page
        .iter()
        .filter(|(t, _)| *t > Duration::from_millis(200))
        .map(|(t, f)| format!("{f} {t:.0?}"))
        .collect();
    let first: Vec<Duration> = found.first_page.iter().map(|(t, _)| *t).collect();
    summary("first page", first);
    summary("of a book", found.book.clone());
    summary("another page", found.page.clone());
    summary("text", found.text.clone());
    summary("a copy", found.save.clone());
    println!(
        "a helper used at most {} MiB, {} MiB of address space",
        found.memory, found.space
    );
    println!(
        "slowest request {:.1?}\nfirst page over 200 ms: {}: {}",
        found.slowest,
        over.len(),
        over.join(", ")
    );
}

fn summary(what: &str, mut times: Vec<Duration>) {
    times.sort();
    if let Some(last) = times.len().checked_sub(1) {
        let at = |part: usize| times[last * part / 100];
        println!(
            "{what:>12}: median {:.1?}, p90 {:.1?}, p99 {:.1?}, most {:.1?}",
            at(50),
            at(90),
            at(99),
            at(100)
        );
    }
}

fn check(source: Source, name: &str, found: &Mutex<Found>, damage: Option<usize>) {
    let note = |what: &str, error: &Error| {
        let stopped = matches!(error, Error::Stopped(_));
        if stopped && damage.is_some() {
            eprintln!("{name}: {what}: {error}");
        }
        found.lock().unwrap().end(format!("{what}: {error}"), name);
    };
    let timed = |started: Instant| {
        let took = started.elapsed();
        let mut found = found.lock().unwrap();
        found.slowest = found.slowest.max(took);
        took
    };
    let mut options = Options::default();
    if damage.is_some() {
        // a damaged file that is slow is one line in the result, not a minute
        options.limits.page = Duration::from_secs(5);
        options.limits.open = Duration::from_secs(5);
    }
    let started = Instant::now();
    let opened = Document::open(source, options.clone()).wait();
    let doc = match opened {
        Ok(doc) => doc,
        Err(e) => {
            timed(started);
            return note("open", &e);
        }
    };
    found.lock().unwrap().end("opened".into(), name);
    let last = doc.page_count() - 1;
    let mut pages = vec![0, last / 2, last];
    pages.dedup();
    for (i, page) in pages.into_iter().enumerate() {
        let size = match doc.sizes(page..page + 1).wait() {
            Ok(sizes) => sizes[0].pixels(SCALE, Rotation::None),
            Err(e) => return note("size", &e),
        };
        let drawing = Instant::now();
        match doc.render(RenderRequest::new(page, size), Priority::Now).wait() {
            Ok(image) => {
                check_image(&image, name);
                let took = timed(drawing);
                let mut found = found.lock().unwrap();
                if i == 0 {
                    if last >= 199 {
                        found.book.push(started.elapsed());
                    }
                    found
                        .first_page
                        .push((started.elapsed(), format!("{name} ({} pages)", last + 1)));
                } else {
                    found.page.push(took);
                }
            }
            Err(e) => note("draw", &e),
        }
        let reading = Instant::now();
        match doc.text(page, Priority::Now).wait() {
            Ok(text) => {
                let took = timed(reading);
                found.lock().unwrap().text.push(took);
                // must hold for any text
                let all = text.rects(0..text.len());
                for r in all {
                    text.position_at(r.left, r.top)
                        .expect("a text with boxes has positions");
                }
            }
            Err(e) => note("text", &e),
        }
        if let Err(e) = doc.items(page, Priority::Now).wait() {
            note("links", &e);
        }
    }
    if let Err(e) = doc.outline().wait() {
        note("contents", &e);
    }
    save(&doc, options, name, found, &note);
    let (space, memory) = (used("VmPeak:"), used("VmHWM:"));
    let mut found = found.lock().unwrap();
    found.space = found.space.max(space);
    found.memory = found.memory.max(memory);
}

/// Fills in one field of each kind on the first page that has any, saves a copy with a highlight
/// and looks for both in it.
fn save(doc: &Document, options: Options, name: &str, found: &Mutex<Found>, note: &dyn Fn(&str, &Error)) {
    let mut filled: Option<(u32, Vec<Field>)> = None;
    for page in 0..doc.page_count().min(5) {
        let fields = match doc.fields(page, Priority::Now).wait() {
            Ok(fields) => fields,
            Err(e) => return note("fields", &e),
        };
        let mut kinds = Vec::new();
        for field in fields.iter().filter(|f| f.is_open()) {
            let (kind, fill) = match &field.kind {
                FieldKind::Text { .. } => (0, Fill::Text("12".into())),
                FieldKind::Check { .. } => (1, Fill::On(true)),
                FieldKind::Radio { .. } => (2, Fill::On(true)),
                FieldKind::Choice { options, .. } if !options.is_empty() => (3, Fill::Chosen(vec![0])),
                FieldKind::List { options, .. } if !options.is_empty() => (4, Fill::Chosen(vec![0])),
                _ => continue,
            };
            if kinds.contains(&kind) {
                continue;
            }
            kinds.push(kind);
            match doc.fill(page, field.id, fill).wait() {
                Ok(now) => filled = Some((page, now)),
                Err(e) => note("fill", &e),
            }
        }
        if filled.is_some() {
            break;
        }
    }
    let mark = Highlight {
        page: 0,
        rects: vec![Rect::new(20., 20., 120., 40.)],
        colour: [246, 193, 119],
        note: "a note".into(),
    };
    let copy = tempfile::tempfile().expect("a temporary file");
    let started = Instant::now();
    let saved = doc.save(vec![mark], copy.try_clone().expect("the same file"));
    if let Err(e) = saved.wait() {
        return note("save", &e);
    }
    found.lock().unwrap().save.push(started.elapsed());
    let again = match Document::open(Source::File(copy), options).wait() {
        Ok(again) => again,
        Err(e) => return note("open the copy", &e),
    };
    let end = |what: &str| found.lock().unwrap().end(what.into(), name);
    if again.page_count() != doc.page_count() {
        return end("a copy with other pages");
    }
    let Some((page, fields)) = filled else {
        return end("saved");
    };
    if again.info().form != Form::Fields {
        return end("a copy with its form in XML too");
    }
    match again.fields(page, Priority::Now).wait() {
        Ok(now) if now == fields => end("saved with its form"),
        Ok(_) => end("a copy with other fields"),
        Err(e) => note("fields of the copy", &e),
    }
}

/// What `/proc` says about the helpers, when files are read one at a time.
fn used(what: &str) -> u64 {
    let children = std::fs::read_dir("/proc/self/task")
        .into_iter()
        .flatten()
        .flatten();
    let children = children.filter_map(|t| std::fs::read_to_string(t.path().join("children")).ok());
    let status = children.flat_map(|c| {
        c.split_whitespace()
            .filter_map(|pid| std::fs::read_to_string(format!("/proc/{pid}/status")).ok())
            .collect::<Vec<_>>()
    });
    let number = |s: String| {
        s.lines()
            .find_map(|l| l.strip_prefix(what)?.split_whitespace().next()?.parse().ok())
    };
    status.filter_map(number).max().unwrap_or(0) / 1024
}

fn check_image(image: &Image, name: &str) {
    let clear = image
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] != 255)
        .count();
    assert_eq!(clear, 0, "{name}: the picture has see-through pixels");
}

/// A copy with some of its bytes changed, cut out or doubled.
fn damaged(path: &Path, number: usize) -> std::fs::File {
    let seed: u64 = std::env::var("SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let mut state = (seed << 32 | number as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut random = |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 16) as usize % below.max(1)
    };
    let mut data = std::fs::read(path).expect("read the file");
    for _ in 0..1 + random(40) {
        if data.is_empty() {
            break;
        }
        let at = random(data.len());
        let end = (at + 1 + random(200)).min(data.len());
        match random(10) {
            0 => drop(data.drain(at..end)),
            1 => {
                let piece = data[at..end].to_vec();
                data.splice(at..at, piece);
            }
            // numbers are lengths, offsets and counts
            2..=5 => {
                if let Some(digit) = (at..data.len().min(at + 4000)).find(|i| data[*i].is_ascii_digit()) {
                    data[digit] = b'0' + random(10) as u8;
                }
            }
            _ => data[at] = random(256) as u8,
        }
    }
    let mut file = tempfile::tempfile().expect("a temporary file");
    file.write_all(&data).expect("write the copy");
    file
}
