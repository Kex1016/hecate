//! Running `update-cakeos apply`. It runs as a system service of its own
//! (`scripts/updater/start.sh`), because an update that switches restarts the shell, and what
//! the shell started would end with it. The shell reads the log, and the shell that comes up in
//! the middle of an update, or just after one, reads on ([`left`]).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use futures::SinkExt;
use futures::channel::mpsc;
use haiiro_iced::{Typed, iced};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::{Message, Mode};
use crate::panels::quick::support;
use crate::services::updates::run;

/// Where the script keeps the run; root's, and gone at the next boot.
const DIR: &str = "/run/hecate-update";
const LOOK: Duration = Duration::from_millis(250);
/// Every so many looks: is it still there at all?
const ASK_EVERY: u32 = 20;
/// A longer line is cut.
const LONGEST_LINE: usize = 4096;
/// The most of sudo's own words that is read.
const SUDO_SAYS: u64 = 64 * 1024;

/// An update that was started: its name and how it applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub id: String,
    pub mode: Mode,
}

impl Run {
    pub fn new(mode: Mode) -> Run {
        Run {
            id: format!("{}-{}", support::now_ms(), std::process::id()),
            mode,
        }
    }
}

/// Starts `run` and follows it. What sudo and the script say before it runs comes as
/// [`Message::Refused`]; from then on it is the update's own output and exit code.
pub fn start(tool: String, run: Run, password: Typed) -> impl futures::Stream<Item = Message> {
    iced::stream::channel(64, async move |mut out: mpsc::Sender<Message>| {
        match sudo(tool, run, password).await {
            Ok(()) => follow(PathBuf::from(DIR), out).await,
            Err((code, said)) => {
                let _ = out.send(Message::Refused(code, said)).await;
            }
        }
    })
}

/// Follows an update an earlier shell started.
pub fn resume() -> impl futures::Stream<Item = Message> {
    iced::stream::channel(64, async move |out| follow(PathBuf::from(DIR), out).await)
}

/// `sudo -S`, the password on stdin. Ends once the update runs, or with the exit code and what
/// was said when it doesn't.
async fn sudo(tool: String, run: Run, password: Typed) -> Result<(), (i32, Vec<String>)> {
    let fut = async move {
        let mut child = tokio::process::Command::new("sudo")
            .args(["-S", "-k", "-p", ""])
            .arg("env")
            .arg(format!("PATH={}", run::path()))
            .arg("bash")
            .arg(support::script("updater/start.sh"))
            .args([DIR, &tool, run.mode.word(), &run.id])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| (127, vec![format!("!!! couldn't start sudo: {e}")]))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(password.as_bytes()).await;
            let _ = stdin.write_all(b"\n").await;
            // closed: sudo doesn't wait for more
        }
        let mut said = Vec::new();
        if let Some(stderr) = child.stderr.take() {
            let _ = stderr.take(SUDO_SAYS).read_to_end(&mut said).await;
        }
        let code = child.wait().await.ok().and_then(|s| s.code()).unwrap_or(-1);
        if code == 0 {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&said);
        Err((code, said.lines().map(str::to_owned).collect()))
    };
    crate::services::hub::runtime()
        .spawn(fut)
        .await
        .unwrap_or_else(|e| Err((-1, vec![format!("!!! {e}")])))
}

/// The run in [`DIR`] this user started and no shell has shown the end of.
pub async fn left() -> Option<Run> {
    // SAFETY: getuid never fails.
    let uid = unsafe { libc::getuid() };
    left_in(Path::new(DIR), &seen_file(), uid)
}

fn left_in(dir: &Path, seen: &Path, uid: u32) -> Option<Run> {
    let run = std::fs::read_to_string(dir.join("run")).ok()?;
    let mut words = run.split_whitespace();
    let (id, by, mode) = (words.next()?, words.next()?, words.next()?);
    if by != uid.to_string() {
        return None;
    }
    let mode = [Mode::Boot, Mode::Switch]
        .into_iter()
        .find(|m| m.word() == mode)?;
    if std::fs::read_to_string(seen).is_ok_and(|s| s.trim() == id) {
        return None;
    }
    Some(Run { id: id.into(), mode })
}

fn seen_file() -> PathBuf {
    support::state_dir().join("update-seen")
}

/// The end of `run` is known here: the next shell doesn't tell it again.
pub fn ended(run: &Run) {
    let file = seen_file();
    let _ = file.parent().map(std::fs::create_dir_all);
    if let Err(e) = std::fs::write(&file, &run.id) {
        tracing::warn!("updater: {}: {e}", file.display());
    }
}

/// The lines of the log as they come, then the exit code.
async fn follow(dir: PathBuf, mut out: mpsc::Sender<Message>) {
    let mut log = Tail::new(dir.join("log"));
    let (mut looks, mut gone) = (0u32, 0);
    loop {
        // read first: what was printed before the end is in the log by then
        let code = exit_code(&dir);
        let ended = code.is_some() || gone > 1;
        let lines = log.read(ended);
        if !lines.is_empty() && out.send(Message::Lines(lines)).await.is_err() {
            return;
        }
        if ended {
            let _ = out.send(Message::Exit(code.unwrap_or(-1))).await;
            return;
        }
        looks += 1;
        if looks.is_multiple_of(ASK_EVERY) {
            gone = if over().await { gone + 1 } else { 0 };
        }
        crate::panels::common::sleep(LOOK).await;
    }
}

fn exit_code(dir: &Path) -> Option<i32> {
    std::fs::read_to_string(dir.join("exit"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// systemd says the update's service has ended (killed, say, so it left no exit code).
async fn over() -> bool {
    let args = ["is-active", "hecate-update.service"];
    run::run("systemctl", &args, "", Duration::from_secs(10))
        .await
        .is_some_and(|o| matches!(o.stdout.trim(), "inactive" | "failed"))
}

/// The lines added to a file since the last look.
struct Tail {
    path: PathBuf,
    at: u64,
    /// The start of a line whose end isn't there yet.
    part: Vec<u8>,
}

impl Tail {
    fn new(path: PathBuf) -> Tail {
        Tail {
            path,
            at: 0,
            part: Vec::new(),
        }
    }

    /// `all`: also a last line without an end.
    fn read(&mut self, all: bool) -> Vec<String> {
        let mut lines = Vec::new();
        let mut line = |part: &mut Vec<u8>| {
            if !part.is_empty() {
                lines.push(String::from_utf8_lossy(part).into_owned());
                part.clear();
            }
        };
        if let Ok(mut file) = std::fs::File::open(&self.path)
            && file.seek(SeekFrom::Start(self.at)).is_ok()
        {
            let mut buf = [0u8; 16 * 1024];
            while let Ok(n @ 1..) = file.read(&mut buf) {
                self.at += n as u64;
                for &b in &buf[..n] {
                    if b == b'\n' || b == b'\r' {
                        line(&mut self.part);
                    } else if self.part.len() < LONGEST_LINE {
                        self.part.push(b);
                    }
                }
            }
        }
        if all {
            line(&mut self.part);
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::process::Command;

    use futures::StreamExt;

    use super::*;

    fn uid() -> u32 {
        // SAFETY: getuid never fails.
        unsafe { libc::getuid() }
    }

    /// A folder with a stand-in for each of `programs` (name, script), to go first on `PATH`.
    fn stand_ins(programs: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, script) in programs {
            let file = dir.path().join(name);
            std::fs::write(&file, format!("#!/usr/bin/env bash\n{script}\n")).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        dir
    }

    /// systemd-run that leaves the command running on its own, as a service does.
    const SYSTEMD_RUN: &str = r#"while [ "$1" != -- ]; do shift; done; shift
setsid "$@" > /dev/null 2>&1 < /dev/null &"#;

    fn script(bin: &Path, dir: &Path, mode: &str) -> std::process::Output {
        let path = std::env::var("PATH").unwrap();
        Command::new("bash")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/updater/start.sh"))
            .arg(dir)
            .arg(bin.join("update-cakeos"))
            .args([mode, "run-1"])
            .env("PATH", format!("{}:{path}", bin.display()))
            .env("SUDO_UID", uid().to_string())
            .output()
            .unwrap()
    }

    async fn followed(dir: &Path) -> (Vec<String>, i32) {
        let (out, mut rx) = mpsc::channel(8);
        let dir = dir.to_owned();
        let task = tokio::spawn(follow(dir, out));
        let (mut lines, mut code) = (Vec::new(), None);
        while let Some(message) = rx.next().await {
            match message {
                Message::Lines(l) => lines.extend(l),
                Message::Exit(c) => code = Some(c),
                other => panic!("{other:?}"),
            }
        }
        task.await.unwrap();
        (lines, code.expect("an end"))
    }

    /// The shell that started the update is restarted by it: nothing of the update hangs on
    /// that shell, and the next one tells how it went.
    #[tokio::test]
    async fn an_update_goes_on_without_the_shell_and_the_next_one_reads_on() {
        let bin = stand_ins(&[
            ("systemctl", "echo inactive; exit 3"),
            ("systemd-run", SYSTEMD_RUN),
            (
                "update-cakeos",
                "echo \"==> $*\"; sleep 1; echo late >&2; printf 'no end'; exit 3",
            ),
        ]);
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("run");
        let started = std::time::Instant::now();
        let out = script(bin.path(), &dir, "switch");
        assert!(out.status.success(), "{out:?}");
        assert!(started.elapsed() < Duration::from_millis(900), "it waited for it");
        assert!(exit_code(&dir).is_none());
        let log = dir.join("log").metadata().unwrap();
        assert_eq!(
            (log.uid(), log.mode() & 0o777),
            (uid(), 0o600),
            "nobody else reads it"
        );

        // whoever reads is a new process with nothing but the folder
        let seen = tmp.path().join("seen");
        let run = left_in(&dir, &seen, uid()).expect("one to read on from");
        assert_eq!((run.id.as_str(), run.mode), ("run-1", Mode::Switch));
        let (lines, code) = followed(&dir).await;
        assert_eq!(lines, ["==> apply --mode switch", "late", "no end"]);
        assert_eq!(code, 3);

        // one that ended between two shells is told too, once, and to who started it
        assert!(left_in(&dir, &seen, uid()).is_some());
        assert!(left_in(&dir, &seen, uid() + 1).is_none());
        std::fs::write(&seen, "run-1").unwrap();
        assert!(left_in(&dir, &seen, uid()).is_none());
    }

    #[test]
    fn a_second_update_leaves_the_first_ones_log_alone() {
        let bin = stand_ins(&[
            ("systemctl", "echo active"),
            ("systemd-run", "exit 1"),
            ("update-cakeos", ""),
        ]);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("log"), "the first\n").unwrap();
        let out = script(bin.path(), dir.path(), "boot");
        assert_eq!(out.status.code(), Some(75));
        assert!(String::from_utf8_lossy(&out.stderr).contains("running already"));
        let log = std::fs::read_to_string(dir.path().join("log")).unwrap();
        assert_eq!(log, "the first\n");
    }

    #[test]
    fn an_update_that_did_not_start_is_not_read_on_from() {
        let bin = stand_ins(&[
            ("systemctl", "echo inactive; exit 3"),
            ("systemd-run", "echo no bus >&2; exit 4"),
            ("update-cakeos", ""),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let out = script(bin.path(), dir.path(), "boot");
        assert_eq!(out.status.code(), Some(4));
        assert!(left_in(dir.path(), &dir.path().join("seen"), uid()).is_none());
    }

    #[test]
    fn a_line_waits_for_its_end() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("log");
        let mut tail = Tail::new(file.clone());
        assert!(tail.read(false).is_empty(), "no file yet");
        std::fs::write(&file, "one\ntw").unwrap();
        assert_eq!(tail.read(false), ["one"]);
        std::fs::write(&file, "one\ntwo\r\nthree").unwrap();
        assert_eq!(tail.read(false), ["two"]);
        assert_eq!(tail.read(true), ["three"]);
    }
}
