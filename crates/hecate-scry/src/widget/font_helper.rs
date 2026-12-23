//! Font files from outside are read and drawn in a process of their own: this program started
//! again with [`FLAG`], with a limit on its memory and its time. A file that asks for more, or
//! trips a reader up, takes that process with it and nothing else.
//!
//! The program that embeds the widget calls [`run_if_asked`] before anything else.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::font::{self, Bitmap, Face, Pen};

/// The first argument that makes a program the helper.
pub const FLAG: &str = "--font-helper";
/// Heap and other private memory of the helper.
const MEMORY: u64 = 768 << 20;
const CPU_SECONDS: u64 = 10;
/// How long one answer may take.
const WAIT: Duration = Duration::from_secs(6);
/// The biggest answer: five lines at their widest and a full board of letters stay under it.
const MAX_ANSWER: u64 = 96 << 20;
/// How many times its size a letter's picture may be wide.
const CELL_WIDE: f32 = 3.0;
/// Before the answer, so that nothing printed on the way is taken for it.
const MARK: &[u8] = b"\0hecate-font\0";

pub(super) const TOO_MUCH: &str = "this font takes more memory or time than scry gives a font";
const CANNOT_DRAW: &str = "scry can read this font but can't draw it (it may lack a postscript name)";
const STOPPED: &str = "stopped";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) enum Ask {
    Face,
    /// Lines at (pixels, words) and single letters, all in one colour.
    Draw {
        rows: Vec<(f32, String)>,
        cells: Vec<char>,
        cell: f32,
        ink: u32,
    },
    Thumbnail {
        width: u32,
        height: u32,
    },
    #[cfg(test)]
    Hang,
    #[cfg(test)]
    Hog,
}

/// What the helper says about a face; the parent works out the rest.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Told {
    family: String,
    style: String,
    weight: u16,
    glyphs: u16,
    format: String,
    faces: u32,
    version: Option<String>,
    licence: Option<String>,
    chars: String,
}

#[derive(Debug, Serialize, Deserialize)]
enum Header {
    Face(Told),
    /// The size of each picture, whose bytes follow in this order; `None` for no picture.
    Pictures(Vec<Option<(u32, u32)>>),
    Refused(String),
}

/// What a program says about itself in a font, made safe to draw and short.
fn said(s: &str) -> String {
    s.chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(c,
                    '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                    | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{feff}' | '\u{e0000}'..='\u{e0fff}')
        })
        .take(80)
        .collect()
}

/// For a test binary, which has no `main` that calls [`run_if_asked`]: the arguments that
/// make it run a test of its own that calls [`serve_as_a_test`].
static TEST_HELPER: OnceLock<&'static [&'static str]> = OnceLock::new();
const IN_TEST: &str = "HECATE_FONT_HELPER_TEST";

#[doc(hidden)]
pub fn use_test_helper(args: &'static [&'static str]) {
    let _ = TEST_HELPER.set(args);
}

#[doc(hidden)]
pub fn serve_as_a_test() {
    if std::env::var_os(IN_TEST).is_some() {
        std::process::exit(serve());
    }
}

fn command() -> Command {
    // this library's own tests
    #[cfg(test)]
    use_test_helper(&["widget::font_helper::tests::serve_for_a_test"]);
    // the running program, also when its file has been replaced since
    let mut c = Command::new("/proc/self/exe");
    match TEST_HELPER.get() {
        Some(args) => c
            .args(["--ignored", "--exact", "--nocapture", "--test-threads=1", "-q"])
            .args(*args)
            .env(IN_TEST, "1"),
        None => c.arg(FLAG),
    };
    c
}

/// Ask a helper about `data`. Setting `stop` kills it. Blocks.
fn exchange(ask: &Ask, data: Arc<Vec<u8>>, stop: &AtomicBool) -> Result<(Header, Vec<u8>), &'static str> {
    const BROKEN: &str = "scry couldn't start its font reader";
    let mut child = command()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| BROKEN)?;
    let mut stdin = child.stdin.take().ok_or(BROKEN)?;
    let stdout = child.stdout.take().ok_or(BROKEN)?;
    let header = serde_json::to_vec(ask).map_err(|_| BROKEN)?;
    // on their own threads: a full pipe either way must not stall the clock
    let writer = std::thread::spawn(move || {
        let _ = stdin
            .write_all(&(header.len() as u32).to_le_bytes())
            .and_then(|()| stdin.write_all(&header))
            .and_then(|()| stdin.write_all(&data));
    });
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.take(MAX_ANSWER).read_to_end(&mut out);
        out
    });
    let until = Instant::now() + WAIT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < until && !stop.load(Ordering::Relaxed) => {
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => break None,
        }
    };
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let _ = writer.join();
    let out = reader.join().unwrap_or_default();
    if stop.load(Ordering::Relaxed) {
        return Err(STOPPED);
    }
    if !status.is_some_and(|s| s.success()) {
        return Err(TOO_MUCH);
    }
    let at = out.windows(MARK.len()).position(|w| w == MARK).ok_or(TOO_MUCH)? + MARK.len();
    let (length, rest) = out[at..].split_first_chunk::<4>().ok_or(TOO_MUCH)?;
    let length = u32::from_le_bytes(*length) as usize;
    let header = rest.get(..length).ok_or(TOO_MUCH)?;
    let header: Header = serde_json::from_slice(header).map_err(|_| TOO_MUCH)?;
    Ok((header, rest[length..].to_vec()))
}

/// What the file says about its first face. Blocks.
pub(super) fn face(data: Arc<Vec<u8>>, stop: &AtomicBool) -> Result<Face, String> {
    match exchange(&Ask::Face, data, stop)? {
        (Header::Face(t), _) => {
            let mut chars: Vec<char> = t.chars.chars().collect();
            chars.sort_unstable();
            chars.dedup();
            let (covers, lacks) = font::coverage(&chars);
            Ok(Face {
                family: said(&t.family),
                style: said(&t.style),
                weight: t.weight,
                glyphs: t.glyphs,
                format: ["truetype font", "opentype font", "font collection"]
                    .into_iter()
                    .find(|f| *f == t.format)
                    .unwrap_or("font"),
                faces: t.faces,
                version: t.version.as_deref().map(said),
                licence: t.licence.as_deref().map(said),
                covers,
                lacks,
                chars: Arc::new(chars),
            })
        }
        (Header::Refused(why), _) => Err(why),
        _ => Err(TOO_MUCH.into()),
    }
}

/// The pictures a [`Ask::Draw`] or [`Ask::Thumbnail`] asks for, in its order. Blocks.
pub(super) fn pictures(
    ask: &Ask,
    data: Arc<Vec<u8>>,
    stop: &AtomicBool,
) -> Result<Vec<Option<Bitmap>>, String> {
    match exchange(ask, data, stop)? {
        (Header::Pictures(sizes), bytes) => {
            let mut found = Vec::with_capacity(sizes.len());
            let mut at = 0;
            for size in sizes {
                found.push(match size {
                    Some((width, height)) => {
                        let length = width as usize * height as usize * 4;
                        let own = bytes.get(at..).and_then(|rest| rest.get(..length));
                        let Some(own) = own.filter(|_| length > 0) else {
                            return Err(TOO_MUCH.into());
                        };
                        at += length;
                        // a copy of its own: splitting the answer would leave each picture
                        // holding the memory of all that follow it
                        let rgba = own.to_vec();
                        Some(Bitmap { width, height, rgba })
                    }
                    None => None,
                });
            }
            Ok(found)
        }
        (Header::Refused(why), _) => Err(why),
        _ => Err(TOO_MUCH.into()),
    }
}

/// Become the helper when the program was started as one, and end with it. Call first thing.
pub fn run_if_asked() {
    if std::env::args_os().nth(1).is_some_and(|a| a == FLAG) {
        std::process::exit(serve());
    }
}

fn limit(what: libc::__rlimit_resource_t, to: u64) {
    let limit = libc::rlimit {
        rlim_cur: to,
        rlim_max: to,
    };
    // SAFETY: a plain system call with a valid pointer; a refusal leaves the old limit.
    unsafe {
        libc::setrlimit(what, &limit);
    }
}

/// One question on standard input, one answer on standard output.
fn serve() -> i32 {
    // before anything of the file is looked at
    limit(libc::RLIMIT_DATA, MEMORY);
    limit(libc::RLIMIT_CPU, CPU_SECONDS);
    limit(libc::RLIMIT_CORE, 0);
    let mut input = std::io::stdin().lock();
    let mut length = [0u8; 4];
    if input.read_exact(&mut length).is_err() {
        return 2;
    }
    let mut header = vec![0u8; u32::from_le_bytes(length) as usize];
    if input.read_exact(&mut header).is_err() {
        return 2;
    }
    let Ok(ask) = serde_json::from_slice::<Ask>(&header) else {
        return 2;
    };
    let mut data = Vec::new();
    if input.read_to_end(&mut data).is_err() {
        return 2;
    }
    let (header, pictures) = answer(ask, Arc::new(data));
    let Ok(header) = serde_json::to_vec(&header) else {
        return 2;
    };
    let mut out = std::io::stdout().lock();
    let sent = out
        .write_all(MARK)
        .and_then(|()| out.write_all(&(header.len() as u32).to_le_bytes()))
        .and_then(|()| out.write_all(&header))
        .and_then(|()| pictures.iter().try_for_each(|p| out.write_all(&p.rgba)))
        .and_then(|()| out.flush());
    if sent.is_ok() { 0 } else { 2 }
}

fn answer(ask: Ask, data: Arc<Vec<u8>>) -> (Header, Vec<Bitmap>) {
    let refused = |why: &str| (Header::Refused(why.to_owned()), Vec::new());
    let shown = |drawn: Vec<Option<Bitmap>>| {
        let sizes = drawn
            .iter()
            .map(|b| b.as_ref().map(|b| (b.width, b.height)))
            .collect();
        (Header::Pictures(sizes), drawn.into_iter().flatten().collect())
    };
    match ask {
        Ask::Face => match font::read(&data) {
            Ok(f) => (
                Header::Face(Told {
                    family: f.family,
                    style: f.style,
                    weight: f.weight,
                    glyphs: f.glyphs,
                    format: f.format.to_owned(),
                    faces: f.faces,
                    version: f.version,
                    licence: f.licence,
                    chars: f.chars.iter().collect(),
                }),
                Vec::new(),
            ),
            Err(why) => refused(why),
        },
        Ask::Draw {
            rows,
            cells,
            cell,
            ink,
        } => {
            let Some(mut pen) = Pen::new(data) else {
                return refused(CANNOT_DRAW);
            };
            let mut drawn: Vec<Option<Bitmap>> =
                rows.iter().map(|(px, words)| pen.draw(words, *px, ink)).collect();
            let widest = (cell * CELL_WIDE).ceil() as u32;
            drawn.extend(
                cells
                    .iter()
                    .map(|c| pen.draw_in(&c.to_string(), cell, ink, widest)),
            );
            shown(drawn)
        }
        Ask::Thumbnail { width, height } => match font::card(data, width, height) {
            Some(b) => shown(vec![Some(b)]),
            None => refused(CANNOT_DRAW),
        },
        #[cfg(test)]
        Ask::Hang => loop {
            std::hint::spin_loop();
        },
        #[cfg(test)]
        Ask::Hog => {
            let mut hoard = Vec::new();
            loop {
                hoard.push(vec![1u8; 64 << 20]);
                std::hint::black_box(&hoard);
            }
        }
    }
}

#[cfg(test)]
mod tests;
