//! The archive explorer's tests. Archives are built here with libarchive's writer, which
//! writes any name it's given, so the hostile ones (zip-slip, links out, devices, bombs) are
//! real archives, not mocks. `testdata/` holds what libarchive can't write: encrypted 7z (made
//! with 7-Zip), an iso and a deb.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::ffi::{self, NewEntry, WriteFormat, Writer, filter};
use super::*;
use crate::core::ops::{Choice, Conflict, Resolution};
use crate::core::tasks::{Finished, Job, Scheduler, TaskEvent};
use crate::core::vfs::{Backend, Cancel, ErrorKind, Kind, Loc};

fn testdata(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/core/archive/testdata")
        .join(name)
}

/// One entry of a hand-built archive.
#[derive(Clone)]
struct E {
    path: Vec<u8>,
    kind: u32,
    perm: u32,
    data: Vec<u8>,
    link: Option<Vec<u8>>,
    hard: Option<Vec<u8>>,
}

fn file(path: &str, data: &[u8]) -> E {
    E {
        path: path.as_bytes().to_vec(),
        kind: ffi::AE_IFREG,
        perm: 0o644,
        data: data.to_vec(),
        link: None,
        hard: None,
    }
}

fn dir(path: &str) -> E {
    E {
        kind: ffi::AE_IFDIR,
        perm: 0o755,
        ..file(path, b"")
    }
}

fn link(path: &str, target: &str) -> E {
    E {
        kind: ffi::AE_IFLNK,
        perm: 0o777,
        link: Some(target.as_bytes().to_vec()),
        ..file(path, b"")
    }
}

fn hard(path: &str, target: &str) -> E {
    E {
        hard: Some(target.as_bytes().to_vec()),
        ..file(path, b"")
    }
}

fn build(out: &Path, fmt: WriteFormat, filt: i32, password: Option<&str>, entries: &[E]) {
    build_with(out, fmt, filt, vec![], password, entries)
}

fn build_with(
    out: &Path,
    fmt: WriteFormat,
    filt: i32,
    mut options: Vec<String>,
    password: Option<&str>,
    entries: &[E],
) {
    if password.is_some() {
        options.push("zip:encryption=aes256".to_owned());
    }
    let mut w = Writer::new(fmt, &[filt], &options, password).unwrap();
    w.open(fs::File::create(out).unwrap()).unwrap();
    for e in entries {
        w.header(&NewEntry {
            path: OsStr::from_bytes(&e.path),
            filetype: e.kind,
            perm: e.perm,
            size: e.data.len() as u64,
            uid: 0,
            gid: 0,
            mtime: (1_700_000_000, 0),
            symlink: e.link.as_deref().map(OsStr::from_bytes),
            hardlink: e.hard.as_deref().map(OsStr::from_bytes),
        })
        .unwrap();
        w.data(&e.data).unwrap();
        w.finish_entry().unwrap();
    }
    w.close().unwrap();
}

/// Every header's raw name, to check the fixtures really carry what they should.
fn raw_names(path: &Path) -> Vec<OsString> {
    let mut r = ffi::Reader::open(fs::File::open(path).unwrap(), &[]).unwrap();
    let mut v = vec![];
    while let Some(h) = r.next().unwrap() {
        v.push(h.path);
    }
    v
}

fn backend(tmp: &Path) -> Arc<Archives> {
    Archives::with_spool_dir(tmp.join("spool"))
}

fn list(a: &Archives, dir: Loc) -> Result<BTreeMap<OsString, Entry>> {
    let mut out = BTreeMap::new();
    a.list(&dir, &Cancel::new(), &mut |b| {
        for e in b {
            out.insert(e.name.clone(), e);
        }
        true
    })?;
    Ok(out)
}

fn inside(archive: &Path, inner: &str) -> Loc {
    Loc::Archive {
        archive: Box::new(Loc::Local(archive.to_path_buf())),
        inner: inner.into(),
    }
}

fn read_all(a: &Archives, loc: &Loc) -> Result<Vec<u8>> {
    let mut r = a.read(loc)?;
    let mut v = vec![];
    r.read_to_end(&mut v)
        .map_err(|e| match e.into_inner().map(|i| i.downcast::<Error>()) {
            Some(Ok(e)) => *e,
            other => Error::Other(format!("{other:?}")),
        })?;
    Ok(v)
}

/// A snapshot of a tree: path → what it is (file bytes, link target, folder).
fn snapshot(root: &Path) -> BTreeMap<PathBuf, String> {
    fn walk(root: &Path, p: &Path, out: &mut BTreeMap<PathBuf, String>) {
        let Ok(rd) = fs::read_dir(p) else { return };
        for e in rd.flatten() {
            let path = e.path();
            let rel = path.strip_prefix(root).unwrap().to_path_buf();
            let m = fs::symlink_metadata(&path).unwrap();
            if m.file_type().is_symlink() {
                out.insert(rel, format!("-> {}", fs::read_link(&path).unwrap().display()));
            } else if m.is_dir() {
                out.insert(rel, "dir".into());
                walk(root, &path, out);
            } else if m.is_file() {
                // a fuzzed mode can leave a file unreadable for anyone but root
                let what = match fs::read(&path) {
                    Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                    Err(e) => format!("unreadable: {e}"),
                };
                out.insert(rel, what);
            } else {
                out.insert(rel, "special".into());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// Runs a custom job on a scheduler; `answer` answers conflicts (and may act first).
fn run(
    job: Box<dyn crate::core::tasks::CustomJob>,
    answer: impl Fn(&Conflict) -> Resolution + Send + Sync + 'static,
) -> Finished {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let answer = Arc::new(answer);
    let s = Scheduler::new(1, move |ev| match ev {
        TaskEvent::Ask { conflict, reply, .. } => reply.send(answer(&conflict)),
        TaskEvent::Finished(f) => {
            let _ = tx.lock().unwrap().send(f);
        }
        _ => {}
    });
    s.submit(Job::Custom(job));
    let f = rx
        .recv_timeout(Duration::from_secs(60))
        .expect("the job finished");
    s.shutdown();
    *f
}

fn never(_: &Conflict) -> Resolution {
    panic!("no conflict expected")
}

fn problems(f: &Finished) -> Vec<Problem> {
    f.failed
        .iter()
        .chain(f.fatal.as_ref())
        .filter_map(problem)
        .collect()
}

const ALL_WRITABLE: &[(&str, WriteFormat, i32)] = &[
    ("t.zip", WriteFormat::Zip, filter::NONE),
    ("t.tar", WriteFormat::Tar, filter::NONE),
    ("t.tar.gz", WriteFormat::Tar, filter::GZIP),
    ("t.tar.xz", WriteFormat::Tar, filter::XZ),
    ("t.tar.zst", WriteFormat::Tar, filter::ZSTD),
    ("t.tar.bz2", WriteFormat::Tar, filter::BZIP2),
    ("t.tar.lz4", WriteFormat::Tar, filter::LZ4),
    ("t.7z", WriteFormat::SevenZip, filter::NONE),
    ("t.cpio", WriteFormat::Cpio, filter::NONE),
];

/// A source tree with the awkward cases: UTF-8 and non-UTF-8 names, an empty folder, a
/// relative symlink, an executable and a bigger file.
fn source_tree(root: &Path) -> PathBuf {
    let src = root.join("src/project");
    fs::create_dir_all(src.join("empty")).unwrap();
    fs::create_dir_all(src.join("héllo/日本")).unwrap();
    fs::write(src.join("héllo/日本/notes.txt"), "konnichiwa").unwrap();
    fs::write(src.join(OsStr::from_bytes(b"caf\xe9.txt")), "latin-1 name").unwrap();
    fs::write(src.join("run.sh"), "#!/bin/sh\n").unwrap();
    fs::set_permissions(src.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    let big: Vec<u8> = (0..700_000u32).map(|i| (i * 7 % 251) as u8).collect();
    fs::write(src.join("big.bin"), &big).unwrap();
    symlink("héllo/日本/notes.txt", src.join("notes-link")).unwrap();
    src
}

#[test]
fn compress_list_read_and_extract_every_writable_format() {
    let tmp = tempfile::tempdir().unwrap();
    let src = source_tree(tmp.path());
    let a = backend(tmp.path());
    for (name, _, _) in ALL_WRITABLE {
        let archive = tmp.path().join(name);
        let f = run(
            Box::new(Compress::new(
                vec![src.clone()],
                archive.clone(),
                CompressOpts::default(),
            )),
            never,
        );
        let seven = *name == "t.7z";
        assert!(f.fatal.is_none(), "{name}: {:?}", f.fatal);
        if seven {
            // 7z keeps UTF-8 names only: that one file is reported, not mangled
            assert_eq!(problems(&f), vec![Problem::NameNotStorable], "{name}");
        } else {
            assert!(f.failed.is_empty(), "{name}: {:?}", f.failed);
        }
        assert!(f.undo_step.is_some(), "{name}: compress is undoable");
        assert_eq!(f.info.bytes_total, 700_032, "{name}: the bytes, not the files");
        assert_eq!(f.info.files_total, 9, "{name}");

        // browsing
        let top = list(&a, inside(&archive, "")).unwrap();
        assert_eq!(
            top.keys().collect::<Vec<_>>(),
            vec![OsStr::new("project")],
            "{name}"
        );
        let proj = list(&a, inside(&archive, "project")).unwrap();
        let caf = OsStr::from_bytes(b"caf\xe9.txt");
        for n in [
            OsStr::new("empty"),
            OsStr::new("héllo"),
            caf,
            OsStr::new("run.sh"),
            OsStr::new("big.bin"),
        ] {
            assert!(
                proj.contains_key(n) != (seven && n == caf),
                "{name}: {n:?} in {:?}",
                proj.keys()
            );
        }
        assert_eq!(proj[OsStr::new("empty")].kind, Kind::Dir, "{name}");
        assert_eq!(proj[OsStr::new("big.bin")].size, 700_000, "{name}");
        if *name != "t.cpio" {
            // cpio newc keeps the link too, but the zip, tar and 7z paths are the ones Satchel offers
            let l = &proj[OsStr::new("notes-link")];
            assert_eq!(l.kind, Kind::Symlink, "{name}");
            assert_eq!(l.target_kind, Some(Kind::File), "{name}");
        }
        assert_eq!(
            read_all(&a, &inside(&archive, "project/héllo/日本/notes.txt")).unwrap(),
            b"konnichiwa",
            "{name}"
        );
        // reading straight from the archive matches the original
        assert_eq!(
            read_all(&a, &inside(&archive, "project/big.bin")).unwrap(),
            fs::read(src.join("big.bin")).unwrap(),
            "{name}"
        );
        let e = a.stat(&inside(&archive, "project/run.sh")).unwrap();
        assert_eq!(e.mode & 0o777, 0o755, "{name}");

        // extracting everything gives the same tree
        let dest = tmp.path().join(format!("out-{name}"));
        fs::create_dir(&dest).unwrap();
        let f = run(
            Box::new(Extract::new(
                a.clone(),
                Loc::Local(archive.clone()),
                Selection::All,
                dest.clone(),
            )),
            never,
        );
        assert!(
            f.fatal.is_none() && f.failed.is_empty(),
            "{name}: {:?} {:?}",
            f.fatal,
            f.failed
        );
        let mut want = snapshot(&src);
        if seven {
            want.remove(Path::new(OsStr::from_bytes(b"caf\xe9.txt")));
        }
        assert_eq!(snapshot(&dest.join("project")), want, "{name}");
        let mode = fs::metadata(dest.join("project/run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111 & !beneath::umask(), "{name}");
    }
}

#[test]
fn listing_streams_in_batches_and_is_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("many.tar.gz");
    let entries: Vec<E> = (0..3000).map(|i| file(&format!("d/f{i:05}"), b"x")).collect();
    build(&archive, WriteFormat::Tar, filter::GZIP, None, &entries);
    let a = backend(tmp.path());
    let mut batches = vec![];
    a.list(&inside(&archive, "d"), &Cancel::new(), &mut |b| {
        batches.push(b.len());
        true
    })
    .unwrap();
    assert_eq!(batches.iter().sum::<usize>(), 3000);
    assert!(
        batches.len() >= 5,
        "rows came in batches as headers were read: {batches:?}"
    );
    // a second listing comes from the index (no reading): the folder that doesn't exist and
    // the file that isn't a folder are told apart
    assert_eq!(
        list(&a, inside(&archive, "nope")).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        list(&a, inside(&archive, "d/f00001")).unwrap_err().raw_os_error(),
        Some(libc::ENOTDIR)
    );
    // a sink that stops early ends the listing without an error
    let mut seen = 0;
    let tmp2 = tempfile::tempdir().unwrap();
    let fresh = backend(tmp2.path());
    fresh
        .list(&inside(&archive, "d"), &Cancel::new(), &mut |b| {
            seen += b.len();
            false
        })
        .unwrap();
    assert_eq!(seen, 512);
}

/// A 100k-entry tarball: the first rows arrive well before the whole archive is read.
/// `cargo test -- --ignored big_tarball` (it builds a 100k-entry archive first).
#[test]
#[ignore]
fn big_tarball_first_rows_fast() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("big.tar.zst");
    let entries: Vec<E> = (0..100_000).map(|i| file(&format!("f{i:06}"), b"")).collect();
    build(&archive, WriteFormat::Tar, filter::ZSTD, None, &entries);
    let a = backend(tmp.path());
    let start = Instant::now();
    let mut first = None;
    let mut n = 0;
    a.list(&inside(&archive, ""), &Cancel::new(), &mut |b| {
        first.get_or_insert(start.elapsed());
        n += b.len();
        true
    })
    .unwrap();
    let all = start.elapsed();
    let start = Instant::now();
    list(&a, inside(&archive, "")).unwrap();
    let again = start.elapsed();
    eprintln!(
        "100k entries: first batch {:?}, all {all:?}, again from the index {again:?}",
        first.unwrap()
    );
    assert_eq!(n, 100_000);
    assert!(first.unwrap() < all / 10);
}

#[test]
fn nested_archives_open_in_place() {
    let tmp = tempfile::tempdir().unwrap();
    let innermost = tmp.path().join("inner.zip");
    build(
        &innermost,
        WriteFormat::Zip,
        filter::NONE,
        None,
        &[file("deep/secret.txt", b"found me")],
    );
    let middle = tmp.path().join("middle.tar.gz");
    build(
        &middle,
        WriteFormat::Tar,
        filter::GZIP,
        None,
        &[file("pkg/inner.zip", &fs::read(&innermost).unwrap())],
    );
    let outer = tmp.path().join("outer.zip");
    build(
        &outer,
        WriteFormat::Zip,
        filter::NONE,
        None,
        &[file("middle.tar.gz", &fs::read(&middle).unwrap())],
    );

    let a = backend(tmp.path());
    let mid = Loc::Archive {
        archive: Box::new(Loc::Local(outer.clone())),
        inner: "middle.tar.gz".into(),
    };
    let inner = Loc::Archive {
        archive: Box::new(mid.clone()),
        inner: "pkg/inner.zip".into(),
    };
    let deep = Loc::Archive {
        archive: Box::new(inner.clone()),
        inner: "deep".into(),
    };
    let rows = list(&a, deep.clone()).unwrap();
    assert!(rows.contains_key(OsStr::new("secret.txt")));
    assert_eq!(read_all(&a, &deep.join("secret.txt")).unwrap(), b"found me");
    assert_eq!(
        display(&deep.join("secret.txt")),
        outer.join("middle.tar.gz/pkg/inner.zip/deep/secret.txt")
    );
    // and back up: the parent of the inner archive's root is the folder it's in
    assert_eq!(
        Loc::Archive {
            archive: Box::new(inner.clone()),
            inner: "".into()
        }
        .parent(),
        Some(Loc::Archive {
            archive: Box::new(mid.clone()),
            inner: "pkg".into()
        })
    );
    // extracting from the innermost archive
    let dest = tmp.path().join("out");
    fs::create_dir(&dest).unwrap();
    let f = run(
        Box::new(Extract::new(
            a.clone(),
            inner,
            Selection::Items(vec!["deep/secret.txt".into()]),
            dest.clone(),
        )),
        never,
    );
    assert!(
        f.fatal.is_none() && f.failed.is_empty(),
        "{:?} {:?}",
        f.fatal,
        f.failed
    );
    assert_eq!(fs::read(dest.join("secret.txt")).unwrap(), b"found me");
    // nested archives are read only
    assert!(!a.caps(&deep).writable);
    assert!(a.caps(&inside(&outer, "")).writable);
}

#[test]
fn passwords() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("locked.zip");
    build(
        &archive,
        WriteFormat::Zip,
        filter::NONE,
        Some("hunter2"),
        &[file("a/secret.txt", b"the plans")],
    );
    let a = backend(tmp.path());
    // the names are not encrypted in a zip: it lists without the password
    assert!(
        list(&a, inside(&archive, "a"))
            .unwrap()
            .contains_key(OsStr::new("secret.txt"))
    );
    let loc = inside(&archive, "a/secret.txt");
    let e = read_all(&a, &loc).unwrap_err();
    assert_eq!(problem(&e), Some(Problem::NeedsPassword), "{e}");
    let dest = tmp.path().join("out");
    fs::create_dir(&dest).unwrap();
    let f = run(
        Box::new(Extract::new(
            a.clone(),
            Loc::Local(archive.clone()),
            Selection::All,
            dest.clone(),
        )),
        never,
    );
    assert_eq!(problems(&f), vec![Problem::NeedsPassword]);

    a.set_password(&Loc::Local(archive.clone()), "wrong".into());
    let e = read_all(&a, &loc).unwrap_err();
    assert_eq!(problem(&e), Some(Problem::WrongPassword), "{e}");

    a.set_password(&Loc::Local(archive.clone()), "hunter2".into());
    assert_eq!(read_all(&a, &loc).unwrap(), b"the plans");
    let f = run(
        Box::new(Extract::new(
            a.clone(),
            Loc::Local(archive.clone()),
            Selection::All,
            dest.clone(),
        )),
        never,
    );
    assert!(
        f.fatal.is_none() && f.failed.is_empty(),
        "{:?} {:?}",
        f.fatal,
        f.failed
    );
    assert_eq!(fs::read(dest.join("a/secret.txt")).unwrap(), b"the plans");

    // compress with a password, and the password is needed to read it back
    let made = tmp.path().join("made.zip");
    let opts = CompressOpts {
        level: Some(9),
        password: Some("pw".into()),
    };
    let f = run(
        Box::new(Compress::new(vec![dest.join("a")], made.clone(), opts.clone())),
        never,
    );
    assert!(f.fatal.is_none(), "{:?}", f.fatal);
    let e = read_all(&a, &inside(&made, "a/secret.txt")).unwrap_err();
    assert_eq!(problem(&e), Some(Problem::NeedsPassword));
    a.set_password(&Loc::Local(made.clone()), "pw".into());
    assert_eq!(
        read_all(&a, &inside(&made, "a/secret.txt")).unwrap(),
        b"the plans"
    );

    // a 7z with a password hides its names too: nothing lists without it
    let seven = tmp.path().join("x.7z");
    let f = run(
        Box::new(Compress::new(vec![dest.join("a")], seven.clone(), opts.clone())),
        never,
    );
    assert!(
        f.fatal.is_none() && f.failed.is_empty(),
        "{:?} {:?}",
        f.fatal,
        f.failed
    );
    let e = list(&a, inside(&seven, "")).unwrap_err();
    assert_eq!(problem(&e), Some(Problem::NeedsPassword), "{e}");
    a.set_password(&Loc::Local(seven.clone()), "wrong".into());
    let e = list(&a, inside(&seven, "")).unwrap_err();
    assert_eq!(problem(&e), Some(Problem::WrongPassword), "{e}");
    a.set_password(&Loc::Local(seven.clone()), "pw".into());
    assert_eq!(
        read_all(&a, &inside(&seven, "a/secret.txt")).unwrap(),
        b"the plans"
    );
    // a password on a tar is refused, and nothing is left behind
    let f = run(
        Box::new(Compress::new(
            vec![dest.join("a")],
            tmp.path().join("x.tar.gz"),
            opts,
        )),
        never,
    );
    assert_eq!(problems(&f), vec![Problem::EncryptionUnsupported]);
    assert!(!tmp.path().join("x.tar.gz").exists());
}

#[test]
fn a_wrong_password_leaves_nothing_behind() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("two.zip");
    build(
        &archive,
        WriteFormat::Zip,
        filter::NONE,
        Some("hunter2"),
        &[file("a.txt", b"one"), file("b.txt", b"two")],
    );
    let loc = Loc::Local(archive.clone());
    let to = tmp.path().join("deep/out");
    for (want, extract) in [
        (
            "deep/out",
            &(|a| Extract::to(a, loc.clone(), to.clone())) as &dyn Fn(_) -> Extract,
        ),
        ("two", &|a| Extract::here(a, archive.clone())),
    ] {
        let a = backend(tmp.path());
        a.set_password(&loc, "wrong".into());
        let f = run(Box::new(extract(a.clone())), never);
        assert_eq!(problems(&f), vec![Problem::WrongPassword]);
        assert!(f.undo_step.is_none(), "there is nothing to undo");
        let top = tmp.path().join(Path::new(want).iter().next().unwrap());
        assert!(!top.exists(), "{want} stayed");
        a.set_password(&loc, "hunter2".into());
        let f = run(Box::new(extract(a)), never);
        assert!(
            f.fatal.is_none() && f.failed.is_empty(),
            "{:?} {:?}",
            f.fatal,
            f.failed
        );
        assert_eq!(fs::read(tmp.path().join(want).join("b.txt")).unwrap(), b"two");
    }
    let mut left: Vec<_> = fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    left.retain(|n| n == "two" || n == "deep" || n.to_string_lossy().starts_with("two ("));
    left.sort();
    assert_eq!(left, ["deep", "two"]);
}

/// Encrypted 7z made by 7-Zip itself (`7zz a -pSECRET`, with and without `-mhe=on`), read
/// with `sevenz-rust2`.
#[test]
fn encrypted_7z_from_7zip() {
    let tmp = tempfile::tempdir().unwrap();
    let a = backend(tmp.path());
    // names in the clear, data encrypted
    let enc = testdata("enc.7z");
    let loc = Loc::Local(enc.clone());
    assert!(
        list(&a, inside(&enc, "docs"))
            .unwrap()
            .contains_key(OsStr::new("a.txt"))
    );
    let e = read_all(&a, &inside(&enc, "docs/a.txt")).unwrap_err();
    assert_eq!(problem(&e), Some(Problem::NeedsPassword), "{e}");
    a.set_password(&loc, "nope".into());
    let e = read_all(&a, &inside(&enc, "docs/a.txt")).unwrap_err();
    assert_eq!(problem(&e), Some(Problem::WrongPassword), "{e}");
    a.set_password(&loc, "SECRET".into());
    assert_eq!(
        read_all(&a, &inside(&enc, "docs/a.txt")).unwrap(),
        b"hello from 7z\n"
    );

    // names encrypted too: nothing lists without the password
    let hidden = testdata("enc-headers.7z");
    let e = list(&a, inside(&hidden, "")).unwrap_err();
    assert_eq!(problem(&e), Some(Problem::NeedsPassword), "{e}");
    a.set_password(&Loc::Local(hidden.clone()), "SECRET".into());
    assert!(
        list(&a, inside(&hidden, "docs"))
            .unwrap()
            .contains_key(OsStr::new("a.txt"))
    );
    let dest = tmp.path().join("out");
    fs::create_dir(&dest).unwrap();
    let f = run(
        Box::new(Extract::new(
            a.clone(),
            Loc::Local(hidden),
            Selection::All,
            dest.clone(),
        )),
        never,
    );
    assert!(
        f.fatal.is_none() && f.failed.is_empty(),
        "{:?} {:?}",
        f.fatal,
        f.failed
    );
    assert_eq!(fs::read(dest.join("docs/a.txt")).unwrap(), b"hello from 7z\n");

    // and changed in place, keeping the password
    let copy = tmp.path().join("copy.7z");
    fs::copy(testdata("enc-headers.7z"), &copy).unwrap();
    let cloc = Loc::Local(copy.clone());
    a.set_password(&cloc, "SECRET".into());
    fs::write(tmp.path().join("new.txt"), "added").unwrap();
    let add = Edit::Add {
        sources: vec![tmp.path().join("new.txt")],
        into: "docs".into(),
    };
    let f = run(Box::new(Change::new(a.clone(), cloc.clone(), add)), never);
    assert!(
        f.fatal.is_none() && f.failed.is_empty(),
        "{:?} {:?}",
        f.fatal,
        f.failed
    );
    assert_eq!(read_all(&a, &inside(&copy, "docs/new.txt")).unwrap(), b"added");
    assert_eq!(
        read_all(&a, &inside(&copy, "docs/a.txt")).unwrap(),
        b"hello from 7z\n"
    );
    let tmp2 = tempfile::tempdir().unwrap();
    let fresh = backend(tmp2.path());
    assert_eq!(
        problem(&list(&fresh, inside(&copy, "")).unwrap_err()),
        Some(Problem::NeedsPassword)
    );
}

#[test]
fn read_only_formats_iso_and_deb() {
    let tmp = tempfile::tempdir().unwrap();
    let a = backend(tmp.path());
    let iso = testdata("small.iso");
    assert!(
        list(&a, inside(&iso, "docs"))
            .unwrap()
            .contains_key(OsStr::new("a.txt"))
    );
    assert_eq!(
        read_all(&a, &inside(&iso, "docs/a.txt")).unwrap(),
        b"hello from 7z\n"
    );
    assert!(!a.caps(&inside(&iso, "")).writable);
    let f = run(
        Box::new(Change::new(
            a.clone(),
            Loc::Local(iso.clone()),
            Edit::Delete {
                paths: vec!["docs".into()],
            },
        )),
        never,
    );
    assert_eq!(problems(&f), vec![Problem::ReadOnlyFormat]);

    // a deb is an ar of tarballs: walk into data.tar.xz
    let deb = testdata("small.deb");
    let top = list(&a, inside(&deb, "")).unwrap();
    assert!(top.contains_key(OsStr::new("data.tar.xz")) && top.contains_key(OsStr::new("debian-binary")));
    let data = Loc::Archive {
        archive: Box::new(inside(&deb, "data.tar.xz")),
        inner: "usr/share/doc/x".into(),
    };
    assert_eq!(read_all(&a, &data.join("README")).unwrap(), b"doc\n");
}

/// The zip-slip set, in tar and zip: nothing lands outside the target, and every refusal says
/// why.
#[test]
fn hostile_entries_are_refused() {
    for (name, fmt) in [("evil.tar", WriteFormat::Tar), ("evil.zip", WriteFormat::Zip)] {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep.txt"), "untouched").unwrap();
        let archive = tmp.path().join(name);
        let mut setuid = file("ok/suid", b"#!/bin/sh\n");
        setuid.perm = 0o6755;
        let mut entries = vec![
            file("../outside/evil.txt", b"pwned"),
            file("/tmp/abs.txt", b"pwned"),
            file("ok/../../outside/evil2.txt", b"pwned"),
            file("ok/fine.txt", b"fine"),
            link("ok/up", "../../outside"),
            link("lnk", "/etc"),
            file("lnk/passwd", b"pwned"),
            link("inside", "ok"),
            file("inside/through-a-link.txt", b"pwned"),
            link("ok/rel", "fine.txt"),
            link("self", "."),
            link("esc", "self/.."),
            setuid,
        ];
        if fmt == WriteFormat::Tar {
            let mut fifo = file("ok/pipe", b"");
            fifo.kind = ffi::AE_IFIFO;
            let mut dev = file("ok/sda", b"");
            dev.kind = ffi::AE_IFBLK;
            entries.extend([
                fifo,
                dev,
                hard("ok/hl-etc", "/etc/passwd"),
                hard("ok/hl-up", "../outside/keep.txt"),
                hard("ok/hl-fine", "ok/fine.txt"),
            ]);
        }
        build(&archive, fmt, filter::NONE, None, &entries);
        let raw = raw_names(&archive);
        assert!(raw.iter().any(|n| n == "../outside/evil.txt"), "{name}: {raw:?}");
        assert!(raw.iter().any(|n| n == "/tmp/abs.txt"), "{name}: {raw:?}");

        let a = backend(tmp.path());
        let dest = tmp.path().join("dest");
        fs::create_dir(&dest).unwrap();
        let before = snapshot(&outside);
        let f = run(
            Box::new(Extract::new(
                a.clone(),
                Loc::Local(archive.clone()),
                Selection::All,
                dest.clone(),
            )),
            never,
        );
        assert!(f.fatal.is_none(), "{name}: {:?}", f.fatal);
        assert_eq!(snapshot(&outside), before, "{name}: something landed outside");
        assert!(!Path::new("/tmp/abs.txt").exists());
        let mut got = problems(&f);
        got.sort_by_key(|p| format!("{p:?}"));
        let mut want = vec![
            Problem::ParentDir,
            Problem::Absolute,
            Problem::ParentDir,
            Problem::LinkOutside,
            Problem::LinkOutside,
            Problem::LinkOutside,
            Problem::InTheWay,
        ];
        if fmt == WriteFormat::Tar {
            want.extend([
                Problem::Special,
                Problem::Special,
                Problem::LinkOutside,
                Problem::LinkOutside,
            ]);
        }
        want.sort_by_key(|p| format!("{p:?}"));
        assert_eq!(got, want, "{name}: {:#?}", f.failed);
        assert_eq!(fs::read(dest.join("ok/fine.txt")).unwrap(), b"fine");
        assert_eq!(fs::read_link(dest.join("ok/rel")).unwrap(), Path::new("fine.txt"));
        assert_eq!(fs::read_link(dest.join("inside")).unwrap(), Path::new("ok"));
        assert!(!dest.join("ok/through-a-link.txt").exists());
        // the link `lnk -> /etc` was refused, so `lnk/` is a plain folder inside
        assert_eq!(fs::read(dest.join("lnk/passwd")).unwrap(), b"pwned");
        assert!(fs::symlink_metadata(dest.join("lnk")).unwrap().is_dir());
        let mode = fs::metadata(dest.join("ok/suid")).unwrap().permissions().mode();
        assert_eq!(mode & 0o7000, 0, "{name}: setuid/setgid must not survive");
        assert!(!dest.join("ok/pipe").exists() && !dest.join("ok/sda").exists());
        if fmt == WriteFormat::Tar {
            assert_eq!(fs::read(dest.join("ok/hl-fine")).unwrap(), b"fine");
        }
        // only what was made inside counts for undo
        assert!(f.undo_step.is_some());
    }
}

#[test]
fn a_symlink_already_in_the_target_is_never_followed() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let dest = tmp.path().join("dest");
    fs::create_dir(&dest).unwrap();
    symlink("../outside", dest.join("docs")).unwrap();
    let archive = tmp.path().join("a.tar");
    build(
        &archive,
        WriteFormat::Tar,
        filter::NONE,
        None,
        &[file("docs/x.txt", b"x"), file("y.txt", b"y")],
    );
    let a = backend(tmp.path());
    let f = run(
        Box::new(Extract::new(a, Loc::Local(archive), Selection::All, dest.clone())),
        never,
    );
    assert_eq!(problems(&f), vec![Problem::InTheWay]);
    assert!(snapshot(&outside).is_empty());
    assert_eq!(fs::read(dest.join("y.txt")).unwrap(), b"y");
}

/// While the task waits for a conflict answer, a folder it already opened is swapped for a
/// symlink pointing outside. Later entries still go into the real folder (by descriptor), or
/// are refused; none lands outside.
#[test]
fn a_folder_swapped_for_a_link_mid_extract_is_not_followed() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let dest = tmp.path().join("dest");
    fs::create_dir(&dest).unwrap();
    fs::write(dest.join("clash.txt"), "old").unwrap();
    let archive = tmp.path().join("a.tar");
    build(
        &archive,
        WriteFormat::Tar,
        filter::NONE,
        None,
        &[
            file("sub/one.txt", b"1"),
            file("clash.txt", b"new"),
            file("sub/two.txt", b"2"),
            file("sub/deeper/three.txt", b"3"),
        ],
    );
    let a = backend(tmp.path());
    let d = dest.clone();
    let o = outside.clone();
    let f = run(
        Box::new(Extract::new(a, Loc::Local(archive), Selection::All, dest.clone())),
        move |_| {
            fs::rename(d.join("sub"), d.join("moved-away")).unwrap();
            symlink(&o, d.join("sub")).unwrap();
            Resolution::once(Choice::Overwrite)
        },
    );
    assert!(f.fatal.is_none(), "{:?}", f.fatal);
    assert!(snapshot(&outside).is_empty(), "{:?}", snapshot(&outside));
    assert_eq!(fs::read(dest.join("clash.txt")).unwrap(), b"new");
    assert_eq!(fs::read(dest.join("moved-away/one.txt")).unwrap(), b"1");
}

#[test]
fn bombs_are_stopped_and_cleaned_up() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("bomb.tar.gz");
    build(
        &archive,
        WriteFormat::Tar,
        filter::GZIP,
        None,
        &[file("first.txt", b"ok"), file("zeros", &vec![0u8; 8 << 20])],
    );
    assert!(fs::metadata(&archive).unwrap().len() < 64 * 1024);
    let a = backend(tmp.path());
    let small = Limits {
        max_ratio: 10,
        ratio_floor: 1 << 20,
        ..Limits::default()
    };
    let dest = tmp.path().join("dest");
    fs::create_dir(&dest).unwrap();
    let f = run(
        Box::new(
            Extract::new(
                a.clone(),
                Loc::Local(archive.clone()),
                Selection::All,
                dest.clone(),
            )
            .limits(small),
        ),
        never,
    );
    assert_eq!(problems(&f), vec![Problem::Bomb]);
    assert!(
        snapshot(&dest).is_empty(),
        "a stopped bomb leaves nothing: {:?}",
        snapshot(&dest)
    );
    // "extract anyway"
    let f = run(
        Box::new(
            Extract::new(
                a.clone(),
                Loc::Local(archive.clone()),
                Selection::All,
                dest.clone(),
            )
            .limits(Limits::none()),
        ),
        never,
    );
    assert!(f.fatal.is_none());
    assert_eq!(fs::metadata(dest.join("zeros")).unwrap().len(), 8 << 20);

    // a nested archive is spooled under the same limit
    let outer = tmp.path().join("outer.zip");
    build(
        &outer,
        WriteFormat::Zip,
        filter::NONE,
        None,
        &[file("inner.tar", &vec![0u8; 4 << 20])],
    );
    a.set_limits(small);
    let e = list(
        &a,
        Loc::Archive {
            archive: Box::new(inside(&outer, "inner.tar")),
            inner: "".into(),
        },
    )
    .unwrap_err();
    assert_eq!(problem(&e), Some(Problem::Bomb), "{e}");

    // too many entries
    let many = tmp.path().join("many.tar.zst");
    let entries: Vec<E> = (0..500).map(|i| file(&format!("f{i}"), b"")).collect();
    build(&many, WriteFormat::Tar, filter::ZSTD, None, &entries);
    a.set_limits(Limits {
        entries_floor: 100,
        bytes_per_entry: u64::MAX,
        ..Limits::default()
    });
    let e = list(&a, inside(&many, "")).unwrap_err();
    assert_eq!(problem(&e), Some(Problem::Bomb));
}

/// A tiny file with a path of many folders: the cursor resting on it used to end the app.
#[test]
fn paths_of_endless_folders_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let a = backend(tmp.path());
    let deep = |levels: usize| {
        let archive = tmp.path().join(format!("{levels}.tar.gz"));
        let path = "a/".repeat(levels) + "f";
        build(
            &archive,
            WriteFormat::Tar,
            filter::GZIP,
            None,
            &[file(&path, b"x")],
        );
        archive
    };
    for levels in [12_000, 200_000] {
        let archive = deep(levels);
        assert!(fs::metadata(&archive).unwrap().len() < 8 * 1024);
        let e = list(&a, inside(&archive, "")).unwrap_err();
        assert_eq!(problem(&e), Some(Problem::TooDeep), "{levels}: {e}");
        let dest = tmp.path().join(format!("dest-{levels}"));
        fs::create_dir(&dest).unwrap();
        let job = Extract::new(a.clone(), Loc::Local(archive), Selection::All, dest.clone());
        let f = run(Box::new(job.limits(Limits::none())), never);
        assert_eq!(problems(&f), vec![Problem::TooDeep]);
        assert!(snapshot(&dest).is_empty());
    }
    // deeper than any path the system opens by name, and still listed
    let fine = deep(1_000);
    assert_eq!(list(&a, inside(&fine, "")).unwrap().len(), 1);
    assert!(
        list(&a, inside(&fine, &"a/".repeat(1_000)))
            .unwrap()
            .contains_key(OsStr::new("f"))
    );
}

/// Folders an archive only implies count against the limit like its entries do.
#[test]
fn implied_folders_are_limited_too() {
    let tmp = tempfile::tempdir().unwrap();
    let a = backend(tmp.path());
    a.set_limits(Limits {
        entries_floor: 1_000,
        entries_ceiling: 1_000,
        ..Limits::default()
    });
    let archive = tmp.path().join("wide.tar.gz");
    let entries: Vec<E> = (0..20)
        .map(|i| file(&(format!("{i}/") + &"a/".repeat(100) + "f"), b""))
        .collect();
    build(&archive, WriteFormat::Tar, filter::GZIP, None, &entries);
    let e = list(&a, inside(&archive, "")).unwrap_err();
    assert_eq!(problem(&e), Some(Problem::Bomb), "{e}");
    let small = tmp.path().join("small.tar.gz");
    build(&small, WriteFormat::Tar, filter::GZIP, None, &entries[..5]);
    assert_eq!(list(&a, inside(&small, "")).unwrap().len(), 5);
}

/// A stored 7z with one byte of its first file turned over.
fn damaged_7z(tmp: &Path, size: usize) -> PathBuf {
    let archive = tmp.join(format!("damaged-{size}.7z"));
    let data: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
    build_with(
        &archive,
        WriteFormat::SevenZip,
        filter::NONE,
        vec!["7zip:compression=store".into()],
        None,
        &[file("bad.bin", &data), file("good.txt", b"still fine")],
    );
    let mut bytes = fs::read(&archive).unwrap();
    bytes[32 + size / 2] ^= 0xff;
    fs::write(&archive, bytes).unwrap();
    archive
}

#[test]
fn a_damaged_7z_is_never_passed_off_as_whole() {
    let tmp = tempfile::tempdir().unwrap();
    let a = backend(tmp.path());
    for size in [11_600, 5_800_000] {
        let archive = damaged_7z(tmp.path(), size);
        let dest = tmp.path().join(format!("out-{size}"));
        fs::create_dir(&dest).unwrap();
        let job = Extract::new(
            a.clone(),
            Loc::Local(archive.clone()),
            Selection::All,
            dest.clone(),
        );
        let f = run(Box::new(job), never);
        assert!(f.fatal.is_none(), "{:?}", f.fatal);
        assert_eq!(f.failed.len(), 1, "{size}: {:?}", f.failed);
        let said = f.failed[0].to_string();
        assert!(said.contains("bad.bin") && said.contains("CRC"), "{said}");
        assert!(!dest.join("bad.bin").exists(), "a cut file is not left behind");
        assert_eq!(fs::read(dest.join("good.txt")).unwrap(), b"still fine");

        assert!(read_all(&a, &inside(&archive, "bad.bin")).is_err());

        // a change would give the damaged file a good checksum: the archive stays as it is
        let before = fs::read(&archive).unwrap();
        let paths = vec![PathBuf::from("good.txt")];
        let job = Change::new(a.clone(), Loc::Local(archive.clone()), Edit::Delete { paths });
        let f = run(Box::new(job), never);
        assert!(f.fatal.is_some());
        assert_eq!(fs::read(&archive).unwrap(), before);
    }
}

#[test]
fn extract_here_is_smart() {
    let tmp = tempfile::tempdir().unwrap();
    let a = backend(tmp.path());
    // one top-level folder: extracted as is
    let one = tmp.path().join("one.tar.gz");
    build(
        &one,
        WriteFormat::Tar,
        filter::GZIP,
        None,
        &[dir("project/"), file("project/a", b"a")],
    );
    let f = run(Box::new(Extract::here(a.clone(), one.clone())), never);
    assert!(f.fatal.is_none());
    assert_eq!(fs::read(tmp.path().join("project/a")).unwrap(), b"a");
    // loose files: into a folder named after the archive, numbered when it's taken
    let loose = tmp.path().join("photos.tar.zst");
    build(
        &loose,
        WriteFormat::Tar,
        filter::ZSTD,
        None,
        &[file("a.jpg", b"1"), file("b.jpg", b"2")],
    );
    for want in ["photos", "photos (1)"] {
        let f = run(Box::new(Extract::here(a.clone(), loose.clone())), never);
        assert!(f.fatal.is_none() && f.failed.is_empty());
        assert_eq!(fs::read(tmp.path().join(want).join("b.jpg")).unwrap(), b"2");
    }
    // "extract to"
    let to = tmp.path().join("elsewhere");
    fs::create_dir(&to).unwrap();
    let f = run(
        Box::new(Extract::to(a.clone(), Loc::Local(loose.clone()), to.clone())),
        never,
    );
    assert!(f.fatal.is_none());
    assert!(to.join("photos/a.jpg").exists());
    // into one that isn't there yet: it is made, and is the folder
    let new = tmp.path().join("deep/new");
    let f = run(Box::new(Extract::to(a, Loc::Local(loose), new.clone())), never);
    assert!(f.fatal.is_none(), "{:?}", f.fatal);
    assert!(new.join("a.jpg").exists() && !new.join("photos").exists());
    assert!(f.undo_step.is_some());
}

#[test]
fn yanked_items_land_under_their_own_names() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("a.tar");
    build(
        &archive,
        WriteFormat::Tar,
        filter::NONE,
        None,
        &[
            file("x/y/keep/1.txt", b"1"),
            file("x/y/keep/sub/2.txt", b"2"),
            file("x/y/other.txt", b"o"),
            file("x/y/note.md", b"n"),
            hard("x/y/keep/hl", "x/y/other.txt"),
        ],
    );
    let a = backend(tmp.path());
    let dest = tmp.path().join("dest");
    fs::create_dir(&dest).unwrap();
    let items = Selection::Items(vec!["x/y/keep".into(), "x/y/note.md".into()]);
    let f = run(
        Box::new(Extract::new(a, Loc::Local(archive), items, dest.clone())),
        never,
    );
    assert!(f.fatal.is_none());
    // the hard link's target wasn't yanked: refused rather than half made
    assert_eq!(problems(&f), vec![Problem::LinkOutside]);
    let snap = snapshot(&dest);
    assert_eq!(
        snap.keys().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        vec!["keep", "keep/1.txt", "keep/sub", "keep/sub/2.txt", "note.md"]
    );
}

#[test]
fn conflicts_skip_overwrite_keep_both() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("a.zip");
    build(
        &archive,
        WriteFormat::Zip,
        filter::NONE,
        None,
        &[
            file("a.txt", b"new a"),
            file("b.txt", b"new b"),
            file("c.txt", b"new c"),
        ],
    );
    let a = backend(tmp.path());
    let dest = tmp.path().join("dest");
    fs::create_dir(&dest).unwrap();
    for n in ["a.txt", "b.txt", "c.txt"] {
        fs::write(dest.join(n), "old").unwrap();
    }
    let f = run(
        Box::new(Extract::new(a, Loc::Local(archive), Selection::All, dest.clone())),
        |c| match c.dst.file_name().unwrap().to_str().unwrap() {
            "a.txt" => Resolution::once(Choice::Skip),
            "b.txt" => Resolution::once(Choice::Overwrite),
            _ => Resolution::once(Choice::KeepBoth),
        },
    );
    assert!(f.fatal.is_none() && f.failed.is_empty());
    assert_eq!(f.skipped, 1);
    assert_eq!(fs::read(dest.join("a.txt")).unwrap(), b"old");
    assert_eq!(fs::read(dest.join("b.txt")).unwrap(), b"new b");
    assert_eq!(fs::read(dest.join("c.txt")).unwrap(), b"old");
    assert_eq!(fs::read(dest.join("c (1).txt")).unwrap(), b"new c");
}

#[test]
fn change_in_place_adds_and_deletes() {
    let tmp = tempfile::tempdir().unwrap();
    let extra = tmp.path().join("extra");
    fs::create_dir_all(extra.join("more")).unwrap();
    fs::write(extra.join("more/m.txt"), "m").unwrap();
    fs::write(tmp.path().join("a.txt"), "replacement").unwrap();
    let a = backend(tmp.path());
    for (name, fmt, filt) in [
        ("c.zip", WriteFormat::Zip, filter::NONE),
        ("c.tar.xz", WriteFormat::Tar, filter::XZ),
        ("c.7z", WriteFormat::SevenZip, filter::NONE),
    ] {
        let archive = tmp.path().join(name);
        build(
            &archive,
            fmt,
            filt,
            None,
            &[
                dir("docs/"),
                file("docs/a.txt", b"a"),
                file("docs/b.txt", b"b"),
                file("top.txt", b"t"),
            ],
        );
        fs::set_permissions(&archive, fs::Permissions::from_mode(0o640)).unwrap();
        let loc = Loc::Local(archive.clone());
        // list first, so the change has to drop the old index
        assert_eq!(list(&a, inside(&archive, "docs")).unwrap().len(), 2);
        let add = Edit::Add {
            sources: vec![extra.join("more"), tmp.path().join("a.txt")],
            into: "docs".into(),
        };
        let f = run(Box::new(Change::new(a.clone(), loc.clone(), add)), |_| {
            Resolution::once(Choice::Overwrite)
        });
        assert!(
            f.fatal.is_none() && f.failed.is_empty(),
            "{name}: {:?} {:?}",
            f.fatal,
            f.failed
        );
        assert!(f.undo_step.is_none(), "{name}: a change in place isn't undoable");
        let docs = list(&a, inside(&archive, "docs")).unwrap();
        assert_eq!(
            docs.keys().map(|k| k.to_str().unwrap()).collect::<Vec<_>>(),
            vec!["a.txt", "b.txt", "more"],
            "{name}"
        );
        assert_eq!(
            read_all(&a, &inside(&archive, "docs/a.txt")).unwrap(),
            b"replacement",
            "{name}"
        );
        assert_eq!(
            read_all(&a, &inside(&archive, "docs/more/m.txt")).unwrap(),
            b"m",
            "{name}"
        );
        assert_eq!(
            fs::metadata(&archive).unwrap().permissions().mode() & 0o777,
            0o640,
            "{name}"
        );

        let del = Edit::Delete {
            paths: vec!["docs/b.txt".into(), "top.txt".into()],
        };
        let f = run(Box::new(Change::new(a.clone(), loc.clone(), del)), never);
        assert!(f.fatal.is_none(), "{name}: {:?}", f.fatal);
        let top = list(&a, inside(&archive, "")).unwrap();
        assert_eq!(
            top.keys().map(|k| k.to_str().unwrap()).collect::<Vec<_>>(),
            vec!["docs"],
            "{name}"
        );
        assert_eq!(list(&a, inside(&archive, "docs")).unwrap().len(), 2, "{name}");
        // nothing left next to it
        let leftovers: Vec<_> = fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .filter(|e| crate::core::ops::is_temp_name(&e.file_name()))
            .collect();
        assert!(leftovers.is_empty(), "{name}");
    }
    // an encrypted zip keeps its password
    let locked = tmp.path().join("locked.zip");
    build(
        &locked,
        WriteFormat::Zip,
        filter::NONE,
        Some("pw"),
        &[file("s.txt", b"s")],
    );
    let loc = Loc::Local(locked.clone());
    let add = Edit::Add {
        sources: vec![tmp.path().join("a.txt")],
        into: "".into(),
    };
    let f = run(Box::new(Change::new(a.clone(), loc.clone(), add.clone())), never);
    assert_eq!(problems(&f), vec![Problem::NeedsPassword]);
    a.set_password(&loc, "pw".into());
    let f = run(Box::new(Change::new(a.clone(), loc.clone(), add)), never);
    assert!(f.fatal.is_none(), "{:?}", f.fatal);
    assert_eq!(read_all(&a, &inside(&locked, "a.txt")).unwrap(), b"replacement");
    a.forget_password(&loc);
    let tmp2 = tempfile::tempdir().unwrap();
    let fresh = backend(tmp2.path());
    assert_eq!(
        problem(&read_all(&fresh, &inside(&locked, "a.txt")).unwrap_err()),
        Some(Problem::NeedsPassword)
    );
}

#[test]
fn a_change_is_refused_when_the_archive_moved_underneath() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("c.tar");
    build(
        &archive,
        WriteFormat::Tar,
        filter::NONE,
        None,
        &[file("a.txt", b"a")],
    );
    fs::write(tmp.path().join("a.txt"), "clash").unwrap();
    let a = backend(tmp.path());
    let arch = archive.clone();
    let add = Edit::Add {
        sources: vec![tmp.path().join("a.txt")],
        into: "".into(),
    };
    let f = run(
        Box::new(Change::new(a.clone(), Loc::Local(archive.clone()), add)),
        move |_| {
            // someone else replaces the archive while we ask
            let other = arch.with_file_name("other.tar");
            build(
                &other,
                WriteFormat::Tar,
                filter::NONE,
                None,
                &[file("theirs.txt", b"t")],
            );
            fs::rename(&other, &arch).unwrap();
            Resolution::once(Choice::Overwrite)
        },
    );
    assert_eq!(problems(&f), vec![Problem::ChangedMeanwhile]);
    assert!(
        list(&a, inside(&archive, ""))
            .unwrap()
            .contains_key(OsStr::new("theirs.txt"))
    );
    // nested archives are read only
    let outer = tmp.path().join("o.zip");
    build(
        &outer,
        WriteFormat::Zip,
        filter::NONE,
        None,
        &[file("in.tar", &fs::read(&archive).unwrap())],
    );
    let f = run(
        Box::new(Change::new(
            a,
            inside(&outer, "in.tar"),
            Edit::Delete {
                paths: vec!["theirs.txt".into()],
            },
        )),
        never,
    );
    assert_eq!(problems(&f), vec![Problem::Nested]);
}

/// Damaged archives: random bit flips, truncations and splices of real ones. Listing and
/// extracting may fail, but never panic, crash or write outside the target.
#[test]
fn fuzzed_archives_never_escape() {
    let tmp = tempfile::tempdir().unwrap();
    let mut seeds = vec![];
    let evil = [
        file("a/b.txt", b"hello hello hello"),
        file("../up.txt", b"x"),
        link("a/l", "../../.."),
        file("a/l/x", b"x"),
        dir("d/"),
        file("d/e/f.txt", &[7u8; 3000]),
        hard("h", "a/b.txt"),
        link("self", "."),
        link("esc", "self/.."),
    ];
    for (name, fmt, filt) in [
        ("s.zip", WriteFormat::Zip, filter::NONE),
        ("s.tar", WriteFormat::Tar, filter::NONE),
        ("s.tar.gz", WriteFormat::Tar, filter::GZIP),
        ("s.tar.xz", WriteFormat::Tar, filter::XZ),
        ("s.7z", WriteFormat::SevenZip, filter::NONE),
        ("s.cpio", WriteFormat::Cpio, filter::NONE),
    ] {
        let p = tmp.path().join(name);
        build(&p, fmt, filt, None, &evil);
        seeds.push((name, fs::read(&p).unwrap()));
    }
    seeds.push(("enc.7z", fs::read(testdata("enc.7z")).unwrap()));
    seeds.push(("small.deb", fs::read(testdata("small.deb")).unwrap()));

    let iterations: usize = std::env::var("SATCHEL_FUZZ_ITERATIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(60);
    let mut state = 0x5a7c_4e1fu64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let small = Limits {
        max_ratio: 50,
        ratio_floor: 4 << 20,
        entries_floor: 2000,
        bytes_per_entry: 1,
        entries_ceiling: 5000,
    };
    let outside = tmp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), "k").unwrap();
    let before = snapshot(&outside);
    let mut opened_ok = 0;
    for i in 0..iterations {
        for (name, seed) in &seeds {
            let mut data = seed.clone();
            match next() % 4 {
                0 => {
                    for _ in 0..1 + next() % 8 {
                        let at = (next() as usize) % data.len();
                        data[at] ^= 1 << (next() % 8);
                    }
                }
                1 => data.truncate((next() as usize) % data.len()),
                2 => {
                    let at = (next() as usize) % data.len();
                    let len = ((next() as usize) % 64).min(data.len() - at);
                    let chunk: Vec<u8> = data[at..at + len].to_vec();
                    let to = (next() as usize) % data.len();
                    data.splice(to..to, chunk);
                }
                _ => {
                    let at = (next() as usize) % data.len();
                    data[at] = (next() & 0xff) as u8;
                }
            }
            let case = tmp.path().join(format!("case-{i}-{name}"));
            fs::write(&case, &data).unwrap();
            let a = backend(tmp.path());
            a.set_limits(small);
            // the 7-Zip seed is encrypted: with its password the 7z decoder sees the damage
            a.set_password(&Loc::Local(case.clone()), "SECRET".into());
            if list(&a, inside(&case, "")).is_ok() {
                opened_ok += 1;
            }
            let _ = read_all(&a, &inside(&case, "a/b.txt"));
            let dest = tmp.path().join(format!("dest-{i}"));
            fs::create_dir_all(&dest).unwrap();
            let _ = run(
                Box::new(
                    Extract::new(a, Loc::Local(case.clone()), Selection::All, dest.clone()).limits(small),
                ),
                |_| Resolution::always(Choice::Overwrite),
            );
            // every link made stays inside
            for (p, what) in snapshot(&dest) {
                if let Some(t) = what.strip_prefix("-> ") {
                    assert!(
                        path::link_stays_inside(&p, OsStr::new(t)),
                        "{name} #{i}: {p:?} -> {t}"
                    );
                }
            }
            fs::remove_dir_all(&dest).unwrap();
            fs::remove_file(&case).unwrap();
        }
    }
    assert_eq!(snapshot(&outside), before);
    assert!(!tmp.path().join("up.txt").exists());
    assert!(opened_ok > 0, "some mutations still open");
}

#[test]
fn names_round_trip_as_bytes() {
    // UTF-8 names in a zip are UTF-8 (the flag is set), non-UTF-8 bytes survive a tar
    let tmp = tempfile::tempdir().unwrap();
    let zip = tmp.path().join("u.zip");
    build(
        &zip,
        WriteFormat::Zip,
        filter::NONE,
        None,
        &[file("ünï/cödé.txt", b"u")],
    );
    assert_eq!(raw_names(&zip), vec![OsString::from("ünï/cödé.txt")]);
    let tar = tmp.path().join("b.tar");
    let mut odd = file("x", b"b");
    odd.path = b"caf\xe9/\xff.txt".to_vec();
    build(&tar, WriteFormat::Tar, filter::NONE, None, &[odd]);
    assert_eq!(
        raw_names(&tar),
        vec![OsString::from_vec(b"caf\xe9/\xff.txt".to_vec())]
    );
    let a = backend(tmp.path());
    let rows = list(&a, inside(&tar, "")).unwrap();
    assert!(rows.contains_key(OsStr::from_bytes(b"caf\xe9")));
}

#[test]
fn archive_names_and_mime_types() {
    assert!(is_archive_name(OsStr::new("x.tar.zst")));
    assert!(is_archive_name(OsStr::new("X.ZIP")));
    assert!(!is_archive_name(OsStr::new("x.txt")));
    assert!(is_archive_mime("application/vnd.debian.binary-package"));
    assert_eq!(stem(OsStr::new("backup.tar.xz")), OsString::from("backup"));
}

/// The file it would replace stays when the hard link can't be made.
#[test]
fn a_hard_link_that_fails_leaves_the_old_file() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("a.tar");
    build(
        &archive,
        WriteFormat::Tar,
        filter::NONE,
        None,
        &[file("first.txt", b"new"), hard("second.txt", "first.txt")],
    );
    let dest = tmp.path().join("dest");
    fs::create_dir(&dest).unwrap();
    fs::write(dest.join("second.txt"), "old").unwrap();
    for gone in [true, false] {
        let first = dest.join("first.txt");
        let f = run(
            Box::new(Extract::new(
                backend(tmp.path()),
                Loc::Local(archive.clone()),
                Selection::All,
                dest.clone(),
            )),
            move |_| {
                if gone {
                    // nothing to link to any more
                    fs::remove_file(&first).unwrap();
                }
                Resolution::once(Choice::Overwrite)
            },
        );
        assert_eq!(f.failed.len(), usize::from(gone), "{:?}", f.failed);
        let want: &[u8] = if gone { b"old" } else { b"new" };
        assert_eq!(fs::read(dest.join("second.txt")).unwrap(), want);
        let left: Vec<_> = fs::read_dir(&dest)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), if gone { 1 } else { 2 }, "{left:?}");
    }
}

/// A file that gets shorter while it is added, or can't be read to its end, is reported and the
/// rest of the archive is made. Files in `/sys` say 4096 bytes and hold a few.
#[test]
fn a_file_that_shrinks_is_reported() {
    let short = Path::new("/sys/kernel/mm/transparent_hugepage/enabled");
    if !fs::metadata(short).is_ok_and(|m| m.len() == 4096) {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let good = tmp.path().join("good.txt");
    fs::write(&good, "good").unwrap();
    let dest = tmp.path().join("a.zip");
    let f = run(
        Box::new(Compress::new(
            vec![short.to_path_buf(), good],
            dest.clone(),
            CompressOpts::default(),
        )),
        never,
    );
    assert!(f.fatal.is_none(), "{:?}", f.fatal);
    assert_eq!(f.failed.len(), 1, "{:?}", f.failed);
    assert!(f.failed[0].to_string().contains("enabled"), "{}", f.failed[0]);
    let a = backend(tmp.path());
    assert_eq!(read_all(&a, &inside(&dest, "good.txt")).unwrap(), b"good");
}
