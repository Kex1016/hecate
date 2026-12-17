//! A cast: one capture source as a PipeWire video source node.
//!
//! The worker thread owns a Wayland connection and a PipeWire loop and drives both from one
//! `poll`. PipeWire allocates nothing itself (`ALLOC_BUFFERS`): every buffer is ours, a memfd or
//! a GBM buffer object, and the same memory is a `wl_buffer` the compositor writes the frame
//! into, so a frame is copied once, by the compositor, and never by Lens (P0's design, as
//! xdg-desktop-portal-wlr does it).

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use pipewire as pw;
use pw::spa;
use pw::spa::pod::Pod;
use wayland_client::protocol::wl_buffer::WlBuffer;

use crate::buffers::{DmaBuf, Gbm, memfd, read_memfd};
use crate::format::{BPP, PREFERENCE, Pixel, fourcc_name};
use crate::pacing::{DamageLog, Pacer};
use crate::params::{self, Modifiers, Negotiated};
use crate::wl::{BufferMaker, Conn, Constraints, FrameFailure, FrameStatus, now_ns};
use crate::{CursorMode, Error, Rect, Source};

/// What to cast and how.
#[derive(Clone, Debug)]
pub struct CastOptions {
    pub source: Source,
    pub cursor: CursorMode,
    /// Frames per second at most (0: as fast as the source draws).
    pub max_fps: u32,
    /// Offer DMA-BUF buffers when the compositor offers a device (shm is always offered too).
    pub dmabuf: bool,
    /// PipeWire `node.name`.
    pub node_name: String,
    /// PipeWire `node.description`.
    pub description: String,
}

impl CastOptions {
    pub fn new(source: Source) -> CastOptions {
        CastOptions {
            source,
            cursor: CursorMode::Embedded,
            max_fps: 60,
            dmabuf: true,
            node_name: "hecate-lens".into(),
            description: "hecate screen capture".into(),
        }
    }
}

/// What a started cast is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CastInfo {
    /// The PipeWire node consumers connect to.
    pub node_id: u32,
    /// Frame size when it started (follows the source; see [`CastEvent::Format`]).
    pub width: u32,
    pub height: u32,
    /// The cursor mode in effect (metadata falls back to embedded when the compositor can't).
    pub cursor: CursorMode,
    /// For a region: the rectangle consumers should crop to (also sent as `SPA_META_VideoCrop`).
    pub crop: Option<Rect>,
}

/// The kind of buffers a consumer took.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferKind {
    Shm,
    DmaBuf { modifier: u64, planes: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopReason {
    /// [`Cast::stop`] or dropped.
    Requested,
    /// The compositor ended the session: the window closed, the output went away.
    SourceClosed,
    /// PipeWire or Wayland failed.
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CastEvent {
    /// A consumer is taking frames.
    Streaming,
    /// No consumer is taking frames (nothing is captured meanwhile).
    Paused,
    /// A consumer and Lens agreed on a format.
    Format {
        width: u32,
        height: u32,
        buffers: BufferKind,
    },
    /// The cast is over; nothing follows.
    Stopped(StopReason),
}

/// Counters since the cast started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct CastStats {
    /// Frames queued to PipeWire.
    pub frames: u64,
    /// Frames that came back sooner than the cap allows and were dropped.
    pub dropped: u64,
    /// Frames the compositor failed.
    pub failed: u64,
    /// Times no PipeWire buffer was free (a slow consumer).
    pub no_buffer: u64,
    /// Buffers sent with only cursor metadata (the pointer moved over a still picture).
    pub cursor_only: u64,
}

/// A running cast. Dropping it stops it.
pub struct Cast {
    info: CastInfo,
    stop: Option<OwnedFd>,
    thread: Option<JoinHandle<()>>,
    events: Option<Receiver<CastEvent>>,
    stats: Arc<Mutex<CastStats>>,
}

impl Cast {
    /// Start casting. Blocks until the PipeWire node exists (a few round trips).
    pub fn start(opts: CastOptions) -> Result<Cast, Error> {
        let (stop_r, stop_w) =
            rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).map_err(std::io::Error::from)?;
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let (ev_tx, ev_rx) = std::sync::mpsc::channel();
        let stats = Arc::new(Mutex::new(CastStats::default()));
        let st = stats.clone();
        let thread = std::thread::Builder::new()
            .name(format!("lens {}", opts.node_name))
            .spawn(move || {
                let ev = ev_tx.clone();
                let reason = match run(opts, stop_r, &ready_tx, ev_tx, st) {
                    Ok(r) => r,
                    Err(e) => {
                        // Before the node existed: the caller gets the error itself.
                        let _ = ready_tx.try_send(Err(e.to_string()));
                        StopReason::Failed(e.to_string())
                    }
                };
                let _ = ev.send(CastEvent::Stopped(reason));
            })?;
        match ready_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(info)) => Ok(Cast {
                info,
                stop: Some(stop_w),
                thread: Some(thread),
                events: Some(ev_rx),
                stats,
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(Error::PipeWire(e))
            }
            Err(_) => {
                drop(stop_w);
                Err(Error::Timeout("the PipeWire node"))
            }
        }
    }

    pub fn info(&self) -> &CastInfo {
        &self.info
    }

    pub fn node_id(&self) -> u32 {
        self.info.node_id
    }

    pub fn stats(&self) -> CastStats {
        *self.stats.lock().unwrap()
    }

    /// The cast's events; `None` once taken.
    pub fn take_events(&mut self) -> Option<Receiver<CastEvent>> {
        self.events.take()
    }

    /// Whether the worker is still running (false after [`CastEvent::Stopped`]).
    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Stop and wait for the worker to finish (it tears the node down).
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        // Closing the pipe's write end wakes the worker's poll.
        self.stop.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Cast {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// ---------------------------------------------------------------- worker

/// What the format offers are built from: the compositor's constraints filtered to our formats.
#[derive(Clone, Debug, Default)]
struct Offers {
    width: u32,
    height: u32,
    max_fps: u32,
    dmabuf: Vec<(Pixel, Vec<u64>)>,
    shm: Vec<Pixel>,
    /// The modifier picked for a DMA-BUF format (the fixation step).
    fixed: Option<(Pixel, u64)>,
}

impl Offers {
    fn new(c: &Constraints, max_fps: u32, gbm: bool) -> Offers {
        let mut dmabuf = Vec::new();
        if gbm {
            for p in PREFERENCE {
                if let Some((_, mods)) = c.dmabuf_formats.iter().find(|(f, _)| *f == p.drm())
                    && !mods.is_empty()
                {
                    dmabuf.push((p, mods.clone()));
                }
            }
        }
        let shm = PREFERENCE
            .into_iter()
            .filter(|p| c.shm_formats.contains(&p.shm()))
            .collect();
        Offers {
            width: c.width,
            height: c.height,
            max_fps,
            dmabuf,
            shm,
            fixed: None,
        }
    }

    fn pods(&self) -> Vec<Vec<u8>> {
        let mut v = Vec::new();
        let f = |p, m: &Modifiers| params::enum_format(p, self.width, self.height, self.max_fps, m);
        if let Some((p, m)) = self.fixed {
            v.push(f(p, &Modifiers::Fixed(m)));
        } else {
            for (p, mods) in &self.dmabuf {
                v.push(f(*p, &Modifiers::Choose(mods.clone())));
            }
        }
        for p in &self.shm {
            v.push(f(*p, &Modifiers::None));
        }
        v
    }
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Shm {
        pixel: Pixel,
        stride: u32,
    },
    Dma {
        pixel: Pixel,
        modifier: u64,
        planes: u32,
    },
}

enum Memory {
    Shm(#[allow(dead_code)] OwnedFd),
    Dma(#[allow(dead_code)] DmaBuf),
}

struct Buf {
    wl: WlBuffer,
    width: u32,
    height: u32,
    /// Per plane: offset, stride, size (for the chunks).
    planes: Vec<(u32, u32, u32)>,
    /// The compositor has filled it before: later frames send no buffer damage.
    captured: bool,
    _mem: Memory,
}

#[derive(Default)]
struct Shared {
    offers: Offers,
    kind: Option<Kind>,
    size: (u32, u32),
    buffers: HashMap<usize, Buf>,
    state: Option<pw::stream::StreamState>,
    state_changed: bool,
    /// A DMA-BUF allocation failed: offer shm only.
    dmabuf_failed: bool,
    /// A format was agreed (reported once per format).
    new_format: Option<BufferKind>,
    want_crop: bool,
    want_cursor: bool,
}

fn send_params(stream: &pw::stream::Stream, pods: &[Vec<u8>]) {
    let mut refs: Vec<&Pod> = pods.iter().filter_map(|b| Pod::from_bytes(b)).collect();
    if let Err(e) = stream.update_params(&mut refs) {
        tracing::warn!("update_params: {e}");
    }
}

/// The negotiated format arrived: fixate a modifier, or ask for buffers.
fn on_format(stream: &pw::stream::Stream, sh: &Rc<RefCell<Shared>>, gbm: Option<&Gbm>, n: Negotiated) {
    let mut s = sh.borrow_mut();
    tracing::debug!(?n, "format");
    s.size = (n.width, n.height);
    // No buffers until this format is settled.
    s.kind = None;
    let (blocks, size, stride, data_type, kind) = match &n.modifiers {
        Modifiers::Choose(mods) => {
            let Some(g) = gbm else { return };
            match g.choose(n.width, n.height, n.pixel.drm(), mods) {
                Ok((m, _)) => {
                    tracing::info!("DMA-BUF {} modifier {m:#018x}", fourcc_name(n.pixel.drm()));
                    s.offers.fixed = Some((n.pixel, m));
                }
                Err(e) => {
                    tracing::warn!(
                        "no DMA-BUF {} from {mods:x?}: {e}; offering shm",
                        fourcc_name(n.pixel.drm())
                    );
                    s.offers.dmabuf.clear();
                    s.offers.fixed = None;
                }
            }
            let pods = s.offers.pods();
            drop(s);
            send_params(stream, &pods);
            return;
        }
        Modifiers::Fixed(m) => {
            let Some(g) = gbm else { return };
            match g.alloc(n.width, n.height, n.pixel.drm(), *m) {
                Ok(b) => {
                    let stride = b.planes[0].stride;
                    let planes = b.planes.len() as u32;
                    (
                        planes,
                        stride * n.height,
                        stride,
                        spa::sys::SPA_DATA_DmaBuf,
                        Kind::Dma {
                            pixel: n.pixel,
                            modifier: *m,
                            planes,
                        },
                    )
                }
                Err(e) => {
                    tracing::warn!("DMA-BUF test allocation failed: {e}; offering shm");
                    s.offers.dmabuf.clear();
                    s.offers.fixed = None;
                    let pods = s.offers.pods();
                    drop(s);
                    send_params(stream, &pods);
                    return;
                }
            }
        }
        Modifiers::None => {
            let stride = n.width * BPP;
            (
                1,
                stride * n.height,
                stride,
                spa::sys::SPA_DATA_MemFd,
                Kind::Shm {
                    pixel: n.pixel,
                    stride,
                },
            )
        }
    };
    s.kind = Some(kind);
    s.new_format = Some(match kind {
        Kind::Shm { .. } => BufferKind::Shm,
        Kind::Dma { modifier, planes, .. } => BufferKind::DmaBuf { modifier, planes },
    });
    let mut pods = vec![
        params::buffers(blocks, size, stride, data_type),
        params::meta(spa::sys::SPA_META_Header, size_of::<spa::sys::spa_meta_header>()),
        params::meta(
            spa::sys::SPA_META_VideoDamage,
            size_of::<spa::sys::spa_meta_region>() * DamageLog::MAX,
        ),
    ];
    if s.want_crop {
        pods.push(params::meta(
            spa::sys::SPA_META_VideoCrop,
            size_of::<spa::sys::spa_meta_region>(),
        ));
    }
    if s.want_cursor {
        pods.push(params::meta(
            spa::sys::SPA_META_Cursor,
            params::cursor_meta_size(),
        ));
    }
    drop(s);
    send_params(stream, &pods);
}

/// PipeWire asks for one more buffer: make it and the matching `wl_buffer`.
///
/// # Safety
/// `pwbuf` is the live `pw_buffer` PipeWire passes to `add_buffer`.
unsafe fn on_add_buffer(
    sh: &Rc<RefCell<Shared>>,
    gbm: Option<&Gbm>,
    maker: &BufferMaker,
    pwbuf: *mut pw::sys::pw_buffer,
) {
    let mut s = sh.borrow_mut();
    let Some(kind) = s.kind else { return };
    let (w, h) = s.size;
    let made = match kind {
        Kind::Shm { pixel, stride } => {
            let size = (stride * h) as usize;
            memfd("hecate-lens", size).map(|fd| {
                let wl = maker.shm(fd.as_fd(), w, h, stride, pixel.shm());
                let raw = fd.as_raw_fd();
                (
                    Buf {
                        wl,
                        width: w,
                        height: h,
                        planes: vec![(0, stride, size as u32)],
                        captured: false,
                        _mem: Memory::Shm(fd),
                    },
                    vec![(raw, spa::sys::SPA_DATA_MemFd, size as u32)],
                )
            })
        }
        Kind::Dma {
            pixel,
            modifier,
            planes,
        } => {
            let Some(g) = gbm else { return };
            g.alloc(w, h, pixel.drm(), modifier).and_then(|b| {
                if b.planes.len() as u32 != planes {
                    return Err(std::io::Error::other("plane count changed"));
                }
                let fds: Vec<_> = b
                    .planes
                    .iter()
                    .map(|p| (p.fd.as_fd(), p.offset, p.stride))
                    .collect();
                let wl = maker
                    .dmabuf(&fds, w, h, pixel.drm(), modifier)
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
                let datas = b
                    .planes
                    .iter()
                    .map(|p| (p.fd.as_raw_fd(), spa::sys::SPA_DATA_DmaBuf, p.stride * h))
                    .collect();
                let planes = b
                    .planes
                    .iter()
                    .map(|p| (p.offset, p.stride, p.stride * h))
                    .collect();
                Ok((
                    Buf {
                        wl,
                        width: w,
                        height: h,
                        planes,
                        captured: false,
                        _mem: Memory::Dma(b),
                    },
                    datas,
                ))
            })
        }
    };
    let (buf, datas) = match made {
        Ok(x) => x,
        Err(e) => {
            tracing::warn!("buffer allocation failed: {e}");
            if matches!(kind, Kind::Dma { .. }) {
                s.dmabuf_failed = true;
            }
            return;
        }
    };
    // SAFETY: PipeWire made `n_datas` data blocks (our Buffers param's `blocks`) for us to fill.
    unsafe {
        let sb = (*pwbuf).buffer;
        if ((*sb).n_datas as usize) < datas.len() {
            tracing::warn!(
                "PipeWire gave {} data blocks for {} planes",
                (*sb).n_datas,
                datas.len()
            );
            buf.wl.destroy();
            return;
        }
        for (i, (fd, ty, size)) in datas.into_iter().enumerate() {
            let d = &mut *(*sb).datas.add(i);
            d.type_ = ty;
            d.flags = if ty == spa::sys::SPA_DATA_MemFd {
                spa::sys::SPA_DATA_FLAG_READWRITE
            } else {
                spa::sys::SPA_DATA_FLAG_READABLE
            };
            d.fd = i64::from(fd);
            d.mapoffset = 0;
            d.maxsize = size;
            d.data = std::ptr::null_mut();
        }
    }
    s.buffers.insert(pwbuf as usize, buf);
}

/// # Safety
/// `buf` must be a live spa_buffer.
unsafe fn find_meta(buf: *mut spa::sys::spa_buffer, kind: u32) -> Option<(*mut u8, usize)> {
    unsafe {
        for i in 0..(*buf).n_metas as usize {
            let m = (*buf).metas.add(i);
            if (*m).type_ == kind && !(*m).data.is_null() {
                return Some(((*m).data as *mut u8, (*m).size as usize));
            }
        }
    }
    None
}

/// The cursor as metadata: its image (when captured) and where it is.
#[derive(Default)]
struct CursorCache {
    session: Option<usize>,
    cursor: Option<usize>,
    buffer: Option<(WlBuffer, OwnedFd, u32, u32, Pixel)>,
    buffer_captured: bool,
    generation: u32,
    /// Latest image: width, height, pixel format, bytes (stride = width * 4).
    image: Option<(u32, u32, Pixel, Vec<u8>)>,
    image_changed: bool,
}

/// Write `SPA_META_Cursor` (and the bitmap when it changed).
///
/// # Safety
/// `buf` must be a live spa_buffer we own.
unsafe fn fill_cursor(
    buf: *mut spa::sys::spa_buffer,
    c: &mut CursorCache,
    inside: bool,
    pos: (i32, i32),
    hotspot: (i32, i32),
) {
    use spa::sys::*;
    unsafe {
        let Some((p, size)) = find_meta(buf, SPA_META_Cursor) else {
            return;
        };
        let mc = &mut *(p as *mut spa_meta_cursor);
        if !inside || c.image.is_none() {
            mc.id = 0;
            mc.bitmap_offset = 0;
            return;
        }
        mc.id = 1;
        mc.flags = 0;
        mc.position.x = pos.0;
        mc.position.y = pos.1;
        mc.hotspot.x = hotspot.0;
        mc.hotspot.y = hotspot.1;
        mc.bitmap_offset = 0;
        if !c.image_changed {
            return;
        }
        let (w, h, pixel, bytes) = c.image.as_ref().unwrap();
        let head = size_of::<spa_meta_cursor>();
        let need = head + size_of::<spa_meta_bitmap>() + bytes.len();
        if need > size || *w > params::CURSOR_MAX || *h > params::CURSOR_MAX {
            return;
        }
        mc.bitmap_offset = head as u32;
        let bm = &mut *(p.add(head) as *mut spa_meta_bitmap);
        bm.format = pixel.spa().as_raw();
        bm.size.width = *w;
        bm.size.height = *h;
        bm.stride = (*w * BPP) as i32;
        bm.offset = size_of::<spa_meta_bitmap>() as u32;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.add(head + bm.offset as usize), bytes.len());
        c.image_changed = false;
    }
}

/// The cursor cache with where the pointer is: inside the source, position, hotspot.
type CursorArgs<'c> = (&'c mut CursorCache, bool, (i32, i32), (i32, i32));

struct Ctx<'a> {
    stream: &'a pw::stream::StreamRc,
    shared: &'a Rc<RefCell<Shared>>,
    stats: &'a Arc<Mutex<CastStats>>,
    seq: u64,
    crop: Option<Rect>,
}

impl Ctx<'_> {
    /// Fill a buffer's chunks and metas and hand it to PipeWire.
    ///
    /// # Safety
    /// `pwbuf` must be a buffer we dequeued and still own.
    #[allow(clippy::too_many_arguments)]
    unsafe fn queue(
        &mut self,
        pwbuf: *mut pw::sys::pw_buffer,
        with_frame: bool,
        pts: u64,
        damage: &mut DamageLog,
        cursor: Option<CursorArgs<'_>>,
    ) {
        use spa::sys::*;
        let s = self.shared.borrow();
        let Some(b) = s.buffers.get(&(pwbuf as usize)) else {
            return;
        };
        let (w, h) = (b.width, b.height);
        self.seq += 1;
        unsafe {
            let sb = (*pwbuf).buffer;
            for (i, (offset, stride, size)) in b.planes.iter().enumerate() {
                let chunk = &mut *(*(*sb).datas.add(i)).chunk;
                chunk.offset = *offset;
                chunk.stride = *stride as i32;
                // A cursor-only buffer carries no picture: size 0 tells consumers to keep theirs.
                chunk.size = if with_frame { *size } else { 0 };
                chunk.flags = 0;
            }
            if let Some((p, _)) = find_meta(sb, SPA_META_Header) {
                let hdr = &mut *(p as *mut spa_meta_header);
                hdr.flags = 0;
                hdr.offset = 0;
                hdr.pts = pts as i64;
                hdr.dts_offset = 0;
                hdr.seq = self.seq;
            }
            if let Some((p, size)) = find_meta(sb, SPA_META_VideoDamage) {
                let n = size / size_of::<spa_meta_region>();
                let regions = std::slice::from_raw_parts_mut(p as *mut spa_meta_region, n);
                let rects = if with_frame {
                    damage.take(w, h, n.saturating_sub(1))
                } else {
                    Vec::new()
                };
                for (r, d) in regions.iter_mut().zip(&rects) {
                    r.region.position.x = d.x;
                    r.region.position.y = d.y;
                    r.region.size.width = d.width as u32;
                    r.region.size.height = d.height as u32;
                }
                // An empty region ends the list.
                if let Some(r) = regions.get_mut(rects.len()) {
                    r.region = std::mem::zeroed();
                }
            }
            if let (Some(c), Some((p, _))) = (self.crop, find_meta(sb, SPA_META_VideoCrop)) {
                let r = &mut *(p as *mut spa_meta_region);
                let c = c.clip(w, h).unwrap_or(crate::Rect {
                    x: 0,
                    y: 0,
                    width: w,
                    height: h,
                });
                r.region.position.x = c.x;
                r.region.position.y = c.y;
                r.region.size.width = c.width;
                r.region.size.height = c.height;
            }
            if let Some((c, inside, pos, hot)) = cursor {
                fill_cursor(sb, c, inside, pos, hot);
            }
            drop(s);
            self.stream.queue_raw_buffer(pwbuf);
        }
        if let Err(e) = self.stream.trigger_process() {
            tracing::debug!("trigger_process: {e}");
        }
        let mut st = self.stats.lock().unwrap();
        if with_frame {
            st.frames += 1;
        } else {
            st.cursor_only += 1;
        }
    }
}

fn run(
    opts: CastOptions,
    stop: OwnedFd,
    ready: &SyncSender<Result<CastInfo, String>>,
    events: Sender<CastEvent>,
    stats: Arc<Mutex<CastStats>>,
) -> Result<StopReason, Error> {
    let mut conn = Conn::connect()?;
    let src = conn.create_source(&opts.source)?;

    // Cursor as metadata needs a pointer cursor session; without one, paint it in.
    let mut cc = CursorCache::default();
    let mut cursor_mode = opts.cursor;
    if opts.cursor == CursorMode::Metadata {
        if let Some(ci) = conn.create_cursor_session(&src)? {
            let si = conn.state.cursors[ci].session;
            conn.roundtrip()?;
            conn.roundtrip()?;
            if conn.state.sessions[si].stopped {
                tracing::info!("the compositor has no cursor sessions: painting the cursor in");
                conn.destroy_session(si);
                cursor_mode = CursorMode::Embedded;
            } else {
                cc.session = Some(si);
                cc.cursor = Some(ci);
            }
        } else {
            cursor_mode = CursorMode::Embedded;
        }
    }
    let main = conn.create_session(&src, cursor_mode == CursorMode::Embedded)?;
    let first = conn.wait_constraints(main, Duration::from_secs(3))?;
    let mut seen_gen = conn.state.sessions[main].generation;

    let crop = match &opts.source {
        Source::Region { rect, .. } => {
            Some(rect.clip(first.width, first.height).ok_or(Error::RegionOutside)?)
        }
        _ => None,
    };

    let gbm = if opts.dmabuf
        && conn.dmabuf.is_some()
        && let Some(dev) = first.dmabuf_device
    {
        match Gbm::open(dev) {
            Ok(g) => {
                tracing::info!("DMA-BUF on {}", g.path.display());
                Some(Rc::new(g))
            }
            Err(e) => {
                tracing::info!("no DMA-BUF: {e}");
                None
            }
        }
    } else {
        None
    };
    let offers = Offers::new(&first, opts.max_fps, gbm.is_some());
    if offers.shm.is_empty() && offers.dmabuf.is_empty() {
        return Err(Error::NoFormat);
    }

    // PipeWire
    pw::init();
    let pwe = |e: pw::Error| Error::PipeWire(e.to_string());
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(pwe)?;
    let context = pw::context::ContextRc::new(&mainloop, None).map_err(pwe)?;
    let core = context.connect_rc(None).map_err(pwe)?;
    let stream = pw::stream::StreamRc::new(
        core.clone(),
        &opts.node_name,
        pw::properties::properties! {
            *pw::keys::MEDIA_CLASS => "Video/Source",
            *pw::keys::NODE_NAME => opts.node_name.as_str(),
            *pw::keys::NODE_DESCRIPTION => opts.description.as_str(),
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )
    .map_err(pwe)?;
    let shared = Rc::new(RefCell::new(Shared {
        offers,
        want_crop: crop.is_some(),
        want_cursor: cc.session.is_some(),
        ..Shared::default()
    }));

    let _listener = {
        let (sh1, sh2, sh3, sh4) = (shared.clone(), shared.clone(), shared.clone(), shared.clone());
        let (g2, g3) = (gbm.clone(), gbm.clone());
        let maker = conn.buffer_maker();
        stream
            .add_local_listener_with_user_data(())
            .state_changed(move |_, _, old, new| {
                tracing::debug!("stream {old:?} -> {new:?}");
                let mut s = sh1.borrow_mut();
                s.state = Some(new);
                s.state_changed = true;
            })
            .param_changed(move |stream, _, id, param| {
                if id != spa::param::ParamType::Format.as_raw() {
                    return;
                }
                let Some(p) = param else { return };
                let Some(n) = params::parse_format(p.as_bytes()) else {
                    tracing::warn!(
                        "a format Lens can't read: {:?}",
                        spa::pod::deserialize::PodDeserializer::deserialize_any_from(p.as_bytes())
                            .map(|(_, v)| v)
                    );
                    return;
                };
                on_format(stream, &sh2, g2.as_deref(), n);
            })
            .add_buffer(move |_, _, pwbuf| {
                // SAFETY: PipeWire's live buffer.
                unsafe { on_add_buffer(&sh3, g3.as_deref(), &maker, pwbuf) };
            })
            .remove_buffer(move |_, _, pwbuf| {
                if let Some(b) = sh4.borrow_mut().buffers.remove(&(pwbuf as usize)) {
                    b.wl.destroy();
                }
            })
            .register()
            .map_err(pwe)?
    };

    let pods = shared.borrow().offers.pods();
    let mut refs: Vec<&Pod> = pods.iter().filter_map(|b| Pod::from_bytes(b)).collect();
    stream
        .connect(
            spa::utils::Direction::Output,
            None,
            pw::stream::StreamFlags::DRIVER | pw::stream::StreamFlags::ALLOC_BUFFERS,
            &mut refs,
        )
        .map_err(pwe)?;

    let pw_loop = mainloop.loop_();
    // Wait for the node id.
    let started = now_ns();
    while stream.node_id() == pw::constants::ID_ANY {
        if now_ns() - started > 5_000_000_000 {
            return Err(Error::Timeout("the PipeWire node"));
        }
        pw_loop.iterate(Duration::from_millis(50));
    }
    let info = CastInfo {
        node_id: stream.node_id(),
        width: first.width,
        height: first.height,
        cursor: cursor_mode,
        crop,
    };
    tracing::info!(?info, "cast ready");
    if ready.send(Ok(info)).is_err() {
        return Ok(StopReason::Requested);
    }

    let mut ctx = Ctx {
        stream: &stream,
        shared: &shared,
        stats: &stats,
        seq: 0,
        crop,
    };
    let mut pacer = Pacer::new(opts.max_fps);
    let mut damage = DamageLog::new_full();
    let mut inflight: Option<*mut pw::sys::pw_buffer> = None;
    let mut spare: Option<*mut pw::sys::pw_buffer> = None;
    let mut failures_in_a_row = 0u32;
    let mut retry_at = 0u64;
    let mut last_queued = 0u64;
    // When to run one more graph cycle. Consumers on async links (GStreamer's pipewiresrc
    // under PipeWire 1.6) take a buffer a cycle after it was queued, and Lens only starts a
    // cycle per frame: on a still screen the last frame, the first one included, would wait
    // for the screen to change. One empty cycle a frame later lets it through.
    let mut flush_at: Option<u64> = None;
    // `spare` holds a whole frame that came in while the stream was paused; with no damage
    // the compositor sends no other, so it goes out when the stream runs again.
    let mut spare_fresh = false;
    let flush_ns = 3 * 1_000_000_000 / (2 * u64::from(opts.max_fps.clamp(1, 1000)));
    let mut streaming = false;
    let mut cursor_frame_in_flight = false;

    let known = |b: *mut pw::sys::pw_buffer| shared.borrow().buffers.contains_key(&(b as usize));

    let reason = loop {
        let now = now_ns();

        // Stream state and formats.
        {
            let mut s = shared.borrow_mut();
            if std::mem::take(&mut s.state_changed) {
                match &s.state {
                    Some(pw::stream::StreamState::Streaming) => {
                        streaming = true;
                        if last_queued > 0 {
                            flush_at = Some(now);
                        }
                        let _ = events.send(CastEvent::Streaming);
                    }
                    Some(pw::stream::StreamState::Paused) => {
                        if streaming {
                            let _ = events.send(CastEvent::Paused);
                        }
                        streaming = false;
                        pacer.reset();
                        damage.mark_full();
                    }
                    Some(pw::stream::StreamState::Error(e)) => break StopReason::Failed(e.clone()),
                    Some(pw::stream::StreamState::Unconnected) => {
                        break StopReason::Failed("PipeWire disconnected".into());
                    }
                    _ => (),
                }
            }
            if let Some(k) = s.new_format.take() {
                let _ = events.send(CastEvent::Format {
                    width: s.size.0,
                    height: s.size.1,
                    buffers: k,
                });
                damage.mark_full();
            }
            if std::mem::take(&mut s.dmabuf_failed) {
                s.offers.dmabuf.clear();
                s.offers.fixed = None;
                let pods = s.offers.pods();
                drop(s);
                send_params(&stream, &pods);
            }
        }

        // The compositor's side.
        if conn.state.sessions[main].stopped {
            break StopReason::SourceClosed;
        }
        let gen_now = conn.state.sessions[main].generation;
        if gen_now != seen_gen {
            seen_gen = gen_now;
            let c = conn.state.sessions[main].constraints.clone().unwrap_or_default();
            let mut s = shared.borrow_mut();
            let next = Offers::new(&c, opts.max_fps, gbm.is_some() && !s.offers.dmabuf.is_empty());
            let changed = (next.width, next.height) != (s.offers.width, s.offers.height)
                || next.shm != s.offers.shm
                || next.dmabuf != s.offers.dmabuf;
            if changed {
                tracing::info!("source is now {}x{}: renegotiating", c.width, c.height);
                s.offers = next;
                let pods = s.offers.pods();
                drop(s);
                send_params(&stream, &pods);
                pacer.reset();
                damage.mark_full();
            }
        }

        // A finished frame.
        if let Some(f) = conn.take_finished(main) {
            let buf = inflight.take();
            match f.status {
                FrameStatus::Ready => {
                    failures_in_a_row = 0;
                    if let Some(b) = buf.filter(|b| known(*b)) {
                        let (w, h) = {
                            let s = shared.borrow();
                            let bb = &s.buffers[&(b as usize)];
                            (bb.width, bb.height)
                        };
                        for d in &f.damage {
                            damage.add(*d, w, h);
                        }
                        if streaming && pacer.accept(now) {
                            let cursor = cc.cursor.map(|ci| {
                                let c = &conn.state.cursors[ci];
                                (c.inside, c.position, c.hotspot)
                            });
                            // SAFETY: a buffer we dequeued and still own.
                            unsafe {
                                ctx.queue(
                                    b,
                                    true,
                                    f.presented.unwrap_or(now),
                                    &mut damage,
                                    cursor.map(|(i, p, h)| (&mut cc, i, p, h)),
                                );
                            }
                            if let Some(ci) = cc.cursor {
                                conn.state.cursors[ci].moved = false;
                            }
                            last_queued = now;
                            flush_at = Some(now + flush_ns);
                        } else {
                            stats.lock().unwrap().dropped += 1;
                            spare = Some(b);
                            spare_fresh = !streaming;
                        }
                    } else {
                        tracing::debug!("frame done after its buffer was removed; dropped");
                    }
                }
                FrameStatus::Failed(FrameFailure::Stopped) => break StopReason::SourceClosed,
                FrameStatus::Failed(why) => {
                    stats.lock().unwrap().failed += 1;
                    failures_in_a_row += 1;
                    if failures_in_a_row > 200 {
                        break StopReason::Failed("the compositor keeps failing frames".into());
                    }
                    if why == FrameFailure::Unknown {
                        retry_at = now + 5_000_000;
                    }
                    // Buffer constraints: the buffer is the old size; it is kept until PipeWire
                    // renegotiates and removes it. Its contents are unknown now.
                    spare = buf.filter(|b| known(*b));
                    spare_fresh = false;
                    if let Some(b) = spare
                        && let Some(bb) = shared.borrow_mut().buffers.get_mut(&(b as usize))
                    {
                        bb.captured = false;
                    }
                }
                FrameStatus::Pending => unreachable!(),
            }
        }

        // The cursor image.
        if let Some(si) = cc.session {
            if conn.state.sessions[si].stopped {
                cc.session = None;
                cc.image = None;
            } else {
                let g = conn.state.sessions[si].generation;
                if g != cc.generation {
                    cc.generation = g;
                    let c = conn.state.sessions[si].constraints.clone().unwrap_or_default();
                    let pixel = PREFERENCE
                        .into_iter()
                        .filter(|p| p.has_alpha())
                        .chain(PREFERENCE)
                        .find(|p| c.shm_formats.contains(&p.shm()));
                    cc.buffer = None;
                    cc.buffer_captured = false;
                    if let Some(pixel) = pixel
                        && c.width > 0
                        && c.height > 0
                    {
                        let stride = c.width * BPP;
                        let fd = memfd("hecate-lens-cursor", (stride * c.height) as usize)?;
                        let wl = conn.shm_buffer(fd.as_fd(), c.width, c.height, stride, pixel.shm());
                        cc.buffer = Some((wl, fd, c.width, c.height, pixel));
                    }
                }
                if let Some(f) = conn.take_finished(si) {
                    cursor_frame_in_flight = false;
                    if matches!(f.status, FrameStatus::Failed(_)) {
                        cc.buffer_captured = false;
                    }
                    if let (FrameStatus::Ready, Some((_, fd, w, h, pixel))) = (&f.status, &cc.buffer) {
                        let bytes = read_memfd(fd, (w * h * BPP) as usize)?;
                        cc.image = Some((*w, *h, *pixel, bytes));
                        cc.image_changed = true;
                        if let Some(ci) = cc.cursor {
                            let c = &mut conn.state.cursors[ci];
                            c.hotspot = c.hotspot_pending;
                            c.moved = true;
                        }
                    }
                }
                if !cursor_frame_in_flight
                    && streaming
                    && let Some((wl, _, w, h, _)) = &cc.buffer
                {
                    conn.capture(si, wl, *w, *h, !cc.buffer_captured);
                    cc.buffer_captured = true;
                    cursor_frame_in_flight = true;
                }
            }
        }

        // A frame that came in while paused, now that the stream runs.
        if streaming && std::mem::take(&mut spare_fresh) {
            let fits = spare.filter(|b| known(*b)).is_some_and(|b| {
                let s = shared.borrow();
                let c = conn.state.sessions[main].constraints.as_ref();
                s.buffers
                    .get(&(b as usize))
                    .is_some_and(|bb| c.is_some_and(|c| (c.width, c.height) == (bb.width, bb.height)))
            });
            if fits && let Some(b) = spare.take() {
                let cursor = cc.cursor.map(|ci| {
                    let c = &conn.state.cursors[ci];
                    (c.inside, c.position, c.hotspot)
                });
                damage.mark_full();
                // SAFETY: a buffer we dequeued and still own, filled by the compositor.
                unsafe {
                    ctx.queue(
                        b,
                        true,
                        now,
                        &mut damage,
                        cursor.map(|(i, p, h)| (&mut cc, i, p, h)),
                    )
                };
                if let Some(ci) = cc.cursor {
                    conn.state.cursors[ci].moved = false;
                }
                last_queued = now;
                flush_at = Some(now + flush_ns);
                let _ = pacer.accept(now);
            }
        }

        // Start the next frame.
        let mut wait_ms: u64 = 100;
        if streaming && inflight.is_none() {
            let at = pacer.request_at().max(retry_at);
            if now < at {
                wait_ms = (at - now) / 1_000_000 + 1;
            } else {
                let b = spare.take().filter(|b| known(*b)).or_else(|| {
                    // SAFETY: dequeue from our own output stream.
                    let b = unsafe { stream.dequeue_raw_buffer() };
                    (!b.is_null()).then_some(b)
                });
                match b {
                    None => {
                        stats.lock().unwrap().no_buffer += 1;
                        wait_ms = 2;
                    }
                    Some(b) => {
                        let fits = {
                            let s = shared.borrow();
                            s.buffers.get(&(b as usize)).map(|bb| {
                                let c = conn.state.sessions[main].constraints.as_ref();
                                let ok = c.is_some_and(|c| (c.width, c.height) == (bb.width, bb.height));
                                (bb.wl.clone(), bb.width, bb.height, bb.captured, ok)
                            })
                        };
                        match fits {
                            Some((wl, w, h, captured, true)) => {
                                conn.capture(main, &wl, w, h, !captured);
                                if let Some(bb) = shared.borrow_mut().buffers.get_mut(&(b as usize)) {
                                    bb.captured = true;
                                }
                                inflight = Some(b);
                            }
                            // An old-size buffer: wait for the renegotiation to replace it.
                            Some((_, _, _, _, false)) => {
                                spare = Some(b);
                                wait_ms = 5;
                            }
                            None => wait_ms = 2,
                        }
                    }
                }
            }
        }

        // The pointer moved over a still picture: a buffer with only the cursor.
        if streaming
            && let Some(ci) = cc.cursor
            && conn.state.cursors[ci].moved
            && inflight.is_some()
            && now.saturating_sub(last_queued) > 1_000_000_000 / u64::from(opts.max_fps.clamp(1, 1000))
        {
            // SAFETY: dequeue from our own output stream.
            let b = unsafe { stream.dequeue_raw_buffer() };
            if !b.is_null() {
                if known(b) {
                    let c = &conn.state.cursors[ci];
                    let (i, p, h) = (c.inside, c.position, c.hotspot);
                    // SAFETY: just dequeued.
                    unsafe { ctx.queue(b, false, now, &mut damage, Some((&mut cc, i, p, h))) };
                    conn.state.cursors[ci].moved = false;
                    last_queued = now;
                    flush_at = Some(now + flush_ns);
                } else {
                    // SAFETY: give it straight back.
                    unsafe { stream.queue_raw_buffer(b) };
                }
            }
        }

        if let Some(at) = flush_at {
            if !streaming {
                flush_at = None;
            } else if now >= at {
                flush_at = None;
                if let Err(e) = stream.trigger_process() {
                    tracing::debug!("trigger_process (flush): {e}");
                }
            } else {
                wait_ms = wait_ms.min((at - now) / 1_000_000 + 1);
            }
        }

        let ready = conn.wait(
            Duration::from_millis(wait_ms.min(100)),
            &[pw_loop.fd(), stop.as_fd()],
        )?;
        if ready[0] {
            pw_loop.iterate(Duration::ZERO);
        }
        if ready[1] {
            break StopReason::Requested;
        }
    };
    tracing::info!(?reason, "cast stopping");
    let _ = stream.disconnect();
    Ok(reason)
}
