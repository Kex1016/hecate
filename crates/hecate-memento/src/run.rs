//! One run of `hecate-memento record` or `replay`: start a Lens cast, build the pipeline (falling
//! back through the encoders when one fails to start), then follow commands on stdin until told
//! to stop, stdin closes, a signal arrives or the window being recorded goes away.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use hecate_lens::{Cast, CastEvent, CastOptions, CursorMode, StopReason};
use hecate_memento_model::{Command, Event, KEYFRAME_SECONDS, Mode, Options, Rect, Target, file_name};

use crate::encoders;
use crate::pause::Pauser;
use crate::pipeline::{self, Out, Picture};
use crate::replay::Replay;

/// Print one event on stdout (the shell reads it line by line).
pub fn emit(e: &Event) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", e.to_line());
    let _ = out.flush();
}

static SIGNALLED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    SIGNALLED.store(true, Ordering::SeqCst);
}

fn catch_signals() {
    for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only stores to an atomic, which is async-signal-safe.
        unsafe {
            libc::signal(s, on_signal as *const () as libc::sighandler_t);
        }
    }
}

/// Commands from stdin; its end is a stop.
fn read_commands() -> mpsc::Receiver<Command> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            match Command::parse(&line) {
                Some(c) => {
                    if tx.send(c).is_err() {
                        return;
                    }
                }
                None if line.trim().is_empty() => {}
                None => tracing::warn!("unknown command {line:?}"),
            }
        }
        let _ = tx.send(Command::Stop);
    });
    rx
}

/// What Lens captures for a target, and the part of it that is kept (buffer pixels).
pub fn resolve(target: &Target) -> Result<(hecate_lens::Source, Option<hecate_lens::Rect>), String> {
    match target {
        Target::Output(name) => Ok((hecate_lens::Source::Output(name.clone()), None)),
        Target::Window(id) => Ok((hecate_lens::Source::window(*id), None)),
        Target::Region(rect) => {
            let outputs = hecate_lens::list().map_err(|e| e.to_string())?.outputs;
            let (name, px) = region(&outputs, *rect).ok_or("the region is on no screen")?;
            Ok((hecate_lens::Source::Output(name), Some(px)))
        }
    }
}

/// The output under a global logical rectangle's centre, and the rectangle in that output's
/// buffer pixels, clipped to it.
pub fn region(outputs: &[hecate_lens::OutputInfo], r: Rect) -> Option<(String, hecate_lens::Rect)> {
    let (cx, cy) = (
        r.x as f64 + r.width as f64 / 2.0,
        r.y as f64 + r.height as f64 / 2.0,
    );
    let o = outputs.iter().find(|o| {
        let (Some((x, y)), Some((w, h))) = (o.logical_position, o.logical_size) else {
            return false;
        };
        cx >= x as f64 && cx < (x + w) as f64 && cy >= y as f64 && cy < (y + h) as f64
    })?;
    let (ox, oy) = o.logical_position?;
    let (lw, lh) = o.logical_size?;
    let (sx, sy) = (o.width as f64 / lw as f64, o.height as f64 / lh as f64);
    let px = hecate_lens::Rect {
        x: ((r.x - ox) as f64 * sx).round() as i32,
        y: ((r.y - oy) as f64 * sy).round() as i32,
        width: (r.width as f64 * sx).round() as u32,
        height: (r.height as f64 * sy).round() as u32,
    };
    Some((o.name.clone(), px.clip(o.width, o.height)?))
}

/// What the stop says when the thing being recorded went away.
fn gone_message(target: &Target) -> String {
    match target {
        Target::Window(_) => "the window closed".to_owned(),
        _ => "the screen went away".to_owned(),
    }
}

/// End the stream so the muxer writes a whole file: EOS from every source, and straight past
/// the picture source too, which may already have stopped with its node gone.
fn finish(built: &crate::pipeline::Built) {
    built.pipeline.send_event(gst::event::Eos::new());
    if let Some(peer) = built
        .pipeline
        .by_name("vsrc")
        .and_then(|v| v.static_pad("src"))
        .and_then(|p| p.peer())
    {
        peer.send_event(gst::event::Eos::new());
    }
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn fatal(message: String) -> i32 {
    emit(&Event::Error { message, fatal: true });
    emit(&Event::Stopped {
        path: None,
        seconds: 0.0,
        bytes: 0,
    });
    1
}

struct Running {
    built: pipeline::Built,
    encoder: encoders::Encoder,
}

fn start(
    opts: &Options,
    picture: Picture,
    path: Option<&PathBuf>,
    pauser: &Arc<Mutex<Pauser>>,
    replay: Option<&Replay>,
    failed: &mut Vec<String>,
) -> Result<Running, String> {
    loop {
        let encoder = encoders::choose(opts.codec, failed, encoders::installed).ok_or_else(|| {
            if failed.is_empty() {
                "no video encoder is installed (VA-API or x264)".to_owned()
            } else {
                format!("every encoder failed: {}", failed.join(", "))
            }
        })?;
        let out = match path {
            Some(p) => Out::File(p),
            None => Out::Sinks,
        };
        let built = match pipeline::build(opts, picture, &encoder, out, pauser.clone()) {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!("{}: {e}", encoder.factory);
                failed.push(encoder.factory);
                continue;
            }
        };
        if let Some(r) = replay {
            r.attach(&built.sinks);
        }
        if let Err(e) = built.pipeline.set_state(gst::State::Playing) {
            tracing::warn!("{}: won't play: {e}", encoder.factory);
            let _ = built.pipeline.set_state(gst::State::Null);
            failed.push(encoder.factory);
            continue;
        }
        return Ok(Running { built, encoder });
    }
}

/// How long a new encoder gets to put out its first frame before the next one is tried.
const FIRST_FRAME: Duration = Duration::from_secs(5);

pub fn run(opts: Options) -> i32 {
    catch_signals();
    if let Err(e) = gst::init() {
        return fatal(format!("GStreamer: {e}"));
    }
    let (source, crop) = match resolve(&opts.target) {
        Ok(s) => s,
        Err(e) => return fatal(e),
    };
    let mut cast_opts = CastOptions::new(source);
    cast_opts.cursor = if opts.cursor {
        CursorMode::Embedded
    } else {
        CursorMode::Hidden
    };
    cast_opts.max_fps = opts.fps;
    // a region is cut on the CPU (videocrop), which wants mapped memory
    cast_opts.dmabuf = crop.is_none();
    cast_opts.node_name = "hecate-memento".into();
    cast_opts.description = match opts.mode {
        Mode::Record => "Memento recording".into(),
        Mode::Replay { .. } => "Memento replay buffer".into(),
    };
    let mut cast = match Cast::start(cast_opts) {
        Ok(c) => c,
        Err(e) => return fatal(format!("can't capture: {e}")),
    };
    let cast_events = cast.take_events();
    let info = cast.info().clone();
    let picture = Picture {
        node: info.node_id,
        width: info.width,
        height: info.height,
        crop,
    };

    let path = match opts.mode {
        Mode::Record => {
            if let Err(e) = std::fs::create_dir_all(&opts.dir) {
                cast.stop();
                return fatal(format!("can't make {}: {e}", opts.dir.display()));
            }
            Some(file_name(&opts.dir, opts.mode, opts.container, now_unix()))
        }
        Mode::Replay { .. } => None,
    };
    let replay = match opts.mode {
        Mode::Replay { seconds } => Some(Replay::new(seconds, 1 + opts.audio_tracks() as usize)),
        Mode::Record => None,
    };
    let pauser = Arc::new(Mutex::new(Pauser::default()));
    let mut failed: Vec<String> = Vec::new();
    let mut running = match start(
        &opts,
        picture,
        path.as_ref(),
        &pauser,
        replay.as_ref(),
        &mut failed,
    ) {
        Ok(r) => r,
        Err(e) => {
            cast.stop();
            return fatal(e);
        }
    };
    let commands = read_commands();
    let mut began = Instant::now();
    let mut started = false;
    let mut stopping: Option<Instant> = None;
    let mut last_buffered = (Instant::now(), (0.0, 0));
    let mut last_key = Instant::now();
    let mut source_gone = false;
    let mut code = 0;

    'run: loop {
        let pipeline = running.built.pipeline.clone();
        let bus = pipeline.bus().expect("a pipeline has a bus");
        // ---- the pipeline
        while let Some(msg) = bus.timed_pop(gst::ClockTime::from_mseconds(100)) {
            match msg.view() {
                gst::MessageView::Eos(_) => break 'run,
                gst::MessageView::Error(err) => {
                    let what = format!(
                        "{}: {}",
                        msg.src().map(|s| s.name().to_string()).unwrap_or_default(),
                        err.error()
                    );
                    tracing::warn!("{what} ({:?})", err.debug());
                    let nothing_yet = running.built.encoded.load(Ordering::Relaxed) == 0;
                    if nothing_yet && stopping.is_none() {
                        // the encoder couldn't start: try the next one
                        let _ = pipeline.set_state(gst::State::Null);
                        failed.push(running.encoder.factory.clone());
                        match start(
                            &opts,
                            picture,
                            path.as_ref(),
                            &pauser,
                            replay.as_ref(),
                            &mut failed,
                        ) {
                            Ok(r) => {
                                running = r;
                                began = Instant::now();
                                continue 'run;
                            }
                            Err(e) => {
                                emit(&Event::Error {
                                    message: format!("{what}; {e}"),
                                    fatal: true,
                                });
                                code = 1;
                                break 'run;
                            }
                        }
                    }
                    let from_picture = msg.src().is_some_and(|s| s.name() == "vsrc");
                    if from_picture && !nothing_yet && stopping.is_none() {
                        // the window or screen went away under the cast: keep what was recorded
                        if !source_gone {
                            source_gone = true;
                            emit(&Event::Error {
                                message: gone_message(&opts.target),
                                fatal: false,
                            });
                        }
                        stopping = Some(Instant::now());
                        if replay.is_some() {
                            break 'run;
                        }
                        finish(&running.built);
                        continue;
                    }
                    emit(&Event::Error {
                        message: what,
                        fatal: true,
                    });
                    code = 1;
                    break 'run;
                }
                _ => {}
            }
            if bus.peek().is_none() {
                break;
            }
        }
        if !started && running.built.encoded.load(Ordering::Relaxed) > 0 {
            started = true;
            began = Instant::now();
            emit(&Event::Started {
                path: path.as_ref().map(|p| p.display().to_string()),
                encoder: running.encoder.factory.clone(),
                codec: running.encoder.codec,
                width: running.built.width,
                height: running.built.height,
                fallback: encoders::fallback_reason(opts.codec, &running.encoder, &failed),
            });
        } else if !started && running.encoder.va && began.elapsed() > FIRST_FRAME && stopping.is_none() {
            // a GPU encoder that takes frames and never gives any back
            tracing::warn!("{} put out nothing in {FIRST_FRAME:?}", running.encoder.factory);
            let _ = running.built.pipeline.set_state(gst::State::Null);
            failed.push(running.encoder.factory.clone());
            match start(
                &opts,
                picture,
                path.as_ref(),
                &pauser,
                replay.as_ref(),
                &mut failed,
            ) {
                Ok(r) => {
                    running = r;
                    began = Instant::now();
                    continue;
                }
                Err(e) => {
                    emit(&Event::Error {
                        message: e,
                        fatal: true,
                    });
                    code = 1;
                    break;
                }
            }
        }

        // ---- what to stop on
        let mut stop = SIGNALLED.load(Ordering::SeqCst);
        if let Some(events) = &cast_events {
            while let Ok(e) = events.try_recv() {
                if let CastEvent::Stopped(reason) = e {
                    let message = match reason {
                        StopReason::SourceClosed => gone_message(&opts.target),
                        other => format!("the capture ended ({other:?})"),
                    };
                    if !source_gone {
                        source_gone = true;
                        emit(&Event::Error {
                            message,
                            fatal: false,
                        });
                    }
                    stop = true;
                }
            }
        }
        loop {
            match commands.try_recv() {
                Ok(Command::Stop) => stop = true,
                Ok(Command::Pause) if replay.is_none() => {
                    let now = pipeline.current_running_time().map_or(0, |t| t.nseconds());
                    let mut p = pauser.lock().unwrap_or_else(|e| e.into_inner());
                    if !p.paused() {
                        p.pause(now);
                        emit(&Event::Paused);
                    }
                }
                Ok(Command::Resume) if replay.is_none() => {
                    let now = pipeline.current_running_time().map_or(0, |t| t.nseconds());
                    let mut p = pauser.lock().unwrap_or_else(|e| e.into_inner());
                    if p.paused() {
                        p.resume(now);
                        emit(&Event::Resumed);
                    }
                }
                Ok(Command::Save) => match &replay {
                    Some(r) => {
                        let r = r.clone();
                        let dir = opts.dir.clone();
                        let container = opts.container;
                        let mode = opts.mode;
                        std::thread::spawn(move || {
                            if let Err(e) = std::fs::create_dir_all(&dir) {
                                emit(&Event::Error {
                                    message: format!("can't make {}: {e}", dir.display()),
                                    fatal: false,
                                });
                                return;
                            }
                            let file = file_name(&dir, mode, container, now_unix());
                            match r.save(container, &file) {
                                Ok((seconds, bytes)) => emit(&Event::Saved {
                                    path: file.display().to_string(),
                                    seconds,
                                    bytes,
                                }),
                                Err(message) => emit(&Event::Error {
                                    message,
                                    fatal: false,
                                }),
                            }
                        });
                    }
                    None => tracing::warn!("save: not a replay buffer"),
                },
                Ok(other) => tracing::warn!("{other:?}: not for a replay buffer"),
                Err(_) => break,
            }
        }
        if stop && stopping.is_none() {
            stopping = Some(Instant::now());
            if replay.is_some() || !started {
                break;
            }
            // finish the file: EOS through every source, then wait for it at the sink
            finish(&running.built);
        }
        if stopping.is_some_and(|t| t.elapsed() > Duration::from_secs(10)) {
            tracing::warn!("no end of stream after 10 s; closing as it is");
            break;
        }

        if replay.is_some() && last_key.elapsed() >= Duration::from_secs(KEYFRAME_SECONDS.into()) {
            running.built.force_keyframe();
            last_key = Instant::now();
        }
        if let Some(r) = &replay
            && last_buffered.0.elapsed() > Duration::from_secs(5)
        {
            let held = r.held();
            if held != last_buffered.1 {
                emit(&Event::Buffered {
                    seconds: held.0,
                    bytes: held.1,
                });
            }
            last_buffered = (Instant::now(), held);
        }
    }

    let _ = running.built.pipeline.set_state(gst::State::Null);
    cast.stop();
    let paused = pauser
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .total(u64::MAX / 2)
        .min(began.elapsed().as_nanos() as u64);
    let seconds = if started {
        (began.elapsed().as_nanos() as u64).saturating_sub(paused) as f64 / 1e9
    } else {
        0.0
    };
    let mut kept = path.clone();
    if !started && let Some(p) = &path {
        // nothing was written that could play
        let _ = std::fs::remove_file(p);
        kept = None;
    }
    let bytes = kept
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok())
        .map_or(0, |m| m.len());
    emit(&Event::Stopped {
        path: kept.map(|p| p.display().to_string()),
        seconds,
        bytes,
    });
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use hecate_lens::OutputInfo;

    fn out(name: &str, x: i32, w: u32, scale: f64) -> OutputInfo {
        OutputInfo {
            name: name.into(),
            width: w,
            height: (w as f64 * 9.0 / 16.0) as u32,
            logical_position: Some((x, 0)),
            logical_size: Some(((w as f64 / scale) as i32, (w as f64 * 9.0 / 16.0 / scale) as i32)),
            ..Default::default()
        }
    }

    #[test]
    fn a_region_lands_on_the_output_under_its_centre() {
        // DP-1 2560x1440 at scale 1 on the left, HDMI 3840x2160 at scale 2 (1920x1080) right
        let outputs = [out("DP-1", 0, 2560, 1.0), out("HDMI-A-1", 2560, 3840, 2.0)];
        let r = Rect {
            x: 2660,
            y: 50,
            width: 200,
            height: 100,
        };
        let (name, px) = region(&outputs, r).unwrap();
        assert_eq!(name, "HDMI-A-1");
        assert_eq!(
            px,
            hecate_lens::Rect {
                x: 200,
                y: 100,
                width: 400,
                height: 200
            }
        );
        // across the edge: cut to the output holding the centre
        let r = Rect {
            x: 2400,
            y: 0,
            width: 200,
            height: 100,
        };
        let (name, px) = region(&outputs, r).unwrap();
        assert_eq!(name, "DP-1");
        assert_eq!((px.x, px.width), (2400, 160));
        // nowhere
        let r = Rect {
            x: -500,
            y: -500,
            width: 10,
            height: 10,
        };
        assert!(region(&outputs, r).is_none());
    }
}
