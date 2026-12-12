//! Decode-ahead: a small pool decodes the current still first, then its neighbours (next before
//! previous, nearest first), and keeps what it decoded within a byte budget, so next/previous
//! in the viewer and moving through a folder in Satchel are instant.
//!
//! It is generic over what a decoded still becomes (`prepare` runs on the worker): the widget
//! layer turns the pixels into an iced image handle there without copying them.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use crate::decode::{self, Still};

/// What [`Prefetcher::get`] has for a file.
#[derive(Debug, Clone)]
pub enum Loaded<T> {
    Ready(Arc<T>),
    /// Decoding failed: show it with mpv, or say why.
    Failed(Arc<str>),
    /// Queued or decoding; `notify` fires when it is done.
    Pending,
}

enum Slot<T> {
    Queued,
    Loading,
    Ready(Arc<T>, usize),
    Failed(Arc<str>),
}

struct State<T> {
    slots: HashMap<PathBuf, Slot<T>>,
    /// Most wanted first.
    queue: VecDeque<PathBuf>,
    /// The files around the current one: never evicted.
    window: Vec<PathBuf>,
    /// Ready entries, least recently used first.
    lru: VecDeque<PathBuf>,
    bytes: usize,
    quit: bool,
}

struct Inner<T> {
    state: Mutex<State<T>>,
    work: Condvar,
    budget: usize,
    opts: decode::Options,
    prepare: Box<dyn Fn(Still) -> (T, usize) + Send + Sync>,
    notify: Box<dyn Fn(&Path) + Send + Sync>,
}

/// The decode-ahead pool.
pub struct Prefetcher<T: Send + Sync + 'static> {
    inner: Arc<Inner<T>>,
    workers: Vec<JoinHandle<()>>,
}

impl<T: Send + Sync + 'static> Prefetcher<T> {
    /// `workers` threads, keeping about `budget` bytes of decoded stills. `prepare` turns a
    /// still into what is cached and says its size in bytes; `notify(path)` runs on a worker
    /// when a file is ready or failed.
    pub fn new(
        workers: usize,
        budget: usize,
        opts: decode::Options,
        prepare: impl Fn(Still) -> (T, usize) + Send + Sync + 'static,
        notify: impl Fn(&Path) + Send + Sync + 'static,
    ) -> Self {
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                slots: HashMap::new(),
                queue: VecDeque::new(),
                window: Vec::new(),
                lru: VecDeque::new(),
                bytes: 0,
                quit: false,
            }),
            work: Condvar::new(),
            budget,
            opts,
            prepare: Box::new(prepare),
            notify: Box::new(notify),
        });
        let workers = (0..workers.max(1))
            .map(|i| {
                let inner = inner.clone();
                std::thread::Builder::new()
                    .name(format!("preview-decode-{i}"))
                    .spawn(move || work(&inner))
                    .expect("spawn decode worker")
            })
            .collect();
        Prefetcher { inner, workers }
    }

    /// What is cached for `path`; asks for it first in line when it isn't.
    pub fn get(&self, path: &Path) -> Loaded<T> {
        let mut s = self.inner.state.lock().unwrap();
        match s.slots.get(path) {
            Some(Slot::Ready(v, _)) => {
                let v = v.clone();
                touch(&mut s.lru, path);
                Loaded::Ready(v)
            }
            Some(Slot::Failed(e)) => Loaded::Failed(e.clone()),
            Some(Slot::Queued | Slot::Loading) => Loaded::Pending,
            None => {
                s.slots.insert(path.to_path_buf(), Slot::Queued);
                s.queue.push_front(path.to_path_buf());
                self.inner.work.notify_one();
                Loaded::Pending
            }
        }
    }

    /// The viewer is on `list[current]`: decode it, then up to `ahead` files after it and
    /// `behind` before it, nearest first, next before previous. Queued files outside that
    /// window are dropped from the queue (not from the cache).
    pub fn focus(&self, list: &[PathBuf], current: usize, ahead: usize, behind: usize) {
        if list.is_empty() {
            return;
        }
        let current = current.min(list.len() - 1);
        let mut order = vec![current];
        for d in 1..=ahead.max(behind) {
            if d <= ahead && current + d < list.len() {
                order.push(current + d);
            }
            if d <= behind && current >= d {
                order.push(current - d);
            }
        }
        let mut s = self.inner.state.lock().unwrap();
        let window: Vec<PathBuf> = order.iter().map(|&i| list[i].clone()).collect();
        // Forget queued files that are no longer wanted.
        let dropped: Vec<PathBuf> = s.queue.iter().filter(|p| !window.contains(p)).cloned().collect();
        for p in dropped {
            s.slots.remove(&p);
        }
        s.queue.clear();
        for p in &window {
            match s.slots.get(p) {
                None => {
                    s.slots.insert(p.clone(), Slot::Queued);
                    s.queue.push_back(p.clone());
                }
                Some(Slot::Queued) => s.queue.push_back(p.clone()),
                _ => {}
            }
        }
        s.window = window;
        evict(&mut s, self.inner.budget);
        self.inner.work.notify_all();
    }

    /// Drop a file (it changed on disk).
    pub fn forget(&self, path: &Path) {
        let mut s = self.inner.state.lock().unwrap();
        if let Some(Slot::Ready(_, n)) = s.slots.remove(path) {
            s.bytes -= n;
        }
        s.lru.retain(|p| p != path);
        s.queue.retain(|p| p != path);
    }

    /// Bytes of decoded stills held.
    pub fn bytes(&self) -> usize {
        self.inner.state.lock().unwrap().bytes
    }
}

impl<T: Send + Sync + 'static> Drop for Prefetcher<T> {
    fn drop(&mut self) {
        self.inner.state.lock().unwrap().quit = true;
        self.inner.work.notify_all();
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
    }
}

fn touch(lru: &mut VecDeque<PathBuf>, path: &Path) {
    if let Some(i) = lru.iter().position(|p| p == path) {
        let p = lru.remove(i).unwrap();
        lru.push_back(p);
    }
}

fn evict<T>(s: &mut State<T>, budget: usize) {
    let mut i = 0;
    while s.bytes > budget && i < s.lru.len() {
        if s.window.contains(&s.lru[i]) {
            i += 1;
            continue;
        }
        let p = s.lru.remove(i).unwrap();
        if let Some(Slot::Ready(_, n)) = s.slots.remove(&p) {
            s.bytes -= n;
        }
    }
}

fn work<T>(inner: &Inner<T>) {
    loop {
        let path = {
            let mut s = inner.state.lock().unwrap();
            loop {
                if s.quit {
                    return;
                }
                if let Some(p) = s.queue.pop_front() {
                    if matches!(s.slots.get(&p), Some(Slot::Queued)) {
                        s.slots.insert(p.clone(), Slot::Loading);
                        break p;
                    }
                    continue;
                }
                s = inner.work.wait(s).unwrap();
            }
        };
        let result = decode::decode(&path, &inner.opts).map(|still| (inner.prepare)(still));
        {
            let mut s = inner.state.lock().unwrap();
            // Forgotten while decoding: drop the result.
            if !matches!(s.slots.get(&path), Some(Slot::Loading)) {
                continue;
            }
            match result {
                Ok((v, n)) => {
                    s.slots.insert(path.clone(), Slot::Ready(Arc::new(v), n));
                    s.bytes += n;
                    s.lru.push_back(path.clone());
                    evict(&mut s, inner.budget);
                }
                Err(e) => {
                    s.slots.insert(path.clone(), Slot::Failed(e.to_string().into()));
                }
            }
        }
        (inner.notify)(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn files(dir: &Path, n: usize) -> Vec<PathBuf> {
        (0..n)
            .map(|i| {
                let p = dir.join(format!("{i}.png"));
                image::RgbaImage::from_pixel(10, 10, image::Rgba([i as u8, 0, 0, 255]))
                    .save(&p)
                    .unwrap();
                p
            })
            .collect()
    }

    fn wait(rx: &mpsc::Receiver<PathBuf>, n: usize) -> Vec<PathBuf> {
        (0..n)
            .map(|_| rx.recv_timeout(Duration::from_secs(10)).unwrap())
            .collect()
    }

    #[test]
    fn current_first_then_neighbours() {
        let d = tempfile::tempdir().unwrap();
        let list = files(d.path(), 10);
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        // One worker, so the order is the queue's.
        let p = Prefetcher::new(
            1,
            1 << 20,
            Default::default(),
            |s| {
                let n = s.bytes();
                (s, n)
            },
            move |p| {
                tx.lock().unwrap().send(p.to_path_buf()).unwrap();
            },
        );
        p.focus(&list, 5, 2, 1);
        let done = wait(&rx, 4);
        assert_eq!(
            done,
            vec![list[5].clone(), list[6].clone(), list[4].clone(), list[7].clone()]
        );
        let Loaded::Ready(s) = p.get(&list[6]) else {
            panic!("not ready")
        };
        assert_eq!(s.rgba[0], 6);
        assert!(matches!(p.get(&list[0]), Loaded::Pending));
        wait(&rx, 1);
        assert!(matches!(p.get(&list[0]), Loaded::Ready(_)));
        assert_eq!(p.bytes(), 5 * 400);
    }

    #[test]
    fn budget_keeps_the_window() {
        let d = tempfile::tempdir().unwrap();
        let list = files(d.path(), 6);
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        // Room for two stills of 400 bytes.
        let p = Prefetcher::new(
            2,
            800,
            Default::default(),
            |s| {
                let n = s.bytes();
                (s, n)
            },
            move |p| {
                tx.lock().unwrap().send(p.to_path_buf()).unwrap();
            },
        );
        p.focus(&list, 0, 1, 0);
        wait(&rx, 2);
        p.focus(&list, 4, 1, 0);
        wait(&rx, 2);
        // 0 and 1 were evicted for 4 and 5.
        assert!(p.bytes() <= 800);
        assert!(matches!(p.get(&list[4]), Loaded::Ready(_)));
        assert!(matches!(p.get(&list[5]), Loaded::Ready(_)));
        assert!(matches!(p.get(&list[0]), Loaded::Pending));
    }

    #[test]
    fn failures_are_reported() {
        let d = tempfile::tempdir().unwrap();
        let bad = d.path().join("bad.png");
        std::fs::write(&bad, b"\x89PNG\r\n\x1a\nbroken").unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let p = Prefetcher::new(
            1,
            1 << 20,
            Default::default(),
            |s| {
                let n = s.bytes();
                (s, n)
            },
            move |p| {
                tx.lock().unwrap().send(p.to_path_buf()).unwrap();
            },
        );
        assert!(matches!(p.get(&bad), Loaded::Pending));
        wait(&rx, 1);
        assert!(matches!(p.get(&bad), Loaded::Failed(_)));
    }
}
