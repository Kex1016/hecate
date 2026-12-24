//! `hecate-scry [PATH...]`: Scry, hecate's viewer for pictures, video and audio.
//!
//! One file opens on its own with its folder around it; a folder opens as the grid; several
//! files are viewed in the order given. The window is `app`; the grid and strip are `gallery`;
//! what Scry draws around mpv, and MPRIS, are `media`. The viewer widget itself is the
//! library (`hecate_scry`), shared with Satchel's preview.

mod app;
mod gallery;
mod media;

use std::path::{Path, PathBuf};

const USAGE: &str = "usage: hecate-scry [--script FILE] [PATH...]

Opens PATH in Scry: a file with its folder around it, a folder as a grid, several files in
the order given. With no PATH, the pictures folder. Keys follow yazi's: ~ or F1 lists them.
Settings: ~/.config/hecate-scry/hecate-scry.toml, keys: ~/.config/hecate-scry/keymap.toml.
--script runs a list of inputs (for the screenshot harness; see app/script.rs).";

/// What the arguments ask for.
fn start_at(args: &[String], cwd: &Path, home: &Path, pictures: &Path) -> app::Start {
    let paths: Vec<PathBuf> = args
        .iter()
        .map(|a| {
            let a = a.strip_prefix("file://").unwrap_or(a);
            let a = percent_decode(a);
            if let Some(rest) = a.strip_prefix("~/") {
                home.join(rest)
            } else {
                cwd.join(a)
            }
        })
        .collect();
    match paths.as_slice() {
        [] => app::Start::Dir(pictures.to_path_buf()),
        [p] if p.is_dir() => app::Start::Dir(p.clone()),
        [p] => app::Start::File(p.clone()),
        many => app::Start::Files(many.iter().filter(|p| p.is_file()).cloned().collect()),
    }
}

/// `%20` and friends in a `file://` URI.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn main() -> std::process::ExitCode {
    // font files are read in a process of their own, which is this program again
    hecate_scry::widget::font_helper::run_if_asked();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "hecate_scry=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return std::process::ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("hecate-scry {}", env!("CARGO_PKG_VERSION"));
        return std::process::ExitCode::SUCCESS;
    }
    let mut script = None;
    if let Some(i) = args.iter().position(|a| a == "--script") {
        if i + 1 >= args.len() {
            eprintln!("hecate-scry: --script needs a file\n\n{USAGE}");
            return std::process::ExitCode::from(2);
        }
        script = Some(PathBuf::from(args.remove(i + 1)));
        args.remove(i);
    }
    if let Some(bad) = args.iter().find(|a| a.starts_with('-') && *a != "-") {
        eprintln!("hecate-scry: unknown option {bad}\n\n{USAGE}");
        return std::process::ExitCode::from(2);
    }
    let dirs = app::config::Dirs::from_env();
    let pictures = app::config::pictures_dir(&dirs);
    let cwd = std::env::current_dir().unwrap_or_else(|_| dirs.home.clone());
    let start = start_at(&args, &cwd, &dirs.home, &pictures);
    match app::run(start, script) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hecate-scry: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_pick_the_start() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a b.png"), "").unwrap();
        std::fs::write(d.path().join("c.png"), "").unwrap();
        let home = Path::new("/home/x");
        let pics = Path::new("/home/x/Pictures");
        let s = |a: &[&str]| {
            start_at(
                &a.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                d.path(),
                home,
                pics,
            )
        };
        assert!(matches!(s(&[]), app::Start::Dir(p) if p == pics));
        assert!(matches!(s(&["."]), app::Start::Dir(_)));
        let uri = format!("file://{}/a%20b.png", d.path().display());
        assert!(matches!(s(&[&uri]), app::Start::File(p) if p == d.path().join("a b.png")));
        assert!(matches!(s(&["a b.png", "c.png", "gone.png"]), app::Start::Files(v) if v.len() == 2));
    }

    #[test]
    fn the_desktop_entry_lists_what_scry_shows_once() {
        let entry = include_str!("../data/hecate-scry.desktop");
        assert!(entry.starts_with("[Desktop Entry]\n"));
        assert!(entry.contains("\nExec=hecate-scry %U\n"));
        let types: Vec<&str> = entry
            .lines()
            .find_map(|l| l.strip_prefix("MimeType="))
            .unwrap()
            .split(';')
            .filter(|t| !t.is_empty())
            .collect();
        assert!(types.len() > 40);
        assert!(types.contains(&"font/ttf") && types.contains(&"font/otf"));
        let mut seen = std::collections::HashSet::new();
        for t in &types {
            assert!(
                ["image/", "video/", "audio/", "font/", "application/x-font-"]
                    .iter()
                    .any(|p| t.starts_with(p)),
                "{t} isn't a picture, video, audio or font type"
            );
            assert!(seen.insert(*t), "{t} twice");
        }
    }
}
