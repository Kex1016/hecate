//! The replay buffer: the encoded tracks' packets kept in a [`Ring`] for the last N seconds, and
//! a clip written from them on `save` while the buffer keeps filling.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use hecate_memento_model::Container;

use crate::ring::{Packet, Ring};

type Shared<T> = Arc<Mutex<T>>;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The buffer of one run.
#[derive(Clone)]
pub struct Replay {
    ring: Shared<Ring<gst::Buffer>>,
    /// Each track's caps, as its app sink last saw them.
    caps: Shared<Vec<Option<gst::Caps>>>,
}

impl Replay {
    pub fn new(seconds: u32, tracks: usize) -> Replay {
        Replay {
            ring: Arc::new(Mutex::new(Ring::new(seconds as u64 * 1_000_000_000, tracks))),
            caps: Arc::new(Mutex::new(vec![None; tracks.max(1)])),
        }
    }

    /// Feed the ring from `sinks` (video first). Called again after a pipeline is rebuilt:
    /// what the old encoder made can't be muxed with the new one's, so the ring starts over.
    pub fn attach(&self, sinks: &[gst_app::AppSink]) {
        lock(&self.ring).clear();
        for c in lock(&self.caps).iter_mut() {
            *c = None;
        }
        for (track, sink) in sinks.iter().enumerate() {
            let ring = self.ring.clone();
            let caps = self.caps.clone();
            sink.set_callbacks(
                gst_app::AppSinkCallbacks::builder()
                    .new_sample(move |sink| {
                        let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                        let Some(buffer) = sample.buffer_owned() else {
                            return Ok(gst::FlowSuccess::Ok);
                        };
                        let Some(pts) = buffer.pts() else {
                            return Ok(gst::FlowSuccess::Ok);
                        };
                        let rt = sample
                            .segment()
                            .and_then(|s| s.clone().downcast::<gst::ClockTime>().ok())
                            .and_then(|s| s.to_running_time(pts))
                            .unwrap_or(pts);
                        if let Some(c) = sample.caps_owned() {
                            let mut all = lock(&caps);
                            if all.get(track).is_some_and(|old| old.as_ref() != Some(&c)) {
                                all[track] = Some(c);
                            }
                        }
                        let key = track > 0 || !buffer.flags().contains(gst::BufferFlags::DELTA_UNIT);
                        lock(&ring).push(
                            track,
                            Packet {
                                pts: rt.nseconds(),
                                key,
                                bytes: buffer.size(),
                                data: buffer,
                            },
                        );
                        Ok(gst::FlowSuccess::Ok)
                    })
                    .build(),
            );
        }
    }

    /// Seconds and bytes held now.
    pub fn held(&self) -> (f64, u64) {
        let r = lock(&self.ring);
        (r.seconds(), r.bytes() as u64)
    }

    /// Write what's held to `path`. Blocks until the file is complete; call it on a thread.
    pub fn save(&self, container: Container, path: &Path) -> Result<(f64, u64), String> {
        let tracks = lock(&self.ring).snapshot();
        let caps = lock(&self.caps).clone();
        let video = tracks
            .first()
            .filter(|v| !v.is_empty())
            .ok_or("nothing recorded yet")?;
        let start = video[0].pts;
        let seconds = (video.last().map_or(start, |p| p.pts) - start) as f64 / 1e9;
        write(container, path, &tracks, &caps, start)?;
        let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        Ok((seconds, bytes))
    }
}

/// The parser that turns stored packets back into what a muxer takes.
fn parser_for(caps: &gst::Caps) -> Option<&'static str> {
    let name = caps.structure(0)?.name().as_str();
    Some(match name {
        "video/x-h264" => "h264parse",
        "video/x-h265" => "h265parse",
        "video/x-av1" => "av1parse",
        "audio/mpeg" => "aacparse",
        "audio/x-opus" => "opusparse",
        _ => return None,
    })
}

fn write(
    container: Container,
    path: &Path,
    tracks: &[Vec<Packet<gst::Buffer>>],
    caps: &[Option<gst::Caps>],
    start: u64,
) -> Result<(), String> {
    let pipeline = gst::Pipeline::with_name("clip");
    let el = |f: &str| {
        gst::ElementFactory::make(f)
            .build()
            .map_err(|e| format!("{f}: {e}"))
    };
    let mux = el(match container {
        Container::Mp4 => "mp4mux",
        Container::Mkv => "matroskamux",
    })?;
    let file = el("filesink")?;
    file.set_property("location", path.display().to_string());
    pipeline.add_many([&mux, &file]).map_err(|e| e.to_string())?;
    mux.link(&file).map_err(|e| e.to_string())?;
    let mut feeds = Vec::new();
    for (track, packets) in tracks.iter().enumerate() {
        let Some(c) = caps.get(track).cloned().flatten() else {
            continue;
        };
        if packets.is_empty() {
            continue;
        }
        let parse = el(parser_for(&c).ok_or_else(|| format!("can't store {c}"))?)?;
        let src = gst_app::AppSrc::builder()
            .caps(&c)
            .format(gst::Format::Time)
            .is_live(false)
            .build();
        let q = el("queue")?;
        pipeline
            .add_many([src.upcast_ref(), &parse, &q])
            .map_err(|e| e.to_string())?;
        gst::Element::link_many([src.upcast_ref(), &parse, &q, &mux]).map_err(|e| e.to_string())?;
        feeds.push((src, packets));
    }
    pipeline
        .set_state(gst::State::Playing)
        .map_err(|e| e.to_string())?;
    for (src, packets) in &feeds {
        for p in packets.iter() {
            let mut b = p.data.clone();
            {
                let b = b.make_mut();
                let pts = gst::ClockTime::from_nseconds(p.pts.saturating_sub(start));
                b.set_pts(pts);
                b.set_dts(pts);
            }
            if src.push_buffer(b).is_err() {
                break;
            }
        }
        let _ = src.end_of_stream();
    }
    let bus = pipeline.bus().ok_or("no bus")?;
    let result = match bus.timed_pop_filtered(
        gst::ClockTime::from_seconds(120),
        &[gst::MessageType::Eos, gst::MessageType::Error],
    ) {
        Some(m) => match m.view() {
            gst::MessageView::Eos(_) => Ok(()),
            gst::MessageView::Error(e) => Err(format!("writing the clip: {}", e.error())),
            _ => Ok(()),
        },
        None => Err("writing the clip took too long".into()),
    };
    let _ = pipeline.set_state(gst::State::Null);
    // let the file close before anyone opens it
    std::thread::sleep(Duration::from_millis(10));
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}
