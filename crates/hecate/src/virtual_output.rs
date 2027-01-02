//! Virtual outputs: outputs with no monitor behind them, drawn on a clock at a client's rate,
//! for streaming (`hecate msg output-virtual`).
//!
//! A virtual output is a normal smithay `Output` (wl_output global, workspaces, layers) that
//! carries [`VirtualOutputMarker`]. It has no buffer of its own: every capture path already
//! renders the scene into the capture client's buffer, so that buffer is the scanout. What a
//! virtual output adds is a frame clock (a timerfd at the requested rate) that stands in for
//! vblank: each tick presents the last frame, clears `waiting_for_vblank` and queues a redraw,
//! so frame callbacks, fifo and commit-timing advance once per tick.
//!
//! None of this depends on the backend: tty and headless route here, winit refuses.

use std::collections::HashMap;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::time::Duration;

use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::desktop::Window;
use smithay::desktop::utils::OutputPresentationFeedback;
use smithay::output::{Mode, Output, PhysicalProperties, Subpixel};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{Interest, LoopHandle, PostAction, RegistrationToken};
use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback;
use smithay::utils::{Logical, Point, Rectangle};
use smithay::wayland::presentation::Refresh;

use crate::backend::{Backend, Frame};
use crate::state::{Hecate, State};
use crate::wm::unplug::Stranded;

/// Smallest and largest size, in pixels.
pub const MIN_SIZE: (u32, u32) = (320, 200);
pub const MAX_SIZE: (u32, u32) = (7680, 4320);
/// Slowest and fastest clock, in mHz.
pub const MIN_REFRESH_MHZ: u32 = 1_000;
pub const MAX_REFRESH_MHZ: u32 = 480_000;

/// In `output.user_data()` of every virtual output, like `TtyOutputId` on real ones.
pub struct VirtualOutputMarker;

/// Whether an output is a virtual one.
pub fn is_virtual(output: &Output) -> bool {
    output.user_data().get::<VirtualOutputMarker>().is_some()
}

/// Every virtual output, in the order they were added.
#[derive(Default)]
pub struct VirtualOutputs {
    list: Vec<VirtualOutput>,
    /// A takeover whose virtual output went away while no other output was left, with the
    /// area that output had: put back when a monitor is added (`wm/takeover.rs`).
    pub parked: Option<Parked>,
    /// Windows put on another output because their monitor was gone (by a restore, or by the
    /// unplug itself): they go home when it comes back, unless they were moved meanwhile.
    pub away: Vec<Away>,
    /// Windows whose output is gone, not moved yet (`wm/unplug.rs`).
    pub stranded: Vec<Stranded>,
    /// Monitors added since the last `on_monitors_added`.
    pub monitors_added: Vec<Output>,
    /// Tests: no timerfd, ticks come from `virtual_output_tick` calls only.
    #[cfg(test)]
    pub manual_clock: bool,
}

/// A takeover kept after its virtual output went away with no output left to restore onto.
#[derive(Debug)]
pub struct Parked {
    pub takeover: Takeover,
    /// The virtual output's name and area when it went away.
    pub name: String,
    pub area: Rectangle<i32, Logical>,
}

/// A window waiting for its monitor to come back.
#[derive(Debug)]
pub struct Away {
    pub window: Window,
    pub home: Home,
    /// Where it was put, and in which workspace (`Wm::generation` and its id); moved since means
    /// the user placed it, and it stays.
    pub put: Point<i32, Logical>,
    pub workspace: (u32, u64),
}

impl VirtualOutputs {
    pub fn get(&self, output: &Output) -> Option<&VirtualOutput> {
        self.list.iter().find(|v| v.output == *output)
    }

    pub fn get_mut(&mut self, output: &Output) -> Option<&mut VirtualOutput> {
        self.list.iter_mut().find(|v| v.output == *output)
    }

    pub fn by_name(&self, name: &str) -> Option<&VirtualOutput> {
        self.list.iter().find(|v| v.output.name() == name)
    }

    pub fn by_name_mut(&mut self, name: &str) -> Option<&mut VirtualOutput> {
        self.list.iter_mut().find(|v| v.output.name() == name)
    }

    /// Whether a virtual output has this name (a wlr-output-management head's name).
    pub fn has_name(&self, name: &str) -> bool {
        self.list.iter().any(|v| v.output.name() == name)
    }

    pub fn iter(&self) -> impl Iterator<Item = &VirtualOutput> {
        self.list.iter()
    }

    fn take(&mut self, name: &str) -> Option<VirtualOutput> {
        let i = self.list.iter().position(|v| v.output.name() == name)?;
        Some(self.list.remove(i))
    }
}

pub struct VirtualOutput {
    pub output: Output,
    /// Size and refresh (mHz).
    pub mode: Mode,
    /// One tick: 1 s / refresh.
    pub interval: Duration,
    clock: Option<RegistrationToken>,
    /// Ticks since it was added, missed ones included (presentation `seq`).
    pub sequence: u64,
    /// Damage of the last frame; never draws, only tells whether anything changed.
    damage: OutputDamageTracker,
    /// Presentation feedback of the last frame that changed something, sent at the next tick.
    pub feedback: Option<OutputPresentationFeedback>,
    /// Monotonic time a client last asked to capture it (screencopy, image-copy-capture).
    pub last_capture_request: Option<Duration>,
    /// Set while it holds the windows of the powered-off monitors (plan §8a.8).
    pub takeover: Option<Takeover>,
    /// Monotonic time it was added.
    pub added_at: Duration,
    /// Added while every monitor was powered off (remote mode): a physical wake removes it.
    /// One added at the desk, with a monitor on, is never touched by input (plan §8a.10).
    pub added_dark: bool,
}

/// What a takeover moved, so a removal can put it back (plan §8a.8, `wm/takeover.rs`).
#[derive(Debug)]
pub struct Takeover {
    /// Every window it moved, hidden workspaces and minimized ones included, with where it was.
    pub homes: Vec<(Window, Home)>,
    /// Where the pointer was.
    pub pointer: Point<f64, Logical>,
    /// Every physical output's name and area, to put the pointer back relative to its
    /// output.
    pub layout: Vec<(String, Rectangle<i32, Logical>)>,
    /// The focused output, by name.
    pub focused_output: Option<String>,
    /// `per_output`: the active workspace index (1-based) of every physical output.
    pub active_index: HashMap<String, usize>,
}

/// Where a window was before a takeover moved it.
#[derive(Debug, Clone)]
pub struct Home {
    /// The physical output it was on; None when it was on no output at all.
    pub output: Option<String>,
    /// That output's area. `loc` and `restore` are put back relative to where it is now,
    /// so a monitor that was unplugged and placed elsewhere meanwhile keeps its windows. When it
    /// has another size now, they are kept in view.
    pub area: Rectangle<i32, Logical>,
    pub loc: Point<i32, Logical>,
    pub restore: Option<Rectangle<i32, Logical>>,
    /// Maximized, fullscreen or snapped: its rect came from the output, not from the user.
    pub fitted: bool,
    /// `per_output`: its workspace's index (1-based) on that output.
    pub ws_index: Option<usize>,
}

impl VirtualOutput {
    /// What IPC reports about it.
    pub fn info(&self, now: Duration) -> hecate_ipc::VirtualInfo {
        hecate_ipc::VirtualInfo {
            refresh_mhz: self.mode.refresh.max(0) as u32,
            took_over: self.takeover.is_some(),
            captured_ms_ago: self
                .last_capture_request
                .map(|t| now.saturating_sub(t).as_millis() as u64),
            age_ms: now.saturating_sub(self.added_at).as_millis() as u64,
        }
    }
}

/// Check a requested mode against the limits.
pub fn validate_mode(width: u32, height: u32, refresh_mhz: u32) -> Result<Mode, String> {
    if !(MIN_SIZE.0..=MAX_SIZE.0).contains(&width) || !(MIN_SIZE.1..=MAX_SIZE.1).contains(&height) {
        return Err(format!(
            "{width}x{height} is outside {}x{}..{}x{}",
            MIN_SIZE.0, MIN_SIZE.1, MAX_SIZE.0, MAX_SIZE.1
        ));
    }
    if !(MIN_REFRESH_MHZ..=MAX_REFRESH_MHZ).contains(&refresh_mhz) {
        return Err(format!(
            "{:.3} Hz is outside {}..{} Hz",
            refresh_mhz as f64 / 1000.0,
            MIN_REFRESH_MHZ / 1000,
            MAX_REFRESH_MHZ / 1000
        ));
    }
    Ok(Mode {
        size: (width as i32, height as i32).into(),
        refresh: refresh_mhz as i32,
    })
}

/// Names end up in config paths (`outputs.<name>.scale`), so no dots or spaces.
fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!(
            "{name:?} is not a valid output name (1 to 64 of A-Z, a-z, 0-9, - and _)"
        ));
    }
    if looks_like_connector(name) {
        return Err(format!(
            "{name} is the kind of name a monitor gets (DP-1, HDMI-A-1, ...); a monitor plugged in later could take it"
        ));
    }
    Ok(())
}

/// DRM connector types as the kernel and drm-rs spell them; a connector is `<type>-<n>`.
const CONNECTOR_TYPES: &[&str] = &[
    "Unknown",
    "VGA",
    "DVI-I",
    "DVI-D",
    "DVI-A",
    "Composite",
    "SVIDEO",
    "LVDS",
    "Component",
    "DIN",
    "DP",
    "HDMI-A",
    "HDMI-B",
    "TV",
    "eDP",
    "Virtual",
    "DSI",
    "DPI",
    "Writeback",
    "SPI",
    "USB",
];

/// Whether a monitor could be called `name` (`DP-3`, `HDMI-A-1`, `Virtual-1`).
fn looks_like_connector(name: &str) -> bool {
    name.rsplit_once('-').is_some_and(|(kind, n)| {
        !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && CONNECTOR_TYPES.contains(&kind)
    })
}

fn interval_of(mode: Mode) -> Duration {
    Duration::from_nanos(1_000_000_000_000 / mode.refresh.max(1) as u64)
}

/// A non-blocking monotonic timerfd firing every `interval`.
fn timerfd(interval: Duration) -> std::io::Result<OwnedFd> {
    // SAFETY: plain syscall; the fd is checked and owned right after.
    let fd = unsafe { libc::timerfd_create(libc::CLOCK_MONOTONIC, libc::TFD_NONBLOCK | libc::TFD_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `fd` was just created and is not owned elsewhere.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let ts = libc::timespec {
        tv_sec: interval.as_secs() as libc::time_t,
        tv_nsec: interval.subsec_nanos() as libc::c_long,
    };
    let spec = libc::itimerspec {
        it_interval: ts,
        it_value: ts,
    };
    // SAFETY: valid fd and a valid itimerspec pointer.
    let res = unsafe { libc::timerfd_settime(fd.as_raw_fd(), 0, &spec, std::ptr::null_mut()) };
    if res < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(fd)
}

/// Expirations since the last read; 0 when there were none.
fn read_expirations(fd: impl AsFd) -> u64 {
    let mut buf = [0u8; 8];
    // SAFETY: reading 8 bytes into an 8-byte buffer.
    let n = unsafe { libc::read(fd.as_fd().as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
    if n == 8 { u64::from_ne_bytes(buf) } else { 0 }
}

/// Start the frame clock of the output called `name`.
fn start_clock(
    event_loop: &LoopHandle<'static, State>,
    name: String,
    interval: Duration,
) -> Result<RegistrationToken, String> {
    let fd = timerfd(interval).map_err(|e| format!("creating the frame clock: {e}"))?;
    let source = Generic::new(fd, Interest::READ, smithay::reexports::calloop::Mode::Level);
    event_loop
        .insert_source(source, move |_, fd, state: &mut State| {
            let n = read_expirations(&**fd);
            if n > 0 {
                state.virtual_output_tick(&name, n);
            }
            Ok(PostAction::Continue)
        })
        .map_err(|e| format!("starting the frame clock: {e}"))
}

/// Draw one frame of a virtual output: build the scene and track its damage, without a GPU
/// draw (capture clients render it into their own buffers). Says `Submitted` every time, so the
/// output waits for its next tick.
pub fn render(hecate: &mut Hecate, renderer: &mut GlesRenderer, output: &Output) -> Frame {
    let elements = hecate.render_elements(renderer, output);
    let Some(vo) = hecate.virtual_outputs.get_mut(output) else {
        return Frame::Unchanged;
    };
    let (damaged, states) = match vo.damage.damage_output(1, &elements) {
        Ok((damage, states)) => (damage.is_some(), states),
        Err(err) => {
            tracing::warn!("damage tracking on {}: {err:?}", output.name());
            return Frame::Submitted;
        }
    };
    hecate.update_primary_scanout_output(output, &states);
    if damaged {
        let feedback = hecate.take_presentation_feedback(output, &states);
        let vo = hecate.virtual_outputs.get_mut(output).unwrap();
        // Drawn twice before a tick (a resume clears the wait): the older one is shown now.
        if let Some(mut old) = vo.feedback.replace(feedback) {
            old.presented::<_, smithay::utils::Monotonic>(
                crate::utils::monotonic_time(),
                Refresh::fixed(vo.interval),
                vo.sequence,
                wp_presentation_feedback::Kind::Vsync,
            );
        }
    }
    Frame::Submitted
}

impl Hecate {
    /// The virtual output a stream is showing: the one holding a takeover, else the one a
    /// client captured most recently. None when no virtual output was ever captured.
    pub fn streamed_output(&self) -> Option<Output> {
        let list = &self.virtual_outputs;
        list.iter()
            .find(|v| v.takeover.is_some())
            .or_else(|| {
                list.iter()
                    .filter(|v| v.last_capture_request.is_some())
                    .max_by_key(|v| v.last_capture_request)
            })
            .map(|v| v.output.clone())
    }
}

impl State {
    /// Add a virtual output, or change the mode of an existing one.
    pub fn virtual_output_add(
        &mut self,
        name: &str,
        width: u32,
        height: u32,
        refresh_mhz: u32,
    ) -> Result<Output, String> {
        if matches!(self.backend, Backend::Winit(_)) {
            return Err("virtual outputs are not supported when nested".into());
        }
        validate_name(name)?;
        let mode = validate_mode(width, height, refresh_mhz)?;
        if self.hecate.config.outputs.get(name).and_then(|o| o.enable) == Some(false) {
            return Err(format!("outputs.{name}.enable is false"));
        }
        if let Some(output) = self
            .hecate
            .virtual_outputs
            .by_name(name)
            .map(|v| v.output.clone())
        {
            self.virtual_output_set_mode(&output, mode)?;
            return Ok(output);
        }
        let clashes = self.backend.heads(&self.hecate).iter().any(|h| h.name == name)
            || self.hecate.wm.output_by_name(name).is_some();
        if clashes {
            return Err(format!("{name} is a connected output"));
        }

        let output = Output::new(
            name.to_string(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "hecate".into(),
                model: "virtual".into(),
                serial_number: name.into(),
            },
        );
        output.add_mode(mode);
        output.set_preferred(mode);
        output.change_current_state(Some(mode), None, None, None);
        output.user_data().insert_if_missing(|| VirtualOutputMarker);

        let interval = interval_of(mode);
        let clock = self.virtual_output_clock(name, interval)?;
        let added_dark = self.all_monitors_dark();
        self.hecate.virtual_outputs.list.push(VirtualOutput {
            output: output.clone(),
            mode,
            interval,
            clock,
            sequence: 0,
            damage: OutputDamageTracker::from_output(&output),
            feedback: None,
            last_capture_request: None,
            takeover: None,
            added_at: crate::utils::monotonic_time(),
            added_dark,
        });
        self.hecate.add_output(output.clone());
        tracing::info!(
            "added virtual output {name}: {width}x{height} at {:.3} Hz",
            refresh_mhz as f64 / 1000.0
        );
        self.virtual_output_added(&output);
        Ok(output)
    }

    fn virtual_output_clock(
        &self,
        name: &str,
        interval: Duration,
    ) -> Result<Option<RegistrationToken>, String> {
        #[cfg(test)]
        if self.hecate.virtual_outputs.manual_clock {
            return Ok(None);
        }
        start_clock(&self.hecate.event_loop, name.to_string(), interval).map(Some)
    }

    /// Runs once after a virtual output was added (never on a mode change): with every
    /// monitor off, it takes over their windows (plan §8a.8).
    fn virtual_output_added(&mut self, output: &Output) {
        if self.virtual_output_can_take_over(output) {
            self.virtual_output_take_over(output);
        }
    }

    /// Runs before a virtual output is removed, while it still exists, whatever removes it
    /// (IPC, output-management, `outputs.<name>.enable = false`, a physical wake): puts back
    /// what its takeover moved (plan §8a.8).
    fn virtual_output_removing(&mut self, output: &Output) {
        self.virtual_output_restore(output);
    }

    fn virtual_output_set_mode(&mut self, output: &Output, mode: Mode) -> Result<(), String> {
        let Some(vo) = self.hecate.virtual_outputs.get(output) else {
            return Ok(());
        };
        let old = vo.mode;
        if old == mode {
            return Ok(());
        }
        let interval = interval_of(mode);
        let clock = self.virtual_output_clock(&output.name(), interval)?;
        let vo = self.hecate.virtual_outputs.get_mut(output).unwrap();
        if let Some(token) = std::mem::replace(&mut vo.clock, clock) {
            self.hecate.event_loop.remove(token);
        }
        vo.mode = mode;
        vo.interval = interval;
        output.add_mode(mode);
        output.set_preferred(mode);
        output.change_current_state(Some(mode), None, None, None);
        output.delete_mode(old);
        tracing::info!(
            "virtual output {}: now {}x{} at {:.3} Hz",
            output.name(),
            mode.size.w,
            mode.size.h,
            mode.refresh as f64 / 1000.0
        );
        self.hecate.output_heads_dirty = true;
        self.hecate.update_output_buffers(output);
        smithay::desktop::layer_map_for_output(output).arrange();
        self.on_usable_area_changed(output);
        self.hecate.queue_redraw(output);
        Ok(())
    }

    /// Remove a virtual output. Returns false if there is none called `name`.
    pub fn virtual_output_remove(&mut self, name: &str) -> bool {
        let Some(output) = self
            .hecate
            .virtual_outputs
            .by_name(name)
            .map(|v| v.output.clone())
        else {
            return false;
        };
        self.virtual_output_removing(&output);
        let Some(mut vo) = self.hecate.virtual_outputs.take(name) else {
            return false;
        };
        if let Some(token) = vo.clock.take() {
            self.hecate.event_loop.remove(token);
        }
        if let Some(mut feedback) = vo.feedback.take() {
            feedback.discarded();
        }
        self.hecate.remove_output(&output);
        tracing::info!("removed virtual output {name}");
        // It may have been the last one: a monitor the config switched off comes back on.
        self.backend.keep_one_output(&mut self.hecate);
        true
    }

    /// Remove virtual outputs the config disables (`outputs.<name>.enable = false`, which is
    /// what output-management sends to disable a head). Called after the config is applied.
    ///
    /// An override that did it is dropped with the output, so the name can be added again;
    /// `enable = false` in the config file keeps refusing it.
    pub fn remove_disabled_virtual_outputs(&mut self) {
        let disabled: Vec<String> = self
            .hecate
            .virtual_outputs
            .iter()
            .map(|v| v.output.name())
            .filter(|n| self.hecate.config.outputs.get(n).and_then(|o| o.enable) == Some(false))
            .collect();
        if disabled.is_empty() {
            return;
        }
        for name in &disabled {
            self.virtual_output_remove(name);
        }
        let before = self.hecate.overrides.len();
        self.hecate
            .overrides
            .retain(|(p, _)| !disabled.iter().any(|n| *p == format!("outputs.{n}.enable")));
        if self.hecate.overrides.len() != before {
            let file = self.hecate.file_config.clone();
            self.hecate.config = self.effective_config(&file);
        }
    }

    /// One frame clock tick of the virtual output `name`, `expirations` ticks after the last
    /// one: present the last frame, end the wait for "vblank", draw again.
    pub fn virtual_output_tick(&mut self, name: &str, expirations: u64) {
        let now = crate::utils::monotonic_time();
        let Some(vo) = self.hecate.virtual_outputs.by_name_mut(name) else {
            return;
        };
        vo.sequence += expirations.max(1);
        let output = vo.output.clone();
        let interval = vo.interval;
        if let Some(mut feedback) = vo.feedback.take() {
            feedback.presented::<_, smithay::utils::Monotonic>(
                now,
                Refresh::fixed(interval),
                vo.sequence,
                wp_presentation_feedback::Kind::Vsync,
            );
        }
        self.hecate.on_vblank(&output, now, interval);
        // Every tick, damage or not: frame callbacks, fifo and commit-timing advance here.
        self.hecate.queue_redraw(&output);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_limits() {
        assert!(validate_mode(320, 200, 1_000).is_ok());
        assert!(validate_mode(7680, 4320, 480_000).is_ok());
        assert!(validate_mode(319, 200, 60_000).is_err());
        assert!(validate_mode(320, 199, 60_000).is_err());
        assert!(validate_mode(7681, 4320, 60_000).is_err());
        assert!(validate_mode(1280, 720, 999).is_err());
        assert!(validate_mode(1280, 720, 480_001).is_err());
    }

    #[test]
    fn names() {
        assert!(validate_name("stream").is_ok());
        assert!(validate_name("HEADLESS-2_b").is_ok());
        for bad in ["", "a.b", "a b", "ä"] {
            assert!(validate_name(bad).is_err(), "{bad:?}");
        }
        for connector in ["DP-3", "HDMI-A-1", "eDP-1", "DVI-D-2", "Virtual-1", "Unknown-1"] {
            let e = validate_name(connector).unwrap_err();
            assert!(e.contains("a monitor"), "{connector}: {e}");
        }
        for fine in ["DP", "DP-", "DP-1a", "dp-1", "stream-2", "HDMI-1"] {
            assert!(validate_name(fine).is_ok(), "{fine}");
        }
    }

    #[test]
    fn interval_matches_refresh() {
        let mode = validate_mode(1280, 720, 120_000).unwrap();
        assert_eq!(interval_of(mode), Duration::from_nanos(8_333_333));
        let mode = validate_mode(1280, 720, 119_880).unwrap();
        assert_eq!(interval_of(mode), Duration::from_nanos(8_341_675));
    }
}
