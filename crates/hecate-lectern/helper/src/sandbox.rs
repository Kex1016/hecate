//! Everything the process gives away before it reads a document.
//!
//! Three layers, all from inside the process, so they need no setuid program, no user
//! namespaces and nothing installed:
//!
//! 1. **seccomp** lets through the few system calls that reading and drawing take. There is none
//!    that makes a socket, starts a process or a program, writes a file, or maps memory that
//!    can be run. This layer is required: without it the process opens nothing.
//! 2. **Landlock** leaves only the font folders readable. On a kernel without it, the first
//!    layer takes opening files away altogether, and only text without fonts of its own suffers.
//! 3. **Limits** on memory, open files and the size of written files.
//!
//! The document itself comes as an open descriptor, so its path is never known in here.

use std::collections::BTreeMap;
use std::path::PathBuf;

use landlock::{
    ABI, Access, AccessFs, AccessNet, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus, Scope,
    path_beneath_rules,
};
use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter, SeccompRule,
};

/// Open files at a time: the socket, the document, a font folder and a few fonts.
const MAX_FILES: u64 = 64;

/// The first thing the process does: drops descriptors that leaked into it and ties its life
/// to the thread that started it.
pub fn leave_the_parent() {
    // SAFETY: plain system calls. Nothing has opened a descriptor above 2 yet.
    unsafe {
        libc::close_range(3, libc::c_uint::MAX, 0);
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
    }
}

/// Locks the process down for good. `fonts` stay readable, `memory` is the most address space.
/// The process must have only this one thread.
pub fn lock_down(fonts: &[PathBuf], memory: u64) -> Result<(), String> {
    limit(libc::RLIMIT_AS, memory)?;
    limit(libc::RLIMIT_NOFILE, MAX_FILES)?;
    limit(libc::RLIMIT_FSIZE, 0)?;
    limit(libc::RLIMIT_CORE, 0)?;
    // SAFETY: a plain system call; keeps other processes of the user from looking in.
    unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0) };
    let files = landlock(fonts).unwrap_or_else(|e| {
        eprintln!("no Landlock, so no system fonts: {e}");
        false
    });
    seccomp(files)
}

fn limit(what: libc::__rlimit_resource_t, most: u64) -> Result<(), String> {
    let limit = libc::rlimit {
        rlim_cur: most,
        rlim_max: most,
    };
    // SAFETY: `limit` outlives the call.
    match unsafe { libc::setrlimit(what, &limit) } {
        0 => Ok(()),
        _ => Err(format!("limit {what}: {}", std::io::Error::last_os_error())),
    }
}

/// True when files are now out of reach, `fonts` aside.
fn landlock(fonts: &[PathBuf]) -> Result<bool, landlock::RulesetError> {
    // the newest rights the crate knows; what an older kernel lacks, seccomp denies anyway
    let abi = ABI::V6;
    let read = AccessFs::ReadFile | AccessFs::ReadDir;
    let status = Ruleset::default()
        .handle_access(AccessFs::from_all(abi))?
        .handle_access(AccessNet::from_all(abi))?
        .scope(Scope::from_all(abi))?
        .create()?
        .add_rules(path_beneath_rules(fonts, read))?
        .restrict_self()?;
    Ok(status.ruleset != RulesetStatus::NotEnforced)
}

fn seccomp(may_open: bool) -> Result<(), String> {
    let failed = |e: &dyn std::fmt::Display| format!("seccomp: {e}");
    // what isn't listed fails as "not permitted": harmless calls of the C library go on, and
    // the others do nothing
    let filter = SeccompFilter::new(
        rules(may_open).map_err(|e| failed(&e))?,
        SeccompAction::Errno(libc::EPERM as u32),
        SeccompAction::Allow,
        std::env::consts::ARCH.try_into().map_err(|e| failed(&e))?,
    )
    .map_err(|e| failed(&e))?;
    let program: BpfProgram = filter.try_into().map_err(|e| failed(&e))?;
    seccompiler::apply_filter(&program).map_err(|e| failed(&e))
}

type Rules = BTreeMap<i64, Vec<SeccompRule>>;

fn rules(may_open: bool) -> Result<Rules, seccompiler::BackendError> {
    let free = [
        // the document, the fonts and the socket
        libc::SYS_read,
        libc::SYS_readv,
        libc::SYS_pread64,
        libc::SYS_lseek,
        libc::SYS_close,
        libc::SYS_fstat,
        libc::SYS_newfstatat,
        libc::SYS_statx,
        libc::SYS_getdents64,
        libc::SYS_write,
        libc::SYS_writev,
        libc::SYS_sendto,
        libc::SYS_sendmsg,
        libc::SYS_recvfrom,
        libc::SYS_recvmsg,
        libc::SYS_ppoll,
        #[cfg(target_arch = "x86_64")]
        libc::SYS_poll,
        // memory
        libc::SYS_brk,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_madvise,
        // the C library and Rust's
        libc::SYS_futex,
        libc::SYS_getrandom,
        libc::SYS_clock_gettime,
        libc::SYS_gettimeofday,
        libc::SYS_sched_yield,
        libc::SYS_getpid,
        libc::SYS_gettid,
        libc::SYS_rt_sigaction,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigreturn,
        libc::SYS_sigaltstack,
        libc::SYS_restart_syscall,
        libc::SYS_exit,
        libc::SYS_exit_group,
    ];
    let mut rules: Rules = free.into_iter().map(|call| (call, vec![])).collect();
    // no memory that can be run
    let not_exec = || zero_bits(2, libc::PROT_EXEC);
    rules.insert(libc::SYS_mmap, vec![not_exec()?]);
    rules.insert(libc::SYS_mprotect, vec![not_exec()?]);
    // abort() signals itself, and nobody else
    let own = u64::from(std::process::id());
    rules.insert(libc::SYS_tgkill, vec![equals(0, own)?]);
    let asks = [libc::F_GETFD, libc::F_GETFL, libc::F_SETFD, libc::F_DUPFD_CLOEXEC];
    rules.insert(
        libc::SYS_fcntl,
        asks.iter()
            .map(|c| equals(1, *c as u64))
            .collect::<Result<_, _>>()?,
    );
    if may_open {
        let writes = libc::O_ACCMODE | libc::O_CREAT | libc::O_TRUNC | libc::O_APPEND;
        rules.insert(libc::SYS_openat, vec![zero_bits(2, writes)?]);
    }
    Ok(rules)
}

/// Allows the call when argument `index` has none of `bits`.
fn zero_bits(index: u8, bits: i32) -> Result<SeccompRule, seccompiler::BackendError> {
    let op = SeccompCmpOp::MaskedEq(bits as u64);
    SeccompRule::new(vec![SeccompCondition::new(
        index,
        SeccompCmpArgLen::Dword,
        op,
        0,
    )?])
}

fn equals(index: u8, value: u64) -> Result<SeccompRule, seccompiler::BackendError> {
    SeccompRule::new(vec![SeccompCondition::new(
        index,
        SeccompCmpArgLen::Dword,
        SeccompCmpOp::Eq,
        value,
    )?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_landlock_nothing_can_be_opened() {
        assert!(rules(true).unwrap().contains_key(&libc::SYS_openat));
        let rules = rules(false).unwrap();
        for call in [
            libc::SYS_openat,
            libc::SYS_openat2,
            libc::SYS_execve,
            libc::SYS_socket,
            libc::SYS_clone3,
        ] {
            assert!(!rules.contains_key(&call), "{call}");
        }
    }
}
