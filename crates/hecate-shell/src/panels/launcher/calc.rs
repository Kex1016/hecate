//! The calculator: `qalc`, which the launcher runs on whatever is in the field, before anybody
//! pressed Enter. libqalculate has functions that start programs (`command`, `plot`) and write
//! files (`export`), under a translated name too, so it is the kernel that stops them: qalc may
//! start no other program and write nothing but its own exchange rates ([`confine`]).

use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use landlock::{
    ABI, AccessFs, CompatLevel, Compatible, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr,
};

/// How long qalc may work on one line, in its own count and by the clock.
const WORK_MS: &str = "2000";
const LIMIT: Duration = Duration::from_secs(5);

/// The rates qalc keeps in its data folder once the person let it fetch them.
const RATES: [&str; 4] = ["eurofxref-daily.xml", "btc.json", "rates.json", "nrby.json"];

/// `expr` and what it comes to (empty: nothing).
pub async fn result(expr: String) -> (String, String) {
    let out = match super::apps::find("qalc") {
        Some(qalc) => {
            let mut cmd = tokio::process::Command::new(&qalc);
            cmd.args(["-t", "-m", WORK_MS, "--", &expr]);
            match confine(&mut cmd, &qalc, &rates()) {
                Ok(()) => printed(cmd).await,
                // rather no answer than a program started by what was pasted
                Err(e) => {
                    tracing::warn!("launcher: no calculator, qalc can't be confined: {e}");
                    String::new()
                }
            }
        }
        None => String::new(),
    };
    (expr, out.trim().to_owned())
}

async fn printed(cmd: tokio::process::Command) -> String {
    crate::panels::quick::support::read(cmd, LIMIT)
        .await
        .map_or_else(String::new, |(_, out)| out)
}

fn rates() -> Vec<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")));
    let Some(dir) = data.map(|d| d.join("qalculate")) else {
        return Vec::new();
    };
    RATES.iter().map(|f| dir.join(f)).collect()
}

/// `cmd`, which runs `program`, may start nothing but that, and write, make and remove no file
/// but those of `files` that exist.
fn confine(cmd: &mut tokio::process::Command, program: &Path, files: &[PathBuf]) -> Result<(), String> {
    let rules = rules(program, files).map_err(|e| e.to_string())?;
    // SAFETY: two system calls, nothing allocated; `rules` lives as long as the closure.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                || libc::syscall(libc::SYS_landlock_restrict_self, rules.as_raw_fd(), 0) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(())
}

/// Landlock's rules for [`confine`]. An error when the kernel can't keep them.
fn rules(program: &Path, files: &[PathBuf]) -> Result<OwnedFd, Box<dyn std::error::Error>> {
    // what every kernel with Landlock knows; the later rights close further ways to write
    let must = AccessFs::from_write(ABI::V1) | AccessFs::Execute;
    let write = AccessFs::WriteFile | AccessFs::Truncate;
    let mut rules = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(must)?
        .set_compatibility(CompatLevel::BestEffort)
        .handle_access(AccessFs::from_write(ABI::V5))?
        .create()?;
    // the kernel starts a program through its interpreter (ld.so)
    for path in [Some(program.to_owned()), interpreter(program)]
        .into_iter()
        .flatten()
    {
        rules = rules.add_rule(PathBeneath::new(PathFd::new(path)?, AccessFs::Execute))?;
    }
    for file in files.iter().map(PathBuf::as_path).chain([Path::new("/dev/null")]) {
        // one that isn't there can't be made either
        if let Ok(fd) = PathFd::new(file) {
            rules = rules.add_rule(PathBeneath::new(fd, write))?;
        }
    }
    Option::<OwnedFd>::from(rules).ok_or_else(|| "no Landlock in this kernel".into())
}

/// The `PT_INTERP` of a 64-bit ELF file.
fn interpreter(program: &Path) -> Option<PathBuf> {
    let file = std::fs::File::open(program).ok()?;
    let read = |at: u64, len: usize| {
        let mut buf = vec![0; len];
        file.read_exact_at(&mut buf, at).ok().map(|()| buf)
    };
    let u16_at = |b: &[u8], at: usize| u16::from_ne_bytes([b[at], b[at + 1]]);
    let u64_at = |b: &[u8], at: usize| u64::from_ne_bytes(b[at..at + 8].try_into().expect("eight"));
    let head = read(0, 64)?;
    if !head.starts_with(b"\x7fELF\x02") {
        return None;
    }
    let (table, size, count) = (u64_at(&head, 32), u16_at(&head, 54), u16_at(&head, 56));
    (0..u64::from(count)).find_map(|i| {
        let entry = read(table.checked_add(i * u64::from(size))?, 56)?;
        let kind = u32::from_ne_bytes(entry[..4].try_into().ok()?);
        if kind != libc::PT_INTERP {
            return None;
        }
        let len = usize::try_from(u64_at(&entry, 32)).ok().filter(|n| *n <= 4096)?;
        let path = read(u64_at(&entry, 8), len)?;
        let path = path.split(|b| *b == 0).next()?;
        Some(PathBuf::from(std::str::from_utf8(path).ok()?))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::launcher::apps::find;

    /// What `sh` says to `script` once it is confined; `$1` is `dir`.
    async fn confined(script: &str, dir: &Path, files: &[PathBuf]) -> String {
        let sh = find("sh").unwrap();
        let mut cmd = tokio::process::Command::new(&sh);
        cmd.args(["-c", script, "sh"]).arg(dir);
        confine(&mut cmd, &sh, files).expect("Landlock");
        printed(cmd).await
    }

    #[tokio::test]
    async fn a_confined_program_starts_nothing_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("kept"), "as it was").unwrap();
        std::fs::write(dir.join("rates.json"), "old").unwrap();
        let touch = find("touch").unwrap();
        let script = format!(
            "'{}' \"$1/started\" 2>/dev/null; (echo x > \"$1/made\") 2>/dev/null; \
             (: > \"$1/kept\") 2>/dev/null; echo new > \"$1/rates.json\"; echo done 2>/dev/null",
            touch.display()
        );
        let files = [dir.join("rates.json"), dir.join("btc.json")];
        assert_eq!(confined(&script, dir, &files).await.trim(), "done");
        assert!(!dir.join("started").exists(), "it started a program");
        assert!(!dir.join("made").exists(), "it made a file");
        assert_eq!(std::fs::read_to_string(dir.join("kept")).unwrap(), "as it was");
        assert_eq!(std::fs::read_to_string(dir.join("rates.json")).unwrap(), "new\n");
    }

    /// Where there is a qalc (the dev shell of a machine with one): the real thing.
    #[tokio::test]
    async fn the_text_in_the_field_runs_no_command() {
        if find("qalc").is_none() {
            eprintln!("no qalc on PATH: only the confinement itself was tested");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let at = tmp.path().display();
        for (text, mark) in [
            (format!("2+2; command(touch, \"{at}/a\")"), "a"),
            (format!("2+2; export([1, 2], \"{at}/b\")"), "b"),
        ] {
            let _ = result(text.clone()).await;
            assert!(!tmp.path().join(mark).exists(), "{text}");
        }
        assert_eq!(result("2+2".into()).await.1, "4");
        // an option is text
        assert_eq!(result("-2+2".into()).await.1, "0");
    }
}
