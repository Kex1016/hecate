//! What every engine binary shares: the commands, the clock and the JSON it prints.
//!
//!   <engine> render FILE OUT_PREFIX SCALE PAGE...   write PPM per page
//!   <engine> text   FILE PAGE...                    characters with boxes
//!   <engine> info   FILE                            pages, outline, links, form fields
//!   <engine> bench  FILE SCALE MAX_PAGES            first page, then page after page
//!   <engine> jump   FILE SCALE                      pages in a scattered order
//!
//! The password comes from PDF_PASSWORD. The file is opened once and handed over as bytes, the way
//! a sandboxed process would get it.

use std::io::Write;
use std::time::Instant;

use serde_json::{Value, json};

pub struct Image {
    pub w: usize,
    pub h: usize,
    /// RGB, three bytes a pixel.
    pub rgb: Vec<u8>,
}

pub struct Char {
    pub c: String,
    /// x0, y0, x1, y1 in points from the top left of the page.
    pub b: [f64; 4],
}

#[derive(Default)]
pub struct Info {
    pub outline: Option<usize>,
    pub links: Option<usize>,
    pub fields: Option<usize>,
}

pub trait Doc {
    fn pages(&self) -> usize;
    fn render(&self, page: usize, scale: f32) -> Result<Image, String>;
    fn text(&self, page: usize) -> Result<Vec<Char>, String>;
    fn info(&self) -> Info;
}

fn rss(key: &str) -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with(key))
                .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        })
        .unwrap_or(0)
}

fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 100_000.0).round() / 100.0
}

/// Runs the command line. `with` opens the bytes and lends the document to the callback, because
/// two of the engines borrow from what they opened.
pub fn run(with: impl Fn(&[u8], Option<&str>, &mut dyn FnMut(&dyn Doc)) -> Result<(), String>) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let password = std::env::var("PDF_PASSWORD").ok();
    let (cmd, file) = (args[0].as_str(), args[1].as_str());
    let base = rss("VmRSS");
    let bytes = std::fs::read(file).expect("read");
    let started = Instant::now();
    let mut out = json!({});
    let res = with(&bytes, password.as_deref(), &mut |doc| {
        let open = ms(started);
        out = match cmd {
            "render" => {
                let scale: f32 = args[3].parse().unwrap();
                let mut pages = vec![];
                for p in args[4..].iter().map(|p| p.parse::<usize>().unwrap()) {
                    if p >= doc.pages() {
                        continue;
                    }
                    let t = Instant::now();
                    match doc.render(p, scale) {
                        Ok(i) => {
                            let took = ms(t);
                            let path = format!("{}-{p}.ppm", args[2]);
                            let mut f = std::fs::File::create(&path).unwrap();
                            write!(f, "P6\n{} {}\n255\n", i.w, i.h).unwrap();
                            f.write_all(&i.rgb).unwrap();
                            pages.push(json!({"page": p, "ms": took, "w": i.w, "h": i.h}));
                        }
                        Err(e) => pages.push(json!({"page": p, "error": e})),
                    }
                }
                json!({"n": doc.pages(), "pages": pages})
            }
            "text" => {
                let mut pages = vec![];
                for p in args[2..].iter().map(|p| p.parse::<usize>().unwrap()) {
                    if p >= doc.pages() {
                        continue;
                    }
                    let t = Instant::now();
                    match doc.text(p) {
                        Ok(chars) => {
                            let took = ms(t);
                            let chars: Vec<Value> = chars
                                .iter()
                                .map(|c| json!([c.c, c.b.map(|v| (v * 100.0).round() / 100.0)]))
                                .collect();
                            pages.push(json!({"page": p, "ms": took, "chars": chars}));
                        }
                        Err(e) => pages.push(json!({"page": p, "error": e})),
                    }
                }
                json!({"n": doc.pages(), "pages": pages})
            }
            "info" => {
                let i = doc.info();
                json!({"n": doc.pages(), "outline": i.outline, "links": i.links, "fields": i.fields})
            }
            "bench" => {
                let scale: f32 = args[2].parse().unwrap();
                let max: usize = args[3].parse().unwrap();
                let _ = doc.render(0, scale);
                let first = ms(started);
                let first_rss = rss("VmHWM");
                let mut each = vec![];
                for p in 1..doc.pages().min(max) {
                    let t = Instant::now();
                    let _ = doc.render(p, scale);
                    each.push(ms(t));
                }
                json!({"n": doc.pages(), "open": open, "first": first, "each": each,
                       "base_kb": base, "first_kb": first_rss, "peak_kb": rss("VmHWM"), "end_kb": rss("VmRSS")})
            }
            "jump" => {
                let scale: f32 = args[2].parse().unwrap();
                let n = doc.pages();
                let _ = doc.render(0, scale);
                let mut each = vec![];
                for k in 1..=20usize {
                    let p = (k * 7919) % n;
                    let t = Instant::now();
                    let _ = doc.render(p, scale);
                    each.push(ms(t));
                }
                json!({"n": n, "open": open, "each": each})
            }
            other => panic!("unknown command {other}"),
        };
        out["open"] = json!(open);
    });
    if let Err(e) = res {
        out = json!({"open_error": e});
    }
    println!("{out}");
}

/// Font lookup for text whose font is not in the file, through fontconfig's own tool. The two
/// engines without a font search of their own (hayro, and MuPDF for Asian text) are given this.
pub fn fc_match(pattern: &str) -> Option<(String, u32)> {
    let out = std::process::Command::new("fc-match")
        .args(["-f", "%{file}#%{index}", pattern])
        .output()
        .ok()?;
    let s = String::from_utf8(out.stdout).ok()?;
    let (file, index) = s.rsplit_once('#')?;
    Some((file.into(), index.parse().unwrap_or(0)))
}
