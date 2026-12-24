//! How fast the terminal takes in output and makes frames, without a window:
//!
//!   cargo run --release -p hecate-seance --example speed
//!
//! Frames are taken as soon as they are made, so this is the most a window could ask for.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use futures::executor::block_on;
use hecate_seance::widget::{Event, Options, Program, Size, Term, Zoom};

/// Bytes of output for each kind.
const MUCH: usize = 64 << 20;

fn main() {
    haiiro_iced::fonts::load();
    let file = std::env::temp_dir().join(format!("seance-speed-{}", std::process::id()));
    println!(
        "{:<34} {:>8} {:>8} {:>10} {:>9}",
        "", "MB/s", "frames", "CPU/frame", "memory"
    );
    for (cols, rows, zoom) in [(80, 24, Zoom::One), (200, 60, Zoom::One), (120, 33, Zoom::Two)] {
        let size = Size { cols, rows, zoom };
        for (what, text) in [
            ("plain lines", lines()),
            ("coloured lines", coloured()),
            ("a new screen each time", screens(size)),
        ] {
            std::fs::write(&file, text.repeat(MUCH / text.len())).unwrap();
            // a window that is never drawn takes no frames, so this is the output alone
            let (still, ..) = run(size, &file, false);
            let (all, frames, memory) = run(size, &file, true);
            println!(
                "{:<40} {:>10.0} {:>12.0} {frames:>8} {memory:>6} MB",
                format!("{cols}x{rows} {zoom:?}, {what}"),
                MUCH as f64 / 1e6 / still.as_secs_f64(),
                MUCH as f64 / 1e6 / all.as_secs_f64(),
            );
        }
    }
    let _ = std::fs::remove_file(file);
}

/// Until the program ends: how long that took, how many frames were made, and the memory then.
fn run(size: Size, file: &std::path::Path, drawn: bool) -> (Duration, u32, u64) {
    let (term, mut events) = Term::open(Options {
        program: Program::Command {
            program: "cat".into(),
            args: vec![file.into()],
        },
        size,
        ..Options::default()
    })
    .unwrap();
    let began = Instant::now();
    let mut frames = 0;
    while let Some(event) = block_on(events.next()) {
        match event {
            Event::Frame => {
                frames += 1;
                if drawn {
                    term.drawn(&term.frame());
                }
            }
            Event::Exit(_) => break,
            _ => {}
        }
    }
    (began.elapsed(), frames, memory())
}

fn lines() -> String {
    (0..2000).fold(String::new(), |mut out, n| {
        let _ = writeln!(
            out,
            "{n:>6}  the quick brown fox jumps over the lazy dog, line after line"
        );
        out
    })
}

fn coloured() -> String {
    (0..2000).fold(String::new(), |mut out, n| {
        let _ = writeln!(
            out,
            "\x1b[1;{}m{n:>6}\x1b[0m \x1b[38;5;{}mcrates\x1b[0m/\x1b[4mhecate-seance\x1b[0m/src \x1b[38;2;{};120;200m│ é 日本 │\x1b[0m",
            31 + n % 7,
            n % 256,
            n % 256
        );
        out
    })
}

/// Every cell another letter and colour, as a full screen program that redraws all of it.
fn screens(size: Size) -> String {
    (0..40).fold(String::new(), |mut out, screen: u32| {
        out.push_str("\x1b[H");
        for cell in 0..u32::from(size.cols) * u32::from(size.rows) {
            let n = cell * 7 + screen * 13;
            let letter = char::from(b'!' + (n % 90) as u8);
            let _ = write!(out, "\x1b[38;5;{};48;5;{}m{letter}", n % 256, (n / 3) % 256);
        }
        out
    })
}

fn memory() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kb = status.lines().find_map(|l| {
        l.strip_prefix("VmRSS:")?
            .trim()
            .strip_suffix(" kB")?
            .trim()
            .parse::<u64>()
            .ok()
    });
    kb.unwrap_or(0) / 1024
}
