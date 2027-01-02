//! Work that may never end, on a thread of its own. A folder on a network that is gone holds whoever
//! asks for it, and no signal helps then. So the work is given up, and only a few may wait behind it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Threads that may be at work on one thing, and on everything together.
pub const MOST_IN_ONE: usize = 2;
const MOST: usize = 8;
/// How soon a stop is noticed.
const TICK: Duration = Duration::from_millis(5);

/// What the threads are at, once for each.
static AT: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);

/// A place among the threads. It is free again once the work is really over.
struct Place(PathBuf);

impl Place {
    fn take(on: &Path) -> Option<Place> {
        let mut at = AT.lock().unwrap_or_else(PoisonError::into_inner);
        let free = at.len() < MOST && at.iter().filter(|other| *other == on).count() < MOST_IN_ONE;
        free.then(|| {
            at.push(on.to_owned());
            Place(on.to_owned())
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut at = AT.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(place) = at.iter().position(|other| *other == self.0) {
            at.swap_remove(place);
        }
    }
}

/// Does `work`, which is on `on`, unless that takes longer than `limit`, `stop` is set or too much is
/// stuck there already. `work` is told once its answer isn't waited for any more.
pub fn run<T: Send + 'static>(
    on: &Path,
    limit: Duration,
    stop: &AtomicBool,
    work: impl FnOnce(&AtomicBool) -> T + Send + 'static,
) -> Option<T> {
    let until = Instant::now() + limit;
    let over = || stop.load(Relaxed) || Instant::now() >= until;
    let place = loop {
        if over() {
            return None;
        }
        match Place::take(on) {
            Some(place) => break place,
            None => std::thread::sleep(TICK),
        }
    };
    let given_up = Arc::new(AtomicBool::new(false));
    let (give, take) = sync_channel(1);
    let told = given_up.clone();
    std::thread::Builder::new()
        .name("seance-look".into())
        .spawn(move || {
            let answer = work(&told);
            drop(place);
            let _ = give.send(answer);
        })
        .ok()?;
    loop {
        match take.recv_timeout(TICK) {
            Ok(answer) => return Some(answer),
            Err(RecvTimeoutError::Timeout) if !over() => {}
            Err(_) => {
                given_up.store(true, Relaxed);
                return None;
            }
        }
    }
}

#[cfg(test)]
pub fn waiting(on: &Path) -> usize {
    AT.lock().unwrap().iter().filter(|other| *other == on).count()
}
