//! The GStreamer pipeline: Lens's PipeWire node and the sound sources in, encoded tracks out,
//! into a muxer and a file (a recording) or into app sinks feeding the replay buffer.
//!
//! ```text
//! pipewiresrc(Lens node) [! videocrop] ! vapostproc ! NV12 VAMemory ! queue ! vah264enc ! h264parse ─┐
//!                                      (videoconvert ! videoscale ! I420 ! queue ! x264enc)         ├─ mp4mux ! filesink
//! pipewiresrc(sink monitor) ! audioconvert ! audioresample ─┐                                       │  (or app sinks)
//! pipewiresrc(default input) ! audioconvert ! audioresample ┴ audiomixer ! fdkaacenc ! aacparse ────┘
//! ```
//!
//! The output size is fixed when the recording starts: a window that resizes is scaled into it
//! with borders, since muxers can't change size mid-file.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use hecate_memento_model::{Container, Options};

use crate::encoders::{self, Encoder};
use crate::pause::Pauser;

/// Where the encoded tracks go.
pub enum Out<'a> {
    File(&'a Path),
    /// One app sink per track (video first), for the replay buffer.
    Sinks,
}

/// The picture: Lens's node and what to cut from it.
#[derive(Debug, Clone, Copy)]
pub struct Picture {
    pub node: u32,
    /// The size Lens sends (buffer pixels).
    pub width: u32,
    pub height: u32,
    /// The part to keep, in buffer pixels (regions).
    pub crop: Option<hecate_lens::Rect>,
}

impl Picture {
    /// The recorded size: the crop or the whole frame, even (4:2:0 needs even sizes).
    pub fn size(&self) -> (u32, u32) {
        let (w, h) = match self.crop {
            Some(r) => (r.width, r.height),
            None => (self.width, self.height),
        };
        ((w & !1).max(2), (h & !1).max(2))
    }
}

pub struct Built {
    pub pipeline: gst::Pipeline,
    pub width: u32,
    pub height: u32,
    /// Video packets that left the encoder (a VA encoder that never gets here failed).
    pub encoded: Arc<AtomicU64>,
    /// The video encoder, for keyframes on demand.
    pub venc: gst::Element,
    /// Video track first, then sound (replay only).
    pub sinks: Vec<gst_app::AppSink>,
}

fn make(factory: &str, name: &str) -> Result<gst::Element, String> {
    gst::ElementFactory::make(factory)
        .name(name)
        .build()
        .map_err(|e| format!("{factory} is missing ({e})"))
}

fn caps(text: &str) -> Result<gst::Element, String> {
    let filter = make("capsfilter", &format!("caps{}", next_id()))?;
    let caps: gst::Caps = text.parse().map_err(|_| format!("bad caps {text}"))?;
    filter.set_property("caps", caps);
    Ok(filter)
}

fn next_id() -> u64 {
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

fn link(chain: &[&gst::Element]) -> Result<(), String> {
    gst::Element::link_many(chain.iter().copied()).map_err(|e| {
        let names: Vec<_> = chain.iter().map(|e| e.name().to_string()).collect();
        format!("can't link {}: {e}", names.join(" ! "))
    })
}

/// Drop what's stamped while paused and move the rest back by the time paused. On the
/// encoders' inputs, so they never see the gap.
fn pause_probe(pad: &gst::Pad, pauser: Arc<Mutex<Pauser>>) {
    let discont = Arc::new(std::sync::atomic::AtomicBool::new(false));
    pad.add_probe(gst::PadProbeType::BUFFER, move |pad, info| {
        let Some(gst::PadProbeData::Buffer(buffer)) = info.data.as_mut() else {
            return gst::PadProbeReturn::Ok;
        };
        let Some(pts) = buffer.pts() else {
            return gst::PadProbeReturn::Ok;
        };
        let segment = pad
            .sticky_event::<gst::event::Segment>(0)
            .and_then(|e| e.segment().clone().downcast::<gst::ClockTime>().ok());
        let rt = segment
            .as_ref()
            .and_then(|s| s.to_running_time(pts))
            .unwrap_or(pts);
        let p = pauser.lock().unwrap_or_else(|e| e.into_inner());
        if p.untouched() {
            return gst::PadProbeReturn::Ok;
        }
        match p.map(rt.nseconds()) {
            None => {
                discont.store(true, Ordering::Relaxed);
                gst::PadProbeReturn::Drop
            }
            Some(mapped) => {
                let shift = gst::ClockTime::from_nseconds(rt.nseconds() - mapped);
                let b = buffer.make_mut();
                b.set_pts(pts.saturating_sub(shift));
                if let Some(dts) = b.dts() {
                    b.set_dts(dts.saturating_sub(shift));
                }
                if discont.swap(false, Ordering::Relaxed) {
                    b.set_flags(gst::BufferFlags::DISCONT);
                }
                gst::PadProbeReturn::Ok
            }
        }
    });
}

/// A sound source: `system` is the default output's monitor, else the default input.
fn sound_source(pipeline: &gst::Pipeline, system: bool, n: usize) -> Result<gst::Element, String> {
    let src = make("pipewiresrc", &format!("asrc{n}"))?;
    src.set_property("client-name", "hecate-memento");
    let props = if system {
        // a capture stream on a sink takes its monitor; with no target, the default sink's
        "props, stream.capture.sink=(string)true, media.role=(string)Screen, node.description=(string)\"Memento (what you hear)\""
    } else {
        "props, media.role=(string)Screen, node.description=(string)\"Memento (microphone)\""
    };
    let s: gst::Structure = props.parse().map_err(|_| "bad stream properties".to_owned())?;
    src.set_property("stream-properties", s);
    let conv = make("audioconvert", &format!("aconv{n}"))?;
    let rs = make("audioresample", &format!("ars{n}"))?;
    let f = caps("audio/x-raw, rate=(int)48000, channels=(int)2")?;
    let q = make("queue", &format!("aq{n}"))?;
    pipeline
        .add_many([&src, &conv, &rs, &f, &q])
        .map_err(|e| e.to_string())?;
    link(&[&src, &conv, &rs, &f, &q])?;
    Ok(q)
}

/// Build the pipeline. `pauser` is shared with the caller, which pauses and resumes it.
pub fn build(
    opts: &Options,
    picture: Picture,
    enc: &Encoder,
    out: Out<'_>,
    pauser: Arc<Mutex<Pauser>>,
) -> Result<Built, String> {
    let pipeline = gst::Pipeline::with_name("memento");
    let (width, height) = picture.size();

    // ---- picture
    let src = make("pipewiresrc", "vsrc")?;
    src.set_property("path", picture.node.to_string());
    src.set_property("client-name", "hecate-memento");
    // a still screen sends no frames (Lens is damage driven): repeat the last one each second,
    // so players get a steady stream and the replay buffer gets keyframes
    src.set_property("keepalive-time", 1000i32);
    pipeline.add(&src).map_err(|e| e.to_string())?;
    let mut chain: Vec<gst::Element> = vec![src];
    if let Some(r) = picture.crop {
        let crop = make("videocrop", "crop")?;
        let (w, h) = (r.width & !1, r.height & !1);
        crop.set_property("left", r.x.max(0));
        crop.set_property("top", r.y.max(0));
        crop.set_property("right", (picture.width as i32 - r.x - w as i32).max(0));
        crop.set_property("bottom", (picture.height as i32 - r.y - h as i32).max(0));
        chain.push(crop);
    }
    if enc.va {
        let pp = make("vapostproc", "vpp")?;
        encoders::set(&pp, "add-borders", "true");
        chain.push(pp);
        chain.push(caps(&format!(
            "video/x-raw(memory:VAMemory), format=(string)NV12, width=(int){width}, height=(int){height}, pixel-aspect-ratio=(fraction)1/1"
        ))?);
    } else {
        chain.push(make("videoconvert", "vconv")?);
        let scale = make("videoscale", "vscale")?;
        encoders::set(&scale, "add-borders", "true");
        chain.push(scale);
        chain.push(caps(&format!(
            "video/x-raw, format=(string)I420, width=(int){width}, height=(int){height}, pixel-aspect-ratio=(fraction)1/1"
        ))?);
    }
    // a slow encoder drops frames here rather than holding Lens's buffers
    let vq = make("queue", "vq")?;
    vq.set_property("max-size-buffers", 4u32);
    vq.set_property("max-size-bytes", 0u32);
    vq.set_property("max-size-time", 0u64);
    vq.set_property_from_str("leaky", "downstream");
    chain.push(vq);
    let kbps = hecate_memento_model::video_kbps(enc.codec, opts.quality, width, height, opts.fps);
    let venc = encoders::video(enc, opts.quality, kbps, opts.fps)?;
    chain.push(venc.clone());
    let vparse = make(enc.parser(), "vparse")?;
    if matches!(out, Out::Sinks) {
        // every keyframe carries the stream's headers, so a clip can start on any of them
        encoders::set(&vparse, "config-interval", "-1");
    }
    chain.push(vparse.clone());
    for e in chain.iter().skip(1) {
        pipeline.add(e).map_err(|e| e.to_string())?;
    }
    let refs: Vec<&gst::Element> = chain.iter().collect();
    link(&refs)?;
    if let Some(pad) = venc.static_pad("sink") {
        pause_probe(&pad, pauser.clone());
    }
    let encoded = Arc::new(AtomicU64::new(0));
    if let Some(pad) = venc.static_pad("src") {
        let n = encoded.clone();
        pad.add_probe(gst::PadProbeType::BUFFER, move |_, _| {
            n.fetch_add(1, Ordering::Relaxed);
            gst::PadProbeReturn::Ok
        });
    }

    // ---- sound: MP4 gets one mixed track, MKV one per source
    let mut sound: Vec<gst::Element> = Vec::new();
    let sources: Vec<bool> = [(opts.system_audio, true), (opts.microphone, false)]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, system)| system)
        .collect();
    if sources.len() == 2 && opts.container == Container::Mp4 {
        let mix = make("audiomixer", "amix")?;
        pipeline.add(&mix).map_err(|e| e.to_string())?;
        for (n, system) in sources.iter().enumerate() {
            let q = sound_source(&pipeline, *system, n)?;
            link(&[&q, &mix])?;
        }
        sound.push(mix);
    } else {
        for (n, system) in sources.iter().enumerate() {
            sound.push(sound_source(&pipeline, *system, n)?);
        }
    }
    let mut tracks: Vec<gst::Element> = vec![vparse];
    for (n, head) in sound.iter().enumerate() {
        let conv = make("audioconvert", &format!("aconvenc{n}"))?;
        // stereo into the encoder: left alone, the mixer settles on whatever the encoder lists first
        let stereo = caps("audio/x-raw, rate=(int)48000, channels=(int)2")?;
        let (aenc, aparse) = encoders::audio(opts.container, n)?;
        pipeline
            .add_many([&conv, &stereo, &aenc, &aparse])
            .map_err(|e| e.to_string())?;
        link(&[head, &conv, &stereo, &aenc, &aparse])?;
        if let Some(pad) = aenc.static_pad("sink") {
            pause_probe(&pad, pauser.clone());
        }
        tracks.push(aparse);
    }

    // ---- out
    let mut sinks = Vec::new();
    match out {
        Out::File(path) => {
            let mux = match opts.container {
                Container::Mp4 => make("mp4mux", "mux")?,
                Container::Mkv => make("matroskamux", "mux")?,
            };
            let file = make("filesink", "file")?;
            file.set_property("location", path.display().to_string());
            pipeline.add_many([&mux, &file]).map_err(|e| e.to_string())?;
            for (n, t) in tracks.iter().enumerate() {
                let q = make("queue", &format!("mq{n}"))?;
                pipeline.add(&q).map_err(|e| e.to_string())?;
                link(&[t, &q, &mux])?;
            }
            link(&[&mux, &file])?;
        }
        Out::Sinks => {
            for (n, t) in tracks.iter().enumerate() {
                let sink = gst_app::AppSink::builder()
                    .name(format!("ring{n}"))
                    .sync(false)
                    .max_buffers(0)
                    .build();
                pipeline.add(&sink).map_err(|e| e.to_string())?;
                link(&[t, sink.upcast_ref()])?;
                sinks.push(sink);
            }
        }
    }
    Ok(Built {
        pipeline,
        width,
        height,
        encoded,
        venc,
        sinks,
    })
}

impl Built {
    /// Ask the encoder for a keyframe on its next frame. A screen only sends frames when it
    /// changes, so a keyframe interval in frames can stretch to a minute; the replay buffer
    /// asks every [`KEYFRAME_SECONDS`](hecate_memento_model::KEYFRAME_SECONDS) instead.
    pub fn force_keyframe(&self) {
        let s = gst::Structure::builder("GstForceKeyUnit")
            .field("running-time", u64::MAX)
            .field("all-headers", true)
            .field("count", 0u32)
            .build();
        if let Some(pad) = self.venc.static_pad("src") {
            pad.send_event(gst::event::CustomUpstream::new(s));
        }
    }
}
