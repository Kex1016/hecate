//! Copies one big file and a tree of small files with the engine and with `cp -a --reflink=auto`,
//! and prints both times. `cargo run --release --example copy_bench -- <scratch dir> [MiB] [files]`.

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

fn best(runs: usize, f: impl FnMut(usize) -> Duration) -> Duration {
    (0..runs).map(f).min().unwrap()
}

fn main() {
    let mut args = std::env::args().skip(1);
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

    let fresh = |name: &str, i: usize| {
        let p = root.join(format!("{name}-{i}"));
        let _ = fs::remove_dir_all(&p);
        let _ = fs::remove_file(&p);
        p
    };
    let runs = 3;
    let e_big = best(runs, |i| {
        let d = fresh("e-big", i);
        let t = engine(&big, &d);
        fs::remove_file(&d).unwrap();
        sync();
        t
    });
    let c_big = best(runs, |i| {
        let d = fresh("c-big", i);
        let t = cp(&big, &d);
        fs::remove_file(&d).unwrap();
        sync();
        t
    });
    let e_tree = best(runs, |i| {
        let d = fresh("e-tree", i);
        let t = engine(&tree, &d);
        fs::remove_dir_all(&d).unwrap();
        sync();
        t
    });
    let c_tree = best(runs, |i| {
        let d = fresh("c-tree", i);
        let t = cp(&tree, &d);
        fs::remove_dir_all(&d).unwrap();
        sync();
        t
    });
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
