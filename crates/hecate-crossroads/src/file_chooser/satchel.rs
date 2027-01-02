//! Running `hecate-satchel --portal`: the question on its stdin, the answer on its stdout,
//! stopped when the frontend closes the request, and its window tinted gold (it speaks for
//! another program, like every portal dialog).

use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use super::answer::{self, Answer};
use super::options::Ask;

/// Names Satchel's binary (an absolute path); else `hecate-satchel` is looked up on `PATH`.
pub const PROGRAM_ENV: &str = "HECATE_SATCHEL";

/// A Satchel that ends sooner than this without answering never showed its window (no
/// display, missing libraries): Crossroads falls back to GTK's chooser instead.
pub const EARLY: Duration = Duration::from_secs(4);

/// Most bytes kept of its stdout: some hundred thousand files.
const MAX_OUT: u64 = 64 << 20;

/// How long a closed request's Satchel gets to quit after SIGTERM.
const GRACE: Duration = Duration::from_secs(2);

pub fn program() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(PROGRAM_ENV).filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        return p.is_absolute().then_some(p);
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join("hecate-satchel"))
        .find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// It never ran or never showed its window: GTK may answer instead.
    Early(String),
    /// It ran a while, then stopped without answering (a crash).
    Late(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Run {
    Answered(Answer),
    /// The frontend closed the request; Satchel was told to quit.
    Closed,
    Failed(Failure),
}

/// Ask Satchel, until it answers or `closed` ends.
pub async fn run(program: &Path, ask: &Ask, closed: impl Future<Output = ()>) -> Run {
    let started = Instant::now();
    let mut child = match Command::new(program)
        .arg("--portal")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return Run::Failed(Failure::Early(format!("{}: {e}", program.display()))),
    };
    let pid = child.id();
    let question = match serde_json::to_vec(ask) {
        Ok(mut q) => {
            q.push(b'\n');
            q
        }
        Err(e) => return Run::Failed(Failure::Early(format!("the question: {e}"))),
    };
    if let Some(mut stdin) = child.stdin.take() {
        // A Satchel that dies at once closes the pipe: its exit says why, below.
        let _ = stdin.write_all(&question).await;
        drop(stdin);
    }
    let tint = pid.map(|pid| tokio::spawn(tint_gold(pid as i32)));
    let mut stdout = child.stdout.take();
    let finished = async {
        let mut out = Vec::new();
        if let Some(s) = stdout.as_mut() {
            let _ = s.take(MAX_OUT).read_to_end(&mut out).await;
            // never leave it waiting on a full pipe: it wouldn't end
            let _ = tokio::io::copy(s, &mut tokio::io::sink()).await;
        }
        (out, child.wait().await)
    };
    let result = tokio::select! {
        (out, status) = finished => Some((out, status)),
        () = closed => None,
    };
    if let Some(t) = tint {
        t.abort();
    }
    match result {
        Some((out, status)) => match answer::parse(&out) {
            Some(a) => Run::Answered(a),
            None => {
                let why = match status {
                    Ok(s) => format!("Satchel ended ({s}) without an answer"),
                    Err(e) => format!("Satchel: {e}"),
                };
                if started.elapsed() < EARLY {
                    Run::Failed(Failure::Early(why))
                } else {
                    Run::Failed(Failure::Late(why))
                }
            }
        },
        None => {
            stop(&mut child, pid).await;
            Run::Closed
        }
    }
}

/// SIGTERM, then SIGKILL if it is still there after [`GRACE`].
async fn stop(child: &mut tokio::process::Child, pid: Option<u32>) {
    if let Some(pid) = pid {
        // SAFETY: plain syscall on our own child, which hasn't been reaped yet (we hold it).
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
    }
    if tokio::time::timeout(GRACE, child.wait()).await.is_err() {
        let _ = child.kill().await;
    }
}

/// Tint Satchel's window gold once hecate maps it (tried for a while; it gives up quietly
/// without hecate).
async fn tint_gold(pid: i32) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let r = crate::compositor::request(hecate_ipc::Request::Action {
            action: serde_json::json!({ "border_tint": "gold" }),
            target: Some(hecate_ipc::Selector::Pid(pid)),
        })
        .await;
        match r {
            Ok(_) => return,
            Err(e) if e.contains("is not set") => return,
            Err(_) => tokio::time::sleep(Duration::from_millis(150)).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn an_answer_with_very_many_files_is_read_to_its_end() {
        let d = tempfile::tempdir().unwrap();
        let program = d.path().join("satchel");
        // 30,000 addresses of about 80 bytes: more than two megabytes on one line
        std::fs::write(
            &program,
            "#!/bin/sh\ncat >/dev/null\nprintf '{\"response\":0,\"uris\":[\"file:///first\"'\n\
             i=0; while [ $i -lt 30000 ]; do \
             printf ',\"file:///a/folder/with/quite/a/long/name/so/that/it/adds/up/quickly/photo-%s.jpeg\"' $i; \
             i=$((i+1)); done\nprintf ']}\\n'\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ask =
            super::super::options::parse(super::super::options::Kind::Open, "", "", "", &Default::default())
                .ask;
        let run = run(&program, &ask, std::future::pending());
        let got = tokio::time::timeout(Duration::from_secs(30), run)
            .await
            .expect("it hangs");
        let Run::Answered(a) = got else { panic!("{got:?}") };
        assert_eq!(a.uris.len(), 30_001);
    }
}
