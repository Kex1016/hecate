//! Pads that appear or go at the same moment, which gilrs loses.
//!
//! gilrs hears of a pad on its own thread, puts it in a queue and writes to an eventfd that the
//! pad thread's epoll watches edge-triggered. The pad thread then takes one pad from the queue per
//! wake-up (gilrs-core 0.6.8, `handle_hotplug`). Two pads within one wake-up are one edge, so the
//! second stays in the queue until some later pad is plugged in or pulled out: a pad and Steam's
//! copy of it, or two pads on one receiver, and one of them does nothing. A pad lost on the way
//! out keeps the thread spinning on its dead node.
//!
//! gilrs has no call for it, so [`Bell`] writes to that eventfd as gilrs's thread does, after every
//! pad that came or went: gilrs takes the next one, and nothing happens when there is none.

use std::fs;
use std::fs::File;
use std::io::Write;
use std::os::fd::{BorrowedFd, RawFd};
use std::path::Path;

/// What gilrs registers the eventfd under (its `HOTPLUG_DATA`).
const HOTPLUG_DATA: u64 = u64::MAX;

/// gilrs's hotplug eventfd. Other libraries in this process may use the same number for their own
/// wake-ups (async-io does), so this can hold more than one: ringing those does nothing either.
pub struct Bell(Vec<File>);

impl Bell {
    /// Looks through this process's epolls. Call it once gilrs is built.
    pub fn find() -> Bell {
        let mut found = Vec::new();
        for fd in fds() {
            if link(fd) != "anon_inode:[eventpoll]" {
                continue;
            }
            let info = fs::read_to_string(format!("/proc/self/fdinfo/{fd}")).unwrap_or_default();
            found.extend(watched(&info).into_iter().filter_map(eventfd));
        }
        Bell(found)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Makes gilrs look at its queue once more. Adding 0 wakes whoever waits for an edge and
    /// leaves the count as it is.
    pub fn ring(&self) {
        for mut fd in &self.0 {
            if let Err(e) = fd.write_all(&0u64.to_ne_bytes()) {
                tracing::debug!("gamepad: can't wake gilrs: {e}");
            }
        }
    }
}

/// The descriptors an epoll's `fdinfo` lists as edge-triggered under [`HOTPLUG_DATA`].
fn watched(info: &str) -> Vec<RawFd> {
    info.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let mut value = |name: &str| words.find(|w| *w == name).and_then(|_| words.next());
            let fd = value("tfd:")?.parse().ok()?;
            let events = u32::from_str_radix(value("events:")?, 16).ok()?;
            let data = u64::from_str_radix(value("data:")?, 16).ok()?;
            (events & libc::EPOLLET as u32 != 0 && data == HOTPLUG_DATA).then_some(fd)
        })
        .collect()
}

/// A descriptor of our own for `fd`, when it is an eventfd. Another thread may close `fd` and its
/// number go to something else meanwhile, so the copy is what gets checked.
fn eventfd(fd: RawFd) -> Option<File> {
    // SAFETY: borrowed only for the call that copies it, which fails on a closed descriptor.
    let copy = unsafe { BorrowedFd::borrow_raw(fd) }.try_clone_to_owned().ok()?;
    use std::os::fd::AsRawFd;
    link(copy.as_raw_fd())
        .starts_with("anon_inode:[eventfd")
        .then(|| copy.into())
}

fn fds() -> Vec<RawFd> {
    let Ok(dir) = fs::read_dir("/proc/self/fd") else {
        return Vec::new();
    };
    dir.flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect()
}

fn link(fd: RawFd) -> String {
    fs::read_link(Path::new("/proc/self/fd").join(fd.to_string()))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    /// An epoll and a non-blocking eventfd in it, as gilrs sets them up.
    fn like_gilrs(data: u64) -> (OwnedFd, OwnedFd) {
        // SAFETY: plain system calls on descriptors this test owns.
        unsafe {
            let epoll = OwnedFd::from_raw_fd(libc::epoll_create1(0));
            let bell = OwnedFd::from_raw_fd(libc::eventfd(1, libc::EFD_NONBLOCK));
            let mut ev = libc::epoll_event {
                events: (libc::EPOLLIN | libc::EPOLLET) as u32,
                u64: data,
            };
            assert_eq!(
                libc::epoll_ctl(epoll.as_raw_fd(), libc::EPOLL_CTL_ADD, bell.as_raw_fd(), &mut ev),
                0
            );
            (epoll, bell)
        }
    }

    fn wakes(epoll: &OwnedFd) -> bool {
        let mut ev = [libc::epoll_event { events: 0, u64: 0 }; 4];
        // SAFETY: `ev` has room for the four events asked for.
        unsafe { libc::epoll_wait(epoll.as_raw_fd(), ev.as_mut_ptr(), 4, 0) > 0 }
    }

    #[test]
    fn a_ring_wakes_an_epoll_that_had_its_edge() {
        // The real one first, in one test with its copy so that the copy can't stand in for it.
        // Not found: gilrs-core does its hotplug some other way now, and the fix does nothing.
        let gilrs = gilrs::GilrsBuilder::new()
            .with_force_feedback(false)
            .build()
            .unwrap();
        assert!(!Bell::find().is_empty(), "gilrs's own eventfd was not found");
        drop(gilrs);
        let (epoll, theirs) = like_gilrs(HOTPLUG_DATA);
        let bell = Bell::find();
        assert!(!bell.is_empty(), "gilrs's eventfd was not found");
        assert!(wakes(&epoll), "a new eventfd is ready");
        // two pads, one wake-up: the edge is gone though the second pad still waits
        File::from(theirs.try_clone().unwrap())
            .write_all(&0u64.to_ne_bytes())
            .unwrap();
        File::from(theirs.try_clone().unwrap())
            .write_all(&0u64.to_ne_bytes())
            .unwrap();
        assert!(wakes(&epoll));
        assert!(!wakes(&epoll), "no second wake-up for the second pad");
        bell.ring();
        assert!(wakes(&epoll), "the ring did not wake it");
        assert!(!wakes(&epoll), "one ring, one wake-up");
    }

    #[test]
    fn only_the_edge_triggered_hotplug_entry_counts() {
        let info = "pos:\t0\nflags:\t02\nmnt_id:\t15\nino:\t2077\n\
            tfd:       12 events: 80000019 data: ffffffffffffffff  pos:0 ino:81d sdev:e\n\
            tfd:       13 events:       19 data:                0  pos:0 ino:3a1 sdev:5\n\
            tfd:       14 events: 40000019 data: ffffffffffffffff  pos:0 ino:81d sdev:e\n";
        assert_eq!(watched(info), [12]);
        assert!(watched("").is_empty());
    }
}
