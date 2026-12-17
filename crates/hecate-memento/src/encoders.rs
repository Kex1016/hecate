//! Which GStreamer encoder records, and how it is set up.
//!
//! VA-API first (`vah264enc`, `vah265enc`, `vaav1enc` and their low-power twins), which GStreamer
//! only registers when the GPU really encodes that codec. A codec the GPU can't encode falls back
//! to H.264 on the GPU, then to `x264enc` on the CPU (plan part 6). The same order is used again
//! when an encoder fails to start.

use gstreamer as gst;
use gstreamer::prelude::*;
use hecate_memento_model::{Codec, Container, KEYFRAME_SECONDS, Quality, audio_kbps};

/// One encoder to try.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encoder {
    pub factory: String,
    pub codec: Codec,
    /// On the GPU (VA-API): takes `VAMemory` NV12 from `vapostproc`.
    pub va: bool,
}

impl Encoder {
    /// The parser between the encoder and the muxer.
    pub fn parser(&self) -> &'static str {
        match self.codec {
            Codec::H264 => "h264parse",
            Codec::H265 => "h265parse",
            Codec::Av1 => "av1parse",
        }
    }
}

fn va_names(codec: Codec) -> [String; 2] {
    let c = codec.id();
    [format!("va{c}enc"), format!("va{c}lpenc")]
}

/// Every encoder for `codec`, best first, whether or not it is installed.
pub fn order(codec: Codec) -> Vec<Encoder> {
    let mut out = Vec::new();
    for c in [codec, Codec::H264] {
        for name in va_names(c) {
            if !out.iter().any(|e: &Encoder| e.factory == name) {
                out.push(Encoder {
                    factory: name,
                    codec: c,
                    va: true,
                });
            }
        }
    }
    out.push(Encoder {
        factory: "x264enc".into(),
        codec: Codec::H264,
        va: false,
    });
    out
}

/// The first encoder that is installed and isn't in `failed`.
pub fn choose(codec: Codec, failed: &[String], installed: impl Fn(&str) -> bool) -> Option<Encoder> {
    order(codec)
        .into_iter()
        .find(|e| !failed.contains(&e.factory) && installed(&e.factory))
}

pub fn installed(factory: &str) -> bool {
    gst::ElementFactory::find(factory).is_some()
}

/// Why the encoder in use isn't what was asked for.
pub fn fallback_reason(asked: Codec, got: &Encoder, failed: &[String]) -> Option<String> {
    if got.codec != asked {
        Some(format!(
            "the GPU doesn't encode {}; recording {} with {}",
            asked.label(),
            got.codec.label(),
            got.factory
        ))
    } else if !got.va {
        Some(if failed.is_empty() {
            "no VA-API encoder; recording on the CPU with x264".to_owned()
        } else {
            format!("{} failed; recording on the CPU with x264", failed.join(", "))
        })
    } else if !failed.is_empty() {
        Some(format!("{} failed; using {}", failed.join(", "), got.factory))
    } else {
        None
    }
}

/// Set `name` from text when the element has it (encoders differ in what they offer).
pub fn set(element: &gst::Element, name: &str, value: &str) -> bool {
    if element.find_property(name).is_none() {
        return false;
    }
    // an enum value this version lacks panics inside glib; check it first
    let pspec = element.find_property(name).expect("checked");
    if let Some(e) = pspec.downcast_ref::<gst::glib::ParamSpecEnum>()
        && e.enum_class().value_by_nick(value).is_none()
        && e.enum_class().value_by_name(value).is_none()
        && value.parse::<i32>().is_err()
    {
        return false;
    }
    element.set_property_from_str(name, value);
    true
}

/// Make and set up the video encoder.
pub fn video(enc: &Encoder, quality: Quality, kbps: u32, fps: u32) -> Result<gst::Element, String> {
    let e = gst::ElementFactory::make(&enc.factory)
        .name("venc")
        .build()
        .map_err(|e| format!("{}: {e}", enc.factory))?;
    let gop = (fps.max(1) * KEYFRAME_SECONDS).to_string();
    if enc.va {
        if quality == Quality::Lossless {
            set(&e, "rate-control", "cqp");
            // the finest step each codec takes (AV1 counts 0..255)
            let qp = if enc.codec == Codec::Av1 { "0" } else { "1" };
            for p in ["qpi", "qpp", "qpb", "qp"] {
                set(&e, p, qp);
            }
        } else {
            if !set(&e, "rate-control", "vbr") {
                set(&e, "rate-control", "cbr");
            }
            set(&e, "bitrate", &kbps.to_string());
            // VBR peaks at twice the mean
            set(&e, "target-percentage", "50");
        }
        set(&e, "key-int-max", &gop);
        set(&e, "b-frames", "0");
        // quality over speed is fine on the GPU's fixed-function block
        set(&e, "target-usage", "4");
    } else {
        // live: no B-frames, no look-ahead, so a clip can start on any keyframe
        set(&e, "tune", "zerolatency");
        set(&e, "key-int-max", &gop);
        set(&e, "bframes", "0");
        if quality == Quality::Lossless {
            set(&e, "pass", "quant");
            set(&e, "quantizer", "0");
            set(&e, "speed-preset", "ultrafast");
        } else {
            set(&e, "bitrate", &kbps.to_string());
            set(&e, "speed-preset", "veryfast");
        }
    }
    Ok(e)
}

/// The sound encoder and its parser for `container`: AAC in MP4 (fdk-aac, else FFmpeg's), Opus
/// in MKV.
pub fn audio(container: Container, n: usize) -> Result<(gst::Element, gst::Element), String> {
    let bps = (audio_kbps(container) * 1000).to_string();
    let (names, parser): (&[&str], &str) = match container {
        Container::Mp4 => (&["fdkaacenc", "avenc_aac", "voaacenc"], "aacparse"),
        Container::Mkv => (&["opusenc"], "opusparse"),
    };
    let name = names
        .iter()
        .find(|n| installed(n))
        .ok_or_else(|| format!("no sound encoder ({})", names.join(", ")))?;
    let enc = gst::ElementFactory::make(name)
        .name(format!("aenc{n}"))
        .build()
        .map_err(|e| format!("{name}: {e}"))?;
    set(&enc, "bitrate", &bps);
    let parse = gst::ElementFactory::make(parser)
        .name(format!("aparse{n}"))
        .build()
        .map_err(|e| format!("{parser}: {e}"))?;
    Ok((enc, parse))
}

/// What `hecate-memento probe` prints: the encoder each codec would use here.
pub fn probe() -> serde_json::Value {
    let mut out = serde_json::Map::new();
    for c in Codec::ALL {
        let got = choose(c, &[], installed);
        out.insert(
            c.id().into(),
            serde_json::json!({
                "encoder": got.as_ref().map(|e| e.factory.clone()),
                "codec": got.as_ref().map(|e| e.codec.id()),
                "gpu": got.as_ref().is_some_and(|e| e.va),
            }),
        );
    }
    let first = |names: &[&str]| names.iter().find(|n| installed(n)).map(|n| n.to_string());
    out.insert(
        "aac".into(),
        first(&["fdkaacenc", "avenc_aac", "voaacenc"]).into(),
    );
    out.insert("opus".into(), first(&["opusenc"]).into());
    serde_json::Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls_back_to_h264_then_the_cpu() {
        let only = |names: &'static [&'static str]| move |n: &str| names.contains(&n);
        let gpu_all = only(&["vah264enc", "vah265enc", "vaav1enc", "x264enc"]);
        assert_eq!(choose(Codec::Av1, &[], gpu_all).unwrap().factory, "vaav1enc");
        // a GPU without AV1 (or with low-power only)
        let lp = only(&["vah264lpenc", "vaav1lpenc", "x264enc"]);
        assert_eq!(choose(Codec::Av1, &[], lp).unwrap().factory, "vaav1lpenc");
        let no_av1 = only(&["vah264enc", "x264enc"]);
        let e = choose(Codec::Av1, &[], no_av1).unwrap();
        assert_eq!((e.factory.as_str(), e.codec), ("vah264enc", Codec::H264));
        assert!(
            fallback_reason(Codec::Av1, &e, &[])
                .unwrap()
                .contains("doesn't encode av1")
        );
        // the GPU encoder failed to start
        let failed = vec!["vah264enc".to_owned()];
        let e = choose(Codec::H264, &failed, no_av1).unwrap();
        assert_eq!(e.factory, "x264enc");
        assert!(
            fallback_reason(Codec::H264, &e, &failed)
                .unwrap()
                .contains("vah264enc failed")
        );
        // no VA at all
        let cpu = only(&["x264enc"]);
        let e = choose(Codec::H265, &[], cpu).unwrap();
        assert_eq!((e.factory.as_str(), e.va), ("x264enc", false));
        assert_eq!(choose(Codec::H264, &["x264enc".into()], cpu), None);
        // nothing to say when it got what it asked for
        let e = choose(Codec::H265, &[], gpu_all).unwrap();
        assert_eq!(fallback_reason(Codec::H265, &e, &[]), None);
    }
}
