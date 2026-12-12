//! The Wayland side: one connection per capture (a cast, a still, a preview, a listing), the
//! globals Lens uses, the outputs and toplevels it can capture, and the
//! `ext-image-copy-capture-v1` sessions and frames.

use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, poll};
use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child,
};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1 as tl_handle, ext_foreign_toplevel_list_v1 as tl_list,
};
use wayland_protocols::ext::image_capture_source::v1::client::{
    ext_foreign_toplevel_image_capture_source_manager_v1 as tl_src_mgr, ext_image_capture_source_v1 as src,
    ext_output_image_capture_source_manager_v1 as out_src_mgr,
};
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_cursor_session_v1 as cursor_session, ext_image_copy_capture_frame_v1 as cap_frame,
    ext_image_copy_capture_manager_v1 as cap_mgr, ext_image_copy_capture_session_v1 as cap_session,
};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1 as dmabuf_params, zwp_linux_dmabuf_v1 as dmabuf,
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1 as xdg_out_mgr, zxdg_output_v1 as xdg_out,
};

use crate::pacing::Damage;
use crate::{Error, OutputInfo, Source, Sources, ToplevelInfo};

/// What the compositor will copy into, for one session. Re-sent (in full) whenever it changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Constraints {
    /// Buffer size in pixels.
    pub width: u32,
    pub height: u32,
    /// `wl_shm` format codes.
    pub shm_formats: Vec<u32>,
    /// The DRM device DMA-BUFs must be allocated on (`dev_t`), when DMA-BUF is offered.
    pub dmabuf_device: Option<u64>,
    /// DRM fourcc and its modifiers.
    pub dmabuf_formats: Vec<(u32, Vec<u64>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameFailure {
    Unknown,
    /// The buffer no longer fits the constraints (a resize): reallocate.
    BufferConstraints,
    /// The session is over.
    Stopped,
}

#[derive(Debug)]
pub enum FrameStatus {
    Pending,
    Ready,
    Failed(FrameFailure),
}

/// The one frame a session may have in flight.
pub struct Frame {
    proxy: cap_frame::ExtImageCopyCaptureFrameV1,
    pub damage: Vec<Damage>,
    /// Presentation time (ns), when the compositor sent one.
    pub presented: Option<u64>,
    pub status: FrameStatus,
}

#[derive(Default)]
pub struct SessionState {
    pending: Constraints,
    pub constraints: Option<Constraints>,
    /// Bumped on every `done`: a new set of constraints to act on.
    pub generation: u32,
    pub stopped: bool,
    pub frame: Option<Frame>,
}

/// A pointer cursor session (cursor as metadata).
#[derive(Default)]
pub struct CursorState {
    pub inside: bool,
    /// Hotspot position relative to the main buffer's top left corner.
    pub position: (i32, i32),
    /// Hotspot offset in the cursor image, effective from the next cursor frame.
    pub hotspot_pending: (i32, i32),
    pub hotspot: (i32, i32),
    /// Its image session, an index into `State::sessions`.
    pub session: usize,
    /// Position or visibility changed since the last delivered frame.
    pub moved: bool,
}

struct OutputEntry {
    proxy: wl_output::WlOutput,
    info: OutputInfo,
}

#[derive(Default)]
pub struct State {
    outputs: Vec<OutputEntry>,
    toplevels: Vec<(tl_handle::ExtForeignToplevelHandleV1, ToplevelInfo, bool)>,
    pub sessions: Vec<SessionState>,
    pub cursors: Vec<CursorState>,
}

/// One connection with the globals Lens binds.
pub struct Conn {
    pub conn: Connection,
    pub queue: EventQueue<State>,
    pub qh: QueueHandle<State>,
    pub state: State,
    globals: GlobalList,
    pub shm: wl_shm::WlShm,
    mgr: Option<cap_mgr::ExtImageCopyCaptureManagerV1>,
    pub dmabuf: Option<dmabuf::ZwpLinuxDmabufV1>,
    sessions: Vec<cap_session::ExtImageCopyCaptureSessionV1>,
    cursor_objs: Vec<(
        wl_pointer::WlPointer,
        cursor_session::ExtImageCopyCaptureCursorSessionV1,
    )>,
    seat: Option<wl_seat::WlSeat>,
}

impl Conn {
    pub fn connect() -> Result<Conn, Error> {
        let conn = Connection::connect_to_env().map_err(|e| Error::Connect(e.to_string()))?;
        let (globals, queue) =
            registry_queue_init::<State>(&conn).map_err(|e| Error::Connect(e.to_string()))?;
        let qh = queue.handle();
        let mut state = State::default();
        let shm: wl_shm::WlShm = globals
            .bind(&qh, 1..=1, ())
            .map_err(|_| Error::MissingGlobal("wl_shm"))?;
        let mgr = globals.bind(&qh, 1..=1, ()).ok();
        let dmabuf = globals.bind(&qh, 2..=3, ()).ok();
        let seat = globals.bind(&qh, 1..=7, ()).ok();
        let _tl_list: Option<tl_list::ExtForeignToplevelListV1> = globals.bind(&qh, 1..=1, ()).ok();
        let xdg: Option<xdg_out_mgr::ZxdgOutputManagerV1> = globals.bind(&qh, 1..=3, ()).ok();
        for g in globals.contents().clone_list() {
            if g.interface == wl_output::WlOutput::interface().name {
                let proxy: wl_output::WlOutput = globals.registry().bind(g.name, g.version.min(4), &qh, ());
                if let Some(x) = &xdg {
                    x.get_xdg_output(&proxy, &qh, proxy.clone());
                }
                state.outputs.push(OutputEntry {
                    proxy,
                    info: OutputInfo::default(),
                });
            }
        }
        let mut c = Conn {
            conn,
            queue,
            qh,
            state,
            globals,
            shm,
            mgr,
            dmabuf,
            sessions: Vec::new(),
            cursor_objs: Vec::new(),
            seat,
        };
        // Outputs and xdg-outputs answer on the first round trip, toplevel handles' details
        // on the second.
        c.roundtrip()?;
        c.roundtrip()?;
        Ok(c)
    }

    pub fn roundtrip(&mut self) -> Result<(), Error> {
        self.queue
            .roundtrip(&mut self.state)
            .map(|_| ())
            .map_err(|e| Error::Wayland(e.to_string()))
    }

    pub fn sources(&self) -> Sources {
        Sources {
            outputs: self.state.outputs.iter().map(|o| o.info.clone()).collect(),
            toplevels: self
                .state
                .toplevels
                .iter()
                .filter(|(_, _, closed)| !closed)
                .map(|(_, t, _)| t.clone())
                .collect(),
        }
    }

    fn mgr(&self) -> Result<&cap_mgr::ExtImageCopyCaptureManagerV1, Error> {
        self.mgr
            .as_ref()
            .ok_or(Error::MissingGlobal("ext_image_copy_capture_manager_v1"))
    }

    /// The capture source for `source` (a region captures its whole output).
    pub fn create_source(&mut self, source: &Source) -> Result<src::ExtImageCaptureSourceV1, Error> {
        match source {
            Source::Output(name) | Source::Region { output: name, .. } => {
                let o = self
                    .state
                    .outputs
                    .iter()
                    .find(|o| &o.info.name == name)
                    .ok_or_else(|| Error::NoSuchOutput(name.clone()))?;
                let m: out_src_mgr::ExtOutputImageCaptureSourceManagerV1 = self
                    .globals
                    .bind(&self.qh, 1..=1, ())
                    .map_err(|_| Error::MissingGlobal("ext_output_image_capture_source_manager_v1"))?;
                let s = m.create_source(&o.proxy, &self.qh, ());
                m.destroy();
                Ok(s)
            }
            Source::Toplevel(id) => {
                let (h, _, _) = self
                    .state
                    .toplevels
                    .iter()
                    .find(|(_, t, closed)| !closed && &t.identifier == id)
                    .ok_or_else(|| Error::NoSuchToplevel(id.clone()))?;
                let m: tl_src_mgr::ExtForeignToplevelImageCaptureSourceManagerV1 =
                    self.globals.bind(&self.qh, 1..=1, ()).map_err(|_| {
                        Error::MissingGlobal("ext_foreign_toplevel_image_capture_source_manager_v1")
                    })?;
                let s = m.create_source(h, &self.qh, ());
                m.destroy();
                Ok(s)
            }
        }
    }

    /// A capture session on `source`; returns its index in `state.sessions`.
    pub fn create_session(
        &mut self,
        source: &src::ExtImageCaptureSourceV1,
        paint_cursors: bool,
    ) -> Result<usize, Error> {
        let opts = if paint_cursors {
            cap_mgr::Options::PaintCursors
        } else {
            cap_mgr::Options::empty()
        };
        let idx = self.state.sessions.len();
        let s = self.mgr()?.create_session(source, opts, &self.qh, idx);
        self.state.sessions.push(SessionState::default());
        self.sessions.push(s);
        Ok(idx)
    }

    /// A pointer cursor session on `source` (cursor as metadata); returns its index in
    /// `state.cursors`. `None` without a seat.
    pub fn create_cursor_session(
        &mut self,
        source: &src::ExtImageCaptureSourceV1,
    ) -> Result<Option<usize>, Error> {
        let Some(seat) = &self.seat else { return Ok(None) };
        let pointer = seat.get_pointer(&self.qh, ());
        let cidx = self.state.cursors.len();
        let cs = self
            .mgr()?
            .create_pointer_cursor_session(source, &pointer, &self.qh, cidx);
        let sidx = self.state.sessions.len();
        let s = cs.get_capture_session(&self.qh, sidx);
        self.state.sessions.push(SessionState::default());
        self.sessions.push(s);
        self.state.cursors.push(CursorState {
            session: sidx,
            ..CursorState::default()
        });
        self.cursor_objs.push((pointer, cs));
        Ok(Some(cidx))
    }

    /// End a session (the compositor stops sending to it).
    pub fn destroy_session(&mut self, idx: usize) {
        if let Some(f) = self.state.sessions[idx].frame.take() {
            f.proxy.destroy();
        }
        self.sessions[idx].destroy();
        self.state.sessions[idx].stopped = true;
    }

    /// Wait for a session's first constraints.
    pub fn wait_constraints(&mut self, idx: usize, timeout: Duration) -> Result<Constraints, Error> {
        let end = Instant::now() + timeout;
        loop {
            let s = &self.state.sessions[idx];
            if s.stopped {
                return Err(Error::Stopped);
            }
            if let Some(c) = &s.constraints {
                return Ok(c.clone());
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::Timeout("buffer constraints"));
            }
            self.wait(left, &[])?;
        }
    }

    /// Ask the compositor to copy the session's next frame into `buffer`.
    ///
    /// `full` damages the whole buffer: the protocol wants that the first time a buffer is
    /// captured, and after a failed frame left it in an unknown state. Otherwise no damage is
    /// sent: Lens never writes into its buffers (consumers only read them), so the compositor
    /// only has to bring the buffer up to date from its own damage history.
    pub fn capture(&mut self, idx: usize, buffer: &wl_buffer::WlBuffer, width: u32, height: u32, full: bool) {
        let s = &self.sessions[idx];
        let proxy = s.create_frame(&self.qh, idx);
        proxy.attach_buffer(buffer);
        if full {
            proxy.damage_buffer(0, 0, width as i32, height as i32);
        }
        proxy.capture();
        if let Some(old) = self.state.sessions[idx].frame.replace(Frame {
            proxy,
            damage: Vec::new(),
            presented: None,
            status: FrameStatus::Pending,
        }) {
            old.proxy.destroy();
        }
    }

    /// Take a session's finished frame (ready or failed); a pending one stays.
    pub fn take_finished(&mut self, idx: usize) -> Option<Frame> {
        let s = &mut self.state.sessions[idx];
        if s.frame
            .as_ref()
            .is_some_and(|f| !matches!(f.status, FrameStatus::Pending))
        {
            let f = s.frame.take()?;
            f.proxy.destroy();
            Some(f)
        } else {
            None
        }
    }

    pub fn in_flight(&self, idx: usize) -> bool {
        self.state.sessions[idx].frame.is_some()
    }

    /// A `wl_shm` buffer over `fd` (`stride`×`height` bytes at offset 0).
    pub fn shm_buffer(
        &self,
        fd: BorrowedFd<'_>,
        width: u32,
        height: u32,
        stride: u32,
        shm_format: u32,
    ) -> wl_buffer::WlBuffer {
        shm_buffer(&self.shm, &self.qh, fd, width, height, stride, shm_format)
    }

    /// What a PipeWire callback needs to make buffers on this connection.
    pub fn buffer_maker(&self) -> BufferMaker {
        BufferMaker {
            shm: self.shm.clone(),
            dmabuf: self.dmabuf.clone(),
            qh: self.qh.clone(),
        }
    }

    /// Flush, wait up to `timeout` for Wayland events or one of `extra` to become readable,
    /// read and dispatch. Returns which of `extra` are readable.
    pub fn wait(&mut self, timeout: Duration, extra: &[BorrowedFd<'_>]) -> Result<Vec<bool>, Error> {
        let werr = |e: &dyn std::fmt::Display| Error::Wayland(e.to_string());
        self.queue
            .dispatch_pending(&mut self.state)
            .map_err(|e| werr(&e))?;
        self.queue.flush().map_err(|e| werr(&e))?;
        let guard = self.queue.prepare_read();
        let mut fds = Vec::with_capacity(extra.len() + 1);
        fds.push(PollFd::from_borrowed_fd(self.conn.as_fd(), PollFlags::IN));
        for fd in extra {
            fds.push(PollFd::from_borrowed_fd(*fd, PollFlags::IN));
        }
        let ts = rustix::time::Timespec {
            tv_sec: timeout.as_secs() as i64,
            tv_nsec: i64::from(timeout.subsec_nanos()),
        };
        match poll(&mut fds, Some(&ts)) {
            Ok(_) | Err(rustix::io::Errno::INTR) => (),
            Err(e) => return Err(Error::Io(e.into())),
        }
        let ready: Vec<bool> = fds
            .iter()
            .map(|f| {
                f.revents()
                    .intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR)
            })
            .collect();
        drop(fds);
        if let Some(g) = guard
            && ready[0]
        {
            g.read().map_err(|e| werr(&e))?;
        }
        self.queue
            .dispatch_pending(&mut self.state)
            .map_err(|e| werr(&e))?;
        Ok(ready[1..].to_vec())
    }
}

/// A `wl_shm` buffer over `fd` (`stride`×`height` bytes at offset 0).
pub fn shm_buffer(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<State>,
    fd: BorrowedFd<'_>,
    width: u32,
    height: u32,
    stride: u32,
    shm_format: u32,
) -> wl_buffer::WlBuffer {
    let pool = shm.create_pool(fd, (stride * height) as i32, qh, ());
    let format = match WEnum::<wl_shm::Format>::from(shm_format) {
        WEnum::Value(f) => f,
        WEnum::Unknown(_) => wl_shm::Format::Xrgb8888,
    };
    let b = pool.create_buffer(0, width as i32, height as i32, stride as i32, format, qh, ());
    pool.destroy();
    b
}

/// Makes `wl_buffer`s from inside PipeWire's callbacks, which can't borrow the connection.
#[derive(Clone)]
pub struct BufferMaker {
    shm: wl_shm::WlShm,
    dmabuf: Option<dmabuf::ZwpLinuxDmabufV1>,
    qh: QueueHandle<State>,
}

impl BufferMaker {
    pub fn shm(
        &self,
        fd: BorrowedFd<'_>,
        width: u32,
        height: u32,
        stride: u32,
        shm_format: u32,
    ) -> wl_buffer::WlBuffer {
        shm_buffer(&self.shm, &self.qh, fd, width, height, stride, shm_format)
    }

    /// A `wl_buffer` over DMA-BUF planes (fd, offset, stride).
    pub fn dmabuf(
        &self,
        planes: &[(BorrowedFd<'_>, u32, u32)],
        width: u32,
        height: u32,
        fourcc: u32,
        modifier: u64,
    ) -> Result<wl_buffer::WlBuffer, Error> {
        let d = self
            .dmabuf
            .as_ref()
            .ok_or(Error::MissingGlobal("zwp_linux_dmabuf_v1"))?;
        let params = d.create_params(&self.qh, ());
        for (i, (fd, offset, stride)) in planes.iter().enumerate() {
            params.add(
                *fd,
                i as u32,
                *offset,
                *stride,
                (modifier >> 32) as u32,
                modifier as u32,
            );
        }
        let b = params.create_immed(
            width as i32,
            height as i32,
            fourcc,
            dmabuf_params::Flags::empty(),
            &self.qh,
            (),
        );
        params.destroy();
        Ok(b)
    }
}

/// CLOCK_MONOTONIC in nanoseconds (Wayland presentation times and PipeWire use it).
pub fn now_ns() -> u64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

// ---------------------------------------------------------------- dispatch

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore wl_seat::WlSeat);
delegate_noop!(State: ignore wl_pointer::WlPointer);
delegate_noop!(State: ignore cap_mgr::ExtImageCopyCaptureManagerV1);
delegate_noop!(State: ignore out_src_mgr::ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(State: ignore tl_src_mgr::ExtForeignToplevelImageCaptureSourceManagerV1);
delegate_noop!(State: ignore src::ExtImageCaptureSourceV1);
delegate_noop!(State: ignore dmabuf::ZwpLinuxDmabufV1);
delegate_noop!(State: ignore dmabuf_params::ZwpLinuxBufferParamsV1);
delegate_noop!(State: ignore xdg_out_mgr::ZxdgOutputManagerV1);

impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(
        st: &mut Self,
        o: &wl_output::WlOutput,
        ev: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(e) = st.outputs.iter_mut().find(|e| &e.proxy == o) else {
            return;
        };
        let i = &mut e.info;
        match ev {
            wl_output::Event::Name { name } => i.name = name,
            wl_output::Event::Description { description } => i.description = description,
            wl_output::Event::Geometry { make, model, .. } => {
                i.make = make;
                i.model = model;
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                refresh,
            } => {
                if let WEnum::Value(f) = flags
                    && f.contains(wl_output::Mode::Current)
                {
                    i.width = width.max(0) as u32;
                    i.height = height.max(0) as u32;
                    i.refresh_mhz = refresh.max(0) as u32;
                }
            }
            wl_output::Event::Scale { factor } => i.scale = factor,
            _ => (),
        }
    }
}

impl Dispatch<xdg_out::ZxdgOutputV1, wl_output::WlOutput> for State {
    fn event(
        st: &mut Self,
        _: &xdg_out::ZxdgOutputV1,
        ev: xdg_out::Event,
        o: &wl_output::WlOutput,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(e) = st.outputs.iter_mut().find(|e| &e.proxy == o) else {
            return;
        };
        let i = &mut e.info;
        match ev {
            xdg_out::Event::LogicalPosition { x, y } => i.logical_position = Some((x, y)),
            xdg_out::Event::LogicalSize { width, height } => i.logical_size = Some((width, height)),
            _ => (),
        }
    }
}

impl Dispatch<tl_list::ExtForeignToplevelListV1, ()> for State {
    fn event(
        st: &mut Self,
        _: &tl_list::ExtForeignToplevelListV1,
        ev: tl_list::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let tl_list::Event::Toplevel { toplevel } = ev {
            st.toplevels.push((toplevel, ToplevelInfo::default(), false));
        }
    }
    event_created_child!(State, tl_list::ExtForeignToplevelListV1, [
        tl_list::EVT_TOPLEVEL_OPCODE => (tl_handle::ExtForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<tl_handle::ExtForeignToplevelHandleV1, ()> for State {
    fn event(
        st: &mut Self,
        h: &tl_handle::ExtForeignToplevelHandleV1,
        ev: tl_handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some((_, t, closed)) = st.toplevels.iter_mut().find(|(x, _, _)| x == h) else {
            return;
        };
        match ev {
            tl_handle::Event::AppId { app_id } => t.app_id = app_id,
            tl_handle::Event::Title { title } => t.title = title,
            tl_handle::Event::Identifier { identifier } => t.identifier = identifier,
            tl_handle::Event::Closed => *closed = true,
            _ => (),
        }
    }
}

impl Dispatch<cap_session::ExtImageCopyCaptureSessionV1, usize> for State {
    fn event(
        st: &mut Self,
        _: &cap_session::ExtImageCopyCaptureSessionV1,
        ev: cap_session::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(s) = st.sessions.get_mut(*idx) else {
            return;
        };
        let p = &mut s.pending;
        match ev {
            cap_session::Event::BufferSize { width, height } => {
                // Every round of constraints is sent in full; a size starts one.
                *p = Constraints {
                    width,
                    height,
                    ..Constraints::default()
                };
            }
            cap_session::Event::ShmFormat { format } => p.shm_formats.push(format.into()),
            cap_session::Event::DmabufDevice { device } => {
                p.dmabuf_device = device.as_slice().try_into().ok().map(u64::from_ne_bytes);
            }
            cap_session::Event::DmabufFormat { format, modifiers } => {
                let mods = modifiers
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|m| u64::from_ne_bytes(*m))
                    .collect();
                p.dmabuf_formats.push((format, mods));
            }
            cap_session::Event::Done => {
                s.constraints = Some(s.pending.clone());
                s.generation += 1;
            }
            cap_session::Event::Stopped => s.stopped = true,
            _ => (),
        }
    }
}

impl Dispatch<cap_frame::ExtImageCopyCaptureFrameV1, usize> for State {
    fn event(
        st: &mut Self,
        f: &cap_frame::ExtImageCopyCaptureFrameV1,
        ev: cap_frame::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(frame) = st
            .sessions
            .get_mut(*idx)
            .and_then(|s| s.frame.as_mut())
            .filter(|fr| &fr.proxy == f)
        else {
            return;
        };
        match ev {
            cap_frame::Event::Damage { x, y, width, height } => {
                frame.damage.push(Damage { x, y, width, height })
            }
            cap_frame::Event::PresentationTime {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
            } => {
                let secs = (u64::from(tv_sec_hi) << 32) | u64::from(tv_sec_lo);
                frame.presented = Some(secs * 1_000_000_000 + u64::from(tv_nsec));
            }
            cap_frame::Event::Ready => frame.status = FrameStatus::Ready,
            cap_frame::Event::Failed { reason } => {
                frame.status = FrameStatus::Failed(match reason {
                    WEnum::Value(cap_frame::FailureReason::BufferConstraints) => {
                        FrameFailure::BufferConstraints
                    }
                    WEnum::Value(cap_frame::FailureReason::Stopped) => FrameFailure::Stopped,
                    _ => FrameFailure::Unknown,
                });
            }
            _ => (),
        }
    }
}

impl Dispatch<cursor_session::ExtImageCopyCaptureCursorSessionV1, usize> for State {
    fn event(
        st: &mut Self,
        _: &cursor_session::ExtImageCopyCaptureCursorSessionV1,
        ev: cursor_session::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(c) = st.cursors.get_mut(*idx) else { return };
        match ev {
            cursor_session::Event::Enter => {
                c.inside = true;
                c.moved = true;
            }
            cursor_session::Event::Leave => {
                c.inside = false;
                c.moved = true;
            }
            cursor_session::Event::Position { x, y } => {
                c.position = (x, y);
                c.moved = true;
            }
            cursor_session::Event::Hotspot { x, y } => c.hotspot_pending = (x, y),
            _ => (),
        }
    }
}
