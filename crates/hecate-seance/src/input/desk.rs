//! What the input needs of the desktop: the clipboard with what is said about it, and programs to open
//! things with.

use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// The most of the clipboard a program gets.
const MOST: u64 = super::preview::MOST as u64;
/// An app that doesn't hand out what it copied is waited for this long.
const PATIENCE: Duration = Duration::from_secs(2);
/// Password managers offer this type beside a password.
const SECRET: &str = "x-kde-passwordManagerHint";

/// What is on the clipboard, for a program that asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Offer {
    Text(String),
    /// Its app marked it as a password.
    Secret,
    Empty,
    /// There is more than a program gets.
    Large,
    /// It can't be told what is there, so it isn't handed over.
    Unknown,
}

/// Looks at the clipboard, or at what is selected. It asks before and after reading if it is a
/// password, so one that is copied right then doesn't slip through.
pub fn offered(primary: bool) -> Offer {
    let types = || paste(primary, &["--list-types"]);
    let secret = |types: &str| types.lines().any(|t| t.trim() == SECRET);
    match types() {
        Ok(types) if secret(&types) => return Offer::Secret,
        Ok(types) if types.trim().is_empty() => return Offer::Empty,
        Ok(_) => {}
        Err(Failed::Nothing) => return Offer::Empty,
        Err(_) => return Offer::Unknown,
    }
    let text = paste(primary, &["--no-newline", "--type", "text"]);
    match types() {
        Ok(types) if !secret(&types) => {}
        Ok(_) => return Offer::Secret,
        Err(_) => return Offer::Unknown,
    }
    match text {
        Ok(text) if text.is_empty() => Offer::Empty,
        Ok(text) => Offer::Text(text),
        Err(Failed::Nothing) => Offer::Empty,
        Err(Failed::Large) => Offer::Large,
        Err(Failed::Other) => Offer::Unknown,
    }
}

enum Failed {
    /// `wl-paste` says no: nothing is copied, or no text.
    Nothing,
    Large,
    Other,
}

fn paste(primary: bool, args: &[&str]) -> Result<String, Failed> {
    let mut command = Command::new("wl-paste");
    if primary {
        command.arg("--primary");
    }
    let mut child = command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            tracing::warn!("wl-paste: {error}");
            Failed::Other
        })?;
    let out = child.stdout.take().ok_or(Failed::Other)?;
    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = out.take(MOST + 1).read_to_end(&mut bytes);
        let _ = tell.send(read.map(|_| bytes));
    });
    let read = told.recv_timeout(PATIENCE);
    if !matches!(&read, Ok(Ok(bytes)) if bytes.len() as u64 <= MOST) {
        let _ = child.kill();
    }
    let ended = child.wait();
    let bytes = read.map_err(|_| Failed::Other)?.map_err(|_| Failed::Other)?;
    if bytes.len() as u64 > MOST {
        return Err(Failed::Large);
    }
    match ended {
        Ok(status) if status.success() => String::from_utf8(bytes).map_err(|_| Failed::Nothing),
        Ok(_) => Err(Failed::Nothing),
        Err(_) => Err(Failed::Other),
    }
}

/// Starts a program that isn't waited for.
fn start(program: &str, arg: &OsStr) -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    let mut child = Command::new(program)
        .arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // what stops Seance doesn't stop it
        .process_group(0)
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Opens an address or a file with what the desktop has for it. Both begin with something else than a
/// dash: an address with its scheme, a file with a slash.
pub fn open(what: &OsStr) -> Result<(), String> {
    start("xdg-open", what).map_err(|error| format!("can't open it: {error}"))
}

/// Opens text in Scribe, from a file only the user can read. It goes away with the session.
pub fn edit(text: &str) -> Result<(), String> {
    let write = || -> io::Result<PathBuf> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let run = std::env::var_os("XDG_RUNTIME_DIR").ok_or(io::ErrorKind::NotFound)?;
        let folder = PathBuf::from(run).join("hecate-seance");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&folder)?;
        for n in 1.. {
            let path = folder.join(format!("output-{}-{n}.txt", std::process::id()));
            let file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path);
            match file {
                Ok(mut file) => {
                    file.write_all(text.as_bytes())?;
                    return Ok(path);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        unreachable!("a number is always free")
    };
    let path = write().map_err(|error| format!("can't write it down: {error}"))?;
    start("hecate-scribe", path.as_os_str()).map_err(|error| format!("can't open scribe: {error}"))
}
