//! P0 consumer: a PipeWire video input that reads the timestamp p0-ticker draws into each frame
//! and reports frame rate and end-to-end latency (ticker commit -> frame in this process).
//!
//! `p0-sink --target <node id or name> [--seconds 30] [--at X,Y]`

use std::cell::RefCell;
use std::rc::Rc;

use p0_capture::{decode_ts, now_ns, percentiles, self_cpu_ns};
use pipewire as pw;
use pw::spa;
use pw::spa::pod::{ChoiceValue, Object, Pod, Property, PropertyFlags, Value};
use pw::spa::utils::{Choice, ChoiceEnum, ChoiceFlags, Fraction, Id, Rectangle};

#[derive(Default)]
struct St {
    size: (u32, u32),
    frames: u64,
    first: Option<u64>,
    lat_ms: Vec<f64>,
    pts_lat_ms: Vec<f64>,
    gaps_ms: Vec<f64>,
    last: Option<u64>,
    unreadable: u64,
    empty: u64,
    last_seq: Option<u64>,
    seq_skips: u64,
    damage_rects: u64,
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let target = arg(&args, "--target").unwrap_or_else(|| "p0-cast".into());
    let seconds: f64 = arg(&args, "--seconds")
        .and_then(|v| v.parse().ok())
        .unwrap_or(30.0);
    let (x0, y0) = arg(&args, "--at")
        .and_then(|s| {
            let (x, y) = s.split_once(',')?;
            Some((x.parse().ok()?, y.parse().ok()?))
        })
        .unwrap_or((0usize, 0usize));

    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;
    let stream = pw::stream::StreamRc::new(
        core.clone(),
        "p0-sink",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
            *pw::keys::TARGET_OBJECT => target.as_str(),
        },
    )?;
    let st = Rc::new(RefCell::new(St::default()));
    let st2 = st.clone();
    let st3 = st.clone();
    let _l = stream
        .add_local_listener_with_user_data(())
        .state_changed(|_, _, old, new| eprintln!("p0-sink: {old:?} -> {new:?}"))
        .param_changed(move |stream, _, id, param| {
            let Some(param) = param else { return };
            if id != spa::param::ParamType::Format.as_raw() {
                return;
            }
            let mut info = spa::param::video::VideoInfoRaw::default();
            if info.parse(param).is_ok() {
                eprintln!(
                    "p0-sink: format {:?} {}x{}",
                    info.format(),
                    info.size().width,
                    info.size().height
                );
                st3.borrow_mut().size = (info.size().width, info.size().height);
            }
            // Ask for the header (pts, seq) and damage metas; without them the producer's are dropped.
            let meta = |kind: u32, size: usize| {
                let o = Object {
                    type_: spa::sys::SPA_TYPE_OBJECT_ParamMeta,
                    id: spa::sys::SPA_PARAM_Meta,
                    properties: vec![
                        Property {
                            key: spa::sys::SPA_PARAM_META_type,
                            flags: PropertyFlags::empty(),
                            value: Value::Id(Id(kind)),
                        },
                        Property {
                            key: spa::sys::SPA_PARAM_META_size,
                            flags: PropertyFlags::empty(),
                            value: Value::Int(size as i32),
                        },
                    ],
                };
                spa::pod::serialize::PodSerializer::serialize(
                    std::io::Cursor::new(Vec::new()),
                    &Value::Object(o),
                )
                .unwrap()
                .0
                .into_inner()
            };
            let h = meta(spa::sys::SPA_META_Header, size_of::<spa::sys::spa_meta_header>());
            let d = meta(
                spa::sys::SPA_META_VideoDamage,
                size_of::<spa::sys::spa_meta_region>() * 16,
            );
            let mut params = [Pod::from_bytes(&h).unwrap(), Pod::from_bytes(&d).unwrap()];
            let _ = stream.update_params(&mut params);
        })
        .process(move |stream, _| {
            let now = now_ns();
            // SAFETY: raw dequeue so the metas are reachable; queued back below.
            let raw = unsafe { stream.dequeue_raw_buffer() };
            if raw.is_null() {
                return;
            }
            let mut s = st2.borrow_mut();
            // SAFETY: reading the header meta of the buffer we hold.
            let (pts, seq, dmg) = unsafe {
                let buf = (*raw).buffer;
                let mut pts = None;
                let mut seq = None;
                let mut dmg = 0;
                for i in 0..(*buf).n_metas as usize {
                    let m = (*buf).metas.add(i);
                    if (*m).type_ == spa::sys::SPA_META_Header {
                        let h = &*((*m).data as *const spa::sys::spa_meta_header);
                        pts = Some(h.pts);
                        seq = Some(h.seq);
                    } else if (*m).type_ == spa::sys::SPA_META_VideoDamage {
                        let n = (*m).size as usize / size_of::<spa::sys::spa_meta_region>();
                        let r = std::slice::from_raw_parts((*m).data as *const spa::sys::spa_meta_region, n);
                        dmg = r.iter().take_while(|r| r.region.size.width > 0).count();
                    }
                }
                (pts, seq, dmg)
            };
            // SAFETY: one mapped data block (MAP_BUFFERS).
            let (size, stride, off, ptr) = unsafe {
                let d = &*(*(*raw).buffer).datas;
                let c = &*d.chunk;
                (c.size, c.stride, c.offset, d.data as *const u8)
            };
            if size == 0 || ptr.is_null() {
                s.empty += 1;
                unsafe { stream.queue_raw_buffer(raw) };
                return;
            }
            // SAFETY: the mapped block is at least offset + size long.
            let bytes = unsafe { std::slice::from_raw_parts(ptr.add(off as usize), size as usize) };
            match decode_ts(bytes, stride as usize, x0, y0) {
                Some(ts) if ts < now && now - ts < 10_000_000_000 => s.lat_ms.push((now - ts) as f64 / 1e6),
                _ => s.unreadable += 1,
            }
            if let Some(p) = pts.filter(|p| *p > 0 && (*p as u64) < now) {
                s.pts_lat_ms.push((now - p as u64) as f64 / 1e6);
            }
            if let Some(q) = seq {
                if let Some(l) = s.last_seq
                    && q > l + 1
                {
                    s.seq_skips += q - l - 1;
                }
                s.last_seq = Some(q);
            }
            s.damage_rects += dmg as u64;
            if let Some(l) = s.last {
                s.gaps_ms.push((now - l) as f64 / 1e6);
            }
            s.last = Some(now);
            s.frames += 1;
            s.first.get_or_insert(now);
            unsafe { stream.queue_raw_buffer(raw) };
        })
        .register()?;

    use spa::param::format::{FormatProperties as F, MediaSubtype, MediaType};
    use spa::param::video::VideoFormat;
    let p = |key: u32, value: Value| Property {
        key,
        flags: PropertyFlags::empty(),
        value,
    };
    let obj = Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties: vec![
            p(F::MediaType.as_raw(), Value::Id(Id(MediaType::Video.as_raw()))),
            p(
                F::MediaSubtype.as_raw(),
                Value::Id(Id(MediaSubtype::Raw.as_raw())),
            ),
            p(F::VideoFormat.as_raw(), Value::Id(Id(VideoFormat::BGRx.as_raw()))),
            p(
                F::VideoSize.as_raw(),
                Value::Choice(ChoiceValue::Rectangle(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: Rectangle {
                            width: 1920,
                            height: 1080,
                        },
                        min: Rectangle { width: 1, height: 1 },
                        max: Rectangle {
                            width: 8192,
                            height: 8192,
                        },
                    },
                ))),
            ),
            p(
                F::VideoFramerate.as_raw(),
                Value::Choice(ChoiceValue::Fraction(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: Fraction { num: 0, denom: 1 },
                        min: Fraction { num: 0, denom: 1 },
                        max: Fraction { num: 1000, denom: 1 },
                    },
                ))),
            ),
        ],
    };
    let bytes =
        spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(obj))
            .unwrap()
            .0
            .into_inner();
    let mut params = [Pod::from_bytes(&bytes).unwrap()];
    stream.connect(
        spa::utils::Direction::Input,
        None,
        pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
        &mut params,
    )?;

    let ml = mainloop.clone();
    let start = now_ns();
    let cpu0 = self_cpu_ns();
    let _t = mainloop.loop_().add_timer(move |_| ml.quit());
    _t.update_timer(Some(std::time::Duration::from_secs_f64(seconds)), None)
        .into_sync_result()?;
    mainloop.run();

    let elapsed = (now_ns() - start) as f64 / 1e9;
    let cpu = (self_cpu_ns() - cpu0) as f64 / 1e9;
    let mut s = st.borrow_mut();
    let active = s
        .first
        .zip(s.last)
        .map(|(f, l)| (l - f) as f64 / 1e9)
        .unwrap_or(0.0);
    let fps = if active > 0.0 {
        (s.frames - 1) as f64 / active
    } else {
        0.0
    };
    let (frames, unreadable, empty, seq_skips, dmg) =
        (s.frames, s.unreadable, s.empty, s.seq_skips, s.damage_rects);
    let size = s.size;
    let (l50, l95, l99, lmax) = percentiles(&mut s.lat_ms);
    let (p50, p95, _, pmax) = percentiles(&mut s.pts_lat_ms);
    let (g50, g95, g99, gmax) = percentiles(&mut s.gaps_ms);
    println!(
        "SUMMARY {{\"frames\":{frames},\"fps\":{fps:.2},\"size\":\"{}x{}\",\"latency_ms_p50\":{l50:.2},\"latency_ms_p95\":{l95:.2},\"latency_ms_p99\":{l99:.2},\"latency_ms_max\":{lmax:.2},\"pts_to_sink_ms_p50\":{p50:.2},\"pts_to_sink_ms_p95\":{p95:.2},\"pts_to_sink_ms_max\":{pmax:.2},\"gap_ms_p50\":{g50:.2},\"gap_ms_p95\":{g95:.2},\"gap_ms_p99\":{g99:.2},\"gap_ms_max\":{gmax:.2},\"unreadable\":{unreadable},\"empty\":{empty},\"seq_skips\":{seq_skips},\"damage_rects\":{dmg},\"cpu_pct_one_core\":{:.2},\"seconds\":{elapsed:.1}}}",
        size.0,
        size.1,
        cpu / elapsed * 100.0
    );
    Ok(())
}
