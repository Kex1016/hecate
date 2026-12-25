//! `hecate-satchel [PATH...]`: Satchel, hecate's file manager.
//!
//! PATH is a folder or an archive to open, or a file to open its folder with the cursor on it, as a path or a
//! `file://` URI; several open a tab each. The window
//! is `ui`; the preview column is `preview`; drag and drop and the file clipboard are `dnd`.

mod dbus;
mod dnd;
mod pad;
mod portal;
mod preview;
mod ui;

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: hecate-satchel [OPTIONS] [PATH...]

Opens Satchel at each PATH (a folder or an archive, or a file to show in its folder; a path or
a file:// URI) in a tab of its own, else where the last session left its tabs, else at home. A running
Satchel opens them in new tabs instead.

  --chooser-file FILE  opening files writes their paths to FILE, one per line, and quits
  --cwd-file FILE      the last folder is written to FILE on quit (Q quits without it)
  --portal             the file chooser Crossroads starts (FileChooser portal): the question
                       on stdin, the answer on stdout; nothing else on the line
  --new-window         a window of its own, not a tab of the running Satchel
  -h, --help           this text
  -V, --version        the version

Keys follow yazi's: ~ or F1 lists them. Settings:
~/.config/hecate-satchel/hecate-satchel.toml, keys: ~/.config/hecate-satchel/keymap.toml (yazi's
keymap.toml format).";

/// The command line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Args {
    paths: Vec<OsString>,
    chooser_file: Option<PathBuf>,
    cwd_file: Option<PathBuf>,
    new_window: bool,
    help: bool,
    version: bool,
}

impl Args {
    fn parse(args: &[OsString]) -> Result<Args, String> {
        let mut out = Args::default();
        let mut it = args.iter();
        let mut only_paths = false;
        while let Some(a) = it.next() {
            let b = a.as_bytes();
            if only_paths || !b.starts_with(b"-") || b == b"-" {
                out.paths.push(a.clone());
                continue;
            }
            let (flag, inline) = match b.iter().position(|&c| c == b'=') {
                Some(i) if b.starts_with(b"--") => (&b[..i], Some(OsString::from_vec(b[i + 1..].to_vec()))),
                _ => (b, None),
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
                b"--" => only_paths = true,
                b"-h" | b"--help" => out.help = true,
                b"-V" | b"--version" => out.version = true,
                b"--new-window" => out.new_window = true,
                b"--chooser-file" => out.chooser_file = Some(value("--chooser-file")?),
                b"--cwd-file" => out.cwd_file = Some(value("--cwd-file")?),
                _ => return Err(format!("unknown option {}", a.to_string_lossy())),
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

/// Where one argument points: a path (`~/` is home, a relative one is from `cwd`) or a `file://`
/// URI.
fn place(arg: &OsStr, cwd: &Path, home: &Path) -> ui::Place {
    let p = match arg.as_bytes().strip_prefix(b"~/") {
        Some(rest) => home.join(OsStr::from_bytes(rest)),
        None => cwd.join(hecate_satchel::core::open::uri::path_or_uri(arg)),
    };
    let p = hecate_satchel::core::ops::names::normalize(&p);
    match std::fs::metadata(&p) {
        Ok(m) if m.is_dir() => ui::Place::folder(p),
        Ok(_) => ui::Place {
            dir: p.parent().map(Path::to_path_buf).unwrap_or_else(|| "/".into()),
            select: p.file_name().map(|n| n.to_os_string()),
        },
        Err(_) => {
            // The nearest folder that exists.
            let mut d = p.clone();
            while !d.is_dir() && d.pop() {}
            ui::Place::folder(d)
        }
    }
}

/// A tab for each argument; none: home.
fn start_at(args: &[OsString], cwd: &Path, home: &Path) -> ui::Start {
    if args.is_empty() {
        return ui::Start::at(home.to_path_buf(), None);
    }
    ui::Start {
        places: args.iter().map(|a| place(a, cwd, home)).collect(),
        ..ui::Start::default()
    }
}

fn main() -> std::process::ExitCode {
    // the preview reads font files in a process of their own, which is this program again
    hecate_scry::widget::font_helper::run_if_asked();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "hecate_satchel=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    // file names need not be UTF-8: `args()` would panic on one
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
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
    let mut start = start_at(&args.paths, &cwd, &home);
    start.restore = args.paths.is_empty() && args.chooser_file.is_none();
    start.chooser_file = args.chooser_file.clone();
    start.cwd_file = args.cwd_file.clone();
    // A plain start (the launcher, no folder named) is a window of its own, as in Dolphin; a
    // folder or file to show goes to the running Satchel as a tab.
    let plain = args.paths.is_empty() && !args.own_process();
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
        Args::parse(&v.iter().map(OsString::from).collect::<Vec<_>>())
    }

    fn start(v: &[&OsStr], cwd: &Path) -> ui::Start {
        let v: Vec<OsString> = v.iter().map(|a| a.to_os_string()).collect();
        start_at(&v, cwd, Path::new("/home/x"))
    }

    #[test]
    fn the_help_names_the_files_that_are_read() {
        let dirs = hecate_satchel::core::config::Dirs::under(std::path::Path::new("/h"));
        let folder = dirs.satchel_config();
        let folder = folder.strip_prefix(&dirs.home).unwrap().display();
        for file in [ui::CONFIG_FILE, "keymap.toml"] {
            let path = format!("~/{folder}/{file}");
            assert!(USAGE.contains(&path), "{path}");
        }
    }

    #[test]
    fn yazis_flags_parse() {
        let a = args(&["--chooser-file", "/tmp/c", "--cwd-file=/tmp/d", "~/x"]).unwrap();
        assert_eq!(a.chooser_file.as_deref(), Some(Path::new("/tmp/c")));
        assert_eq!(a.cwd_file.as_deref(), Some(Path::new("/tmp/d")));
        assert_eq!(a.paths, ["~/x"]);
        assert!(a.own_process());
        assert!(!args(&["/a"]).unwrap().own_process());
        assert!(args(&["--new-window"]).unwrap().own_process());
        assert!(args(&["--chooser-file"]).is_err());
        assert!(args(&["--what"]).is_err());
        assert_eq!(args(&["--", "-odd"]).unwrap().paths, ["-odd"]);
    }

    #[test]
    fn every_path_counts_and_need_not_be_utf8() {
        assert_eq!(args(&["a", "b"]).unwrap().paths, ["a", "b"]);
        let bad = OsString::from_vec(b"/tmp/caf\xe9".to_vec());
        assert_eq!(
            Args::parse(std::slice::from_ref(&bad)).unwrap().paths,
            std::slice::from_ref(&bad)
        );
        let mut flag = OsString::from("--cwd-file=");
        flag.push(&bad);
        assert_eq!(Args::parse(&[flag]).unwrap().cwd_file, Some(PathBuf::from(bad)));
    }

    #[test]
    fn a_file_opens_its_folder_with_the_cursor_on_it() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "").unwrap();
        let at = |a: &str| start(&[OsStr::new(a)], d.path()).places.remove(0);
        let p = at("a.txt");
        assert_eq!(p.dir, d.path());
        assert_eq!(p.select.as_deref(), Some(OsStr::new("a.txt")));
        assert_eq!(at("missing/deeper"), ui::Place::folder(d.path().into()));
        assert_eq!(start(&[], d.path()).places, [ui::Place::folder("/home/x".into())]);
    }

    /// The desktop entry is `%U`: file managers and browsers start Satchel with URIs.
    #[test]
    fn uris_are_decoded_and_each_gets_a_tab() {
        let d = tempfile::tempdir().unwrap();
        let (dir, bad) = (d.path().join("my dir"), OsStr::from_bytes(b"caf\xe9"));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(d.path().join("50%20 off"), "").unwrap();
        let root = d.path().to_str().unwrap();
        let s = start(
            &[
                OsStr::new(&format!("file://{root}/my%20dir")),
                OsStr::new(&format!("file://{root}/50%2520%20off")),
                // a plain path is never decoded
                OsStr::new("50%20 off"),
            ],
            d.path(),
        );
        let off = ui::Place {
            dir: d.path().into(),
            select: Some("50%20 off".into()),
        };
        assert_eq!(s.places, [ui::Place::folder(dir), off.clone(), off]);
        // a name that isn't UTF-8, both ways
        if std::fs::write(d.path().join(bad), "").is_ok() {
            let want = ui::Place {
                dir: d.path().into(),
                select: Some(bad.into()),
            };
            let uri = format!("file://{root}/caf%E9");
            assert_eq!(
                start(&[bad, OsStr::new(&uri)], d.path()).places,
                [want.clone(), want]
            );
        }
    }
}
