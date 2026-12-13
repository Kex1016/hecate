//! What Wisp does to processes: signals, nice, I/O priority, and the units they belong to.
//!
//! The caller's own processes are handled here, through the same checks the helper makes
//! (`Verified`: a pidfd and the start time, so a reused pid is refused). What needs more than
//! the user has (raising priority, another user's or root's processes, a system unit) goes to
//! `hecate-wisp-helper` on the system bus, which asks polkit for the password. A call that fails
//! here with "not permitted" is retried through the helper rather than reported.

use hecate_sysinfo::Process;
use hecate_wisp_helper::client::{self, HelperProxy};
use hecate_wisp_helper::{Target, TargetError, Verified};

/// The signals Wisp offers, in the order the K menu lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Term,
    Kill,
    Stop,
    Cont,
    Hup,
    Int,
    Usr1,
    Usr2,
}

impl Signal {
    pub const ALL: [Signal; 8] = [
        Signal::Term,
        Signal::Kill,
        Signal::Stop,
        Signal::Cont,
        Signal::Hup,
        Signal::Int,
        Signal::Usr1,
        Signal::Usr2,
    ];

    pub fn number(self) -> i32 {
        match self {
            Signal::Term => libc::SIGTERM,
            Signal::Kill => libc::SIGKILL,
            Signal::Stop => libc::SIGSTOP,
            Signal::Cont => libc::SIGCONT,
            Signal::Hup => libc::SIGHUP,
            Signal::Int => libc::SIGINT,
            Signal::Usr1 => libc::SIGUSR1,
            Signal::Usr2 => libc::SIGUSR2,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Signal::Term => "TERM",
            Signal::Kill => "KILL",
            Signal::Stop => "STOP",
            Signal::Cont => "CONT",
            Signal::Hup => "HUP",
            Signal::Int => "INT",
            Signal::Usr1 => "USR1",
            Signal::Usr2 => "USR2",
        }
    }

    pub fn parse(s: &str) -> Option<Signal> {
        let s = s.trim().to_ascii_uppercase();
        let s = s.trim_start_matches("SIG");
        Signal::ALL.into_iter().find(|g| g.name() == s)
    }
}

/// An I/O scheduling class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoClass {
    Realtime = 1,
    BestEffort = 2,
    Idle = 3,
}

impl IoClass {
    pub fn name(self) -> &'static str {
        match self {
            IoClass::Realtime => "realtime",
            IoClass::BestEffort => "best-effort",
            IoClass::Idle => "idle",
        }
    }

    /// What `ionice` reads: the class and its level (idle has none).
    pub fn describe(self, level: u32) -> String {
        match self {
            IoClass::Idle => "idle".into(),
            c => format!("{} {level}", c.name()),
        }
    }

    pub fn parse(s: &str) -> Option<IoClass> {
        match s.trim() {
            "1" | "rt" | "realtime" => Some(IoClass::Realtime),
            "2" | "be" | "best-effort" => Some(IoClass::BestEffort),
            "3" | "idle" => Some(IoClass::Idle),
            _ => None,
        }
    }
}

/// A process as the list showed it: the pid with its start time names one process.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Who {
    pub pid: u32,
    pub start_time: u64,
    pub uid: u32,
    pub name: String,
}

impl From<&Process> for Who {
    fn from(p: &Process) -> Self {
        Who {
            pid: p.pid,
            start_time: p.start_time,
            uid: p.uid,
            name: p.name.clone(),
        }
    }
}

impl Who {
    fn target(&self) -> Target {
        Target {
            pid: self.pid,
            start_time: self.start_time,
        }
    }

    fn label(&self) -> String {
        format!("{} ({})", self.name, self.pid)
    }
}

/// One thing to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Signal {
        who: Vec<Who>,
        signal: Signal,
    },
    Nice {
        who: Vec<Who>,
        nice: i32,
    },
    Io {
        who: Vec<Who>,
        class: IoClass,
        level: u32,
    },
    /// Stop a whole unit: `systemctl --user stop` for the caller's own user units, the helper
    /// for system units.
    StopUnit {
        unit: String,
        user: Option<u32>,
    },
    /// A unit's `CPUWeight` and `IOWeight` (1 to 10000).
    UnitWeights {
        unit: String,
        user: Option<u32>,
        cpu: u64,
        io: u64,
    },
}

/// How it went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// How many targets it worked on.
    pub done: usize,
    /// Why the others didn't (a process that ended, one that is another process now, ...).
    pub notes: Vec<String>,
    /// The password prompt was cancelled or polkit said no.
    pub denied: bool,
}

impl Report {
    pub fn ok(&self) -> bool {
        !self.denied && self.notes.is_empty() && self.done > 0
    }

    /// One line for the status line.
    pub fn summary(&self, what: &str) -> String {
        if self.denied {
            return format!("{what}: not allowed");
        }
        match (self.done, self.notes.first()) {
            (0, Some(n)) => format!("{what}: {n}"),
            (0, None) => format!("{what}: nothing to do"),
            (n, None) => format!("{what}: {n} done"),
            (n, Some(note)) => format!("{what}: {n} done, {note}"),
        }
    }
}

/// Whether a failed call is the system saying "not you": the helper may be allowed.
pub fn needs_helper(e: &TargetError) -> bool {
    match e {
        TargetError::Failed(io) => matches!(io.raw_os_error(), Some(libc::EPERM) | Some(libc::EACCES)),
        _ => false,
    }
}

/// What a request does to one process, as the helper's verbs.
#[derive(Clone, Copy)]
enum Verb {
    Signal(Signal),
    Nice(i32),
    Io(IoClass, u32),
}

fn apply(v: &Verified, verb: Verb) -> Result<(), TargetError> {
    match verb {
        Verb::Signal(s) => v.signal(s.number()),
        Verb::Nice(n) => v.renice(n),
        Verb::Io(c, l) => v.set_ioprio(c as u32, l),
    }
}

/// Does it now, for the caller's own processes: what the helper would do, without the bus.
fn direct(who: &Who, verb: Verb) -> Result<(), TargetError> {
    let v = Verified::open(who.target())?;
    apply(&v, verb)
}

/// Do a request. Blocking (a pidfd, a few syscalls, maybe a password prompt): call it from a
/// worker.
pub async fn perform(req: Request, me: u32) -> Report {
    match req {
        Request::Signal { who, signal } => process_verb(who, Verb::Signal(signal), me).await,
        Request::Nice { who, nice } => process_verb(who, Verb::Nice(nice), me).await,
        Request::Io { who, class, level } => process_verb(who, Verb::Io(class, level), me).await,
        Request::StopUnit { unit, user } => stop_unit(&unit, user, me).await,
        Request::UnitWeights { unit, user, cpu, io } => unit_weights(&unit, user, cpu, io, me).await,
    }
}

async fn process_verb(who: Vec<Who>, verb: Verb, me: u32) -> Report {
    let mut report = Report::default();
    let mut for_helper: Vec<Who> = Vec::new();
    // the direct part touches /proc and runs syscalls: off the async threads
    let (own, others): (Vec<Who>, Vec<Who>) = who.into_iter().partition(|w| w.uid == me);
    for_helper.extend(others);
    let results = tokio::task::spawn_blocking(move || {
        own.into_iter()
            .map(|w| {
                let r = direct(&w, verb);
                (w, r)
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    for (w, r) in results {
        match r {
            Ok(()) => report.done += 1,
            Err(e) if needs_helper(&e) => for_helper.push(w),
            Err(TargetError::Gone(_)) => report.notes.push(format!("{} ended already", w.label())),
            Err(e) => report.notes.push(format!("{}: {e}", w.label())),
        }
    }
    if !for_helper.is_empty() {
        through_helper(&for_helper, verb, &mut report).await;
    }
    report
}

async fn through_helper(who: &[Who], verb: Verb, report: &mut Report) {
    let conn = match zbus::Connection::system().await {
        Ok(c) => c,
        Err(e) => {
            report.notes.push(format!("the system bus: {e}"));
            return;
        }
    };
    let proxy = match HelperProxy::new(&conn).await {
        Ok(p) => p,
        Err(e) => {
            report.notes.push(format!("the helper: {e}"));
            return;
        }
    };
    let targets: Vec<(u32, u64)> = who.iter().map(|w| (w.pid, w.start_time)).collect();
    let r = match verb {
        Verb::Signal(s) => proxy.signal(&targets, s.number()).await,
        Verb::Nice(n) => proxy.renice(&targets, n).await,
        Verb::Io(c, l) => proxy.set_io_priority(&targets, c as u32, l).await,
    };
    match r {
        Ok(outcomes) => {
            for (pid, code, message) in outcomes {
                match client::status(&code) {
                    client::Status::Ok => report.done += 1,
                    client::Status::Gone => report.notes.push(format!("{pid} ended already")),
                    _ => {
                        let who = who
                            .iter()
                            .find(|w| w.pid == pid)
                            .map(Who::label)
                            .unwrap_or(pid.to_string());
                        report.notes.push(format!("{who}: {message}"));
                    }
                }
            }
        }
        Err(e) if client::is_not_authorized(&e) => report.denied = true,
        Err(e) => report.notes.push(format!("the helper: {e}")),
    }
}

async fn systemctl_user(args: &[&str]) -> Result<(), String> {
    let out = tokio::process::Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .await
        .map_err(|e| format!("systemctl: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err.lines().next().unwrap_or("systemctl failed").trim().to_owned())
    }
}

async fn stop_unit(unit: &str, user: Option<u32>, me: u32) -> Report {
    let mut report = Report::default();
    if user == Some(me) {
        match systemctl_user(&["stop", unit]).await {
            Ok(()) => report.done = 1,
            Err(e) => report.notes.push(e),
        }
        return report;
    }
    if user.is_some() {
        // another user's manager: only the helper's per-pid verbs reach it
        report
            .notes
            .push("another user's unit: end its processes instead".into());
        return report;
    }
    match system_proxy().await {
        Ok(p) => match p.stop_unit(unit).await {
            Ok(()) => report.done = 1,
            Err(e) if client::is_not_authorized(&e) => report.denied = true,
            Err(e) => report.notes.push(e.to_string()),
        },
        Err(e) => report.notes.push(e),
    }
    report
}

async fn unit_weights(unit: &str, user: Option<u32>, cpu: u64, io: u64, me: u32) -> Report {
    let mut report = Report::default();
    if user == Some(me) {
        let (c, i) = (format!("CPUWeight={cpu}"), format!("IOWeight={io}"));
        match systemctl_user(&["set-property", "--runtime", unit, &c, &i]).await {
            Ok(()) => report.done = 1,
            Err(e) => report.notes.push(e),
        }
        return report;
    }
    if user.is_some() {
        report.notes.push("another user's unit".into());
        return report;
    }
    match system_proxy().await {
        Ok(p) => match p.set_unit_weights(unit, cpu, io).await {
            Ok(()) => report.done = 1,
            Err(e) if client::is_not_authorized(&e) => report.denied = true,
            Err(e) => report.notes.push(e.to_string()),
        },
        Err(e) => report.notes.push(e),
    }
    report
}

async fn system_proxy() -> Result<HelperProxy<'static>, String> {
    let conn = zbus::Connection::system()
        .await
        .map_err(|e| format!("the system bus: {e}"))?;
    HelperProxy::new(&conn)
        .await
        .map_err(|e| format!("the helper: {e}"))
}

/// The I/O priority a process has now: its class and level. A process that never set one is
/// best-effort at the level its nice value gives it.
pub fn ioprio_of(pid: u32, nice: i32) -> Option<(IoClass, u32)> {
    // IOPRIO_WHO_PROCESS is 1
    // SAFETY: plain syscall wrapper.
    let v = unsafe { libc::syscall(libc::SYS_ioprio_get, 1, pid as libc::c_int) };
    if v < 0 {
        return None;
    }
    let (class, level) = ((v >> 13) as u32, (v & 7) as u32);
    match class {
        1 => Some((IoClass::Realtime, level)),
        2 => Some((IoClass::BestEffort, level)),
        3 => Some((IoClass::Idle, 0)),
        _ => Some((IoClass::BestEffort, (((nice + 20) / 5).clamp(0, 7)) as u32)),
    }
}

/// What a `/proc` state letter says.
pub fn state_word(state: char) -> &'static str {
    match state {
        'R' => "running",
        'S' => "sleeping",
        'D' => "waiting on disk",
        'Z' => "zombie",
        'T' => "stopped",
        't' => "traced",
        'I' => "idle",
        _ => "unknown",
    }
}

/// Why ending this process ends more than itself, for the second question: the desktop, the
/// login session, the session's own services.
pub fn danger(p: &Process, own_pid: u32) -> Option<&'static str> {
    if p.pid == own_pid {
        return Some("this is Wisp itself");
    }
    if p.pid == 1 {
        return Some("this is the whole system");
    }
    if matches!(p.name.as_str(), "hecate" | "hecate-shell" | "hecate-greetd") {
        return Some("this is your desktop");
    }
    if let Some(u) = &p.unit {
        let n = u.name.as_str();
        if n.starts_with("session-") || n.starts_with("user@") || n == "user.slice" {
            return Some("this is your login session");
        }
        if matches!(
            n,
            "hecate.service"
                | "hecate-shell.service"
                | "pipewire.service"
                | "wireplumber.service"
                | "dbus-broker.service"
                | "dbus.service"
                | "polkit.service"
                | "NetworkManager.service"
        ) {
            return Some("the desktop depends on this");
        }
    }
    if matches!(
        p.name.as_str(),
        "systemd" | "(sd-pam)" | "dbus-broker" | "dbus-broker-lau" | "pipewire" | "wireplumber"
    ) {
        return Some("the desktop depends on this");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use hecate_sysinfo::{Unit, UnitKind};

    fn proc(name: &str, unit: Option<&str>) -> Process {
        Process {
            pid: 4000,
            name: name.into(),
            unit: unit.map(|u| Unit {
                name: u.into(),
                kind: UnitKind::Service,
                user: Some(1000),
                cgroup: String::new(),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn signals_parse_by_name() {
        assert_eq!(Signal::parse("TERM"), Some(Signal::Term));
        assert_eq!(Signal::parse("sigusr1"), Some(Signal::Usr1));
        assert_eq!(Signal::parse("QUIT"), None);
        for s in Signal::ALL {
            assert_eq!(Signal::parse(s.name()), Some(s));
        }
    }

    #[test]
    fn this_process_has_an_io_priority() {
        let (class, level) = ioprio_of(std::process::id(), 0).unwrap();
        assert!(matches!(
            class,
            IoClass::BestEffort | IoClass::Realtime | IoClass::Idle
        ));
        assert!(level <= 7);
        assert_eq!(state_word('R'), "running");
    }

    #[test]
    fn io_classes() {
        assert_eq!(IoClass::parse("be"), Some(IoClass::BestEffort));
        assert_eq!(IoClass::BestEffort.describe(4), "best-effort 4");
        assert_eq!(IoClass::Idle.describe(0), "idle");
    }

    #[test]
    fn the_desktop_asks_twice() {
        assert!(danger(&proc("hecate", None), 1).is_some());
        assert!(danger(&proc("hecate-shell", Some("hecate-shell.service")), 1).is_some());
        assert!(danger(&proc("pipewire", Some("pipewire.service")), 1).is_some());
        assert!(danger(&proc("kitty", Some("app-kitty.scope")), 1).is_none());
        assert!(danger(&proc("anything", Some("session-3.scope")), 1).is_some());
        let mut me = proc("hecate-wisp", None);
        me.pid = 77;
        assert!(danger(&me, 77).is_some());
    }

    #[test]
    fn eperm_goes_to_the_helper_and_the_rest_does_not() {
        let eperm = TargetError::Failed(std::io::Error::from_raw_os_error(libc::EPERM));
        let enoent = TargetError::Failed(std::io::Error::from_raw_os_error(libc::ENOENT));
        assert!(needs_helper(&eperm));
        assert!(!needs_helper(&enoent));
        assert!(!needs_helper(&TargetError::Gone(5)));
        assert!(!needs_helper(&TargetError::Stale(5, 1, 2)));
    }

    #[test]
    fn reports_read_as_one_line() {
        let r = Report {
            done: 2,
            ..Default::default()
        };
        assert!(r.ok());
        assert_eq!(r.summary("term"), "term: 2 done");
        let r = Report {
            denied: true,
            ..Default::default()
        };
        assert_eq!(r.summary("kill"), "kill: not allowed");
        let r = Report {
            done: 1,
            notes: vec!["x ended already".into()],
            denied: false,
        };
        assert_eq!(r.summary("stop"), "stop: 1 done, x ended already");
    }

    #[tokio::test]
    async fn a_stale_start_time_is_refused_not_signalled() {
        let me = unsafe { libc::getuid() };
        let who = Who {
            pid: std::process::id(),
            start_time: 1, // not ours
            uid: me,
            name: "test".into(),
        };
        let r = perform(
            Request::Signal {
                who: vec![who],
                signal: Signal::Cont,
            },
            me,
        )
        .await;
        assert_eq!(r.done, 0);
        assert_eq!(r.notes.len(), 1, "{r:?}");
    }

    #[tokio::test]
    async fn an_own_child_is_signalled_directly() {
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        let start = hecate_wisp_helper::target::start_time_of(pid).unwrap();
        let me = unsafe { libc::getuid() };
        let r = perform(
            Request::Signal {
                who: vec![Who {
                    pid,
                    start_time: start,
                    uid: me,
                    name: "sleep".into(),
                }],
                signal: Signal::Term,
            },
            me,
        )
        .await;
        assert_eq!(r.done, 1, "{r:?}");
        let st = child.wait().unwrap();
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(st.signal(), Some(libc::SIGTERM));
    }

    #[tokio::test]
    async fn an_own_child_can_be_reniced_down() {
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        let start = hecate_wisp_helper::target::start_time_of(pid).unwrap();
        let me = unsafe { libc::getuid() };
        let r = perform(
            Request::Nice {
                who: vec![Who {
                    pid,
                    start_time: start,
                    uid: me,
                    name: "sleep".into(),
                }],
                nice: 10,
            },
            me,
        )
        .await;
        assert_eq!(r.done, 1, "{r:?}");
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        assert_eq!(hecate_sysinfo::proc::parse_pid_stat(&stat).unwrap().nice, 10);
        child.kill().ok();
        child.wait().ok();
    }
}
