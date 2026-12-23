//! Changing your own password with the system's `passwd`.
//!
//! `passwd` runs the PAM `passwd` conversation as root, which is the only way a user's own process
//! can change a shadow password (`pam_chauthtok` in the shell could not write the file). It is
//! started without arguments, and the passwords are written to its stdin as it asks for them: they
//! are never on a command line, in the environment, in a file or in a log. This is how GNOME
//! Settings does it too.
//!
//! Nothing stops `passwd` half-way once it has everything: to give up, its stdin is closed, and it
//! ends by itself with the password unchanged.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use haiiro_iced::Typed;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use zeroize::Zeroizing;

/// The most bytes a password may have here. PAM reads an answer into 512 bytes; what is past that
/// would be read as the answer to the next question.
pub const MAX: usize = 500;

/// How long the whole conversation may take. A wrong password alone costs about two seconds.
pub const DEADLINE: Duration = Duration::from_secs(30);

/// Why the password was not changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The password you have now was wrong.
    Now(String),
    /// The new one was not good enough, in the system's own words.
    New(String),
    /// Anything else.
    Other(String),
}

impl Refused {
    pub fn words(&self) -> &str {
        match self {
            Refused::Now(w) | Refused::New(w) | Refused::Other(w) => w,
        }
    }
}

/// The system's `passwd`: NixOS keeps the setuid one in its wrappers. `None` when there is none
/// that can change a password.
pub fn program() -> Option<PathBuf> {
    ["/run/wrappers/bin/passwd", "/usr/bin/passwd", "/bin/passwd"]
        .into_iter()
        .map(PathBuf::from)
        .find(|p| setuid_root(p))
}

fn setuid_root(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.uid() == 0 && m.mode() & 0o4000 != 0)
}

/// What a prompt asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    Now,
    New,
    Again,
}

impl Asked {
    /// From the prompt's words, in the C locale. The order matters: "Retype new password".
    fn of(prompt: &str) -> Option<Asked> {
        let p = prompt.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| p.contains(w));
        if !p.contains("password") {
            None
        } else if has(&["retype", "re-type", "re-enter", "reenter", "again", "confirm"]) {
            Some(Asked::Again)
        } else if has(&["current", "old"]) {
            Some(Asked::Now)
        } else if has(&["new"]) {
            Some(Asked::New)
        } else {
            None
        }
    }
}

/// One of its output streams: whole lines are what it says, a tail that ends in a colon and
/// has no newline is a question.
#[derive(Default)]
struct Heard {
    tail: Vec<u8>,
}

impl Heard {
    fn take(&mut self, bytes: &[u8], said: &mut Vec<String>) {
        self.tail.extend_from_slice(bytes);
        while let Some(i) = self.tail.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.tail.drain(..=i).collect();
            said.push(String::from_utf8_lossy(&line).trim().to_owned());
        }
    }

    fn question(&self) -> Option<String> {
        let t = String::from_utf8_lossy(&self.tail);
        let t = t.trim();
        t.ends_with(':').then(|| t.to_owned())
    }
}

/// How long a tail that looks like a question, but not one we know, may still turn out to be the
/// first half of a line.
const SETTLE: Duration = Duration::from_millis(500);
/// How long `passwd` gets to end after its stdin was closed.
const LEAVE: Duration = Duration::from_secs(5);
/// The most output that is listened to.
const MOST: usize = 64 * 1024;

/// Changes the password from `now` to `new`, or says why not.
pub async fn change(program: &Path, now: Typed, new: Typed, deadline: Duration) -> Result<(), Refused> {
    change_in(std::env::var_os("XDG_RUNTIME_DIR"), program, now, new, deadline).await
}

/// `runtime_dir` is where PAM's keyring module finds the running keyring, which has to learn the
/// new password too: the next login opens it with that. Nothing else of the environment is passed.
async fn change_in(
    runtime_dir: Option<OsString>,
    program: &Path,
    now: Typed,
    new: Typed,
    deadline: Duration,
) -> Result<(), Refused> {
    for (what, refused) in [
        (&now, Refused::Now as fn(String) -> Refused),
        (&new, Refused::New),
    ] {
        if what.len() > MAX {
            return Err(refused(format!("a password here can have {MAX} bytes at most")));
        }
        if what.contains(|c: char| c.is_control()) {
            return Err(refused(
                "a password can't hold a line break or another control key".into(),
            ));
        }
    }
    let mut child = tokio::process::Command::new(program)
        .env_clear()
        .env("LC_ALL", "C")
        .envs(runtime_dir.map(|dir| ("XDG_RUNTIME_DIR", dir)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Refused::Other(format!("passwd did not start: {e}")))?;
    let (Some(stdin), Some(out), Some(err)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(Refused::Other("passwd did not start".into()));
    };
    let end = tokio::time::Instant::now() + deadline;
    let mut talk = Talk::default();
    let gave_up = tokio::time::timeout_at(end, talk.run(stdin, out, err, &now, &new)).await;
    // Its stdin is closed now: a `passwd` that still waits for an answer ends by itself.
    let left = tokio::time::timeout(LEAVE, child.wait()).await;
    let status = match left {
        Ok(status) => status.ok(),
        Err(_) => {
            let _ = child.start_kill();
            None
        }
    };
    if gave_up.is_err() || (status.is_none() && talk.unknown.is_none()) {
        return Err(Refused::Other(
            "the system did not answer in time. Try the old password before you log out.".into(),
        ));
    }
    if status.is_some_and(|s| s.success()) {
        return Ok(());
    }
    Err(talk.why())
}

/// The conversation so far.
#[derive(Default)]
struct Talk {
    /// What the last answer was for.
    last: Option<Asked>,
    said: Vec<String>,
    /// A question this page has no answer for.
    unknown: Option<String>,
}

impl Talk {
    /// Answers until the program closes its output, asks for a second new password (it refused
    /// the first) or asks something unknown. Dropping `stdin` on the way out ends it.
    async fn run(
        &mut self,
        mut stdin: tokio::process::ChildStdin,
        mut out: impl AsyncRead + Unpin,
        mut err: impl AsyncRead + Unpin,
        now: &Typed,
        new: &Typed,
    ) {
        let (mut from_out, mut from_err) = (Heard::default(), Heard::default());
        let (mut out_open, mut err_open) = (true, true);
        let (mut a, mut b) = ([0u8; 1024], [0u8; 1024]);
        let mut read = 0;
        let mut answered_new = false;
        while (out_open || err_open) && read < MOST {
            let question = from_err.question().or_else(|| from_out.question());
            if let Some(q) = &question
                && let Some(asked) = Asked::of(q)
            {
                let answer = match asked {
                    // a second time: what was sent before was refused
                    Asked::Now if self.last.is_some() => return,
                    Asked::New if answered_new => return,
                    Asked::Now => now,
                    Asked::New | Asked::Again => new,
                };
                answered_new |= asked == Asked::New;
                self.last = Some(asked);
                from_err.tail.clear();
                from_out.tail.clear();
                let mut line = Zeroizing::new(Vec::with_capacity(answer.len() + 1));
                line.extend_from_slice(answer.as_bytes());
                line.push(b'\n');
                if stdin.write_all(&line).await.is_err() {
                    return;
                }
                continue;
            }
            let settled = async {
                match &question {
                    Some(_) => tokio::time::sleep(SETTLE).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                n = out.read(&mut a), if out_open => match n {
                    Ok(n) if n > 0 => { read += n; from_out.take(&a[..n], &mut self.said) }
                    _ => out_open = false,
                },
                n = err.read(&mut b), if err_open => match n {
                    Ok(n) if n > 0 => { read += n; from_err.take(&b[..n], &mut self.said) }
                    _ => err_open = false,
                },
                () = settled => {
                    self.unknown = question;
                    return;
                }
            }
        }
    }

    /// Why it failed, in the system's words where it had any.
    fn why(&self) -> Refused {
        if let Some(q) = &self.unknown {
            return Refused::Other(format!(
                "the system asks for something this page can't answer ({q}). Use passwd in a terminal."
            ));
        }
        let words: Vec<&str> = self
            .said
            .iter()
            .map(|l| l.strip_prefix("passwd: ").unwrap_or(l))
            .filter(|l| !l.is_empty() && !empty_words(l))
            .collect();
        let words = words.join(" ");
        match self.last {
            Some(Asked::Now) if words.is_empty() => {
                Refused::Now("that is not the password you have now".into())
            }
            Some(Asked::New | Asked::Again) if words.is_empty() => {
                Refused::New("the system refused it and gave no reason".into())
            }
            Some(Asked::New | Asked::Again) => Refused::New(words),
            _ if words.is_empty() => Refused::Other("the system refused and gave no reason".into()),
            _ => Refused::Other(words),
        }
    }
}

/// Lines `passwd` prints around every failure, which say nothing about it.
fn empty_words(line: &str) -> bool {
    let l = line.to_lowercase();
    [
        "changing password for",
        "password unchanged",
        "authentication token manipulation error",
        "authentication failure",
        "have exhausted maximum number of retries",
    ]
    .iter()
    .any(|w| l.contains(w))
}

/// What `passwd -S` says about your password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Age {
    /// Set by the installer and never changed (NixOS writes day 1 for it).
    Installed,
    Days(i64),
    /// The account has no password.
    Empty,
    Locked,
}

impl Age {
    pub fn words(self) -> String {
        match self {
            Age::Installed => "not changed since the install".into(),
            Age::Days(0) => "changed today".into(),
            Age::Days(1) => "changed yesterday".into(),
            Age::Days(n) => format!("changed {n} days ago"),
            Age::Empty => "none, anyone gets in".into(),
            Age::Locked => "locked".into(),
        }
    }
}

/// Reads one `passwd -S` line, `today` in days since 1970.
pub fn age(line: &str, today: i64) -> Option<Age> {
    let mut f = line.split_whitespace().skip(1);
    match f.next()? {
        "NP" => return Some(Age::Empty),
        "L" | "LK" => return Some(Age::Locked),
        _ => {}
    }
    let day = days(f.next()?)?;
    Some(if day <= 1 {
        Age::Installed
    } else {
        Age::Days((today - day).max(0))
    })
}

/// `2026-12-23` or `12/23/2026` in days since 1970.
fn days(date: &str) -> Option<i64> {
    let part = |sep| -> Option<[i64; 3]> {
        let v: Vec<i64> = date.split(sep).map(|n| n.parse().ok()).collect::<Option<_>>()?;
        v.try_into().ok()
    };
    let (y, m, d) = match (part('-'), part('/')) {
        (Some([y, m, d]), _) => (y, m, d),
        (_, Some([m, d, y])) => (y, m, d),
        _ => return None,
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || !(1900..=9999).contains(&y) {
        return None;
    }
    // Howard Hinnant's days_from_civil
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    Some(era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468)
}

/// How old your password is, asked of `passwd -S` (which tells everyone about their own).
pub async fn own_age(program: &Path) -> Option<Age> {
    let out = tokio::process::Command::new(program)
        .arg("-S")
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(5), out)
        .await
        .ok()?
        .ok()?;
    let today = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs()
        / 86_400;
    age(&String::from_utf8_lossy(&out.stdout), today as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::testing::write_script;

    fn t(s: &str) -> Typed {
        s.to_owned().into()
    }

    /// A stand-in that talks as `passwd` does with pam_unix (taken down from the real one): prompts
    /// on stderr without a newline, one answer a line, a refused new password asked for again, and
    /// everything it was given kept in `log`.
    const FAKE: &str = r#"#!/bin/sh
log="$(dirname "$0")/log"
{ echo "args: $*"; env; } > "$log"
ask() { printf '%s' "$1" >&2; IFS= read -r a || { echo eof >> "$log"; bye; }; echo "got: $a" >> "$log"; }
bye() { echo 'passwd: Authentication token manipulation error' >&2; echo 'passwd: password unchanged' >&2; exit 10; }
ask 'Current password: '
[ "$a" = 'old one' ] || bye
while :; do
  ask 'New password: '; n="$a"
  ask 'Retype new password: '
  [ "$a" = "$n" ] || { echo 'Sorry, passwords do not match.' >&2; bye; }
  [ ${#n} -lt 6 ] && { echo 'You must choose a longer password.' >&2; continue; }
  break
done
echo 'Changing password for cakes.'
echo 'passwd: password updated successfully' >&2
"#;

    /// `change` starts the stand-in without a PATH, and the shell's own default finds nothing in a
    /// Nix build. So it gets this test's, not exported.
    fn stand_in(p: &Path, script: &str) {
        let path = std::env::var("PATH").expect("no PATH for the stand-in's tools");
        let body = script.strip_prefix("#!/bin/sh\n").expect("a sh script");
        write_script(p, &format!("#!/bin/sh\nPATH='{path}'\n{body}"));
    }

    fn run(script: &str, now: &str, new: &str, deadline: Duration) -> (Result<(), Refused>, String) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("passwd");
        stand_in(&p, script);
        let (now, new) = (t(now), t(new));
        let q = p.clone();
        let out =
            crate::services::hub::runtime().block_on(async move { change(&q, now, new, deadline).await });
        let log = std::fs::read_to_string(dir.path().join("log")).unwrap_or_default();
        (out, log)
    }

    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn it_answers_each_question_and_reports_the_change() {
        let (out, log) = run(FAKE, "old one", "battery staple", LONG);
        assert_eq!(out, Ok(()));
        let got: Vec<&str> = log.lines().filter(|l| l.starts_with("got")).collect();
        assert_eq!(
            got,
            ["got: old one", "got: battery staple", "got: battery staple"]
        );
    }

    #[test]
    fn no_password_is_on_the_command_line_or_in_the_environment() {
        let (out, log) = run(FAKE, "old one", "battery staple", LONG);
        assert_eq!(out, Ok(()));
        let started: Vec<&str> = log.lines().take_while(|l| !l.starts_with("got")).collect();
        assert_eq!(started[0], "args: ");
        assert!(started.contains(&"LC_ALL=C"), "{started:?}");
        assert!(
            !started
                .iter()
                .any(|l| l.contains("old one") || l.contains("battery")),
            "{started:?}"
        );
    }

    #[test]
    fn the_keyring_can_be_found_and_nothing_else_of_the_environment_is_passed() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("passwd");
        stand_in(&p, "#!/bin/sh\nenv > \"$(dirname \"$0\")/log\"\n");
        let _ = crate::services::hub::runtime()
            .block_on(async move { change_in(Some("/run/user/1".into()), &p, t("a"), t("b"), LONG).await });
        let log = std::fs::read_to_string(dir.path().join("log")).unwrap();
        // the shell that runs the script adds these
        let shells = |l: &&str| {
            !["PWD=", "SHLVL=", "_=", "OLDPWD=", "PATH="]
                .iter()
                .any(|v| l.starts_with(v))
        };
        let mut got: Vec<&str> = log.lines().filter(shells).collect();
        got.sort_unstable();
        assert_eq!(got, ["LC_ALL=C", "XDG_RUNTIME_DIR=/run/user/1"]);
    }

    #[test]
    fn a_wrong_current_password_is_told_apart() {
        let (out, log) = run(FAKE, "older one", "battery staple", LONG);
        assert!(matches!(out, Err(Refused::Now(_))), "{out:?}");
        assert!(!log.contains("battery"), "the new one was sent anyway");
    }

    #[test]
    fn a_refused_new_password_comes_with_the_systems_words_and_stops() {
        let (out, log) = run(FAKE, "old one", "abc", LONG);
        assert_eq!(
            out,
            Err(Refused::New("You must choose a longer password.".into()))
        );
        assert_eq!(log.matches("got: abc").count(), 2, "{log}");
        assert!(log.contains("eof"), "it was left waiting: {log}");
    }

    #[test]
    fn a_question_nobody_expected_is_not_answered() {
        let (out, log) = run(
            "#!/bin/sh\nprintf 'One-time code: ' >&2\nread -r a && echo \"got: $a\" > \"$(dirname \"$0\")/log\"\nexit 1\n",
            "old one",
            "battery staple",
            LONG,
        );
        assert!(
            matches!(&out, Err(Refused::Other(w)) if w.contains("One-time code")),
            "{out:?}"
        );
        assert_eq!(log, "");
    }

    #[test]
    fn a_reason_with_a_colon_is_not_a_question() {
        let (out, _) = run(
            "#!/bin/sh\nprintf 'Current password: ' >&2; read -r a\nprintf 'BAD PASSWORD:' >&2; sleep 0.1; echo ' not today' >&2\nexit 1\n",
            "old one",
            "battery staple",
            LONG,
        );
        assert_eq!(out, Err(Refused::Other("BAD PASSWORD: not today".into())));
    }

    #[test]
    fn a_silent_system_is_given_up_on() {
        let start = std::time::Instant::now();
        let (out, _) = run("#!/bin/sh\nexec sleep 60\n", "a", "b", Duration::from_millis(400));
        assert!(matches!(out, Err(Refused::Other(_))), "{out:?}");
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn what_would_run_into_the_next_answer_is_refused_here() {
        for new in ["x".repeat(MAX + 1), "two\nlines".into(), "nul\0".into()] {
            let (out, log) = run(FAKE, "old one", &new, LONG);
            assert!(matches!(out, Err(Refused::New(_))), "{out:?}");
            assert_eq!(log, "", "passwd was started");
        }
    }

    #[test]
    fn a_missing_program_is_said() {
        let r = crate::services::hub::runtime()
            .block_on(async { change(Path::new("/nonexistent/passwd"), t("a"), t("b"), LONG).await });
        assert!(matches!(r, Err(Refused::Other(_))), "{r:?}");
    }

    #[test]
    fn a_typed_password_is_never_printed() {
        assert_eq!(format!("{:?}", t("hunter2")), "Typed(..)");
    }

    #[test]
    fn the_age_of_a_password() {
        // 2026-12-23 is day 20810
        let today = 20810;
        let of = |s: &str| age(s, today);
        assert_eq!(of("cakes P 2026-12-23 0 99999 7 -1"), Some(Age::Days(0)));
        assert_eq!(of("cakes P 2026-11-19 0 99999 7 -1"), Some(Age::Days(34)));
        // older shadow prints month first
        assert_eq!(of("cakes P 11/19/2026 0 99999 7 -1"), Some(Age::Days(34)));
        assert_eq!(of("cakes P 1970-01-02 0 99999 7 -1"), Some(Age::Installed));
        assert_eq!(of("cakes NP 2026-11-19 0 99999 7 -1"), Some(Age::Empty));
        assert_eq!(of("cakes L 2026-11-19 0 99999 7 -1"), Some(Age::Locked));
        assert_eq!(of("cakes P never 0 99999 7 -1"), None);
        assert_eq!(of(""), None);
        assert_eq!(Age::Days(0).words(), "changed today");
        assert_eq!(Age::Days(1).words(), "changed yesterday");
        assert_eq!(Age::Days(34).words(), "changed 34 days ago");
    }

    /// The real `passwd`, for a throwaway account only: run the test binary as that user with
    /// `HECATE_TEST_PASSWD=<now>:<new>`.
    #[test]
    #[ignore = "changes the password of the user running it"]
    fn the_real_passwd() {
        let pair = std::env::var("HECATE_TEST_PASSWD").expect("HECATE_TEST_PASSWD=<now>:<new>");
        let (now, new) = pair.split_once(':').unwrap();
        let p = program().expect("no setuid passwd");
        let go = |a: &str, b: &str| {
            let (p, a, b) = (p.clone(), t(a), t(b));
            crate::services::hub::runtime().block_on(async move { change(&p, a, b, DEADLINE).await })
        };
        assert!(matches!(go("not it", new), Err(Refused::Now(_))));
        assert!(matches!(go(now, "ab"), Err(Refused::New(_))));
        assert_eq!(go(now, new), Ok(()));
        assert_eq!(go(new, now), Ok(()));
    }
}
