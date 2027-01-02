//! Running `flatpak` and `fwupdmgr`: one call with a time limit, or one followed line by line.

use std::process::Stdio;
use std::time::Duration;

use futures::channel::mpsc;
use futures::{SinkExt, Stream};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

/// The user's tools may only be in a profile.
pub fn path() -> String {
    let path = std::env::var("PATH").unwrap_or_default();
    let user = std::env::var("USER").unwrap_or_default();
    let home = std::env::var("HOME").unwrap_or_default();
    format!("{path}:/run/current-system/sw/bin:/etc/profiles/per-user/{user}/bin:{home}/.nix-profile/bin")
}

#[derive(Debug, Clone, Default)]
pub struct Output {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

fn command(program: &str, args: &[&str]) -> tokio::process::Command {
    let mut c = tokio::process::Command::new(program);
    // the answers are read by their English words
    c.args(args).env("PATH", path()).env("LC_ALL", "C.UTF-8");
    c
}

/// Whether there is such a program to run.
pub fn there(program: &str) -> bool {
    std::env::split_paths(&path()).any(|dir| dir.join(program).is_file())
}

/// `None` when the program isn't there, couldn't start or took longer than `limit`.
pub async fn run(program: &str, args: &[&str], input: &str, limit: Duration) -> Option<Output> {
    let mut child = command(program, args)
        .stdin(if input.is_empty() {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let stdin = child.stdin.take();
    let (out, err) = (child.stdout.take()?, child.stderr.take()?);
    let all = async {
        let told = async {
            if let Some(mut stdin) = stdin {
                let _ = stdin.write_all(input.as_bytes()).await;
            }
        };
        let (_, stdout, stderr) = futures::join!(told, whole(out), whole(err));
        Some(Output {
            ok: child.wait().await.ok()?.success(),
            stdout,
            stderr,
        })
    };
    tokio::time::timeout(limit, all).await.ok()?
}

/// The most that is read of one answer: an install with many apps lists hundreds of kilobytes.
const MOST_OUTPUT: u64 = 16 * 1024 * 1024;

async fn whole(from: impl AsyncRead + Unpin) -> String {
    let mut text = Vec::new();
    let _ = from.take(MOST_OUTPUT).read_to_end(&mut text).await;
    String::from_utf8_lossy(&text).into_owned()
}

#[derive(Debug, Clone)]
pub enum Step {
    Line(String),
    /// The exit code, -1 when it didn't end by itself.
    Exit(i32),
}

/// Follow one command: every line of both streams (a `\r` ends a line too, for progress
/// drawn over itself), then its exit code. Dropping the stream does not stop the command: an
/// install that was started goes on.
pub fn follow(program: &'static str, args: Vec<String>) -> impl Stream<Item = Step> + Send {
    let (mut out, rx) = mpsc::channel(64);
    // the services' runtime: a panel may ask from outside any
    crate::services::hub::runtime().spawn(async move {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let spawned = command(program, &args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(false)
            .spawn();
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => {
                let _ = out
                    .send(Step::Line(format!("error: couldn't start {program}: {e}")))
                    .await;
                let _ = out.send(Step::Exit(127)).await;
                return;
            }
        };
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        futures::join!(lines(stdout, out.clone()), lines(stderr, out.clone()));
        let code = child.wait().await.ok().and_then(|s| s.code()).unwrap_or(-1);
        let _ = out.send(Step::Exit(code)).await;
    });
    rx
}

/// Reads to the end even when nobody listens any more: a full pipe would stall the command.
async fn lines(mut from: impl AsyncRead + Unpin, mut out: mpsc::Sender<Step>) {
    let mut buf = [0u8; 1024];
    let mut line = Vec::new();
    loop {
        let n = match from.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for &b in &buf[..n] {
            if b == b'\n' || b == b'\r' {
                if !line.is_empty() {
                    let _ = out
                        .send(Step::Line(String::from_utf8_lossy(&line).into_owned()))
                        .await;
                    line.clear();
                }
            } else if line.len() < 4096 {
                line.push(b);
            }
        }
    }
    if !line.is_empty() {
        let _ = out
            .send(Step::Line(String::from_utf8_lossy(&line).into_owned()))
            .await;
    }
}

#[cfg(test)]
mod tests {
    use futures::StreamExt;

    use super::*;

    #[tokio::test]
    async fn a_followed_command_gives_both_streams_then_its_code() {
        let steps: Vec<Step> = follow(
            "sh",
            vec!["-c".into(), "printf 'a\\rb\\n'; echo c >&2; exit 3".into()],
        )
        .collect()
        .await;
        let mut lines: Vec<String> = steps
            .iter()
            .filter_map(|s| match s {
                Step::Line(l) => Some(l.clone()),
                Step::Exit(_) => None,
            })
            .collect();
        lines.sort();
        assert_eq!(lines, ["a", "b", "c"]);
        assert!(matches!(steps.last(), Some(Step::Exit(3))));
    }

    #[tokio::test]
    async fn a_missing_program_and_a_slow_one_give_no_answer() {
        let soon = Duration::from_millis(200);
        assert!(run("hecate-no-such-program", &[], "", soon).await.is_none());
        assert!(run("sleep", &["5"], "", soon).await.is_none());
        let echoed = run("cat", &[], "n\n", Duration::from_secs(5)).await.unwrap();
        assert!(echoed.ok && echoed.stdout == "n\n");
        // more than a pipe holds, to a program that reads none of it
        let long = "n".repeat(1024 * 1024);
        let asked = tokio::time::timeout(Duration::from_secs(10), run("sleep", &["60"], &long, soon)).await;
        assert!(asked.expect("the limit counts from the start").is_none());
    }
}
