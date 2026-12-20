//! `hecate-satchel [PATH]`: Satchel, hecate's file manager.
//!
//! PATH is a folder to open, or a file to open its folder with the cursor on it. The window
//! is `ui`; the preview column is `preview`; drag and drop and the file clipboard are `dnd`.

mod dbus;
mod dnd;
mod pad;
mod portal;
mod preview;
mod ui;

use std::path::{Path, PathBuf};

const USAGE: &str = "usage: hecate-satchel [OPTIONS] [PATH]

Opens Satchel at PATH (a folder, or a file to show in its folder), else where the last
session left its tabs, else at home. A running Satchel opens PATH in a new tab instead.

  --chooser-file FILE  opening files writes their paths to FILE, one per line, and quits
  --cwd-file FILE      the last folder is written to FILE on quit (Q quits without it)
  --portal             the file chooser Crossroads starts (FileChooser portal): the question
                       on stdin, the answer on stdout; nothing else on the line
  --new-window         a window of its own, not a tab of the running Satchel
  -h, --help           this text
  -V, --version        the version

Keys follow yazi's: ~ or F1 lists them. Settings: ~/.config/hecate/hecate-satchel.toml,
keys: ~/.config/hecate/keymap.toml (yazi's keymap.toml format).";

/// The command line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Args {
    path: Option<String>,
    chooser_file: Option<PathBuf>,
    cwd_file: Option<PathBuf>,
    new_window: bool,
    help: bool,
    version: bool,
}

impl Args {
    fn parse(args: &[String]) -> Result<Args, String> {
        let mut out = Args::default();
        let mut it = args.iter();
        let mut only_paths = false;
        while let Some(a) = it.next() {
            if only_paths || !a.starts_with('-') || a == "-" {
                if out.path.replace(a.clone()).is_some() {
                    return Err("one PATH at most".into());
                }
                continue;
            }
            let (flag, inline) = match a.split_once('=') {
                Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
                _ => (a.as_str(), None),
            };
            let mut value = |name: &str| -> Result<PathBuf, String> {
                inline
                    .clone()
                    .or_else(|| it.next().cloned())
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .ok_or_else(|| format!("{name} needs a file"))
            };
            match flag {
                "--" => only_paths = true,
                "-h" | "--help" => out.help = true,
                "-V" | "--version" => out.version = true,
                "--new-window" => out.new_window = true,
                "--chooser-file" => out.chooser_file = Some(value("--chooser-file")?),
                "--cwd-file" => out.cwd_file = Some(value("--cwd-file")?),
                _ => return Err(format!("unknown option {a}")),
            }
        }
        Ok(out)
    }

    /// A chooser or a shell's "cd on quit" is its own process: it must not hand over to a
    /// running Satchel.
    fn own_process(&self) -> bool {
        self.new_window || self.chooser_file.is_some() || self.cwd_file.is_some()
    }
}

fn start_at(arg: Option<&str>, cwd: &Path, home: &Path) -> ui::Start {
    let Some(a) = arg else {
        return ui::Start::at(home.to_path_buf(), None);
    };
    let a = a.strip_prefix("file://").unwrap_or(a);
    let p = if let Some(rest) = a.strip_prefix("~/") {
        home.join(rest)
    } else {
        cwd.join(a)
    };
    let p = hecate_satchel::core::ops::names::normalize(&p);
    match std::fs::metadata(&p) {
        Ok(m) if m.is_dir() => ui::Start::at(p, None),
        Ok(_) => ui::Start::at(
            p.parent().map(Path::to_path_buf).unwrap_or_else(|| "/".into()),
            p.file_name().map(|n| n.to_os_string()),
        ),
        Err(_) => {
            // The nearest folder that exists.
            let mut d = p.clone();
            while !d.is_dir() && d.pop() {}
            ui::Start::at(d, None)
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
    // the chooser is a whole command line of its own: no single instance, no session
    if args.len() == 1 && args[0] == "--portal" {
        return portal_main();
    }
    let args = match Args::parse(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("hecate-satchel: {e}\n\n{USAGE}");
            return std::process::ExitCode::from(2);
        }
    };
    if args.help {
        println!("{USAGE}");
        return std::process::ExitCode::SUCCESS;
    }
    if args.version {
        println!("hecate-satchel {}", env!("CARGO_PKG_VERSION"));
        return std::process::ExitCode::SUCCESS;
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/".into());
    let cwd = std::env::current_dir().unwrap_or_else(|_| home.clone());
    let mut start = start_at(args.path.as_deref(), &cwd, &home);
    start.restore = args.path.is_none() && args.chooser_file.is_none();
    start.chooser_file = args.chooser_file.clone();
    start.cwd_file = args.cwd_file.clone();
    // A plain start (the launcher, no folder named) is a window of its own, as in Dolphin; a
    // folder or file to show goes to the running Satchel as a tab.
    let plain = args.path.is_none() && !args.own_process();
    if plain && dbus::running() {
        start.restore = false;
        start.single_instance = false;
    } else {
        if !args.own_process() {
            match dbus::hand_over(&start) {
                Ok(true) => return std::process::ExitCode::SUCCESS,
                Ok(false) => {}
                Err(e) => tracing::debug!("no running Satchel to hand over to: {e}"),
            }
        }
        start.single_instance = !args.own_process();
    }
    match ui::run(start, None) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hecate-satchel: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// `--portal`: the question on stdin, one answer line on stdout (`portal`). Nothing is
/// printed when the window can't open, so Crossroads hands the call to GTK.
fn portal_main() -> std::process::ExitCode {
    let ask = match portal::Ask::read(std::io::stdin().lock()) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("hecate-satchel --portal: {e}");
            portal::send(&portal::refusal(2));
            return std::process::ExitCode::from(2);
        }
    };
    let dirs = hecate_satchel::core::config::Dirs::from_env();
    let start = portal_start(&ask, &dirs.home);
    let places = portal::places::load(&dirs);
    match ui::run(start, Some(portal::Chooser::new(ask, places))) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hecate-satchel --portal: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// Where the chooser starts: the file being saved again (the cursor on it), the folder
/// Crossroads chose, else home.
fn portal_start(ask: &portal::Ask, home: &Path) -> ui::Start {
    if ask.kind == portal::Kind::Save
        && let Some(file) = hecate_satchel::core::open::uri::uri_to_path(&ask.file)
        && let Some(dir) = file.parent().filter(|d| d.is_dir())
    {
        return ui::Start::at(dir.to_path_buf(), file.file_name().map(|n| n.to_os_string()));
    }
    ui::Start::at(ask.start_folder().unwrap_or_else(|| home.to_path_buf()), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Result<Args, String> {
        Args::parse(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn yazis_flags_parse() {
        let a = args(&["--chooser-file", "/tmp/c", "--cwd-file=/tmp/d", "~/x"]).unwrap();
        assert_eq!(a.chooser_file.as_deref(), Some(Path::new("/tmp/c")));
        assert_eq!(a.cwd_file.as_deref(), Some(Path::new("/tmp/d")));
        assert_eq!(a.path.as_deref(), Some("~/x"));
        assert!(a.own_process());
        assert!(!args(&["/a"]).unwrap().own_process());
        assert!(args(&["--new-window"]).unwrap().own_process());
        assert!(args(&["--chooser-file"]).is_err());
        assert!(args(&["--what"]).is_err());
        assert!(args(&["a", "b"]).is_err());
        assert_eq!(args(&["--", "-odd"]).unwrap().path.as_deref(), Some("-odd"));
    }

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
