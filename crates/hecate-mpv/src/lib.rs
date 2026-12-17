//! libmpv inside iced, for Scry (video, audio, animated and HDR images) and Satchel's media
//! preview (plan part 10d, task V1; route decided after V0, 2026-12-12).
//!
//! - **Subsurface** ([`RouteKind::Subsurface`]) where the window is on Wayland and EGL works:
//!   mpv's OpenGL renderer draws into a `wl_subsurface` below the iced window, with VA-API
//!   interop; iced draws chrome over a hole. Geometry is synced with iced's frames; a resize
//!   waits at most one output frame ([`sub`]).
//! - **Software** ([`RouteKind::Software`]) otherwise, or with `HECATE_MPV_RENDER=sw`: mpv's
//!   software renderer into an iced texture, with `profile=fast` ([`sw`]).
//!
//! libmpv is opened at run time ([`ffi`]); [`Player::new`] says so when it is missing.
//!
//! The subsurface sits *below* the window, so the window must be transparent
//! (`window::Settings::transparent` and a transparent application background) and nothing
//! opaque may be drawn under a [`video`] view: draw backgrounds on the containers around it.
//! Chrome drawn over the view (controls, a scrim) shows on top of the video.
//!
//! ```ignore
//! // Get the window's Wayland handles on iced's thread, then make the player:
//! iced::window::run(id, |w| hecate_mpv::wl::raw_handles(w)).map(Message::Handles)
//! // ...
//! let player = Player::new(handles, &Options::default())?;
//! player.load(path)?;
//! // view: hecate_mpv::host(&[&player], column![hecate_mpv::video(&player), controls])
//! // subscription: player.events().map(Message::Mpv)
//! ```

pub mod egl;
pub mod ffi;
pub mod player;
pub mod render;
pub mod stats;
pub mod sub;
pub mod sw;
pub mod widget;
pub mod wl;

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use haiiro_iced::iced;
use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

pub use player::{EndReason, Event, Format, Mpv, Value};
pub use stats::Snapshot;
pub use widget::{host, video};
pub use wl::{RawHandles, raw_handles};

#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    NoLibmpv(String),
    #[error("mpv: {0}")]
    Mpv(String),
    #[error("EGL: {0}")]
    Egl(String),
    #[error("Wayland: {0}")]
    Wayland(String),
}

/// How the video reaches the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteKind {
    Subsurface,
    Software,
}

/// Player options.
#[derive(Debug, Clone)]
pub struct Options {
    /// `hwdec` for the subsurface route (`auto-safe` tries VA-API first); the software route
    /// uses the copy-back variant (`auto-copy-safe`).
    pub hwdec: String,
    /// More mpv options, set before initialization.
    pub mpv: Vec<(String, String)>,
    /// Use the software route even when the subsurface would work.
    pub software: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            hwdec: "auto-safe".into(),
            mpv: Vec::new(),
            software: std::env::var("HECATE_MPV_RENDER").as_deref() == Ok("sw"),
        }
    }
}

#[derive(Clone)]
pub(crate) enum Route {
    Sub(Arc<sub::Sub>),
    Sw(Arc<sw::Sw>),
}

struct Inner {
    id: u64,
    route: Route,
    mpv: Arc<Mpv>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // The render thread frees its render context before the core goes.
        match &self.route {
            Route::Sub(s) => s.quit(),
            Route::Sw(s) => s.quit(),
        }
        self.mpv.stop_events();
        receivers().lock().unwrap().remove(&self.id);
    }
}

/// An mpv core and the route that draws it. Cheap to clone; the last clone stops it.
#[derive(Clone)]
pub struct Player {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Player")
            .field("id", &self.inner.id)
            .field("route", &self.route())
            .finish()
    }
}

fn receivers() -> &'static Mutex<HashMap<u64, UnboundedReceiver<Event>>> {
    static R: std::sync::OnceLock<Mutex<HashMap<u64, UnboundedReceiver<Event>>>> = std::sync::OnceLock::new();
    R.get_or_init(Default::default)
}

/// How a looping file is looped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Looping {
    Off,
    /// Seek back to the start (videos).
    File,
    /// Reopen the file (animated images: ffmpeg's WebP demuxer can't seek back, V0).
    Reopen,
}

impl Player {
    /// A player for the window with `handles` (subsurface route), or for none (software).
    /// Falls back to the software route when the subsurface can't be set up.
    pub fn new(handles: Option<RawHandles>, opts: &Options) -> Result<Player, Error> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = unbounded::<Event>();
        receivers().lock().unwrap().insert(id, rx);
        let sink: Arc<dyn Fn(Event) + Send + Sync> = {
            let tx: UnboundedSender<Event> = tx;
            Arc::new(move |e| {
                let _ = tx.unbounded_send(e);
            })
        };
        let base = |hwdec: &str| -> Result<Arc<Mpv>, Error> {
            let mut o: Vec<(&str, &str)> = vec![("hwdec", hwdec)];
            o.extend(opts.mpv.iter().map(|(k, v)| (k.as_str(), v.as_str())));
            let mpv = Arc::new(Mpv::new(&o)?);
            let s = sink.clone();
            mpv.start_events(move |e| s(e));
            Ok(mpv)
        };
        if let (Some(h), false) = (handles, opts.software) {
            let mpv = base(&opts.hwdec)?;
            match unsafe { sub::Sub::new(h, mpv.clone(), sink.clone()) } {
                Ok(s) => {
                    if s.software() {
                        // llvmpipe: mpv's default quality is 8 fps at 1080p (V0).
                        let _ = mpv.command(&["apply-profile", "fast"]);
                    }
                    tracing::info!(
                        "mpv: subsurface route on {} ({} Hz)",
                        s.renderer(),
                        s.refresh_mhz() / 1000
                    );
                    return Ok(Player {
                        inner: Arc::new(Inner {
                            id,
                            route: Route::Sub(s),
                            mpv,
                        }),
                    });
                }
                Err(e) => {
                    tracing::warn!("mpv: subsurface route failed ({e}); using the software route");
                    mpv.stop_events();
                }
            }
        }
        let hwdec = if opts.hwdec == "no" {
            "no"
        } else {
            "auto-copy-safe"
        };
        let mpv = base(hwdec)?;
        let _ = mpv.command(&["apply-profile", "fast"]);
        let s = sw::Sw::new(mpv.clone(), sink)?;
        tracing::info!("mpv: software route");
        Ok(Player {
            inner: Arc::new(Inner {
                id,
                route: Route::Sw(s),
                mpv,
            }),
        })
    }

    pub fn route(&self) -> RouteKind {
        match self.inner.route {
            Route::Sub(_) => RouteKind::Subsurface,
            Route::Sw(_) => RouteKind::Software,
        }
    }

    pub(crate) fn route_ref(&self) -> &Route {
        &self.inner.route
    }

    /// The core, for any command or property this API doesn't wrap.
    pub fn mpv(&self) -> &Mpv {
        &self.inner.mpv
    }

    /// The renderer mpv draws with (`GL_RENDERER`, or "software").
    pub fn renderer(&self) -> String {
        match &self.inner.route {
            Route::Sub(s) => s.renderer().to_string(),
            Route::Sw(_) => "mpv software renderer".into(),
        }
    }

    /// mpv's events and [`Event::Frame`] (redraw), as an iced subscription. One stream per
    /// player: it can be subscribed to from one place.
    pub fn events(&self) -> iced::Subscription<Event> {
        iced::Subscription::run_with(self.inner.id, |id| {
            let rx = receivers().lock().unwrap().remove(id);
            use iced::futures::StreamExt;
            iced::futures::stream::iter(rx).flatten()
        })
    }

    /// Open `path` and play it.
    pub fn load(&self, path: &Path) -> Result<(), Error> {
        self.load_looping(path, Looping::Off)
    }

    /// Open `path`, looping as asked: [`Looping::Reopen`] for animated images.
    pub fn load_looping(&self, path: &Path, looping: Looping) -> Result<(), Error> {
        let mpv = &self.inner.mpv;
        let (file, playlist) = match looping {
            Looping::Off => ("no", "no"),
            Looping::File => ("inf", "no"),
            Looping::Reopen => ("no", "inf"),
        };
        mpv.set_property("loop-file", file)?;
        mpv.set_property("loop-playlist", playlist)?;
        let p = path
            .to_str()
            .ok_or_else(|| Error::Mpv("mpv needs a UTF-8 path".into()))?;
        mpv.command(&["loadfile", p, "replace"])
    }

    pub fn set_paused(&self, paused: bool) -> Result<(), Error> {
        self.inner.mpv.set_property("pause", paused)
    }

    pub fn toggle_pause(&self) -> Result<(), Error> {
        self.inner.mpv.command(&["cycle", "pause"])
    }

    /// Seek by `seconds` (relative) or to `seconds` (absolute).
    pub fn seek(&self, seconds: f64, absolute: bool) -> Result<(), Error> {
        let s = format!("{seconds}");
        self.inner
            .mpv
            .command(&["seek", &s, if absolute { "absolute" } else { "relative" }])
    }

    pub fn stop(&self) -> Result<(), Error> {
        self.inner.mpv.command(&["stop"])
    }

    /// Rotate what mpv draws (degrees, a multiple of 90).
    pub fn set_rotation(&self, degrees: i64) -> Result<(), Error> {
        self.inner
            .mpv
            .set_property("video-rotate", degrees.rem_euclid(360))
    }

    /// How the route kept up.
    pub fn stats(&self) -> Snapshot {
        match &self.inner.route {
            Route::Sub(s) => s.stats.snapshot(),
            Route::Sw(s) => s.stats.snapshot(),
        }
    }
}
