//! P0 capture spike: an ext-image-copy-capture-v1 client feeding a PipeWire video source.
//!
//! `p0-cast (--output NAME | --toplevel APP_ID) [--cursor hidden|embedded|metadata]
//!          [--max-fps 60] [--seconds N] [--node-name p0-cast] [--constraints-only]`
//!
//! Buffers: the stream allocates its own (PW_STREAM_FLAG_ALLOC_BUFFERS) as memfds and hands
//! each one to the compositor as a wl_shm buffer, so a frame is written once, by the compositor,
//! straight into the memory PipeWire shares with the consumer (no copy in this process). This is
//! xdg-desktop-portal-wlr's design. The DMA-BUF path (gbm buffers + modifier negotiation) needs a
//! DRM device, which the cloud spike doesn't have: the constraints the compositor offers are
//! printed so the PC run can see them.
//!
//! Prints `NODE <id>` on stdout once the PipeWire node exists, then stats on stderr, and a JSON
//! summary line (`SUMMARY {...}`) on exit.

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::rc::Rc;

use p0_capture::{memfd, now_ns, percentiles, self_cpu_ns};
use pipewire as pw;
use pw::spa;
use pw::spa::pod::{ChoiceValue, Object, Pod, Property, PropertyFlags, Value};
use pw::spa::utils::{Choice, ChoiceEnum, ChoiceFlags, Fraction, Id, Rectangle};
use rustix::event::{PollFd, PollFlags, poll};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child};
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

// ---------------------------------------------------------------- Wayland side

#[derive(Default, Debug, Clone)]
struct Toplevel {
    app_id: String,
    title: String,
    identifier: String,
    closed: bool,
}

#[derive(Default, Debug, Clone)]
struct Constraints {
    size: Option<(u32, u32)>,
    shm_formats: Vec<String>,
    dmabuf_device: Option<String>,
    dmabuf_formats: Vec<(String, Vec<String>)>,
}

#[derive(Debug)]
enum FrameState {
    Pending,
    Ready,
    Failed(String),
}

struct InFlight {
    frame: cap_frame::ExtImageCopyCaptureFrameV1,
    pwbuf: *mut pw::sys::pw_buffer,
    started: u64,
    state: FrameState,
    damage: Vec<(i32, i32, i32, i32)>,
    presented: Option<u64>,
}

#[derive(Default)]
struct CursorProbe {
    events: Vec<String>,
    stopped: bool,
    constraints: Constraints,
    done: bool,
}

#[derive(Default)]
struct Wl {
    outputs: Vec<(wl_output::WlOutput, Option<String>)>,
    toplevels: Vec<(tl_handle::ExtForeignToplevelHandleV1, Toplevel)>,
    constraints: Constraints,
    constraints_rounds: u32,
    session_stopped: bool,
    inflight: Option<InFlight>,
    cursor: CursorProbe,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Wl {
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
delegate_noop!(Wl: ignore wl_shm::WlShm);
delegate_noop!(Wl: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Wl: ignore wl_buffer::WlBuffer);
delegate_noop!(Wl: ignore wl_seat::WlSeat);
delegate_noop!(Wl: ignore wl_pointer::WlPointer);
delegate_noop!(Wl: ignore cap_mgr::ExtImageCopyCaptureManagerV1);
delegate_noop!(Wl: ignore out_src_mgr::ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(Wl: ignore tl_src_mgr::ExtForeignToplevelImageCaptureSourceManagerV1);
delegate_noop!(Wl: ignore src::ExtImageCaptureSourceV1);

impl Dispatch<wl_output::WlOutput, ()> for Wl {
    fn event(
        wl: &mut Self,
        o: &wl_output::WlOutput,
        ev: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = ev
            && let Some(e) = wl.outputs.iter_mut().find(|(x, _)| x == o)
        {
            e.1 = Some(name);
        }
    }
}

impl Dispatch<tl_list::ExtForeignToplevelListV1, ()> for Wl {
    fn event(
        wl: &mut Self,
        _: &tl_list::ExtForeignToplevelListV1,
        ev: tl_list::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let tl_list::Event::Toplevel { toplevel } = ev {
            wl.toplevels.push((toplevel, Toplevel::default()));
        }
    }
    event_created_child!(Wl, tl_list::ExtForeignToplevelListV1, [
        tl_list::EVT_TOPLEVEL_OPCODE => (tl_handle::ExtForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<tl_handle::ExtForeignToplevelHandleV1, ()> for Wl {
    fn event(
        wl: &mut Self,
        h: &tl_handle::ExtForeignToplevelHandleV1,
        ev: tl_handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some((_, t)) = wl.toplevels.iter_mut().find(|(x, _)| x == h) else {
            return;
        };
        match ev {
            tl_handle::Event::AppId { app_id } => t.app_id = app_id,
            tl_handle::Event::Title { title } => t.title = title,
            tl_handle::Event::Identifier { identifier } => t.identifier = identifier,
            tl_handle::Event::Closed => t.closed = true,
            _ => (),
        }
    }
}

fn fourcc(f: u32) -> String {
    let b = f.to_le_bytes();
    b.iter()
        .map(|c| *c as char)
        .collect::<String>()
        .trim_end()
        .to_string()
}

fn record_constraint(c: &mut Constraints, ev: &cap_session::Event) -> bool {
    match ev {
        cap_session::Event::BufferSize { width, height } => c.size = Some((*width, *height)),
        cap_session::Event::ShmFormat { format } => c.shm_formats.push(match format {
            WEnum::Value(f) => format!("{f:?}"),
            WEnum::Unknown(u) => format!("0x{u:x}"),
        }),
        cap_session::Event::DmabufDevice { device } => {
            let dev = u64::from_ne_bytes(device.as_slice().try_into().unwrap_or([0; 8]));
            c.dmabuf_device = Some(format!("{}:{}", rustix::fs::major(dev), rustix::fs::minor(dev)));
        }
        cap_session::Event::DmabufFormat { format, modifiers } => {
            let mods = modifiers
                .chunks_exact(8)
                .map(|m| format!("0x{:016x}", u64::from_ne_bytes(m.try_into().unwrap())))
                .collect();
            c.dmabuf_formats.push((fourcc(*format), mods));
        }
        cap_session::Event::Done => return true,
        _ => (),
    }
    false
}

/// User data telling the main session from the cursor probe's session.
#[derive(Clone, Copy, PartialEq)]
enum Which {
    Main,
    Cursor,
}

impl Dispatch<cap_session::ExtImageCopyCaptureSessionV1, Which> for Wl {
    fn event(
        wl: &mut Self,
        _: &cap_session::ExtImageCopyCaptureSessionV1,
        ev: cap_session::Event,
        which: &Which,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match which {
            Which::Main => {
                if let cap_session::Event::Stopped = ev {
                    wl.session_stopped = true;
                    return;
                }
                if matches!(ev, cap_session::Event::BufferSize { .. }) {
                    // A new round of constraints starts with a size (or so every compositor does).
                    wl.constraints = Constraints::default();
                }
                if record_constraint(&mut wl.constraints, &ev) {
                    wl.constraints_rounds += 1;
                }
            }
            Which::Cursor => {
                wl.cursor.events.push(format!("session {ev:?}"));
                if let cap_session::Event::Stopped = ev {
                    wl.cursor.stopped = true;
                } else if record_constraint(&mut wl.cursor.constraints, &ev) {
                    wl.cursor.done = true;
                }
            }
        }
    }
}

impl Dispatch<cursor_session::ExtImageCopyCaptureCursorSessionV1, ()> for Wl {
    fn event(
        wl: &mut Self,
        _: &cursor_session::ExtImageCopyCaptureCursorSessionV1,
        ev: cursor_session::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        wl.cursor.events.push(format!("cursor {ev:?}"));
    }
}

impl Dispatch<cap_frame::ExtImageCopyCaptureFrameV1, ()> for Wl {
    fn event(
        wl: &mut Self,
        f: &cap_frame::ExtImageCopyCaptureFrameV1,
        ev: cap_frame::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(inf) = wl.inflight.as_mut().filter(|i| &i.frame == f) else {
            return;
        };
        match ev {
            cap_frame::Event::Damage { x, y, width, height } => inf.damage.push((x, y, width, height)),
            cap_frame::Event::PresentationTime {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
            } => {
                let secs = (u64::from(tv_sec_hi) << 32) | u64::from(tv_sec_lo);
                inf.presented = Some(secs * 1_000_000_000 + u64::from(tv_nsec));
            }
            cap_frame::Event::Ready => inf.state = FrameState::Ready,
            cap_frame::Event::Failed { reason } => inf.state = FrameState::Failed(format!("{reason:?}")),
            _ => (),
        }
    }
}

// ---------------------------------------------------------------- PipeWire side

struct PwBuf {
    wl_buffer: wl_buffer::WlBuffer,
    _fd: OwnedFd,
}

#[derive(Default)]
struct PwShared {
    format: Option<(u32, u32)>,
    stride: i32,
    buffers: HashMap<usize, PwBuf>,
    streaming: bool,
    state_log: Vec<String>,
    new_state: bool,
}

fn pod_bytes(obj: Object) -> Vec<u8> {
    spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(obj))
        .unwrap()
        .0
        .into_inner()
}

fn prop(key: u32, value: Value) -> Property {
    Property {
        key,
        flags: PropertyFlags::empty(),
        value,
    }
}

fn enum_format(w: u32, h: u32, max_fps: u32) -> Vec<u8> {
    use spa::param::format::{FormatProperties as F, MediaSubtype, MediaType};
    use spa::param::video::VideoFormat;
    pod_bytes(Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties: vec![
            prop(F::MediaType.as_raw(), Value::Id(Id(MediaType::Video.as_raw()))),
            prop(
                F::MediaSubtype.as_raw(),
                Value::Id(Id(MediaSubtype::Raw.as_raw())),
            ),
            // XRGB8888 in Wayland (little-endian 32-bit) is B,G,R,X in memory: SPA's BGRx.
            prop(F::VideoFormat.as_raw(), Value::Id(Id(VideoFormat::BGRx.as_raw()))),
            prop(
                F::VideoSize.as_raw(),
                Value::Rectangle(Rectangle { width: w, height: h }),
            ),
            // Variable frame rate (damage driven), at most max_fps.
            prop(
                F::VideoFramerate.as_raw(),
                Value::Fraction(Fraction { num: 0, denom: 1 }),
            ),
            prop(
                F::VideoMaxFramerate.as_raw(),
                Value::Choice(ChoiceValue::Fraction(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: Fraction {
                            num: max_fps,
                            denom: 1,
                        },
                        min: Fraction { num: 1, denom: 1 },
                        max: Fraction {
                            num: max_fps,
                            denom: 1,
                        },
                    },
                ))),
            ),
        ],
    })
}

fn buffers_param(size: i32, stride: i32) -> Vec<u8> {
    use spa::sys::*;
    pod_bytes(Object {
        type_: SPA_TYPE_OBJECT_ParamBuffers,
        id: SPA_PARAM_Buffers,
        properties: vec![
            prop(
                SPA_PARAM_BUFFERS_buffers,
                Value::Choice(ChoiceValue::Int(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: 4,
                        min: 2,
                        max: 8,
                    },
                ))),
            ),
            prop(SPA_PARAM_BUFFERS_blocks, Value::Int(1)),
            prop(SPA_PARAM_BUFFERS_size, Value::Int(size)),
            prop(SPA_PARAM_BUFFERS_stride, Value::Int(stride)),
            // A flags choice, as xdpw does: OBS fails "alloc buffers: Invalid argument" on a plain Int.
            prop(
                SPA_PARAM_BUFFERS_dataType,
                Value::Choice(ChoiceValue::Int(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Flags {
                        default: 1 << SPA_DATA_MemFd,
                        flags: vec![],
                    },
                ))),
            ),
        ],
    })
}

fn meta_param(kind: u32, size: i32) -> Vec<u8> {
    use spa::sys::*;
    pod_bytes(Object {
        type_: SPA_TYPE_OBJECT_ParamMeta,
        id: SPA_PARAM_Meta,
        properties: vec![
            prop(SPA_PARAM_META_type, Value::Id(Id(kind))),
            prop(SPA_PARAM_META_size, Value::Int(size)),
        ],
    })
}

/// # Safety
/// `buf` must be a live spa_buffer.
unsafe fn find_meta(buf: *mut spa::sys::spa_buffer, kind: u32) -> Option<(*mut u8, u32)> {
    unsafe {
        for i in 0..(*buf).n_metas as usize {
            let m = (*buf).metas.add(i);
            if (*m).type_ == kind {
                return Some(((*m).data as *mut u8, (*m).size));
            }
        }
    }
    None
}

// ---------------------------------------------------------------- main

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

struct Stats {
    frames: u64,
    failed: HashMap<String, u64>,
    capture_ms: Vec<f64>,
    no_buffer: u64,
    first_frame_ns: Option<u64>,
    started_ns: u64,
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let output_name = arg(&args, "--output");
    let toplevel_id = arg(&args, "--toplevel");
    let cursor_mode = arg(&args, "--cursor").unwrap_or_else(|| "embedded".into());
    let max_fps: u32 = arg(&args, "--max-fps").and_then(|v| v.parse().ok()).unwrap_or(60);
    let seconds: Option<f64> = arg(&args, "--seconds").and_then(|v| v.parse().ok());
    let node_name = arg(&args, "--node-name").unwrap_or_else(|| "p0-cast".into());
    let constraints_only = args.iter().any(|a| a == "--constraints-only");

    // Wayland
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Wl>(&conn)?;
    let qh = queue.handle();
    let mut wl = Wl::default();
    let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ())?;
    let mgr: cap_mgr::ExtImageCopyCaptureManagerV1 = globals.bind(&qh, 1..=1, ())?;
    for g in globals.contents().clone_list() {
        if g.interface == wl_output::WlOutput::interface().name {
            let o: wl_output::WlOutput = globals.registry().bind(g.name, g.version.min(4), &qh, ());
            wl.outputs.push((o, None));
        }
    }
    let _tl_list: Option<tl_list::ExtForeignToplevelListV1> = globals.bind(&qh, 1..=1, ()).ok();
    queue.roundtrip(&mut wl)?;
    queue.roundtrip(&mut wl)?;

    let source = if let Some(id) = &toplevel_id {
        let m: tl_src_mgr::ExtForeignToplevelImageCaptureSourceManagerV1 = globals.bind(&qh, 1..=1, ())?;
        let (h, t) = wl
            .toplevels
            .iter()
            .find(|(_, t)| !t.closed && (&t.app_id == id || &t.identifier == id))
            .cloned()
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "no toplevel {id}; have: {:?}",
                    wl.toplevels.iter().map(|(_, t)| &t.app_id).collect::<Vec<_>>()
                )
            })?;
        eprintln!("p0-cast: toplevel {:?} ({})", t.title, t.identifier);
        m.create_source(&h, &qh, ())
    } else {
        let m: out_src_mgr::ExtOutputImageCaptureSourceManagerV1 = globals.bind(&qh, 1..=1, ())?;
        let (o, name) = wl
            .outputs
            .iter()
            .find(|(_, n)| output_name.is_none() || n.as_deref() == output_name.as_deref())
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("no output {output_name:?}"))?;
        eprintln!("p0-cast: output {name:?}");
        m.create_source(&o, &qh, ())
    };

    let opts = if cursor_mode == "embedded" {
        cap_mgr::Options::PaintCursors
    } else {
        cap_mgr::Options::empty()
    };
    let session = mgr.create_session(&source, opts, &qh, Which::Main);

    // Cursor as metadata needs a cursor session (ext_image_copy_capture_cursor_session_v1).
    let mut _cursor_objs = None;
    if cursor_mode == "metadata" {
        let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=9, ())?;
        let pointer = seat.get_pointer(&qh, ());
        let cs = mgr.create_pointer_cursor_session(&source, &pointer, &qh, ());
        let csess = cs.get_capture_session(&qh, Which::Cursor);
        _cursor_objs = Some((seat, pointer, cs, csess));
    }

    while wl.constraints_rounds == 0 && !wl.session_stopped {
        queue.blocking_dispatch(&mut wl)?;
    }
    if cursor_mode == "metadata" {
        for _ in 0..3 {
            queue.roundtrip(&mut wl)?;
        }
        eprintln!("CURSOR {:?}", wl.cursor.events);
        eprintln!(
            "CURSOR_RESULT stopped={} constraints={:?}",
            wl.cursor.stopped, wl.cursor.constraints
        );
    }
    eprintln!("CONSTRAINTS {:?}", wl.constraints);
    if wl.session_stopped {
        anyhow::bail!("session stopped before constraints");
    }
    if constraints_only {
        return Ok(());
    }
    let (w, h) = wl.constraints.size.unwrap();
    anyhow::ensure!(
        wl.constraints.shm_formats.iter().any(|f| f == "Xrgb8888"),
        "no XRGB8888 shm"
    );

    // PipeWire
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;
    let stream = pw::stream::StreamRc::new(
        core.clone(),
        &node_name,
        pw::properties::properties! {
            *pw::keys::MEDIA_CLASS => "Video/Source",
            *pw::keys::NODE_NAME => node_name.as_str(),
            *pw::keys::NODE_DESCRIPTION => "P0 capture spike",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )?;
    let shared = Rc::new(RefCell::new(PwShared::default()));

    let _listener = {
        let sh_state = shared.clone();
        let sh_param = shared.clone();
        let sh_add = shared.clone();
        let sh_rm = shared.clone();
        let shm = shm.clone();
        let qh = qh.clone();
        stream
            .add_local_listener_with_user_data(())
            .state_changed(move |_, _, old, new| {
                let mut s = sh_state.borrow_mut();
                s.state_log.push(format!("{old:?}->{new:?}"));
                s.streaming = matches!(new, pw::stream::StreamState::Streaming);
                s.new_state = true;
            })
            .param_changed(move |stream, _, id, param| {
                let Some(param) = param else { return };
                if id != spa::param::ParamType::Format.as_raw() {
                    return;
                }
                let mut info = spa::param::video::VideoInfoRaw::default();
                if info.parse(param).is_err() {
                    return;
                }
                let (fw, fh) = (info.size().width, info.size().height);
                let stride = (fw * 4) as i32;
                eprintln!(
                    "p0-cast: format {:?} {fw}x{fh} max {}/{}",
                    info.format(),
                    info.max_framerate().num,
                    info.max_framerate().denom
                );
                {
                    let mut s = sh_param.borrow_mut();
                    s.format = Some((fw, fh));
                    s.stride = stride;
                }
                let b = buffers_param(stride * fh as i32, stride);
                let hdr = meta_param(
                    spa::sys::SPA_META_Header,
                    size_of::<spa::sys::spa_meta_header>() as i32,
                );
                let dmg = meta_param(
                    spa::sys::SPA_META_VideoDamage,
                    (size_of::<spa::sys::spa_meta_region>() * 16) as i32,
                );
                let mut params = [
                    Pod::from_bytes(&b).unwrap(),
                    Pod::from_bytes(&hdr).unwrap(),
                    Pod::from_bytes(&dmg).unwrap(),
                ];
                if let Err(e) = stream.update_params(&mut params) {
                    eprintln!("p0-cast: update_params: {e}");
                }
            })
            .add_buffer(move |_, _, pwbuf| {
                let mut s = sh_add.borrow_mut();
                let Some((fw, fh)) = s.format else { return };
                let stride = s.stride;
                let size = (stride as u32 * fh) as usize;
                let fd = memfd("p0-cast", size).expect("memfd");
                let pool = shm.create_pool(fd.as_fd(), size as i32, &qh, ());
                let wl_buffer =
                    pool.create_buffer(0, fw as i32, fh as i32, stride, wl_shm::Format::Xrgb8888, &qh, ());
                pool.destroy();
                // SAFETY: PipeWire hands us a buffer with one data block (blocks = 1) to fill in.
                unsafe {
                    let buf = (*pwbuf).buffer;
                    let d = &mut *(*buf).datas;
                    d.type_ = spa::sys::SPA_DATA_MemFd;
                    d.flags = spa::sys::SPA_DATA_FLAG_READWRITE;
                    d.fd = fd.as_raw_fd() as i64;
                    d.mapoffset = 0;
                    d.maxsize = size as u32;
                    d.data = std::ptr::null_mut();
                }
                s.buffers.insert(pwbuf as usize, PwBuf { wl_buffer, _fd: fd });
            })
            .remove_buffer(move |_, _, pwbuf| {
                if let Some(b) = sh_rm.borrow_mut().buffers.remove(&(pwbuf as usize)) {
                    b.wl_buffer.destroy();
                }
            })
            .register()?
    };

    let fmt = enum_format(w, h, max_fps);
    let mut params = [Pod::from_bytes(&fmt).unwrap()];
    stream.connect(
        spa::utils::Direction::Output,
        None,
        pw::stream::StreamFlags::DRIVER | pw::stream::StreamFlags::ALLOC_BUFFERS,
        &mut params,
    )?;

    let mut printed_node = false;
    let mut spare: Option<*mut pw::sys::pw_buffer> = None;
    let mut seq = 0u64;
    let min_gap = 1_000_000_000 / u64::from(max_fps.max(1));
    let mut last_start = 0u64;
    let mut stats = Stats {
        frames: 0,
        failed: HashMap::new(),
        capture_ms: Vec::new(),
        no_buffer: 0,
        first_frame_ns: None,
        started_ns: now_ns(),
    };
    let cpu0 = self_cpu_ns();
    let mut last_report = (now_ns(), 0u64, cpu0);
    let pw_loop = mainloop.loop_();

    loop {
        queue.flush()?;
        queue.dispatch_pending(&mut wl)?;
        let now = now_ns();
        if wl.session_stopped {
            eprintln!("p0-cast: session stopped by the compositor");
            break;
        }
        if seconds.is_some_and(|s| (now - stats.started_ns) as f64 / 1e9 >= s) {
            break;
        }
        if !printed_node && stream.node_id() != pw::constants::ID_ANY {
            println!("NODE {}", stream.node_id());
            use std::io::Write;
            std::io::stdout().flush().ok();
            printed_node = true;
        }
        {
            let mut s = shared.borrow_mut();
            if s.new_state {
                eprintln!("p0-cast: stream {:?}", s.state_log);
                s.new_state = false;
            }
        }
        if wl.constraints_rounds > 1 {
            eprintln!(
                "p0-cast: constraints changed: {:?} (renegotiation not done in the spike)",
                wl.constraints
            );
            wl.constraints_rounds = 1;
        }

        // Finish a frame.
        if wl
            .inflight
            .as_ref()
            .is_some_and(|i| !matches!(i.state, FrameState::Pending))
        {
            let mut inf = wl.inflight.take().unwrap();
            let inf_state = std::mem::replace(&mut inf.state, FrameState::Pending);
            inf.frame.destroy();
            match inf_state {
                FrameState::Ready if !shared.borrow().buffers.contains_key(&(inf.pwbuf as usize)) => {
                    // PipeWire took the buffer back (renegotiation, consumer left) mid-capture.
                    eprintln!("p0-cast: frame done after its buffer was removed; dropped");
                }
                FrameState::Ready => {
                    let s = shared.borrow();
                    let (_, fh) = s.format.unwrap();
                    seq += 1;
                    // SAFETY: a buffer we dequeued and still own.
                    unsafe {
                        let buf = (*inf.pwbuf).buffer;
                        let chunk = &mut *(*(*buf).datas).chunk;
                        chunk.offset = 0;
                        chunk.size = (s.stride as u32) * fh;
                        chunk.stride = s.stride;
                        chunk.flags = 0;
                        if let Some((p, _)) = find_meta(buf, spa::sys::SPA_META_Header) {
                            let hdr = &mut *(p as *mut spa::sys::spa_meta_header);
                            hdr.flags = 0;
                            hdr.offset = 0;
                            hdr.pts = inf.presented.unwrap_or(now) as i64;
                            hdr.dts_offset = 0;
                            hdr.seq = seq;
                        }
                        if let Some((p, size)) = find_meta(buf, spa::sys::SPA_META_VideoDamage) {
                            let n = size as usize / size_of::<spa::sys::spa_meta_region>();
                            let regions =
                                std::slice::from_raw_parts_mut(p as *mut spa::sys::spa_meta_region, n);
                            let mut i = 0;
                            if inf.damage.len() < n {
                                for (x, y, dw, dh) in &inf.damage {
                                    regions[i].region.position.x = *x;
                                    regions[i].region.position.y = *y;
                                    regions[i].region.size.width = *dw as u32;
                                    regions[i].region.size.height = *dh as u32;
                                    i += 1;
                                }
                            } else {
                                regions[0].region.position.x = 0;
                                regions[0].region.position.y = 0;
                                regions[0].region.size.width = w;
                                regions[0].region.size.height = h;
                                i = 1;
                            }
                            if i < n {
                                regions[i].region.size.width = 0;
                                regions[i].region.size.height = 0;
                            }
                        }
                        stream.queue_raw_buffer(inf.pwbuf);
                    }
                    drop(s);
                    if let Err(e) = stream.trigger_process() {
                        eprintln!("p0-cast: trigger_process: {e}");
                    }
                    stats.frames += 1;
                    stats.first_frame_ns.get_or_insert(now);
                    stats.capture_ms.push((now - inf.started) as f64 / 1e6);
                }
                FrameState::Failed(reason) => {
                    *stats.failed.entry(reason.clone()).or_default() += 1;
                    if stats.failed.values().sum::<u64>() < 5 {
                        eprintln!("p0-cast: frame failed: {reason}");
                    }
                    if shared.borrow().buffers.contains_key(&(inf.pwbuf as usize)) {
                        spare = Some(inf.pwbuf);
                    }
                }
                FrameState::Pending => unreachable!(),
            }
        }

        // Start a frame.
        let mut wait_ms: i32 = 100;
        let streaming = shared.borrow().streaming;
        if !streaming {
            spare = None;
        }
        if streaming && wl.inflight.is_none() {
            if now < last_start + min_gap {
                wait_ms = ((last_start + min_gap - now) / 1_000_000) as i32 + 1;
            } else {
                // SAFETY: dequeue from our own output stream.
                let pwbuf = spare
                    .take()
                    .unwrap_or_else(|| unsafe { stream.dequeue_raw_buffer() });
                if pwbuf.is_null() {
                    stats.no_buffer += 1;
                    wait_ms = 2;
                } else if let Some(b) = shared.borrow().buffers.get(&(pwbuf as usize)) {
                    let frame = session.create_frame(&qh, ());
                    frame.attach_buffer(&b.wl_buffer);
                    frame.damage_buffer(0, 0, w as i32, h as i32);
                    frame.capture();
                    last_start = now;
                    wl.inflight = Some(InFlight {
                        frame,
                        pwbuf,
                        started: now,
                        state: FrameState::Pending,
                        damage: Vec::new(),
                        presented: None,
                    });
                } else {
                    eprintln!("p0-cast: dequeued an unknown buffer");
                }
            }
        }

        if now - last_report.0 >= 5_000_000_000 {
            let dt = (now - last_report.0) as f64 / 1e9;
            let cpu = self_cpu_ns();
            eprintln!(
                "p0-cast: {:.1} fps, cpu {:.1}% of one core, {} frames, failed {:?}, no buffer {}",
                (stats.frames - last_report.1) as f64 / dt,
                (cpu - last_report.2) as f64 / 1e9 / dt * 100.0,
                stats.frames,
                stats.failed,
                stats.no_buffer
            );
            last_report = (now, stats.frames, cpu);
        }

        queue.flush()?;
        let guard = conn.prepare_read();
        let mut fds = [
            PollFd::from_borrowed_fd(conn.as_fd(), PollFlags::IN),
            PollFd::from_borrowed_fd(pw_loop.fd(), PollFlags::IN),
        ];
        let timeout = rustix::time::Timespec {
            tv_sec: 0,
            tv_nsec: i64::from(wait_ms) * 1_000_000,
        };
        poll(&mut fds, Some(&timeout))?;
        let (wl_in, pw_in) = (
            fds[0].revents().contains(PollFlags::IN),
            fds[1].revents().contains(PollFlags::IN),
        );
        match (wl_in, guard) {
            (true, Some(g)) => {
                let _ = g.read();
            }
            (_, g) => drop(g),
        }
        if pw_in {
            pw_loop.iterate(std::time::Duration::ZERO);
        }
    }

    let elapsed = (now_ns() - stats.started_ns) as f64 / 1e9;
    let cpu = (self_cpu_ns() - cpu0) as f64 / 1e9;
    let (p50, p95, p99, max) = percentiles(&mut stats.capture_ms);
    let active = stats
        .first_frame_ns
        .map(|f| (now_ns() - f) as f64 / 1e9)
        .unwrap_or(0.0);
    println!(
        "SUMMARY {{\"frames\":{},\"seconds\":{:.2},\"fps\":{:.2},\"cpu_pct_one_core\":{:.2},\"capture_ms_p50\":{:.2},\"capture_ms_p95\":{:.2},\"capture_ms_p99\":{:.2},\"capture_ms_max\":{:.2},\"failed\":{:?},\"no_buffer\":{},\"size\":\"{}x{}\",\"cursor\":\"{}\"}}",
        stats.frames,
        elapsed,
        stats.frames as f64 / active.max(1e-9),
        cpu / elapsed * 100.0,
        p50,
        p95,
        p99,
        max,
        format!("{:?}", stats.failed),
        stats.no_buffer,
        w,
        h,
        cursor_mode
    );
    let _ = stream.disconnect();
    Ok(())
}
