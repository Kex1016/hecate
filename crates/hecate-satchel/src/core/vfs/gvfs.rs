//! Remote places through GVfs: `gio mount` makes the mount, `gvfsd-fuse` shows it as a folder
//! under `$XDG_RUNTIME_DIR/gvfs/`, and from there it's a local path with [`super::Caps::remote`]
//! set (listed on a worker with a deadline, polled, no thumbnails or sniffing).
//!
//! `gio` is GVfs's own client; it's the service, not an app (plan, part 8 "Builtins over
//! external apps"). Every call here blocks until `gio` answers: call them from a task, never
//! the UI thread.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::{Error, IoContext, Op, Result};

/// `$XDG_RUNTIME_DIR/gvfs`, where gvfsd-fuse mounts.
pub fn fuse_root() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("gvfs"))
}

/// A path inside GVfs's FUSE folder.
pub fn is_gvfs_path(path: &Path) -> bool {
    fuse_root().is_some_and(|root| path.starts_with(&root) && path != root)
}

/// A mounted GVfs location, as its FUSE folder names it (`sftp:host=nas,user=david`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GvfsMount {
    pub path: PathBuf,
    pub name: OsString,
    /// The scheme before the first `:` (`sftp`, `smb-share`, `dav`, `mtp`, `afc`, ...).
    pub scheme: String,
    /// `host=` or `server=`, when there is one.
    pub host: Option<String>,
}

/// The mounted GVfs locations. Reading the FUSE root's own listing is cheap even with a stalled
/// server (F0: 6 ms); nothing inside a mount is touched.
pub fn mounts() -> Vec<GvfsMount> {
    let Some(root) = fuse_root() else {
        return Vec::new();
    };
    let Ok(rd) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    rd.filter_map(|e| e.ok())
        .map(|e| {
            let name = e.file_name();
            let text = name.to_string_lossy().into_owned();
            let (scheme, rest) = text.split_once(':').unwrap_or((&text, ""));
            let host = rest
                .split(',')
                .find_map(|kv| kv.strip_prefix("host=").or_else(|| kv.strip_prefix("server=")))
                .map(str::to_owned);
            GvfsMount {
                path: root.join(&name),
                name,
                scheme: scheme.to_owned(),
                host,
            }
        })
        .collect()
}

fn gio() -> Command {
    let mut cmd = Command::new("gio");
    cmd.env("LC_ALL", "C");
    cmd
}

/// Runs `cmd`, killing it after `deadline` (a stalled server never answers otherwise).
fn run(
    mut cmd: Command,
    input: Option<&[u8]>,
    deadline: Duration,
    what: &Path,
) -> Result<std::process::Output> {
    cmd.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd.spawn().ctx(Op::Mount, what)?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        let _ = stdin.write_all(input);
    }
    let start = std::time::Instant::now();
    loop {
        if child.try_wait().ctx(Op::Mount, what)?.is_some() {
            return child.wait_with_output().ctx(Op::Mount, what);
        }
        if start.elapsed() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::TimedOut(what.to_path_buf()));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What a `gio mount` needs answered, line by line, in the order gio asks (user, domain,
/// password). `None` fields are sent as empty lines.
#[derive(Debug, Clone, Default)]
pub struct Credentials {
    pub user: Option<String>,
    pub domain: Option<String>,
    pub password: Option<String>,
}

/// Mounts `uri` (`sftp://nas/`, `smb://nas/share`, `davs://...`) and returns its FUSE folder.
pub fn mount(uri: &str, creds: &Credentials, deadline: Duration) -> Result<PathBuf> {
    let what = Path::new(uri);
    let mut answers = String::new();
    for field in [&creds.user, &creds.domain, &creds.password] {
        answers.push_str(field.as_deref().unwrap_or(""));
        answers.push('\n');
    }
    let mut cmd = gio();
    cmd.arg("mount").arg(uri);
    let out = run(cmd, Some(answers.as_bytes()), deadline, what)?;
    // "already mounted" is fine
    if !out.status.success() && !String::from_utf8_lossy(&out.stderr).contains("already mounted") {
        return Err(Error::Other(format!(
            "gio mount {uri}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    local_path(uri, deadline)
}

/// Unmounts `uri` (or a FUSE folder's location).
pub fn unmount(uri: &str, deadline: Duration) -> Result<()> {
    let mut cmd = gio();
    cmd.arg("mount").arg("-u").arg(uri);
    let out = run(cmd, None, deadline, Path::new(uri))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(Error::Other(format!(
            "gio mount -u {uri}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// The FUSE folder of a mounted location, as `gio info` reports it (`local path: ...`).
pub fn local_path(uri: &str, deadline: Duration) -> Result<PathBuf> {
    let mut cmd = gio();
    cmd.arg("info").arg(uri);
    let out = run(cmd, None, deadline, Path::new(uri))?;
    parse_local_path(&out.stdout)
        .ok_or_else(|| Error::Other(format!("{uri} has no local folder (is it mounted?)")))
}

fn parse_local_path(stdout: &[u8]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    stdout
        .split(|&b| b == b'\n')
        .find_map(|l| l.strip_prefix(b"local path: "))
        .map(|p| PathBuf::from(std::ffi::OsStr::from_bytes(p)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_gio_info() {
        let out =
            b"display name: nas\nlocal path: /run/user/1000/gvfs/sftp:host=nas/home\nuri: sftp://nas/home\n";
        assert_eq!(
            parse_local_path(out),
            Some(PathBuf::from("/run/user/1000/gvfs/sftp:host=nas/home"))
        );
        assert_eq!(parse_local_path(b"uri: x\n"), None);
    }

    #[test]
    fn gvfs_paths() {
        let root = fuse_root();
        if let Some(root) = root {
            assert!(is_gvfs_path(&root.join("sftp:host=a")));
            assert!(!is_gvfs_path(&root));
            assert!(!is_gvfs_path(Path::new("/home")));
        }
    }
}
