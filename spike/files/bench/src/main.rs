//! F0 measurements for Satchel: streaming listing, inotify on a big folder, in-process mime.
//!
//!   f0-bench list  <dir>            stream a folder's entries in batches, then sort them naturally
//!   f0-bench watch <dir> [n]        watch a folder (inotify) and time n creates seen by the watcher
//!   f0-bench mime  <dir> [--file]   shared-mime-info in process, optionally against `file`
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("list") => list(Path::new(&args[2])),
        Some("watch") => watch(Path::new(&args[2]), args.get(3).map_or(Ok(20), |s| s.parse())?),
        Some("one") => {
            let db = xdg_mime::SharedMimeInfo::new();
            let p = Path::new(&args[2]);
            let n = p.file_name().unwrap().to_string_lossy();
            let mut g = db.guess_mime_type();
            g.path(p);
            let data = fs::read(p)?;
            println!("name {:?} data {:?} guess {:?}", db.get_mime_types_from_file_name(&n), db.get_mime_type_for_data(&data[..data.len().min(4096)]), g.guess().mime_type());
            Ok(())
        }
        Some("mime") => mime(Path::new(&args[2]), args.iter().any(|a| a == "--file")),
        _ => bail!("usage: f0-bench list|watch|mime <dir>"),
    }
}

struct Entry {
    name: OsString,
    is_dir: bool,
    #[allow(dead_code)]
    size: u64,
}

/// What Satchel's engine would do: one thread reads the folder and lstats each entry, sending
/// batches; the UI draws the first batch while the rest streams in.
fn list(dir: &Path) -> Result<()> {
    const BATCH: usize = 512;
    let t0 = Instant::now();
    let (tx, rx) = mpsc::channel::<Vec<Entry>>();
    let d = dir.to_owned();
    let reader = std::thread::spawn(move || -> Result<()> {
        let mut batch = Vec::with_capacity(BATCH);
        for e in fs::read_dir(&d)? {
            let e = e?;
            // DirEntry::metadata is an fstatat on the open folder, no path walk per entry.
            let md = e.metadata()?;
            batch.push(Entry { name: e.file_name(), is_dir: md.is_dir(), size: md.len() });
            if batch.len() == BATCH {
                tx.send(std::mem::replace(&mut batch, Vec::with_capacity(BATCH))).ok();
            }
        }
        if !batch.is_empty() {
            tx.send(batch).ok();
        }
        Ok(())
    });
    let mut all: Vec<Entry> = Vec::new();
    let mut first = None;
    for b in rx {
        first.get_or_insert_with(|| t0.elapsed());
        all.extend(b);
    }
    reader.join().unwrap()?;
    let listed = t0.elapsed();
    let t1 = Instant::now();
    all.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| natord::compare(&a.name.to_string_lossy(), &b.name.to_string_lossy()))
    });
    let sorted = t1.elapsed();
    println!(
        "list {}: {} entries, first batch of {BATCH} {:.1} ms, all {:.1} ms, natural sort (folders first) {:.1} ms",
        dir.display(),
        all.len(),
        ms(first.unwrap_or_default()),
        ms(listed),
        ms(sorted)
    );
    Ok(())
}

/// inotify through `notify` on one folder (Satchel watches the folders on screen, not trees).
fn watch(dir: &Path, n: usize) -> Result<()> {
    use notify::{Event, RecursiveMode, Watcher};
    let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
    let t0 = Instant::now();
    let mut w = notify::recommended_watcher(tx)?;
    w.watch(dir, RecursiveMode::NonRecursive)?;
    let setup = t0.elapsed();
    let mut lat = Vec::new();
    for i in 0..n {
        let p = dir.join(format!(".f0-watch-{i}"));
        // F0_WRITE_DIR: create the file through another path to the same folder (the server
        // side of a network mount), to see whether the watch on the mount notices
        let write_at = std::env::var_os("F0_WRITE_DIR").map(|d| PathBuf::from(d).join(format!(".f0-watch-{i}")));
        let t = Instant::now();
        fs::write(write_at.as_ref().unwrap_or(&p), b"x")?;
        loop {
            let Ok(ev) = rx.recv_timeout(Duration::from_secs(3)) else {
                println!("watch {}: no event within 3 s of a create", dir.display());
                if let Some(w) = &write_at { fs::remove_file(w)?; }
                return Ok(());
            };
            let ev = ev?;
            if ev.paths.iter().any(|q| q == &p) {
                lat.push(t.elapsed());
                break;
            }
        }
        fs::remove_file(write_at.as_ref().unwrap_or(&p))?;
        // drain the remove
        while rx.recv_timeout(Duration::from_millis(5)).is_ok() {}
    }
    lat.sort();
    println!(
        "watch {}: setup {:.2} ms, create seen after median {:.3} ms, max {:.3} ms ({n} creates)",
        dir.display(),
        ms(setup),
        ms(lat[lat.len() / 2]),
        ms(*lat.last().unwrap())
    );
    Ok(())
}

fn files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)?.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    v.sort();
    Ok(v)
}

/// The shared-mime-info database read in process (globs first, magic when the name doesn't
/// decide), against `file --mime-type`, one process per file and one batched run.
fn mime(dir: &Path, with_file: bool) -> Result<()> {
    let paths = files(dir)?;
    let t0 = Instant::now();
    let db = xdg_mime::SharedMimeInfo::new();
    let load = t0.elapsed();

    // Names only: what a listing does for every row.
    let t1 = Instant::now();
    let by_name: Vec<Option<String>> = paths
        .iter()
        .map(|p| {
            let n = p.file_name().unwrap().to_string_lossy();
            db.get_mime_types_from_file_name(&n).first().map(|m| m.essence_str().to_owned())
        })
        .collect();
    let names = t1.elapsed();
    let undecided = by_name.iter().filter(|m| m.is_none()).count();

    // Full guess: name, then magic on the first bytes (what the hovered file and ambiguous names get).
    let t2 = Instant::now();
    let full: Vec<String> = paths
        .iter()
        .map(|p| {
            let mut g = db.guess_mime_type();
            g.path(p);
            g.guess().mime_type().essence_str().to_owned()
        })
        .collect();
    let guessed = t2.elapsed();
    println!(
        "mime {}: {} files, database load {:.1} ms, names only {:.1} ms ({undecided} undecided by name), name+magic {:.1} ms",
        dir.display(),
        paths.len(),
        ms(load),
        ms(names),
        ms(guessed)
    );

    if !with_file {
        return Ok(());
    }
    // `file`, one process per file: what shelling out per row would cost.
    let t3 = Instant::now();
    if std::env::var_os("F0_NO_PER_FILE").is_none() {
        for p in &paths {
            Command::new("file").args(["--mime-type", "-b"]).arg(p).output()?;
        }
    }
    let per_file = t3.elapsed();
    // `file`, one batched run, for the agreement check.
    let list = std::env::temp_dir().join("f0-mime-list");
    fs::write(&list, paths.iter().map(|p| p.to_string_lossy() + "\n").collect::<String>())?;
    let t4 = Instant::now();
    let out = Command::new("file").args(["--mime-type", "-b", "-f"]).arg(&list).output()?;
    let batched = t4.elapsed();
    let theirs: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(str::to_owned).collect();
    let mut agree = 0;
    let mut finer = 0;
    let mut finer_pairs: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut pairs: BTreeMap<(String, String), usize> = BTreeMap::new();
    for (ours, theirs) in full.iter().zip(&theirs) {
        if ours == theirs {
            agree += 1;
        } else if db.mime_type_subclass(&parse(ours), &parse(theirs))
            || db.unalias_mime_type(&parse(theirs)).is_some_and(|t| t.essence_str() == ours)
        {
            finer += 1;
            *finer_pairs.entry((ours.clone(), theirs.clone())).or_default() += 1;
        } else if false {
            agree += 1;
        } else {
            *pairs.entry((ours.clone(), theirs.clone())).or_default() += 1;
        }
    }
    println!(
        "file: per-file processes {:.0} ms, one batched run {:.0} ms; same type {agree}/{}, ours a subclass or alias of file's {finer}, different {}",
        ms(per_file),
        ms(batched),
        full.len(),
        full.len() - agree - finer,
    );
    let mut fp: Vec<_> = finer_pairs.into_iter().collect();
    fp.sort_by(|a, b| b.1.cmp(&a.1));
    println!(" finer (ours is a subclass of file's):");
    for ((ours, theirs), n) in fp.iter().take(8) {
        println!("  {n:5}  ours {ours:40} file {theirs}");
    }
    println!(" different:");
    let mut pairs: Vec<_> = pairs.into_iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1));
    for ((ours, theirs), n) in pairs.iter().take(15) {
        println!("  {n:5}  ours {ours:40} file {theirs}");
    }
    Ok(())
}

fn parse(s: &str) -> mime::Mime {
    s.parse().unwrap_or(mime::APPLICATION_OCTET_STREAM)
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}
