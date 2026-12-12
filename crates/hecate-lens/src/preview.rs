//! Live previews: a few small frames a second from one source, for the share picker.
//!
//! shm only (the pictures go to the CPU to be scaled anyway), one frame in flight, and frames
//! only when the source changed: a still window costs nothing after its first frame.

use std::os::fd::{AsFd, OwnedFd};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::still::{Image, ShmTarget};
use crate::wl::{Conn, FrameFailure, FrameStatus, now_ns};
use crate::{Error, Source};

#[derive(Clone, Debug)]
pub struct PreviewOptions {
    pub source: Source,
    /// Frames per second at most.
    pub fps: u32,
    /// Scale frames down to fit this box (pixels); `None` keeps full size.
    pub max_size: Option<(u32, u32)>,
    pub cursor: bool,
}

impl PreviewOptions {
    pub fn new(source: Source) -> PreviewOptions {
        PreviewOptions {
            source,
            fps: 5,
            max_size: Some((480, 270)),
            cursor: false,
        }
    }
}

#[derive(Clone, Debug)]
pub enum PreviewEvent {
    Frame(Image),
    /// The preview is over (the source went away, or an error); nothing follows.
    Stopped(Option<String>),
}

/// A running preview. Dropping it stops it.
pub struct Preview {
    stop: Option<OwnedFd>,
    thread: Option<JoinHandle<()>>,
}

impl Preview {
    /// Start a preview; `on_event` runs on the preview's thread.
    pub fn start<F>(opts: PreviewOptions, mut on_event: F) -> Result<Preview, Error>
    where
        F: FnMut(PreviewEvent) + Send + 'static,
    {
        let (stop_r, stop_w) =
            rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).map_err(std::io::Error::from)?;
        // Connect and find the source here, so a wrong source is an error, not an event.
        let mut conn = Conn::connect()?;
        let src = conn.create_source(&opts.source)?;
        let thread = std::thread::Builder::new()
            .name("lens preview".into())
            .spawn(move || {
                let r = run(&mut conn, &src, &opts, &stop_r, &mut on_event);
                on_event(PreviewEvent::Stopped(r.err().map(|e| e.to_string())));
            })?;
        Ok(Preview {
            stop: Some(stop_w),
            thread: Some(thread),
        })
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run(
    conn: &mut Conn,
    src: &wayland_protocols::ext::image_capture_source::v1::client::ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    opts: &PreviewOptions,
    stop: &OwnedFd,
    on_event: &mut dyn FnMut(PreviewEvent),
) -> Result<(), Error> {
    let s = conn.create_session(src, opts.cursor)?;
    let interval = 1_000_000_000 / u64::from(opts.fps.max(1));
    let crop = match &opts.source {
        Source::Region { rect, .. } => Some(*rect),
        _ => None,
    };
    let mut target: Option<ShmTarget> = None;
    let mut generation = 0;
    let mut next_at = 0u64;
    loop {
        let st = &conn.state.sessions[s];
        if st.stopped {
            return Ok(());
        }
        if st.generation != generation {
            generation = st.generation;
            target = None;
            if let Some(c) = st.constraints.clone() {
                target = Some(ShmTarget::new(conn, &c)?);
            }
        }
        if let Some(f) = conn.take_finished(s) {
            match f.status {
                FrameStatus::Ready => {
                    if let Some(t) = &target {
                        on_event(PreviewEvent::Frame(t.read(crop, opts.max_size)?));
                    }
                }
                FrameStatus::Failed(FrameFailure::Stopped) => return Ok(()),
                // New constraints follow (the next round makes a new buffer), or retry with
                // the whole buffer damaged.
                FrameStatus::Failed(_) => {
                    if let Some(t) = &mut target {
                        t.captured = false;
                    }
                }
                FrameStatus::Pending => unreachable!(),
            }
        }
        let now = now_ns();
        let mut wait = Duration::from_millis(250);
        if !conn.in_flight(s)
            && let Some(t) = &mut target
        {
            if now >= next_at {
                conn.capture(s, &t.wl, t.width, t.height, !t.captured);
                t.captured = true;
                next_at = now + interval;
            } else {
                wait = Duration::from_nanos(next_at - now);
            }
        }
        if conn.wait(wait, &[stop.as_fd()])?[0] {
            return Ok(());
        }
    }
}
