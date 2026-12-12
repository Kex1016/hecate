//! **Lens**: hecate's capture library.
//!
//! A Wayland client of `ext-image-copy-capture-v1` (which hecate serves for outputs and windows)
//! shared by everything that captures the screen:
//!
//! - [`Cast`]: a PipeWire video source for an output, a window or a region of an output, with
//!   DMA-BUF buffers and modifier negotiation where the compositor and the consumer allow it and
//!   shm (memfds) otherwise, damage-driven frames paced to a cap, and the cursor hidden,
//!   painted in or sent as metadata. The ScreenCast portal hands out its node; Memento records
//!   from it.
//! - [`still`]: one frame as an RGBA [`Image`] (PNG on request), for the Screenshot portal.
//! - [`Preview`]: a few frames a second, scaled down, for the share picker's live previews.
//! - [`list`]: the outputs and windows that can be captured.
//!
//! Every capture runs on its own Wayland connection; [`Cast`] and [`Preview`] run on a thread
//! of their own, so a slow consumer or a stuck window never blocks the caller. Calls that set
//! up a capture block for a few round trips: call them from a blocking task in async code.
//!
//! `hecate-lens` (the binary in this crate) is a small CLI over the same calls, for tests.

mod buffers;
mod cast;
pub mod format;
pub mod pacing;
mod params;
mod preview;
mod still;
mod wl;

use std::time::Duration;

pub use cast::{BufferKind, Cast, CastEvent, CastInfo, CastOptions, CastStats, StopReason};
pub use preview::{Preview, PreviewEvent, PreviewOptions};
pub use still::{Image, StillOptions, still};

/// What to capture.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// An output, by its `wl_output` name (`DP-1`).
    Output(String),
    /// A window, by its `ext-foreign-toplevel-list` identifier (stable for the window's life and
    /// the same for every client; see [`list`]).
    Toplevel(String),
    /// Part of an output. The whole output is captured: stills are cropped, casts carry the
    /// rectangle as `SPA_META_VideoCrop` (and in [`CastInfo::crop`] for consumers that crop
    /// themselves).
    Region { output: String, rect: Rect },
}

impl Source {
    /// The window hecate's IPC calls `id` (`hecate msg windows`): hecate names its
    /// ext-foreign-toplevel-list handles `hecate-<id as 16 hex digits>` and never reuses an id
    /// (`crates/hecate/src/protocols/foreign_toplevel.rs`), so the share picker and the portal
    /// can go from IPC window ids to a capture without listing.
    pub fn window(id: u64) -> Source {
        Source::Toplevel(format!("hecate-{id:016x}"))
    }
}

/// A rectangle in an output's buffer pixels (the mode's pixels, not logical ones).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    /// The part of this rectangle inside a `width`×`height` buffer.
    pub fn clip(self, width: u32, height: u32) -> Option<Rect> {
        pacing::Damage {
            x: self.x,
            y: self.y,
            width: self.width.min(i32::MAX as u32) as i32,
            height: self.height.min(i32::MAX as u32) as i32,
        }
        .clip(width, height)
        .map(|d| Rect {
            x: d.x,
            y: d.y,
            width: d.width as u32,
            height: d.height as u32,
        })
    }
}

/// How the pointer appears in a capture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorMode {
    /// Not shown.
    Hidden,
    /// Painted into the frames.
    #[default]
    Embedded,
    /// Sent beside the frames (`SPA_META_Cursor`), for consumers that draw it themselves. Needs
    /// the compositor's pointer cursor sessions; without them a cast falls back to
    /// [`CursorMode::Embedded`] and says so in [`CastInfo::cursor`].
    Metadata,
}

/// An output that can be captured.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OutputInfo {
    pub name: String,
    pub description: String,
    pub make: String,
    pub model: String,
    /// Current mode, in pixels: the size of a capture.
    pub width: u32,
    pub height: u32,
    pub refresh_mhz: u32,
    /// Integer scale from `wl_output` (fractional scales round up here).
    pub scale: i32,
    /// Place and size in the layout, in logical pixels (from xdg-output).
    pub logical_position: Option<(i32, i32)>,
    pub logical_size: Option<(i32, i32)>,
}

/// A window that can be captured.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToplevelInfo {
    /// What [`Source::Toplevel`] takes.
    pub identifier: String,
    pub app_id: String,
    pub title: String,
}

/// Everything that can be captured right now.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Sources {
    pub outputs: Vec<OutputInfo>,
    pub toplevels: Vec<ToplevelInfo>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("can't connect to the compositor: {0}")]
    Connect(String),
    #[error("the compositor doesn't offer {0}")]
    MissingGlobal(&'static str),
    #[error("no output named {0}")]
    NoSuchOutput(String),
    #[error("no window with identifier {0}")]
    NoSuchToplevel(String),
    #[error("the region is outside its output")]
    RegionOutside,
    #[error("the compositor stopped the capture")]
    Stopped,
    #[error("timed out waiting for {0}")]
    Timeout(&'static str),
    #[error("no pixel format both sides know")]
    NoFormat,
    #[error("Wayland: {0}")]
    Wayland(String),
    #[error("PipeWire: {0}")]
    PipeWire(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// The outputs and windows that can be captured.
pub fn list() -> Result<Sources, Error> {
    Ok(wl::Conn::connect()?.sources())
}

/// What the compositor offers for one source, as the capture session reports it: buffer size,
/// shm formats, the DMA-BUF device and formats with modifiers, and whether a pointer cursor
/// session (cursor as metadata) works. For diagnostics (`hecate-lens constraints`).
#[derive(Clone, Debug, serde::Serialize)]
pub struct Offer {
    pub width: u32,
    pub height: u32,
    pub shm_formats: Vec<String>,
    pub dmabuf_device: Option<String>,
    pub dmabuf_render_node: Option<String>,
    pub dmabuf_formats: Vec<(String, Vec<String>)>,
    pub cursor_sessions: bool,
}

/// Ask the compositor what it offers for `source`.
pub fn offer(source: &Source) -> Result<Offer, Error> {
    let mut c = wl::Conn::connect()?;
    let src = c.create_source(source)?;
    let main = c.create_session(&src, false)?;
    let cursor = c.create_cursor_session(&src)?;
    let k = c.wait_constraints(main, Duration::from_secs(3))?;
    let cursor_sessions = match cursor {
        Some(ci) => {
            let si = c.state.cursors[ci].session;
            c.wait_constraints(si, Duration::from_millis(500)).is_ok()
        }
        None => false,
    };
    let shm_name = |code: u32| match format::Pixel::from_shm(code) {
        Some(p) => format::fourcc_name(p.drm()),
        None if code > 1 => format::fourcc_name(code),
        None => code.to_string(),
    };
    Ok(Offer {
        width: k.width,
        height: k.height,
        shm_formats: k.shm_formats.iter().map(|f| shm_name(*f)).collect(),
        dmabuf_device: k
            .dmabuf_device
            .map(|d| format!("{}:{}", rustix::fs::major(d), rustix::fs::minor(d))),
        dmabuf_render_node: k
            .dmabuf_device
            .and_then(buffers::render_node)
            .map(|p| p.display().to_string()),
        dmabuf_formats: k
            .dmabuf_formats
            .iter()
            .map(|(f, mods)| {
                (
                    format::fourcc_name(*f),
                    mods.iter().map(|m| format!("{m:#018x}")).collect(),
                )
            })
            .collect(),
        cursor_sessions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_serialise_plainly() {
        let s = Source::Region {
            output: "DP-1".into(),
            rect: Rect {
                x: 10,
                y: 20,
                width: 300,
                height: 200,
            },
        };
        let j = serde_json::to_string(&s).unwrap();
        assert_eq!(
            j,
            r#"{"region":{"output":"DP-1","rect":{"x":10,"y":20,"width":300,"height":200}}}"#
        );
        assert_eq!(serde_json::from_str::<Source>(&j).unwrap(), s);
        assert_eq!(
            serde_json::to_string(&Source::Output("DP-1".into())).unwrap(),
            r#"{"output":"DP-1"}"#
        );
    }

    #[test]
    fn rects_clip_to_their_output() {
        let r = Rect {
            x: 1800,
            y: -20,
            width: 300,
            height: 100,
        };
        assert_eq!(
            r.clip(1920, 1080),
            Some(Rect {
                x: 1800,
                y: 0,
                width: 120,
                height: 80
            })
        );
        assert_eq!(
            Rect {
                x: 2000,
                y: 0,
                width: 5,
                height: 5
            }
            .clip(1920, 1080),
            None
        );
    }
}
