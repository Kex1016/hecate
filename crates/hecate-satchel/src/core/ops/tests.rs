//! Transfers against random trees, with and without faults, and undo of what they did.
//!
//! The property every case checks: **no file is ever lost or left half-written.** After a copy
//! the source is untouched and every file at the destination is a whole copy. After a move,
//! every file of the original tree exists whole in at least one of the two places (both only
//! when the report says removing the source failed). No temporary file is left anywhere. Undo
//! then brings the source back exactly.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::copy::temp_files_in;
use super::fault::{Faults, Point};
use super::testutil::{Node, Snapshot, next, random_tree, snapshot};
use super::*;
use crate::core::trash::tests::with_home_trash;
use crate::core::undo::{Record, undo};

const POINTS: &[Point] = &[
    Point::OpenSource,
    Point::Create,
    Point::Read,
    Point::Write,
    Point::Sync,
    Point::Attrs,
    Point::Rename,
    Point::MoveRename,
    Point::Unlink,
    Point::Rmdir,
];
const ERRNOS: &[i32] = &[
    libc::ENOSPC,
    libc::EIO,
    libc::EACCES,
    libc::ENOENT,
    libc::EROFS,
    libc::EDQUOT,
];

fn never(_: &Conflict) -> Resolution {
    panic!("no conflict expected")
}

fn files(s: &Snapshot) -> impl Iterator<Item = (&PathBuf, &Node)> {
    s.iter().filter(|(_, n)| !matches!(n, Node::Dir { .. }))
}

/// Every file or link in `dst` is the same as in `src` (a subset, never a partial file).
fn assert_whole_subset(src: &Snapshot, dst: &Snapshot, what: &str) {
    for (rel, node) in files(dst) {
        assert_eq!(
            src.get(rel),
            Some(node),
            "{what}: {} differs from its source",
            rel.display()
        );
    }
}

fn faulty(seed: &mut u64) -> (Ctx, String) {
    let point = POINTS[(next(seed) % POINTS.len() as u64) as usize];
    let errno = ERRNOS[(next(seed) % ERRNOS.len() as u64) as usize];
    let skip = (next(seed) % 6) as usize;
    let sticky = next(seed).is_multiple_of(3);
    let faults = if sticky {
        Faults::new().fail_from(point, skip, errno)
    } else {
        Faults::new().fail(point, skip, errno)
    };
    let ctx = Ctx {
        faults: Some(Arc::new(faults)),
        ..Ctx::new()
    };
    (
        ctx,
        format!("{point:?} errno {errno} skip {skip} sticky {sticky}"),
    )
}

/// Cross-filesystem moves inside one temporary folder: every rename a move tries fails with
/// EXDEV, so the move takes the copy-check-remove path.
fn cross_device(faults: Faults) -> Faults {
    faults.fail_from(Point::MoveRename, 0, libc::EXDEV)
}

#[test]
fn copy_random_trees() {
    for seed0 in 1..=40u64 {
        let mut seed = seed0 * 0x9e37_79b9;
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        random_tree(&src.join("tree"), &mut seed, 3);
        let before = snapshot(&src);
        let dst = dir.path().join("dst");
        std::fs::create_dir(&dst).unwrap();
        let ctx = Ctx::new();
        let report = Transfer::new(&ctx, Mode::Copy, CopyOpts::default(), &mut never)
            .into_dir(&[src.join("tree")], &dst);
        assert!(report.is_clean(), "seed {seed0}: {:?}", report.failed);
        assert_eq!(report.done, vec![Done::Created(dst.join("tree"))]);
        assert_eq!(snapshot(&dst), before, "seed {seed0}: copy differs");
        assert_eq!(snapshot(&src), before, "seed {seed0}: source changed");
        assert!(temp_files_in(dir.path()).is_empty());
    }
}

#[test]
fn move_random_trees_across_filesystems_and_undo() {
    with_home_trash(|_| {
        for seed0 in 1..=25u64 {
            let mut seed = seed0 * 0x85eb_ca6b;
            let dir = tempfile::tempdir().unwrap();
            let src = dir.path().join("src");
            random_tree(&src.join("tree"), &mut seed, 3);
            let before = snapshot(&src);
            let dst = dir.path().join("dst");
            std::fs::create_dir(&dst).unwrap();
            let ctx = Ctx {
                faults: Some(Arc::new(cross_device(Faults::new()))),
                ..Ctx::new()
            };
            let report = Transfer::new(&ctx, Mode::Move, CopyOpts::default(), &mut never)
                .into_dir(&[src.join("tree")], &dst);
            assert!(report.is_clean(), "seed {seed0}: {:?}", report.failed);
            assert_eq!(snapshot(&dst), before, "seed {seed0}");
            assert!(!src.join("tree").exists());
            assert_eq!(
                report.done,
                vec![Done::Moved {
                    from: src.join("tree"),
                    to: dst.join("tree")
                }]
            );

            let record = Record::from_transfer(&report).unwrap();
            let back = undo(
                &Ctx {
                    faults: Some(Arc::new(cross_device(Faults::new()))),
                    ..Ctx::new()
                },
                &record,
                &mut never,
            );
            assert!(back.failed.is_empty(), "{:?}", back.failed);
            assert_eq!(snapshot(&src), before, "seed {seed0}: undo didn't bring it back");
            assert!(!dst.join("tree").exists());
        }
    });
}

#[test]
fn copy_with_faults_never_loses_or_half_writes() {
    with_home_trash(|_| {
        for seed0 in 1..=150u64 {
            let mut seed = seed0 * 0xc2b2_ae35;
            let dir = tempfile::tempdir().unwrap();
            let src = dir.path().join("src");
            random_tree(&src.join("tree"), &mut seed, 2);
            let before = snapshot(&src);
            let dst = dir.path().join("dst");
            std::fs::create_dir(&dst).unwrap();
            let (ctx, what) = faulty(&mut seed);
            let opts = CopyOpts {
                fsync: next(&mut seed).is_multiple_of(2),
                ..CopyOpts::default()
            };
            let report =
                Transfer::new(&ctx, Mode::Copy, opts, &mut never).into_dir(&[src.join("tree")], &dst);
            let what = format!("seed {seed0} ({what})");
            assert_eq!(snapshot(&src), before, "{what}: source changed");
            assert!(temp_files_in(dir.path()).is_empty(), "{what}: temp file left");
            let copied = snapshot(&dst);
            let rebased: Snapshot = copied.into_iter().collect();
            assert_whole_subset(&before, &rebased, &what);
            if let Some(f) = &report.fatal {
                assert!(is_fatal(f), "{what}: {f}");
            }
            // undo takes the (partial) copy away, into the trash
            if let Some(record) = Record::from_transfer(&report) {
                let r = undo(&Ctx::new(), &record, &mut never);
                assert!(r.failed.is_empty(), "{what}: {:?}", r.failed);
                assert!(!dst.join("tree").exists(), "{what}: undo left the copy");
            }
        }
    });
}

#[test]
fn move_with_faults_keeps_every_file_somewhere_and_undo_restores() {
    with_home_trash(|_| {
        for seed0 in 1..=200u64 {
            let mut seed = seed0 * 0x27d4_eb2f;
            let dir = tempfile::tempdir().unwrap();
            let src = dir.path().join("src");
            random_tree(&src.join("tree"), &mut seed, 2);
            let before = snapshot(&src);
            let dst = dir.path().join("dst");
            std::fs::create_dir(&dst).unwrap();
            let (point, errno, skip, sticky) = pick(&mut seed);
            let base = if sticky {
                Faults::new().fail_from(point, skip, errno)
            } else {
                Faults::new().fail(point, skip, errno)
            };
            // across filesystems (the interesting path) unless the rename itself is what fails
            let faults = if point == Point::MoveRename {
                base
            } else {
                cross_device(base)
            };
            let ctx = Ctx {
                faults: Some(Arc::new(faults)),
                ..Ctx::new()
            };
            let what = format!("{point:?} errno {errno} skip {skip} sticky {sticky}");
            let report = Transfer::new(&ctx, Mode::Move, CopyOpts::default(), &mut never)
                .into_dir(&[src.join("tree")], &dst);
            let what = format!("seed {seed0} ({what})");
            assert!(temp_files_in(dir.path()).is_empty(), "{what}: temp file left");

            // every file of the original exists whole in at least one place
            let (now_src, now_dst) = (snapshot(&src), snapshot(&dst));
            for (rel, node) in files(&before) {
                let a = now_src.get(rel) == Some(node);
                let b = now_dst.get(rel) == Some(node);
                assert!(a || b, "{what}: {} is lost", rel.display());
                if a && b {
                    assert!(
                        !report.is_clean(),
                        "{what}: {} in both places without a reported error",
                        rel.display()
                    );
                }
            }
            // and nothing partial anywhere
            assert_whole_subset(&before, &now_dst, &what);
            assert_whole_subset(&before, &now_src, &what);

            // undo puts the source back exactly
            if let Some(record) = Record::from_transfer(&report) {
                let r = undo(
                    &Ctx {
                        faults: Some(Arc::new(cross_device(Faults::new()))),
                        ..Ctx::new()
                    },
                    &record,
                    &mut never,
                );
                assert!(r.failed.is_empty(), "{what}: undo failed: {:?}", r.failed);
            }
            assert_eq!(snapshot(&src), before, "{what}: undo didn't restore the source");
            assert!(
                temp_files_in(dir.path()).is_empty(),
                "{what}: temp file left by undo"
            );
        }
    });
}

fn pick(seed: &mut u64) -> (Point, i32, usize, bool) {
    (
        POINTS[(next(seed) % POINTS.len() as u64) as usize],
        ERRNOS[(next(seed) % ERRNOS.len() as u64) as usize],
        (next(seed) % 8) as usize,
        next(seed).is_multiple_of(3),
    )
}

fn write(p: &Path, data: &[u8]) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, data).unwrap();
}

#[test]
fn conflicts_overwrite_skip_keep_both_merge() {
    let dir = tempfile::tempdir().unwrap();
    let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
    write(&src.join("a.txt"), b"new a");
    write(&src.join("b.txt"), b"new b");
    write(&src.join("c.txt"), b"new c");
    write(&src.join("folder/inner.txt"), b"new inner");
    write(&src.join("folder/only-new"), b"x");
    write(&dst.join("a.txt"), b"old a");
    write(&dst.join("b.txt"), b"old b");
    write(&dst.join("c.txt"), b"old c");
    write(&dst.join("folder/inner.txt"), b"old inner");
    write(&dst.join("folder/only-old"), b"y");

    let mut asked = vec![];
    let mut ask = |c: &Conflict| {
        asked.push(c.dst.file_name().unwrap().to_owned());
        match c.dst.file_name().unwrap().to_str().unwrap() {
            "a.txt" => Resolution::once(Choice::Overwrite),
            "b.txt" => Resolution::once(Choice::Skip),
            "c.txt" => Resolution::once(Choice::KeepBoth),
            "folder" => Resolution::once(Choice::Merge),
            "inner.txt" => Resolution::once(Choice::KeepBoth),
            other => panic!("{other}"),
        }
    };
    let ctx = Ctx::new();
    let sources: Vec<PathBuf> = ["a.txt", "b.txt", "c.txt", "folder"]
        .iter()
        .map(|n| src.join(n))
        .collect();
    let report = Transfer::new(&ctx, Mode::Copy, CopyOpts::default(), &mut ask).into_dir(&sources, &dst);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(std::fs::read(dst.join("a.txt")).unwrap(), b"new a");
    assert_eq!(std::fs::read(dst.join("b.txt")).unwrap(), b"old b");
    assert_eq!(std::fs::read(dst.join("c.txt")).unwrap(), b"old c");
    assert_eq!(std::fs::read(dst.join("c (1).txt")).unwrap(), b"new c");
    assert_eq!(std::fs::read(dst.join("folder/inner.txt")).unwrap(), b"old inner");
    assert_eq!(
        std::fs::read(dst.join("folder/inner (1).txt")).unwrap(),
        b"new inner"
    );
    assert!(dst.join("folder/only-old").exists() && dst.join("folder/only-new").exists());
    assert_eq!(report.skipped, vec![src.join("b.txt")]);
    assert!(report.done.contains(&Done::Replaced(dst.join("a.txt"))));
    assert!(report.done.contains(&Done::Created(dst.join("folder/only-new"))));
    assert_eq!(asked.len(), 5);
}

#[test]
fn apply_to_rest_sticks_per_kind() {
    let dir = tempfile::tempdir().unwrap();
    let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
    for n in ["1", "2", "3"] {
        write(&src.join(n), b"new");
        write(&dst.join(n), b"old");
    }
    let mut count = 0;
    let mut ask = |_: &Conflict| {
        count += 1;
        Resolution::always(Choice::Skip)
    };
    let sources: Vec<PathBuf> = ["1", "2", "3"].iter().map(|n| src.join(n)).collect();
    let report =
        Transfer::new(&Ctx::new(), Mode::Copy, CopyOpts::default(), &mut ask).into_dir(&sources, &dst);
    assert_eq!(count, 1);
    assert_eq!(report.skipped.len(), 3);
}

#[test]
fn cancel_from_a_conflict_stops_everything() {
    let dir = tempfile::tempdir().unwrap();
    let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
    write(&src.join("1"), b"new");
    write(&src.join("2"), b"new");
    write(&dst.join("1"), b"old");
    let mut ask = |_: &Conflict| Resolution::once(Choice::Cancel);
    let report = Transfer::new(&Ctx::new(), Mode::Copy, CopyOpts::default(), &mut ask)
        .into_dir(&[src.join("1"), src.join("2")], &dst);
    assert!(report.fatal.as_ref().is_some_and(Error::is_cancelled));
    assert!(!dst.join("2").exists());
}

#[test]
fn paste_onto_itself_and_into_itself() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("d/f.txt"), b"x");
    let d = dir.path().join("d");
    // copy into the folder it's in: a numbered copy, no question
    let report = Transfer::new(&Ctx::new(), Mode::Copy, CopyOpts::default(), &mut never)
        .into_dir(&[d.join("f.txt")], &d);
    assert_eq!(report.done, vec![Done::Created(d.join("f (1).txt"))]);
    // move onto itself: nothing happens
    let report = Transfer::new(&Ctx::new(), Mode::Move, CopyOpts::default(), &mut never)
        .into_dir(&[d.join("f.txt")], &d);
    assert!(report.done.is_empty() && report.is_clean());
    // a folder into itself is refused
    let report = Transfer::new(&Ctx::new(), Mode::Copy, CopyOpts::default(), &mut never)
        .into_dir(std::slice::from_ref(&d), &d.join("sub"));
    assert_eq!(report.failed.len(), 1);
    // a folder file conflict can't overwrite
    write(&dir.path().join("e/f.txt/x"), b"");
    let mut ask = |_: &Conflict| Resolution::once(Choice::Overwrite);
    let report = Transfer::new(&Ctx::new(), Mode::Copy, CopyOpts::default(), &mut ask)
        .into_dir(&[d.join("f.txt")], &dir.path().join("e"));
    assert_eq!(report.failed.len(), 1);
    assert!(dir.path().join("e/f.txt/x").exists());
}

#[test]
fn enospc_ends_the_transfer_and_reports_it() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    for i in 0..10 {
        write(&src.join(format!("f{i}")), &[1u8; 1000]);
    }
    let dst = dir.path().join("dst");
    std::fs::create_dir(&dst).unwrap();
    let ctx = Ctx {
        faults: Some(Arc::new(Faults::new().fail_from(Point::Write, 3, libc::ENOSPC))),
        ..Ctx::new()
    };
    let opts = CopyOpts {
        reflink: Reflink::Never,
        ..CopyOpts::default()
    };
    let report = Transfer::new(&ctx, Mode::Copy, opts, &mut never).into_dir(std::slice::from_ref(&src), &dst);
    let fatal = report.fatal.expect("ENOSPC must end it");
    assert_eq!(fatal.kind(), crate::core::vfs::ErrorKind::NoSpace);
    let made = std::fs::read_dir(dst.join("src")).unwrap().count();
    assert!(made < 10, "it went on after ENOSPC");
    assert!(temp_files_in(dir.path()).is_empty());
    // the folder created for the copy is in the report, so undo can take it away
    assert_eq!(report.done, vec![Done::Created(dst.join("src"))]);
}

#[test]
fn eacces_on_one_file_goes_on_with_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    for i in 0..4 {
        write(&src.join(format!("f{i}")), b"data");
    }
    let dst = dir.path().join("dst");
    std::fs::create_dir(&dst).unwrap();
    let ctx = Ctx {
        faults: Some(Arc::new(Faults::new().fail(Point::OpenSource, 1, libc::EACCES))),
        ..Ctx::new()
    };
    let report = Transfer::new(&ctx, Mode::Copy, CopyOpts::default(), &mut never)
        .into_dir(std::slice::from_ref(&src), &dst);
    assert!(report.fatal.is_none());
    assert_eq!(report.failed.len(), 1);
    assert_eq!(
        report.failed[0].kind(),
        crate::core::vfs::ErrorKind::PermissionDenied
    );
    assert_eq!(std::fs::read_dir(dst.join("src")).unwrap().count(), 3);
}

/// The destination is inside the source, which only the disk can tell.
#[test]
fn a_folder_is_not_copied_into_itself_through_a_link() {
    for (mode, merge) in [(Mode::Copy, false), (Mode::Copy, true), (Mode::Move, false)] {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("A");
        std::fs::create_dir_all(a.join("sub")).unwrap();
        std::fs::write(a.join("f"), b"x").unwrap();
        if merge {
            std::fs::create_dir(a.join("A")).unwrap();
        }
        for (link, target) in [("to-it", "A"), ("below-it", "A/sub")] {
            let link = dir.path().join(link);
            std::os::unix::fs::symlink(target, &link).unwrap();
            let before = snapshot(dir.path());
            let ctx = Ctx::new();
            let mut ask = |_: &Conflict| Resolution::always(Choice::Merge);
            let report = Transfer::new(&ctx, mode, CopyOpts::default(), &mut ask)
                .into_dir(std::slice::from_ref(&a), &link);
            assert!(report.fatal.is_none() && report.done.is_empty(), "{report:?}");
            assert_eq!(report.failed.len(), 1);
            let said = report.failed[0].to_string();
            assert!(said.contains("can't go inside itself"), "{said}");
            assert_eq!(snapshot(dir.path()), before);
        }
    }
}

/// Beside the source through a link is not inside it.
#[test]
fn a_folder_copied_next_to_itself_through_a_link_is_numbered() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("here/A")).unwrap();
    std::os::unix::fs::symlink("here", dir.path().join("link")).unwrap();
    let ctx = Ctx::new();
    let report = Transfer::new(&ctx, Mode::Copy, CopyOpts::default(), &mut never)
        .into_dir(&[dir.path().join("here/A")], &dir.path().join("link"));
    assert!(report.is_clean(), "{report:?}");
    assert!(dir.path().join("here/A (1)").is_dir());
}

/// A phone, a network share or a drive mounted for someone else takes the bytes and refuses the
/// mode or the times: the copy is still a copy.
#[test]
fn a_destination_that_keeps_no_attributes_still_gets_the_file() {
    for point in [Point::Mode, Point::Times] {
        for errno in [libc::EPERM, libc::EOPNOTSUPP, libc::ENOSYS, libc::EINVAL] {
            for mode in [Mode::Copy, Mode::Move] {
                let dir = tempfile::tempdir().unwrap();
                let (src, dst) = (dir.path().join("f"), dir.path().join("dst"));
                std::fs::write(&src, b"the bytes").unwrap();
                std::fs::create_dir(&dst).unwrap();
                let faults = cross_device(Faults::new()).fail_from(point, 0, errno);
                let ctx = Ctx {
                    faults: Some(Arc::new(faults)),
                    ..Ctx::new()
                };
                let report = Transfer::new(&ctx, mode, CopyOpts::default(), &mut never)
                    .into_dir(std::slice::from_ref(&src), &dst);
                assert!(report.is_clean(), "{point:?} {errno}: {:?}", report.failed);
                assert_eq!(std::fs::read(dst.join("f")).unwrap(), b"the bytes");
                assert_eq!(src.exists(), mode == Mode::Copy);
            }
        }
        // a failing disk is no such refusal
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("f");
        std::fs::write(&src, b"x").unwrap();
        let dst = dir.path().join("dst");
        std::fs::create_dir(&dst).unwrap();
        let ctx = Ctx {
            faults: Some(Arc::new(Faults::new().fail(point, 0, libc::EIO))),
            ..Ctx::new()
        };
        let report = Transfer::new(&ctx, Mode::Copy, CopyOpts::default(), &mut never).into_dir(&[src], &dst);
        assert!(!report.is_clean());
        assert!(!dst.join("f").exists());
    }
}

/// `copy_file_range` says only that something failed: the plain read and write that follow say
/// which side, and a source that can't be read costs that file, not the rest.
#[test]
fn an_unreadable_file_is_named_and_the_rest_is_copied() {
    let dir = tempfile::tempdir().unwrap();
    let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
    for n in ["a", "b", "c"] {
        write(&src.join(n), b"data");
    }
    std::fs::create_dir(&dst).unwrap();
    let go = |faults: Faults| {
        let ctx = Ctx {
            faults: Some(Arc::new(faults)),
            ..Ctx::new()
        };
        let opts = CopyOpts {
            reflink: Reflink::Never,
            ..CopyOpts::default()
        };
        Transfer::new(&ctx, Mode::Copy, opts, &mut never).into_dir(std::slice::from_ref(&src), &dst)
    };
    let r = go(Faults::new().fail(Point::Read, 1, libc::EIO));
    assert!(r.fatal.is_none(), "{r:?}");
    assert_eq!(r.failed.len(), 1);
    assert!(
        matches!(&r.failed[0], Error::Io { op: Op::Read, path, .. } if *path == src.join("b")),
        "{r:?}"
    );
    assert!(dst.join("src/a").exists() && dst.join("src/c").exists() && !dst.join("src/b").exists());
    std::fs::remove_dir_all(dst.join("src")).unwrap();

    let r = go(Faults::new().fail(Point::CopyRange, 1, libc::EIO));
    assert!(r.is_clean(), "{r:?}");
    assert_eq!(std::fs::read(dst.join("src/b")).unwrap(), b"data");
}

#[test]
fn folders_keep_their_extended_attributes() {
    use rustix::fs::{XattrFlags, getxattr, setxattr};
    for mode in [Mode::Copy, Mode::Move] {
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
        write(&src.join("sub/f"), b"x");
        std::fs::create_dir(&dst).unwrap();
        for d in [&src, &src.join("sub")] {
            if setxattr(d, "user.tag", b"red", XattrFlags::empty()).is_err() {
                return; // this filesystem has none
            }
        }
        let ctx = Ctx {
            faults: Some(Arc::new(cross_device(Faults::new()))),
            ..Ctx::new()
        };
        let r = Transfer::new(&ctx, mode, CopyOpts::default(), &mut never)
            .into_dir(std::slice::from_ref(&src), &dst);
        assert!(r.is_clean(), "{r:?}");
        for d in [dst.join("src"), dst.join("src/sub")] {
            let mut v = [0u8; 8];
            let n = getxattr(&d, "user.tag", &mut v[..]).unwrap_or(0);
            assert_eq!(&v[..n], b"red", "{mode:?} {}", d.display());
        }
    }
}

/// A move across drives takes the source away only while it is still what was copied: another
/// program may save it meanwhile, and a drive reached two ways shows the new copy as the source.
#[test]
fn a_source_that_is_no_longer_what_was_copied_is_kept() {
    for same_file in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        std::fs::write(a.join("f"), b"first").unwrap();
        std::fs::write(b.join("f"), b"old").unwrap();
        let copy = b.join("f");
        let faults = Faults::new().run(Point::Unlink, 0, move |src| {
            if same_file {
                std::fs::remove_file(src).unwrap();
                std::fs::hard_link(&copy, src).unwrap();
            } else {
                std::fs::write(src, b"second").unwrap();
            }
        });
        let ctx = Ctx {
            faults: Some(Arc::new(cross_device(faults))),
            ..Ctx::new()
        };
        let mut over = |_: &Conflict| Resolution {
            choice: Choice::Overwrite,
            apply_to_rest: false,
        };
        let report =
            Transfer::new(&ctx, Mode::Move, CopyOpts::default(), &mut over).into_dir(&[a.join("f")], &b);
        let want: &[u8] = if same_file { b"first" } else { b"second" };
        assert_eq!(std::fs::read(a.join("f")).unwrap(), want);
        assert_eq!(std::fs::read(b.join("f")).unwrap(), b"first");
        assert_eq!(report.failed.len(), 1, "{:?}", report.failed);
    }
}

/// The other ways a file can be pasted over itself, as the user.
#[test]
fn a_move_over_the_same_file_loses_neither_name() {
    for source in ["a/d/f", "a/d"] {
        let dir = tempfile::tempdir().unwrap();
        for d in ["a/d", "b/d"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        std::fs::write(dir.path().join("a/d/f"), b"x").unwrap();
        std::fs::hard_link(dir.path().join("a/d/f"), dir.path().join("b/d/f")).unwrap();
        std::os::unix::fs::symlink("a", dir.path().join("via")).unwrap();
        let before = snapshot(dir.path());
        let src = dir.path().join(source);
        for to in ["a", "via", "b"] {
            let dest = dir.path().join(source.replacen('a', to, 1));
            let mut over = |_: &Conflict| Resolution {
                choice: Choice::Merge,
                apply_to_rest: false,
            };
            for faults in [Faults::new(), cross_device(Faults::new())] {
                let ctx = Ctx {
                    faults: Some(Arc::new(faults)),
                    ..Ctx::new()
                };
                let _ = Transfer::new(&ctx, Mode::Move, CopyOpts::default(), &mut over)
                    .into_dir(std::slice::from_ref(&src), dest.parent().unwrap());
                assert_eq!(snapshot(dir.path()), before, "{source} {to}");
            }
        }
    }
}
