//! `hecate-lectern [FILE...]`: Lectern, hecate's viewer for PDF files. The window is `app`; the
//! pages are the library (`hecate_lectern`), shared with Satchel's preview.

mod app;

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: hecate-lectern [FILE...]

Opens PDF files, each where it was left. Without one, lists what was read last.
~ or F1 shows every key.
Settings: ~/.config/hecate-lectern/hecate-lectern.toml, keys: ~/.config/hecate-lectern/keymap.toml.";

/// The files that the arguments name. File managers give `file://` addresses.
fn files(args: &[String], cwd: &Path) -> Vec<PathBuf> {
    let named = args.iter().map(|arg| match arg.strip_prefix("file://") {
        Some(rest) => from_address(rest),
        None => cwd.join(arg),
    });
    let mut files: Vec<PathBuf> = vec![];
    for file in named {
        if !files.contains(&file) {
            files.push(file);
        }
    }
    files
}

/// The path in a `file://` address: `[host]/a%20b.pdf`.
fn from_address(rest: &str) -> PathBuf {
    let path = &rest.as_bytes()[rest.find('/').unwrap_or(0)..];
    let mut out = Vec::with_capacity(path.len());
    let mut at = 0;
    while at < path.len() {
        let hex = |i: usize| char::from(*path.get(i)?).to_digit(16);
        match (path[at], hex(at + 1), hex(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            (plain, ..) => {
                out.push(plain);
                at += 1;
            }
        }
    }
    PathBuf::from(OsString::from_vec(out))
}

fn main() -> std::process::ExitCode {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| "hecate_lectern=info".into());
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    // after `--` everything is a file
    let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
    for arg in &args[..end] {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return std::process::ExitCode::SUCCESS;
            }
            "-V" | "--version" => {
                println!("hecate-lectern {}", env!("CARGO_PKG_VERSION"));
                return std::process::ExitCode::SUCCESS;
            }
            arg if arg.starts_with('-') && arg.len() > 1 => {
                eprintln!("hecate-lectern: unknown option {arg}\n\n{USAGE}");
                return std::process::ExitCode::from(2);
            }
            _ => {}
        }
    }
    let named: Vec<String> = args[..end]
        .iter()
        .chain(args[end..].iter().skip(1))
        .cloned()
        .collect();
    let cwd = std::env::current_dir().unwrap_or_else(|_| "/".into());
    match app::run(files(&named, &cwd)) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hecate-lectern: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_named_by_path_or_address() {
        let of = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
            files(&args, Path::new("/books"))
        };
        assert!(of(&[]).is_empty());
        let same = of(&[
            "night walks.pdf",
            "/books/night walks.pdf",
            "file:///books/night%20walks.pdf",
        ]);
        assert_eq!(same, [PathBuf::from("/books/night walks.pdf")]);
        assert_eq!(of(&["file://host/50%.pdf"]), [PathBuf::from("/50%.pdf")]);
        assert_eq!(of(&["-.pdf"]), [PathBuf::from("/books/-.pdf")]);
    }

    #[test]
    fn the_desktop_entry_opens_pdf_files() {
        let entry = include_str!("../data/hecate-lectern.desktop");
        assert!(entry.starts_with("[Desktop Entry]\n"));
        for line in [
            "Exec=hecate-lectern %U",
            "Icon=hecate-lectern",
            "StartupWMClass=hecate-lectern",
            "MimeType=application/pdf;",
        ] {
            assert!(entry.lines().any(|l| l == line), "{line}");
        }
    }
}
