//! What a password prompt says: the processes or the unit it is for, so nobody gives a password
//! for "a process".

use crate::target::{Target, TargetError, Verified};

/// Most processes named in one prompt.
const NAMED: usize = 3;

/// A process's own name for itself, made safe to show: a process can call itself anything, line
/// breaks and direction marks included.
fn plain(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| {
            let odd = c.is_control()
                || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
            if odd { '\u{fffd}' } else { c }
        })
        .take(32)
        .collect();
    if name.trim().is_empty() {
        "a process with no name".into()
    } else {
        format!("\u{201c}{name}\u{201d}")
    }
}

/// Names the processes of a call (\u{201c}nginx\u{201d} (process 812), ...). `Err` when none of them is one the
/// helper would act on: then there is nothing to ask a password for.
pub fn processes(targets: &[(u32, u64)]) -> Result<String, Vec<(u32, TargetError)>> {
    let mut errors = Vec::new();
    let mut named = Vec::new();
    let mut live = 0;
    for &(pid, start_time) in targets {
        match Verified::open(Target { pid, start_time }).and_then(|v| v.name()) {
            Ok(name) => {
                live += 1;
                if named.len() < NAMED {
                    named.push(format!("{} (process {pid})", plain(&name)));
                }
            }
            Err(e) => errors.push((pid, e)),
        }
    }
    if live == 0 {
        return Err(errors);
    }
    let more = live - named.len();
    Ok(match (named.as_slice(), more) {
        ([one], 0) => one.clone(),
        ([first @ .., last], 0) => format!("{} and {last}", first.join(", ")),
        (all, 1) => format!("{} and 1 more process", all.join(", ")),
        (all, n) => format!("{} and {n} more processes", all.join(", ")),
    })
}

/// `SIGTERM` for 15.
pub fn signal(n: i32) -> &'static str {
    match n {
        libc::SIGTERM => "SIGTERM",
        libc::SIGKILL => "SIGKILL",
        libc::SIGSTOP => "SIGSTOP",
        libc::SIGCONT => "SIGCONT",
        libc::SIGHUP => "SIGHUP",
        libc::SIGINT => "SIGINT",
        libc::SIGUSR1 => "SIGUSR1",
        libc::SIGUSR2 => "SIGUSR2",
        _ => "a signal",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_can_not_rewrite_the_prompt() {
        assert_eq!(plain("nginx"), "\u{201c}nginx\u{201d}");
        assert_eq!(plain("a\nb\u{202e}c"), "\u{201c}a\u{fffd}b\u{fffd}c\u{201d}");
        assert_eq!(plain(" "), "a process with no name");
        assert!(plain(&"x".repeat(500)).chars().count() <= 34);
    }

    #[test]
    fn every_offered_signal_has_a_name() {
        for s in crate::target::SIGNALS {
            assert_ne!(signal(s), "a signal", "{s}");
        }
    }
}
