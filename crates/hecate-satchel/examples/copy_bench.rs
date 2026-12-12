//! Copies one big file and a tree of small files with the engine and with `cp -a --reflink=auto`,
//! and prints both times. `cargo run --release --example copy_bench -- <scratch dir> [MiB] [files]`,
//! or `-- --one <src> <dst>` for one engine copy to profile.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use hecate_satchel::core::ops::{CopyOpts, Ctx, Mode, Resolution, Transfer};

fn engine(src: &Path, dst: &Path) -> Duration {
    let ctx = Ctx::new();
    let mut ask = |_: &hecate_satchel::core::ops::Conflict| {
        Resolution::always(hecate_satchel::core::ops::Choice::Cancel)
    };
    let t = Instant::now();
    let report =
        Transfer::new(&ctx, Mode::Copy, CopyOpts::default(), &mut ask).pairs(&[(src.into(), dst.into())]);
    let took = t.elapsed();
    assert!(report.failed.is_empty() && report.fatal.is_none(), "{report:?}");
    took
}

fn cp(src: &Path, dst: &Path) -> Duration {
    let t = Instant::now();
    let ok = Command::new("cp")
        .arg("-a")
        .arg("--reflink=auto")
        .arg(src)
        .arg(dst)
        .status()
        .unwrap();
    assert!(ok.success());
    t.elapsed()
}

fn sync() {
    let _ = Command::new("sync").status();
}

/// Runs the engine and `cp` `runs` times each, alternating which goes first, and returns
/// the median time of each.
fn race(runs: usize, mut one: impl FnMut(usize) -> (Duration, Duration)) -> (Duration, Duration) {
    let (mut e, mut c): (Vec<_>, Vec<_>) = (0..runs).map(&mut one).unzip();
    e.sort();
    c.sort();
    (e[runs / 2], c[runs / 2])
}

/// One engine copy and one `cp` of `src`, in the order `i` picks, each into a fresh name that
/// is removed (and synced) before the next.
fn bench_one(root: &Path, src: &Path, i: usize, dir: bool) -> (Duration, Duration) {
    let run = |engine_side: bool| {
        let d = root.join(format!("out-{i}-{engine_side}"));
        let t = if engine_side { engine(src, &d) } else { cp(src, &d) };
        if dir {
            fs::remove_dir_all(&d).unwrap();
        } else {
            fs::remove_file(&d).unwrap();
        }
        sync();
        t
    };
    if i.is_multiple_of(2) {
        let e = run(true);
        (e, run(false))
    } else {
        let c = run(false);
        (run(true), c)
    }
}

fn main() {
    let mut args = std::env::args().skip(1).peekable();
    // `--one <src> <dst>`: a single engine copy, for strace or perf
    if args.peek().is_some_and(|a| a == "--one") {
        let (src, dst) = (args.nth(1).unwrap(), args.next().unwrap());
        println!("{:?}", engine(Path::new(&src), Path::new(&dst)));
        return;
    }
    let root = PathBuf::from(args.next().expect("scratch dir"));
    let mib: usize = args.next().map(|a| a.parse().unwrap()).unwrap_or(512);
    let files: usize = args.next().map(|a| a.parse().unwrap()).unwrap_or(10_000);
    fs::create_dir_all(&root).unwrap();

    let big = root.join("big");
    let mut f = fs::File::create(&big).unwrap();
    let mut chunk = vec![0u8; 1 << 20];
    let mut x = 0x9e3779b97f4a7c15u64;
    for _ in 0..mib {
        for b in chunk.iter_mut() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = x as u8;
        }
        f.write_all(&chunk).unwrap();
    }
    drop(f);

    let tree = root.join("tree");
    for i in 0..files {
        let d = tree.join(format!("d{}", i / 100));
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join(format!("f{i}.txt")),
            vec![b'a' + (i % 26) as u8; 1 + (i * 37) % 8192],
        )
        .unwrap();
    }
    sync();

    let runs = 9;
    let (e_big, c_big) = race(runs, |i| bench_one(&root, &big, i, false));
    let (e_tree, c_tree) = race(runs, |i| bench_one(&root, &tree, i, true));
    let pct = |e: Duration, c: Duration| (e.as_secs_f64() / c.as_secs_f64() - 1.0) * 100.0;
    println!(
        "big file {mib} MiB: engine {e_big:?}, cp {c_big:?} ({:+.1}%)",
        pct(e_big, c_big)
    );
    println!(
        "tree {files} files: engine {e_tree:?}, cp {c_tree:?} ({:+.1}%)",
        pct(e_tree, c_tree)
    );
    let _ = fs::remove_dir_all(&root);
}
