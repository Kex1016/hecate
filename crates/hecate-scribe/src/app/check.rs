//! Checks on save (plan part 10a, ScribeInsert board): TOML, JSON and YAML parse in process,
//! Nix through `nix-instantiate --parse`, hecate's own `config.toml` through `hecate validate`.
//! A failed check marks the line and says why; it never stops the save.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long an outside checker may take.
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Toml,
    Json,
    Yaml,
    Nix,
    /// `~/.config/hecate/config.toml`: TOML, then hecate's own parser.
    Hecate,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Toml => "toml",
            Kind::Json => "json",
            Kind::Yaml => "yaml",
            Kind::Nix => "nix",
            Kind::Hecate => "hecate",
        }
    }
}

/// A failed check: where (0-based line and column, when known) and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub kind: Kind,
    pub line: Option<usize>,
    pub col: Option<usize>,
    pub message: String,
}

/// Which check a file gets, by its name, else by the syntax it is highlighted as.
pub fn kind_for(path: Option<&Path>, syntax: &str, config: &Path) -> Option<Kind> {
    if let Some(p) = path {
        if p == config.join("hecate/config.toml") {
            return Some(Kind::Hecate);
        }
        let ext = p
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "toml" => return Some(Kind::Toml),
            "json" => return Some(Kind::Json),
            "yaml" | "yml" => return Some(Kind::Yaml),
            "nix" => return Some(Kind::Nix),
            _ => {}
        }
        if p.file_name().is_some_and(|n| n == "flake.lock") {
            return Some(Kind::Json);
        }
    }
    match syntax.to_ascii_lowercase().as_str() {
        "toml" => Some(Kind::Toml),
        "json" => Some(Kind::Json),
        "yaml" => Some(Kind::Yaml),
        "nix" => Some(Kind::Nix),
        _ => None,
    }
}

fn line_col(text: &str, byte: usize) -> (usize, usize) {
    let mut byte = byte.min(text.len());
    while !text.is_char_boundary(byte) {
        byte -= 1;
    }
    let before = &text[..byte];
    let line = before.matches('\n').count();
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count());
    (line, col)
}

fn toml(text: &str) -> Option<Report> {
    let e = text.parse::<toml::Table>().err()?;
    let (line, col) = e.span().map(|s| line_col(text, s.start)).unzip();
    Some(Report {
        kind: Kind::Toml,
        line,
        col,
        message: e.message().trim().to_string(),
    })
}

fn json(text: &str) -> Option<Report> {
    let e = serde_json::from_str::<serde_json::Value>(text).err()?;
    let msg = e.to_string();
    let msg = msg.split(" at line ").next().unwrap_or(&msg).to_string();
    Some(Report {
        kind: Kind::Json,
        line: (e.line() > 0).then(|| e.line() - 1),
        col: (e.line() > 0).then(|| e.column().saturating_sub(1)),
        message: msg,
    })
}

fn yaml(text: &str) -> Option<Report> {
    let e = yaml_rust::YamlLoader::load_from_str(text).err()?;
    let m = e.marker();
    let msg = e.to_string();
    let msg = msg.split(" at line ").next().unwrap_or(&msg).to_string();
    Some(Report {
        kind: Kind::Yaml,
        line: Some(m.line().saturating_sub(1)),
        col: Some(m.col()),
        message: msg,
    })
}

/// Runs a checker with `input` on stdin; `None` when it isn't installed or took too long.
/// Returns its exit success and stderr.
fn run(mut cmd: Command, input: &[u8]) -> Option<(bool, String)> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let input = input.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let mut stderr = child.stderr.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = stderr.by_ref().take(64 * 1024).read_to_end(&mut s);
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() < TIMEOUT => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let _ = writer.join();
    let err = reader.join().unwrap_or_default();
    Some((status.success(), String::from_utf8_lossy(&err).into_owned()))
}

/// Strips terminal colours.
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            if it.peek() == Some(&'[') {
                it.next();
                for d in it.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Reads `nix-instantiate --parse`'s error: the first `error:` line and `«stdin»:L:C`.
pub fn parse_nix_error(stderr: &str) -> Report {
    let s = plain(stderr);
    let message = s
        .lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("error:"))
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .or_else(|| {
            // Newer Nix puts the words on the next line.
            let mut lines = s.lines().map(str::trim).skip_while(|l| !l.starts_with("error:"));
            lines.next();
            lines
                .find(|l| !l.is_empty() && !l.starts_with("at "))
                .map(str::to_string)
        })
        .unwrap_or_else(|| {
            s.lines()
                .next()
                .unwrap_or("nix could not parse it")
                .trim()
                .to_string()
        });
    let re = regex::Regex::new(r"«stdin»:(\d+):(\d+)").expect("valid");
    let (line, col) = re
        .captures(&s)
        .map(|c| {
            (
                c[1].parse::<usize>().ok().map(|l| l.saturating_sub(1)),
                c[2].parse::<usize>().ok().map(|c| c.saturating_sub(1)),
            )
        })
        .unwrap_or((None, None));
    Report {
        kind: Kind::Nix,
        line,
        col,
        message,
    }
}

fn nix(text: &str) -> Option<Report> {
    let mut cmd = Command::new("nix-instantiate");
    cmd.args(["--parse", "-"]);
    let (ok, err) = run(cmd, text.as_bytes())?;
    (!ok).then(|| parse_nix_error(&err))
}

/// Reads `hecate validate`'s error (`<file>: <message>`, the TOML or schema error inside).
pub fn parse_hecate_error(stderr: &str, file: &str) -> Report {
    let s = plain(stderr);
    let first = s.trim();
    let msg = first
        .strip_prefix(file)
        .and_then(|m| m.strip_prefix(':'))
        .unwrap_or(first)
        .trim();
    let re = regex::Regex::new(r"line (\d+),? column (\d+)").expect("valid");
    let (line, col) = re
        .captures(msg)
        .map(|c| {
            (
                c[1].parse::<usize>().ok().map(|l| l.saturating_sub(1)),
                c[2].parse::<usize>().ok().map(|c| c.saturating_sub(1)),
            )
        })
        .unwrap_or((None, None));
    let message = msg
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty() && !l.starts_with('|') && !l.chars().all(|c| c == '^' || c == ' '))
        .unwrap_or(msg)
        .to_string();
    Report {
        kind: Kind::Hecate,
        line,
        col,
        message,
    }
}

fn hecate(text: &str) -> Option<Report> {
    if let Some(r) = toml(text) {
        return Some(Report {
            kind: Kind::Hecate,
            ..r
        });
    }
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let tmp = tempfile_in(&dir, text.as_bytes())?;
    let file = tmp.to_string_lossy().into_owned();
    let mut cmd = Command::new("hecate");
    cmd.args(["validate", &file]);
    let out = run(cmd, b"");
    let _ = std::fs::remove_file(&tmp);
    let (ok, err) = out?;
    (!ok).then(|| parse_hecate_error(&err, &file))
}

/// A private file (0600, created new) holding `bytes`, for a checker that wants a path.
fn tempfile_in(dir: &Path, bytes: &[u8]) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::OpenOptionsExt;
    for n in 0..16 {
        let p = dir.join(format!(".scribe-check-{}-{n}.toml", std::process::id()));
        let f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&p);
        if let Ok(mut f) = f {
            f.write_all(bytes).ok()?;
            return Some(p);
        }
    }
    None
}

/// Checks `text` as `kind`: `None` when it is fine (or the checker isn't there). Blocking for
/// Nix and hecate (up to five seconds): run it off the UI thread.
pub fn check(kind: Kind, text: &str) -> Option<Report> {
    match kind {
        Kind::Toml => toml(text),
        Kind::Json => json(text),
        Kind::Yaml => yaml(text),
        Kind::Nix => nix(text),
        Kind::Hecate => hecate(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_check() {
        let cfg = Path::new("/home/u/.config");
        assert_eq!(
            kind_for(Some(Path::new("/home/u/.config/hecate/config.toml")), "TOML", cfg),
            Some(Kind::Hecate)
        );
        assert_eq!(kind_for(Some(Path::new("/a/b.yml")), "", cfg), Some(Kind::Yaml));
        assert_eq!(
            kind_for(Some(Path::new("/a/flake.lock")), "", cfg),
            Some(Kind::Json)
        );
        assert_eq!(kind_for(Some(Path::new("/a/x")), "Nix", cfg), Some(Kind::Nix));
        assert_eq!(kind_for(None, "Rust", cfg), None);
    }

    #[test]
    fn toml_errors_have_a_line_and_column() {
        let text = "[editor]\nprepend_keymap = [\n    { on = \"x\", run = \"find, desc = \"find\" },\n]\n";
        let r = check(Kind::Toml, text).unwrap();
        assert_eq!(r.line, Some(2));
        assert!(r.col.is_some());
        assert!(!r.message.is_empty());
        assert_eq!(check(Kind::Toml, "a = 1\n"), None);
    }

    #[test]
    fn json_and_yaml_errors() {
        let r = check(Kind::Json, "{\n  \"a\": 1,\n  \"b\" 2\n}").unwrap();
        assert_eq!(r.line, Some(2));
        assert!(!r.message.contains(" at line "), "{}", r.message);
        assert_eq!(check(Kind::Json, "[1, 2]"), None);
        let r = check(Kind::Yaml, "a: 1\nb: [1, 2\nc: 3\n").unwrap();
        assert!(r.line.is_some());
        assert_eq!(check(Kind::Yaml, "a: 1\nb:\n  - x\n"), None);
    }

    #[test]
    fn reads_nix_errors() {
        let old = "error: syntax error, unexpected '}', expecting ';', at «stdin»:3:1\n";
        let r = parse_nix_error(old);
        assert_eq!((r.line, r.col), (Some(2), Some(0)));
        assert!(r.message.starts_with("syntax error"));
        let new = "\u{1b}[31;1merror:\u{1b}[0m syntax error, unexpected end of file\n       at «stdin»:7:2:\n            6|\n";
        let r = parse_nix_error(new);
        assert_eq!((r.line, r.col), (Some(6), Some(1)));
        assert_eq!(r.message, "syntax error, unexpected end of file");
    }

    #[test]
    fn reads_hecate_errors() {
        let e = "/run/x.toml: TOML parse error at line 4, column 9\n  |\n4 | lock = yes\n  |        ^\ninvalid type: expected a number\n";
        let r = parse_hecate_error(e, "/run/x.toml");
        assert_eq!((r.line, r.col), (Some(3), Some(8)));
        assert_eq!(r.message, "invalid type: expected a number");
    }

    #[test]
    fn runs_nix_when_it_is_there() {
        // Only where nix-instantiate is on PATH.
        if Command::new("nix-instantiate").arg("--version").output().is_err() {
            return;
        }
        assert_eq!(check(Kind::Nix, "{ a = 1; }\n"), None);
        let r = check(Kind::Nix, "{\n  a = 1\n}\n").unwrap();
        assert_eq!(r.line, Some(2));
    }
}
