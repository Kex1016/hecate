//! Sleeping until a time of day, not for a length of time: a `timerfd` on the real-time clock.
//!
//! tokio's timers count monotonic time, which stands still while the computer sleeps, so an
//! alarm set for 07:00 would ring hours late after a night of suspend. This one fires at
//! 07:00 on the wall, at once on waking if that has passed, and again when the clock is set.
//! It never wakes the computer.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use tokio::io::Interest;
use tokio::io::unix::AsyncFd;

use crate::panels::widgets::time::{Ms, now_ms};

/// Far enough off to mean "only tell me when the clock is set".
const NEVER: Ms = 3650 * 24 * 3_600_000;

/// The time zone's file changed. `localtime_r` keeps the zone it has already read until this.
pub fn new_zone() {
    unsafe extern "C" {
        safe fn tzset();
    }
    tzset();
}

pub struct WallClock(AsyncFd<OwnedFd>);

impl WallClock {
    pub fn new() -> io::Result<WallClock> {
        // SAFETY: no pointers; the descriptor is checked and then owned by `OwnedFd`.
        let fd =
            unsafe { libc::timerfd_create(libc::CLOCK_REALTIME, libc::TFD_NONBLOCK | libc::TFD_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` is a fresh descriptor nothing else owns.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        Ok(WallClock(AsyncFd::with_interest(fd, Interest::READABLE)?))
    }

    fn arm(&self, at: Ms) -> io::Result<()> {
        // a zero `it_value` would disarm the timer instead of firing at once
        let at = at.max(1);
        let spec = libc::itimerspec {
            it_interval: libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: libc::timespec {
                tv_sec: (at / 1000) as libc::time_t,
                tv_nsec: ((at % 1000) * 1_000_000) as _,
            },
        };
        // SAFETY: `spec` outlives the call and the old value is not asked for.
        let r = unsafe {
            libc::timerfd_settime(
                self.0.as_raw_fd(),
                libc::TFD_TIMER_ABSTIME | libc::TFD_TIMER_CANCEL_ON_SET,
                &spec,
                std::ptr::null_mut(),
            )
        };
        if r < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Returns at `at` (`None`: never), or sooner when the clock is set. Waking early is
    /// always possible, so the caller looks at the time again.
    pub async fn until(&self, at: Option<Ms>) {
        let target = at.unwrap_or_else(|| now_ms() + NEVER);
        if let Err(e) = self.arm(target) {
            // without the timer, fall back to a plain sleep that looks again every minute
            tracing::warn!("schedule: timer: {e}");
            let left = (target - now_ms()).clamp(0, 60_000);
            tokio::time::sleep(std::time::Duration::from_millis(left as u64)).await;
            return;
        }
        loop {
            let Ok(mut ready) = self.0.readable().await else {
                return std::future::pending().await;
            };
            let read = ready.try_io(|fd| {
                let mut count = 0u64;
                // SAFETY: eight writable bytes, which is what a timerfd read fills.
                let n = unsafe { libc::read(fd.as_raw_fd(), (&raw mut count).cast(), 8) };
                if n < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
            match read {
                // expired, or `ECANCELED`: the clock was set
                Ok(_) => return,
                Err(_would_block) => {}
            }
        }
    }
}
