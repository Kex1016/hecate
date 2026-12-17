//! `hecate-memento`: **Memento**, hecate's screen recorder.
//!
//! ```text
//! hecate-memento record (--output NAME | --window ID | --region X,Y,WxH) [options]
//! hecate-memento replay --seconds N (--output NAME | …) [options]
//! hecate-memento probe
//!
//! options: --codec h264|h265|av1  --container mp4|mkv  --quality small|balanced|high|lossless
//!          --fps N  --cursor|--no-cursor  --system-audio  --mic  --dir FOLDER
//! ```
//!
//! Video comes from Lens (hecate's capture library) as a PipeWire node; sound straight from
//! PipeWire (the default output's monitor and the default input), mixed in the pipeline; both
//! are encoded with GStreamer, on the GPU through VA-API when it can, else with x264.
//!
//! The shell's recorder service runs it and talks over stdin (`stop`, `pause`, `resume`,
//! `save`) and stdout (one JSON event per line; see `hecate_memento_model::Event`). Closing
//! stdin, SIGINT and SIGTERM all finish the file properly. A stopped Memento is not running at
//! all, so it costs nothing at idle.

mod encoders;
mod pause;
mod pipeline;
mod replay;
mod ring;
mod run;

use hecate_memento_model::Options;

const USAGE: &str = "usage: hecate-memento record|replay (--output NAME | --window ID | --region X,Y,WxH) \
[--seconds N] [--codec h264|h265|av1] [--container mp4|mkv] [--quality small|balanced|high|lossless] \
[--fps N] [--cursor|--no-cursor] [--system-audio] [--mic] --dir FOLDER\n       hecate-memento probe";

fn main() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("MEMENTO_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("probe") => {
            if let Err(e) = gstreamer::init() {
                eprintln!("GStreamer: {e}");
                std::process::exit(1);
            }
            println!("{}", encoders::probe());
        }
        Some("-h" | "--help") | None => {
            println!("{USAGE}");
        }
        Some(_) => match Options::parse(&args) {
            Ok(opts) => std::process::exit(run::run(opts)),
            Err(e) => {
                eprintln!("hecate-memento: {e}\n{USAGE}");
                std::process::exit(2);
            }
        },
    }
}
