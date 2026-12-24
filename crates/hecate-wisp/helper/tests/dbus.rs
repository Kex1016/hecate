//! The helper on a private bus, with a fake polkit and a fake systemd next to it.
//!
//! Skipped (and says so) where there is no `dbus-daemon`, the way the shell's service tests are.
//! Everything is done to child processes of the test (`sleep`), so it also runs as a normal user.

use std::collections::{HashMap, HashSet};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use hecate_wisp_helper::client::{HelperProxy, Status, is_not_authorized, status};
use hecate_wisp_helper::names::*;
use hecate_wisp_helper::service::KEPT;
use hecate_wisp_helper::target::start_time_of;
use hecate_wisp_helper::{Idle, serve};
use zbus::zvariant::{OwnedObjectPath, OwnedValue};
use zbus::{Connection, connection::Builder, interface};

struct Bus {
    address: String,
    _daemon: Child,
    _dir: tempfile::TempDir,
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self._daemon.kill();
        let _ = self._daemon.wait();
    }
}

const CONFIG: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir=@DIR@</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#;

fn find(program: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .chain([
            PathBuf::from("/usr/bin"),
            PathBuf::from("/run/current-system/sw/bin"),
        ])
        .map(|d| d.join(program))
        .find(|p| p.is_file())
}

fn bus() -> Option<Bus> {
    let Some(daemon) = find("dbus-daemon") else {
        eprintln!("no dbus-daemon: skipping a D-Bus test");
        return None;
    };
    let dir = tempfile::tempdir().ok()?;
    let config = dir.path().join("bus.conf");
    std::fs::write(&config, CONFIG.replace("@DIR@", &dir.path().to_string_lossy())).ok()?;
    let mut command = Command::new(daemon);
    command
        .arg(format!("--config-file={}", config.display()))
        .args(["--nofork", "--print-address=1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // A test run that is killed never drops the bus.
    unsafe {
        command.pre_exec(|| {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        })
    };
    let mut child = command.spawn().ok()?;
    let mut out = child.stdout.take()?;
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    use std::io::Read;
    while out.read(&mut byte).ok()? == 1 && byte[0] != b'\n' {
        buf.push(byte[0]);
    }
    Some(Bus {
        address: String::from_utf8(buf).ok()?,
        _daemon: child,
        _dir: dir,
    })
}

async fn connect(bus: &Bus) -> Connection {
    Builder::address(bus.address.as_str())
        .unwrap()
        .build()
        .await
        .unwrap()
}

/// The words of each prompt (`polkit.message`), in order.
type Said = Arc<Mutex<Vec<String>>>;

/// What polkit was asked: `(who, action, flags)`.
type Asked = Arc<Mutex<Vec<(String, String, u32)>>>;

struct FakePolkit {
    asked: Asked,
    said: Said,
    deny: Arc<Mutex<HashSet<String>>>,
}

#[interface(name = "org.freedesktop.PolicyKit1.Authority")]
impl FakePolkit {
    fn check_authorization(
        &self,
        subject: (String, HashMap<String, OwnedValue>),
        action_id: String,
        details: HashMap<String, String>,
        flags: u32,
        _cancellation_id: String,
    ) -> (bool, bool, HashMap<String, String>) {
        assert_eq!(subject.0, "system-bus-name");
        let who: String = subject.1["name"].clone().try_into().unwrap();
        let ok = !self.deny.lock().unwrap().contains(&action_id);
        self.asked.lock().unwrap().push((who, action_id, flags));
        let said = details.get("polkit.message").cloned().unwrap_or_default();
        self.said.lock().unwrap().push(said);
        (ok, false, HashMap::new())
    }
}

/// What systemd was asked.
type Calls = Arc<Mutex<Vec<String>>>;

struct FakeSystemd {
    calls: Calls,
}

#[interface(name = "org.freedesktop.systemd1.Manager")]
impl FakeSystemd {
    fn stop_unit(&self, name: String, mode: String) -> OwnedObjectPath {
        self.calls.lock().unwrap().push(format!("stop {name} {mode}"));
        OwnedObjectPath::try_from("/org/freedesktop/systemd1/job/1").unwrap()
    }

    fn kill_unit(&self, name: String, whom: String, signal: i32) {
        self.calls
            .lock()
            .unwrap()
            .push(format!("kill {name} {whom} {signal}"));
    }

    fn set_unit_properties(&self, name: String, runtime: bool, props: Vec<(String, OwnedValue)>) {
        let props: Vec<String> = props
            .into_iter()
            .map(|(k, v)| format!("{k}={}", u64::try_from(v).unwrap()))
            .collect();
        self.calls
            .lock()
            .unwrap()
            .push(format!("props {name} {runtime} {}", props.join(",")));
    }
}

struct Rig {
    _bus: Bus,
    _helper: Connection,
    _polkit: Option<Connection>,
    _systemd: Connection,
    client: Connection,
    asked: Asked,
    said: Said,
    deny: Arc<Mutex<HashSet<String>>>,
    calls: Calls,
}

async fn rig(with_polkit: bool) -> Option<Rig> {
    let bus = bus()?;
    let asked = Asked::default();
    let said = Said::default();
    let deny = Arc::new(Mutex::new(HashSet::new()));
    let calls = Calls::default();
    let polkit = if with_polkit {
        Some(
            Builder::address(bus.address.as_str())
                .unwrap()
                .name("org.freedesktop.PolicyKit1")
                .unwrap()
                .serve_at(
                    "/org/freedesktop/PolicyKit1/Authority",
                    FakePolkit {
                        asked: asked.clone(),
                        said: said.clone(),
                        deny: deny.clone(),
                    },
                )
                .unwrap()
                .build()
                .await
                .unwrap(),
        )
    } else {
        None
    };
    let systemd = Builder::address(bus.address.as_str())
        .unwrap()
        .name("org.freedesktop.systemd1")
        .unwrap()
        .serve_at("/org/freedesktop/systemd1", FakeSystemd { calls: calls.clone() })
        .unwrap()
        .build()
        .await
        .unwrap();
    let helper = serve(
        Builder::address(bus.address.as_str()).unwrap(),
        Arc::new(Idle::new()),
    )
    .await
    .unwrap();
    let client = connect(&bus).await;
    Some(Rig {
        _bus: bus,
        _helper: helper,
        _polkit: polkit,
        _systemd: systemd,
        client,
        asked,
        said,
        deny,
        calls,
    })
}

fn sleeper() -> (Child, (u32, u64)) {
    let c = Command::new("sleep").arg("300").spawn().expect("sleep");
    let pid = c.id();
    // the child may not have exec'd yet: its start time is the same either way
    let start = start_time_of(pid).expect("start time");
    (c, (pid, start))
}

fn alive(c: &mut Child) -> bool {
    c.try_wait().unwrap().is_none()
}

fn run<F: std::future::Future>(f: F) -> F::Output {
    zbus::block_on(f)
}

#[test]
fn a_signal_goes_to_the_process_it_names_after_polkit_says_yes() {
    run(async {
        let Some(rig) = rig(true).await else { return };
        let me = rig.client.unique_name().unwrap().to_string();
        let proxy = HelperProxy::new(&rig.client).await.unwrap();
        let (mut a, ta) = sleeper();
        let (mut b, tb) = sleeper();

        let out = proxy.signal(&[ta, tb], libc::SIGTERM).await.unwrap();
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|o| status(&o.1) == Status::Ok), "{out:?}");
        assert!(!a.wait().unwrap().success() && !b.wait().unwrap().success());

        // one polkit question for the two, asked about the caller, with interaction allowed
        let asked = rig.asked.lock().unwrap().clone();
        assert_eq!(asked, vec![(me, ACTION_SIGNAL.to_owned(), 1)]);
    });
}

#[test]
fn a_reused_pid_is_stale_and_nothing_is_signalled() {
    run(async {
        let Some(rig) = rig(true).await else { return };
        let proxy = HelperProxy::new(&rig.client).await.unwrap();
        let (mut c, (pid, start)) = sleeper();
        let out = proxy.signal(&[(pid, start + 1)], libc::SIGKILL).await.unwrap();
        assert_eq!(status(&out[0].1), Status::Stale, "{out:?}");
        assert!(alive(&mut c));
        // a process that has gone
        c.kill().unwrap();
        c.wait().unwrap();
        let out = proxy.signal(&[(pid, start)], libc::SIGKILL).await.unwrap();
        assert!(
            matches!(status(&out[0].1), Status::Gone | Status::Stale),
            "{out:?}"
        );
    });
}

#[test]
fn the_prompt_says_which_process_or_service() {
    run(async {
        let Some(rig) = rig(true).await else { return };
        let proxy = HelperProxy::new(&rig.client).await.unwrap();
        let (mut a, ta) = sleeper();
        let (mut b, tb) = sleeper();
        // Not before both are `sleep`: until the exec they carry this test's name.
        for t in [ta, tb] {
            let comm = format!("/proc/{}/comm", t.0);
            while std::fs::read_to_string(&comm).unwrap().trim() != "sleep" {
                std::thread::yield_now();
            }
        }
        proxy.renice(&[ta], 5).await.unwrap();
        proxy.set_io_priority(&[ta, tb], 2, 5).await.unwrap();
        proxy.signal(&[ta, tb], libc::SIGKILL).await.unwrap();
        a.wait().unwrap();
        b.wait().unwrap();
        proxy.stop_unit("foo.service").await.unwrap();
        proxy.kill_unit("foo.service", libc::SIGHUP).await.unwrap();
        proxy.set_unit_weights("foo.service", 50, 0).await.unwrap();
        let one = |t: (u32, u64)| format!("\u{201c}sleep\u{201d} (process {})", t.0);
        let both = format!("{} and {}", one(ta), one(tb));
        assert_eq!(
            *rig.said.lock().unwrap(),
            [
                format!("Authentication is required to set the priority of {} to 5{KEPT}", one(ta)),
                format!("Authentication is required to change the disk priority of {both}{KEPT}"),
                format!("Authentication is required to send SIGKILL to {both}"),
                "Authentication is required to stop the system service foo.service".to_owned(),
                "Authentication is required to send SIGHUP to every process of the system service foo.service".to_owned(),
                format!("Authentication is required to change the CPU or disk weight of the system service foo.service{KEPT}"),
            ]
        );

        // Both are gone: nothing to ask a password for.
        let out = proxy.signal(&[ta, tb], libc::SIGKILL).await.unwrap();
        assert!(out.iter().all(|o| status(&o.1) != Status::Ok), "{out:?}");
        assert_eq!(rig.said.lock().unwrap().len(), 6);
    });
}

#[test]
fn some_processes_are_never_offered() {
    run(async {
        let Some(rig) = rig(true).await else { return };
        let proxy = HelperProxy::new(&rig.client).await.unwrap();
        let init = start_time_of(1).unwrap_or(1);
        let me = std::process::id();
        let mine = start_time_of(me).unwrap();
        let out = proxy
            .signal(&[(1, init), (0, 0), (me, mine)], libc::SIGTERM)
            .await
            .unwrap();
        assert!(out.iter().all(|o| status(&o.1) == Status::Refused), "{out:?}");
        // a kernel thread, where the sandbox has one to try
        if let Some(t) = start_time_of(2) {
            let out = proxy.signal(&[(2, t)], libc::SIGTERM).await.unwrap();
            assert_eq!(status(&out[0].1), Status::Refused, "{out:?}");
        }
    });
}

#[test]
fn polkit_saying_no_stops_it() {
    run(async {
        let Some(rig) = rig(true).await else { return };
        rig.deny.lock().unwrap().insert(ACTION_SIGNAL.to_owned());
        let proxy = HelperProxy::new(&rig.client).await.unwrap();
        let (mut c, t) = sleeper();
        let err = proxy.signal(&[t], libc::SIGKILL).await.unwrap_err();
        assert!(is_not_authorized(&err), "{err:?}");
        assert!(alive(&mut c));
        // each verb has its own action: renice is not covered by the signal's refusal
        let out = proxy.renice(&[t], 5).await.unwrap();
        assert_eq!(status(&out[0].1), Status::Ok, "{out:?}");
        c.kill().unwrap();
        c.wait().unwrap();
    });
}

#[test]
fn polkit_not_there_is_a_failure_not_a_yes() {
    run(async {
        let Some(rig) = rig(false).await else { return };
        let proxy = HelperProxy::new(&rig.client).await.unwrap();
        let (mut c, t) = sleeper();
        let err = proxy.signal(&[t], libc::SIGKILL).await.unwrap_err();
        assert!(!is_not_authorized(&err));
        assert!(
            matches!(&err, zbus::Error::MethodError(n, _, _) if n.as_str().ends_with(".Failed")),
            "{err:?}"
        );
        assert!(alive(&mut c));
        c.kill().unwrap();
        c.wait().unwrap();
    });
}

#[test]
fn bad_arguments_are_refused_before_polkit_is_asked() {
    run(async {
        let Some(rig) = rig(true).await else { return };
        let proxy = HelperProxy::new(&rig.client).await.unwrap();
        let (mut c, t) = sleeper();
        for err in [
            proxy.signal(&[t], libc::SIGSEGV).await.unwrap_err(),
            proxy.signal(&[], libc::SIGTERM).await.unwrap_err(),
            proxy.renice(&[t], 20).await.unwrap_err(),
            proxy.renice(&[t], -21).await.unwrap_err(),
            proxy.set_io_priority(&[t], 0, 0).await.unwrap_err(),
            proxy.set_io_priority(&[t], 2, 8).await.unwrap_err(),
            proxy.stop_unit("../etc/passwd").await.unwrap_err(),
            proxy.stop_unit("foo.slice").await.unwrap_err(),
            proxy.kill_unit("foo.service", libc::SIGSEGV).await.unwrap_err(),
            proxy.set_unit_weights("foo.service", 0, 0).await.unwrap_err(),
            proxy
                .set_unit_weights("foo.service", 10_001, 0)
                .await
                .unwrap_err(),
        ] {
            assert!(
                matches!(&err, zbus::Error::MethodError(n, _, _) if n.as_str() == format!("{ERROR_PREFIX}.Invalid")),
                "{err:?}"
            );
        }
        let too_many: Vec<(u32, u64)> = vec![t; 513];
        assert!(proxy.signal(&too_many, libc::SIGTERM).await.is_err());
        assert!(
            rig.asked.lock().unwrap().is_empty(),
            "polkit was asked about a call that was never valid"
        );
        assert!(alive(&mut c));
        c.kill().unwrap();
        c.wait().unwrap();
    });
}

#[test]
fn priorities_are_set_on_the_process() {
    run(async {
        let Some(rig) = rig(true).await else { return };
        let proxy = HelperProxy::new(&rig.client).await.unwrap();
        let (mut c, t) = sleeper();
        let out = proxy.renice(&[t], 7).await.unwrap();
        assert_eq!(status(&out[0].1), Status::Ok, "{out:?}");
        // SAFETY: plain syscalls on a pid of ours.
        let got = unsafe { libc::getpriority(libc::PRIO_PROCESS, t.0) };
        assert_eq!(got, 7);

        let out = proxy.set_io_priority(&[t], 2, 5).await.unwrap();
        assert_eq!(status(&out[0].1), Status::Ok, "{out:?}");
        // IOPRIO_WHO_PROCESS is 1
        let prio = unsafe { libc::syscall(libc::SYS_ioprio_get, 1, t.0 as libc::c_int) };
        assert_eq!(prio, (2 << 13) | 5);

        let asked: Vec<String> = rig.asked.lock().unwrap().iter().map(|a| a.1.clone()).collect();
        assert_eq!(asked, vec![ACTION_RENICE.to_owned(), ACTION_IOPRIO.to_owned()]);
        c.kill().unwrap();
        c.wait().unwrap();
    });
}

#[test]
fn units_go_to_systemd_with_their_own_actions() {
    run(async {
        let Some(rig) = rig(true).await else { return };
        let proxy = HelperProxy::new(&rig.client).await.unwrap();
        proxy.stop_unit("foo.service").await.unwrap();
        proxy.kill_unit("app-x-1.scope", libc::SIGHUP).await.unwrap();
        proxy.set_unit_weights("foo.service", 50, 0).await.unwrap();
        proxy.set_unit_weights("foo.service", 0, 9000).await.unwrap();
        assert_eq!(
            *rig.calls.lock().unwrap(),
            vec![
                "stop foo.service replace".to_owned(),
                format!("kill app-x-1.scope all {}", libc::SIGHUP),
                "props foo.service true CPUWeight=50".to_owned(),
                "props foo.service true IOWeight=9000".to_owned(),
            ]
        );
        let asked: Vec<String> = rig.asked.lock().unwrap().iter().map(|a| a.1.clone()).collect();
        assert_eq!(
            asked,
            vec![
                ACTION_UNIT_STOP.to_owned(),
                ACTION_UNIT_KILL.to_owned(),
                ACTION_UNIT_WEIGHT.to_owned(),
                ACTION_UNIT_WEIGHT.to_owned()
            ]
        );
        // a "no" from polkit reaches systemd not at all
        rig.deny.lock().unwrap().insert(ACTION_UNIT_STOP.to_owned());
        let before = rig.calls.lock().unwrap().len();
        assert!(proxy.stop_unit("foo.service").await.is_err());
        assert_eq!(rig.calls.lock().unwrap().len(), before);
    });
}

#[test]
fn a_root_helper_reaches_another_users_process() {
    // the point of the helper: only where the tests run as root and `setpriv` can drop to another uid
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 || find("setpriv").is_none() {
        eprintln!("not root or no setpriv: skipping the other-user test");
        return;
    }
    run(async {
        let Some(rig) = rig(true).await else { return };
        let proxy = HelperProxy::new(&rig.client).await.unwrap();
        let mut c = Command::new("setpriv")
            .args([
                "--reuid=65534",
                "--regid=65534",
                "--clear-groups",
                "--",
                "sleep",
                "300",
            ])
            .spawn()
            .unwrap();
        let pid = c.id();
        // setpriv execs sleep in place: the pid is the same, the start time too
        let start = start_time_of(pid).unwrap();
        // setpriv drops the uid first and execs after
        use std::os::unix::fs::MetadataExt;
        let owner = || {
            std::fs::metadata(format!("/proc/{pid}"))
                .map(|m| m.uid())
                .unwrap_or(0)
        };
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while owner() != 65534 && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(owner(), 65534);
        let out = proxy.renice(&[(pid, start)], 10).await.unwrap();
        assert_eq!(status(&out[0].1), Status::Ok, "{out:?}");
        assert_eq!(unsafe { libc::getpriority(libc::PRIO_PROCESS, pid) }, 10);
        let out = proxy.signal(&[(pid, start)], libc::SIGKILL).await.unwrap();
        assert_eq!(status(&out[0].1), Status::Ok, "{out:?}");
        assert!(!c.wait().unwrap().success());
    });
}
