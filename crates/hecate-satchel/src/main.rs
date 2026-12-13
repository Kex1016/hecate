//! `hecate-satchel [PATH]`: Satchel, hecate's file manager.
//!
//! PATH is a folder to open, or a file to open its folder with the cursor on it. The window
//! is `ui`; the preview column is `preview`; drag and drop and the file clipboard are `dnd`.

mod dnd;
mod preview;
mod ui;

use std::path::{Path, PathBuf};

const USAGE: &str = "usage: hecate-satchel [PATH]

Opens Satchel at PATH (a folder, or a file to show in its folder), else at home.
Keys follow yazi's: ~ or F1 lists them. Settings: ~/.config/hecate/hecate-satchel.toml,
keys: ~/.config/hecate/keymap.toml (yazi's keymap.toml format).";

fn start_at(arg: Option<&str>, cwd: &Path, home: &Path) -> ui::Start {
    let Some(a) = arg else {
        return ui::Start {
            dir: home.to_path_buf(),
            select: None,
        };
    };
    let a = a.strip_prefix("file://").unwrap_or(a);
    let p = if let Some(rest) = a.strip_prefix("~/") {
        home.join(rest)
    } else {
        cwd.join(a)
    };
    let p = hecate_satchel::core::ops::names::normalize(&p);
    match std::fs::metadata(&p) {
        Ok(m) if m.is_dir() => ui::Start { dir: p, select: None },
        Ok(_) => ui::Start {
            dir: p.parent().map(Path::to_path_buf).unwrap_or_else(|| "/".into()),
            select: p.file_name().map(|n| n.to_os_string()),
        },
        Err(_) => {
            // The nearest folder that exists.
            let mut d = p.clone();
            while !d.is_dir() && d.pop() {}
            ui::Start { dir: d, select: None }
        }
    }
}

fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "hecate_satchel=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return std::process::ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("hecate-satchel {}", env!("CARGO_PKG_VERSION"));
        return std::process::ExitCode::SUCCESS;
    }
    if let Some(bad) = args.iter().find(|a| a.starts_with('-')) {
        eprintln!("hecate-satchel: unknown option {bad}\n\n{USAGE}");
        return std::process::ExitCode::from(2);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/".into());
    let cwd = std::env::current_dir().unwrap_or_else(|_| home.clone());
    let start = start_at(args.first().map(String::as_str), &cwd, &home);
    match ui::run(start) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hecate-satchel: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_opens_its_folder_with_the_cursor_on_it() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "").unwrap();
        let s = start_at(Some("a.txt"), d.path(), Path::new("/home/x"));
        assert_eq!(s.dir, d.path());
        assert_eq!(s.select.as_deref(), Some(std::ffi::OsStr::new("a.txt")));
        let s = start_at(Some("missing/deeper"), d.path(), Path::new("/home/x"));
        assert_eq!(s.dir, d.path());
        let s = start_at(None, d.path(), Path::new("/home/x"));
        assert_eq!(s.dir, Path::new("/home/x"));
    }
}
