//! A timer on the wall clock. The hours of quiet and a popup's end are times of day, so it has
//! to fire at the right one after the machine slept and when the clock is set. A new time zone
//! moves them too, and that the timer doesn't see: [`zones`] does.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::PathBuf;

use futures::{Stream, StreamExt};
use tokio::io::unix::AsyncFd;

use crate::panels::widgets::files;

/// An item once at the start and then for every new time zone, with the C library told to read
/// it: `localtime_r` keeps the zone it has until then.
pub fn zones() -> impl Stream<Item = ()> {
    // the variable is for the test
    let file = std::env::var_os("HECATE_SHELL_LOCALTIME")
        .map_or_else(|| PathBuf::from("/etc/localtime"), PathBuf::from);
    files::watch(vec![file]).map(|_| {
        unsafe extern "C" {
            safe fn tzset();
        }
        tzset();
    })
}

pub struct Clock(AsyncFd<OwnedFd>);

impl Clock {
    pub fn new() -> io::Result<Clock> {
        // SAFETY: a plain system call; the descriptor it returns is ours alone.
        let fd = unsafe {
            let fd = libc::timerfd_create(libc::CLOCK_REALTIME, libc::TFD_NONBLOCK | libc::TFD_CLOEXEC);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            OwnedFd::from_raw_fd(fd)
        };
        Ok(Clock(AsyncFd::new(fd)?))
    }

    /// Returns at `ms` since the epoch, or when the clock was set; never without a time.
    pub async fn at(&self, ms: Option<i64>) {
        let Some(ms) = ms else {
            return std::future::pending().await;
        };
        if let Err(e) = self.arm(ms.max(1)) {
            tracing::warn!("notifications: timer: {e}");
            return tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        loop {
            let Ok(mut ready) = self.0.readable().await else {
                return std::future::pending().await;
            };
            let read = ready.try_io(|fd| {
                let mut count = 0u64;
                // SAFETY: reads eight bytes into a u64 of ours.
                let n = unsafe { libc::read(fd.as_raw_fd(), (&raw mut count).cast(), 8) };
                if n < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
            // an error other than "not yet" is ECANCELED: the clock was set
            if read.is_ok() {
                return;
            }
        }
    }

    fn arm(&self, ms: i64) -> io::Result<()> {
        let spec = libc::itimerspec {
            it_interval: libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: libc::timespec {
                tv_sec: ms / 1000,
                tv_nsec: (ms % 1000) * 1_000_000,
            },
        };
        // SAFETY: `spec` lives over the call and nothing is written back.
        let r = unsafe {
            libc::timerfd_settime(
                self.0.get_ref().as_raw_fd(),
                libc::TFD_TIMER_ABSTIME | libc::TFD_TIMER_CANCEL_ON_SET,
                &spec,
                std::ptr::null_mut(),
            )
        };
        if r < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}
