//! `hecate-lens`: Lens's calls from a terminal, for tests and diagnostics.

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use hecate_lens::{
    Cast, CastEvent, CastOptions, CursorMode, Preview, PreviewEvent, PreviewOptions, Rect, Source,
    StillOptions,
};

const USAGE: &str = "\
hecate-lens: hecate's capture library from a terminal

usage:
  hecate-lens list [--json]
  hecate-lens offer SOURCE
  hecate-lens still SOURCE [--cursor] [-o FILE.png]
  hecate-lens cast SOURCE [--cursor hidden|embedded|metadata] [--max-fps N] [--no-dmabuf]
                          [--seconds N] [--node-name NAME]
  hecate-lens preview SOURCE [--fps N] [--max-size WxH] [--frames N] [-o DIR]

SOURCE is one of:
  --output NAME               an output (`hecate-lens list` names them)
  --toplevel ID               a window, by identifier or app id
  --region NAME:X,Y,WxH       part of an output, in its pixels

`cast` prints `NODE <id>` once the PipeWire node exists, events and stats on stderr, and a
`SUMMARY {json}` line when it ends (Ctrl+C, --seconds, or the source going away).
";

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn parse_region(s: &str) -> Option<Source> {
    let (output, rest) = s.rsplit_once(':')?;
    let (xy, wh) = rest
        .split_once(',')
        .and_then(|(x, r)| r.split_once(',').map(|(y, wh)| ((x, y), wh)))?;
    let (w, h) = wh.split_once('x')?;
    Some(Source::Region {
        output: output.to_string(),
        rect: Rect {
            x: xy.0.parse().ok()?,
            y: xy.1.parse().ok()?,
            width: w.parse().ok()?,
            height: h.parse().ok()?,
        },
    })
}

fn source(args: &[String]) -> Result<Source, String> {
    if let Some(o) = arg(args, "--output") {
        return Ok(Source::Output(o));
    }
    if let Some(r) = arg(args, "--region") {
        return parse_region(&r).ok_or_else(|| format!("bad region {r:?}: want NAME:X,Y,WxH"));
    }
    if let Some(id) = arg(args, "--toplevel") {
        // An identifier, or an app id when it names exactly one window.
        let s = hecate_lens::list().map_err(|e| e.to_string())?;
        if s.toplevels.iter().any(|t| t.identifier == id) {
            return Ok(Source::Toplevel(id));
        }
        let m: Vec<_> = s.toplevels.iter().filter(|t| t.app_id == id).collect();
        return match m.as_slice() {
            [t] => Ok(Source::Toplevel(t.identifier.clone())),
            [] => Err(format!("no window {id:?}")),
            _ => Err(format!(
                "{} windows of {id:?}: use an identifier from `hecate-lens list`",
                m.len()
            )),
        };
    }
    // One output: take it.
    let s = hecate_lens::list().map_err(|e| e.to_string())?;
    match s.outputs.as_slice() {
        [o] => Ok(Source::Output(o.name.clone())),
        _ => Err("name a source: --output, --toplevel or --region".into()),
    }
}

/// Process CPU time (user + system) in nanoseconds.
fn cpu_ns() -> u64 {
    let s = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let rest = s.rsplit_once(')').map(|(_, r)| r).unwrap_or("");
    let f: Vec<&str> = rest.split_whitespace().collect();
    let tick = 100u64;
    let ut: u64 = f.get(11).and_then(|v| v.parse().ok()).unwrap_or(0);
    let st: u64 = f.get(12).and_then(|v| v.parse().ok()).unwrap_or(0);
    (ut + st) * 1_000_000_000 / tick
}

static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn on_signal(_: i32) {
    STOP.store(true, std::sync::atomic::Ordering::SeqCst);
}

fn catch_signals() {
    // SAFETY: the handler only stores to an atomic.
    unsafe {
        let h = on_signal as extern "C" fn(i32) as libc::sighandler_t;
        libc::signal(libc::SIGINT, h);
        libc::signal(libc::SIGTERM, h);
    }
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "hecate_lens=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("list") => list(&args),
        Some("offer") => offer(&args),
        Some("still") => still(&args),
        Some("cast") => cast(&args),
        Some("preview") => preview(&args),
        _ => {
            eprint!("{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(e) = r {
        eprintln!("hecate-lens: {e}");
        std::process::exit(1);
    }
}

fn list(args: &[String]) -> Result<(), String> {
    let s = hecate_lens::list().map_err(|e| e.to_string())?;
    if flag(args, "--json") {
        println!("{}", serde_json::to_string_pretty(&s).unwrap());
        return Ok(());
    }
    for o in &s.outputs {
        println!(
            "output   {:<12} {}x{} @{:.2} Hz  {}",
            o.name,
            o.width,
            o.height,
            f64::from(o.refresh_mhz) / 1000.0,
            o.description
        );
    }
    for t in &s.toplevels {
        println!("toplevel {:<12} {:<20} {}", t.identifier, t.app_id, t.title);
    }
    Ok(())
}

fn offer(args: &[String]) -> Result<(), String> {
    let o = hecate_lens::offer(&source(args)?).map_err(|e| e.to_string())?;
    println!("{}", serde_json::to_string_pretty(&o).unwrap());
    Ok(())
}

fn still(args: &[String]) -> Result<(), String> {
    let mut o = StillOptions::new(source(args)?);
    o.cursor = flag(args, "--cursor");
    let path = PathBuf::from(arg(args, "-o").unwrap_or_else(|| "hecate-lens.png".into()));
    let t = Instant::now();
    let img = hecate_lens::still(&o).map_err(|e| e.to_string())?;
    let captured = t.elapsed();
    img.write_png(&path).map_err(|e| e.to_string())?;
    println!(
        "{} {}x{} captured in {:.1} ms, written in {:.1} ms",
        path.display(),
        img.width,
        img.height,
        captured.as_secs_f64() * 1e3,
        (t.elapsed() - captured).as_secs_f64() * 1e3
    );
    Ok(())
}

fn cast(args: &[String]) -> Result<(), String> {
    let mut o = CastOptions::new(source(args)?);
    o.cursor = match arg(args, "--cursor").as_deref() {
        None | Some("embedded") => CursorMode::Embedded,
        Some("hidden") => CursorMode::Hidden,
        Some("metadata") => CursorMode::Metadata,
        Some(x) => return Err(format!("unknown cursor mode {x}")),
    };
    if let Some(f) = arg(args, "--max-fps") {
        o.max_fps = f.parse().map_err(|_| "bad --max-fps")?;
    }
    o.dmabuf = !flag(args, "--no-dmabuf");
    if let Some(n) = arg(args, "--node-name") {
        o.node_name = n;
    }
    let seconds: Option<f64> = arg(args, "--seconds").and_then(|s| s.parse().ok());
    catch_signals();
    let cpu0 = cpu_ns();
    let t0 = Instant::now();
    let mut c = Cast::start(o).map_err(|e| e.to_string())?;
    let info = c.info().clone();
    println!("NODE {}", info.node_id);
    std::io::stdout().flush().ok();
    eprintln!("hecate-lens: {info:?}");
    let events = c.take_events().unwrap();
    let mut last = (Instant::now(), c.stats(), cpu_ns());
    let mut first_frame: Option<Instant> = None;
    let mut last_frame = (Instant::now(), 0u64);
    let mut buffers = None;
    let mut reason = None;
    while !STOP.load(std::sync::atomic::Ordering::SeqCst) {
        if seconds.is_some_and(|s| t0.elapsed().as_secs_f64() >= s) {
            break;
        }
        match events.recv_timeout(Duration::from_millis(200)) {
            Ok(CastEvent::Stopped(r)) => {
                reason = Some(format!("{r:?}"));
                break;
            }
            Ok(CastEvent::Format { buffers: b, .. }) => {
                eprintln!("hecate-lens: format {b:?}");
                buffers = Some(format!("{b:?}"));
            }
            Ok(e) => eprintln!("hecate-lens: {e:?}"),
            Err(_) => (),
        }
        let st = c.stats();
        if first_frame.is_none() && st.frames > 0 {
            first_frame = Some(Instant::now());
        }
        if st.frames != last_frame.1 {
            last_frame = (Instant::now(), st.frames);
        }
        if last.0.elapsed() >= Duration::from_secs(5) {
            let dt = last.0.elapsed().as_secs_f64();
            let cpu = cpu_ns();
            eprintln!(
                "hecate-lens: {:.1} fps, cpu {:.2}% of one core, {:?}",
                (st.frames - last.1.frames) as f64 / dt,
                (cpu - last.2) as f64 / 1e9 / dt * 100.0,
                st
            );
            last = (Instant::now(), st, cpu);
        }
    }
    let st = c.stats();
    let elapsed = t0.elapsed().as_secs_f64();
    let cpu = (cpu_ns() - cpu0) as f64 / 1e9;
    c.stop();
    // Frame rate while frames flowed (from the first to the last one seen).
    let active = first_frame
        .map(|f| last_frame.0.duration_since(f).as_secs_f64())
        .unwrap_or(0.0);
    let summary = serde_json::json!({
        "node": info.node_id,
        "size": format!("{}x{}", info.width, info.height),
        "cursor": info.cursor,
        "buffers": buffers,
        "seconds": elapsed,
        "fps": if active >= 1.0 { Some(st.frames as f64 / active) } else { None },
        "cpu_pct_one_core": cpu / elapsed * 100.0,
        "stats": st,
        "stopped": reason.unwrap_or_else(|| "Requested".into()),
    });
    println!("SUMMARY {summary}");
    Ok(())
}

fn preview(args: &[String]) -> Result<(), String> {
    let mut o = PreviewOptions::new(source(args)?);
    if let Some(f) = arg(args, "--fps") {
        o.fps = f.parse().map_err(|_| "bad --fps")?;
    }
    if let Some(s) = arg(args, "--max-size") {
        let (w, h) = s.split_once('x').ok_or("bad --max-size")?;
        o.max_size = Some((
            w.parse().map_err(|_| "bad --max-size")?,
            h.parse().map_err(|_| "bad --max-size")?,
        ));
    }
    let frames: usize = arg(args, "--frames").and_then(|s| s.parse().ok()).unwrap_or(5);
    let dir = arg(args, "-o").map(PathBuf::from);
    if let Some(d) = &dir {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let t0 = Instant::now();
    let p = Preview::start(o, move |e| {
        let _ = tx.send(e);
    })
    .map_err(|e| e.to_string())?;
    let mut n = 0;
    while n < frames {
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(PreviewEvent::Frame(img)) => {
                n += 1;
                println!(
                    "frame {n} {}x{} at {:.0} ms",
                    img.width,
                    img.height,
                    t0.elapsed().as_secs_f64() * 1e3
                );
                if let Some(d) = &dir {
                    img.write_png(&d.join(format!("preview-{n:03}.png")))
                        .map_err(|e| e.to_string())?;
                }
            }
            Ok(PreviewEvent::Stopped(e)) => return Err(format!("preview stopped: {e:?}")),
            Err(_) => return Err("no frame for 10 s (a still source sends none after its first)".into()),
        }
    }
    p.stop();
    Ok(())
}
