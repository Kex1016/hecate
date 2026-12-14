//! The processes the shell starts to capture the screen for itself (Memento's recording and
//! replay buffer, the region tool's grim). The bar's dot and Lens's "who is looking" leave
//! exactly these out. Every other process the shell starts (the launcher starts every app as
//! its child) is an app like any other: if it captures the screen, it is listed.

use std::sync::Mutex;

static PIDS: Mutex<Vec<i32>> = Mutex::new(Vec::new());

/// Keeps a pid on the list until it is dropped.
#[derive(Debug)]
pub struct Guard(i32);

/// Marks `pid` as a capture helper of the shell, for as long as the guard lives.
pub fn register(pid: u32) -> Guard {
    let pid = pid as i32;
    PIDS.lock().unwrap_or_else(|e| e.into_inner()).push(pid);
    Guard(pid)
}

impl Drop for Guard {
    fn drop(&mut self) {
        let mut all = PIDS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = all.iter().position(|p| *p == self.0) {
            all.swap_remove(i);
        }
    }
}

/// Is `pid` one of the shell's own capture helpers?
pub fn is_helper(pid: i32) -> bool {
    PIDS.lock().unwrap_or_else(|e| e.into_inner()).contains(&pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pid_is_a_helper_only_while_its_guard_lives() {
        // a pid no other test registers
        let g = register(4_000_001);
        assert!(is_helper(4_000_001));
        assert!(!is_helper(4_000_002));
        drop(g);
        assert!(!is_helper(4_000_001));
    }
}
