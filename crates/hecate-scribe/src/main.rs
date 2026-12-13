//! `hecate-scribe [FILE[:LINE[:COL]]]...`: Scribe, hecate's text editor (plan part 10a).

use std::path::PathBuf;

use hecate_scribe::app::{self, Start};

const USAGE: &str = "usage: hecate-scribe [FILE[:LINE[:COL]]]...

Opens each FILE in a tab (a file that doesn't exist is made when you save), at LINE and
COL when given. With no FILE, an empty draft. Keys follow Satchel's: ~ or F1 lists them,
: runs a command (w, q, e <file>, set, %s/a/b/). Keys and settings: the [editor] sections
of ~/.config/hecate-satchel/keymap.toml.";

fn parse(args: &[String], cwd: &std::path::Path, home: &std::path::Path) -> Result<Start, String> {
    let mut files = Vec::new();
    let mut plain = false;
    let mut line: Option<usize> = None;
    for a in args {
        if !plain && a == "--" {
            plain = true;
            continue;
        }
        if !plain && a.starts_with('+') && a.len() > 1 {
            line = Some(a[1..].parse().map_err(|_| format!("{a}: +LINE takes a number"))?);
            continue;
        }
        if !plain && a.starts_with('-') && a != "-" {
            return Err(format!("unknown option {a}"));
        }
        let a = a.strip_prefix("file://").unwrap_or(a);
        let (file, at) = hecate_scribe::app::files::split_line(a);
        let path = hecate_scribe::app::files::expand(&file, cwd, home);
        let at = at.or(line.take().map(|l| (l, 1)));
        files.push((path, at));
    }
    Ok(Start { files })
}

fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "hecate_scribe=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return std::process::ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("hecate-scribe {}", env!("CARGO_PKG_VERSION"));
        return std::process::ExitCode::SUCCESS;
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/".into());
    let cwd = std::env::current_dir().unwrap_or_else(|_| home.clone());
    let start = match parse(&args, &cwd, &home) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("hecate-scribe: {e}\n\n{USAGE}");
            return std::process::ExitCode::from(2);
        }
    };
    match app::run(start) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hecate-scribe: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn files_lines_and_options() {
        let s = parse(
            &["a.toml:12".into(), "+3".into(), "/etc/hosts".into()],
            Path::new("/w"),
            Path::new("/h"),
        )
        .unwrap();
        assert_eq!(s.files[0], (PathBuf::from("/w/a.toml"), Some((12, 1))));
        assert_eq!(s.files[1], (PathBuf::from("/etc/hosts"), Some((3, 1))));
        assert!(parse(&["--frob".into()], Path::new("/w"), Path::new("/h")).is_err());
        let s = parse(&["--".into(), "-odd".into()], Path::new("/w"), Path::new("/h")).unwrap();
        assert_eq!(s.files[0].0, PathBuf::from("/w/-odd"));
    }
}
