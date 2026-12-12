//! Test helpers: a small seeded generator, random trees and tree snapshots.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// xorshift64*: deterministic per seed, good enough to pick shapes.
pub fn next(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    x.wrapping_mul(0x2545_f491_4f6c_dd1d)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    /// Length and a hash of the bytes (the bytes themselves would flood a failing assert).
    File {
        len: u64,
        hash: u64,
        mode: u32,
    },
    Dir {
        mode: u32,
    },
    Link(PathBuf),
}

/// Relative path → what's there, for comparing trees.
pub type Snapshot = BTreeMap<PathBuf, Node>;

pub fn snapshot(root: &Path) -> Snapshot {
    fn walk(root: &Path, rel: &Path, out: &mut Snapshot) {
        let p = root.join(rel);
        let meta = std::fs::symlink_metadata(&p).unwrap();
        let node = if meta.file_type().is_symlink() {
            Node::Link(std::fs::read_link(&p).unwrap())
        } else if meta.is_dir() {
            let mut names: Vec<_> = std::fs::read_dir(&p)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            names.sort();
            for n in names {
                walk(root, &rel.join(n), out);
            }
            Node::Dir {
                mode: meta.mode() & 0o7777,
            }
        } else {
            let data = std::fs::read(&p).unwrap();
            let mut h = std::hash::DefaultHasher::new();
            std::hash::Hash::hash(&data, &mut h);
            Node::File {
                len: data.len() as u64,
                hash: std::hash::Hasher::finish(&h),
                mode: meta.mode() & 0o7777,
            }
        };
        out.insert(rel.to_path_buf(), node);
    }
    let mut out = Snapshot::new();
    walk(root, Path::new(""), &mut out);
    out.remove(Path::new(""));
    out
}

fn name(seed: &mut u64, i: usize) -> OsString {
    const PARTS: &[&[u8]] = &[
        b"a",
        b"B",
        b"10",
        b"2",
        b" ",
        b".",
        b"\xc3\xa9",
        b"\xff",
        b"-",
        b"(1)",
        b"txt",
        b"tar.gz",
    ];
    let mut v = Vec::new();
    for _ in 0..1 + next(seed) % 4 {
        v.extend_from_slice(PARTS[(next(seed) % PARTS.len() as u64) as usize]);
    }
    // unique within its folder, never "." or ".."
    v.extend_from_slice(format!("_{i}").as_bytes());
    OsString::from_vec(v)
}

/// A random tree under `root`: folders up to `depth` deep, files of 0 B to ~300 KB (some
/// sparse), symlinks (relative, absolute, dangling), awkward names.
pub fn random_tree(root: &Path, seed: &mut u64, depth: u32) {
    std::fs::create_dir_all(root).unwrap();
    let count = 1 + next(seed) % 6;
    for i in 0..count as usize {
        let p = root.join(name(seed, i));
        match next(seed) % 10 {
            0..=1 if depth > 0 => {
                random_tree(&p, seed, depth - 1);
                if next(seed).is_multiple_of(4) {
                    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o750)).unwrap();
                }
            }
            2 => {
                let target = match next(seed) % 3 {
                    0 => PathBuf::from("../elsewhere"),
                    1 => PathBuf::from("/nonexistent/target"),
                    _ => PathBuf::from("."),
                };
                std::os::unix::fs::symlink(target, &p).unwrap();
            }
            3 => {
                let f = std::fs::File::create(&p).unwrap();
                f.set_len(1 << 20).unwrap();
                rustix::io::pwrite(&f, b"island", 1000 + next(seed) % 500_000).unwrap();
            }
            _ => {
                let len = match next(seed) % 4 {
                    0 => 0,
                    1 => next(seed) % 100,
                    _ => next(seed) % 300_000,
                } as usize;
                let mut s = next(seed);
                let data: Vec<u8> = (0..len).map(|_| (next(&mut s) >> 56) as u8).collect();
                std::fs::write(&p, data).unwrap();
                let mode = [0o644, 0o600, 0o755, 0o444][(next(seed) % 4) as usize];
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
            }
        }
    }
}
