//! Test support: one private D-Bus daemon for the whole test binary, standing in for both the
//! session and the system bus, and a temporary cache/state/runtime home.
//!
//! Tests that need it call [`bus`]; it returns `None` (and the test returns early, saying so)
//! where no `dbus-daemon` is installed, so the crate's tests still run in a bare build sandbox.
//! Every service is one instance per process, so each service has one test that walks through
//! its cases in order.
//!
//! With `HECATE_TEST_PIPEWIRE` set to directories holding `pipewire`, `wireplumber`,
//! `pipewire-pulse` and `pactl` (colon-separated), the bus also starts a PipeWire with its
//! PulseAudio server for the audio test, and points `$PULSE_SERVER` and `$PATH` at them.
//!
//! With `HECATE_TEST_COMPOSITOR` set to a `hecate` binary, it also starts that hecate headless
//! for the idle test and points `$WAYLAND_DISPLAY` at it.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

pub struct Bus {
    pub address: String,
    /// Whether a PipeWire runs for the audio test.
    pub pipewire: bool,
    /// Whether a headless hecate runs for the idle test.
    pub compositor: bool,
    _daemon: Child,
    _compositor: Option<Child>,
    _audio: Vec<Child>,
    _dir: tempfile::TempDir,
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

fn start() -> Option<Bus> {
    // `HECATE_SHELL_LOG=debug` shows the services' logs in a failing test.
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_env("HECATE_SHELL_LOG"))
        .with_test_writer()
        .try_init();
    let daemon = find("dbus-daemon")?;
    let dir = tempfile::tempdir().ok()?;
    let config = dir.path().join("bus.conf");
    std::fs::write(&config, CONFIG.replace("@DIR@", &dir.path().to_string_lossy())).ok()?;
    let mut child = tied(&mut Command::new(daemon))
        .arg(format!("--config-file={}", config.display()))
        .args(["--nofork", "--print-address=1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    use std::io::Read;
    while out.read(&mut byte).ok()? == 1 && byte[0] != b'\n' {
        buf.push(byte[0]);
    }
    let address = String::from_utf8(buf).ok()?;
    let home = dir.path().join("home");
    for d in ["cache", "state", "config", "run"] {
        std::fs::create_dir_all(home.join(d)).ok()?;
    }
    let (audio, pulse, path) = pipewire(&home.join("run"), &address).unwrap_or_default();
    let (backlight, ddcutil) = fake_brightness(&home).ok()?;
    let polkit_helper = fake_polkit_helper(&home).ok()?;
    let (compositor, wayland) = match hecate(&home) {
        Some((c, w)) => (Some(c), Some(w)),
        None => (None, None),
    };
    // Other tests set and read variables under this lock, so whoever holds it must have called
    // `bus()` before taking it.
    let env = crate::services::claude::ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // SAFETY: set once, before any service or bus connection exists (the first call of
    // `bus()` in the test binary, under the OnceLock), and under ENV_LOCK.
    unsafe {
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &address);
        std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &address);
        std::env::set_var("XDG_CACHE_HOME", home.join("cache"));
        std::env::set_var("XDG_STATE_HOME", home.join("state"));
        std::env::set_var("XDG_CONFIG_HOME", home.join("config"));
        std::env::set_var("HECATE_SHELL_BACKLIGHT_DIR", &backlight);
        std::env::set_var("HECATE_SHELL_DDCUTIL", &ddcutil);
        std::env::set_var("XDG_SESSION_ID", "test-session");
        std::env::set_var("HECATE_SHELL_POLKIT_HELPER", &polkit_helper);
        if let Some(pulse) = &pulse {
            std::env::set_var("PULSE_SERVER", pulse);
            // PipeWire's own clients (Lens, the privacy service) find it without XDG_RUNTIME_DIR
            std::env::set_var("PIPEWIRE_REMOTE", home.join("run/pipewire-0"));
            std::env::set_var("PATH", path);
        }
        match &wayland {
            Some(socket) => std::env::set_var("WAYLAND_DISPLAY", socket),
            None => std::env::remove_var("WAYLAND_DISPLAY"),
        }
    }
    drop(env);
    Some(Bus {
        address,
        pipewire: pulse.is_some(),
        compositor: wayland.is_some(),
        _compositor: compositor,
        _audio: audio,
        _daemon: child,
        _dir: dir,
    })
}

/// Have the kernel end a process with the test binary, however that ends: the [`Bus`] is in a
/// static, so nothing drops it. The signal comes when the thread that spawned the process ends,
/// so these are only spawned by [`bus`]'s own thread, which never does.
fn tied(command: &mut Command) -> &mut Command {
    use std::os::unix::process::CommandExt;
    // SAFETY: prctl is async-signal-safe and touches nothing of this process.
    unsafe {
        command.pre_exec(|| {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        })
    }
}

/// The test bus, or `None` without a `dbus-daemon`.
pub fn bus() -> Option<&'static Bus> {
    static BUS: OnceLock<Option<Bus>> = OnceLock::new();
    let bus = BUS
        .get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(start());
                loop {
                    std::thread::park();
                }
            });
            rx.recv().ok().flatten()
        })
        .as_ref();
    if bus.is_none() {
        eprintln!("no dbus-daemon: skipping a D-Bus test");
    }
    bus
}

/// A client connection to the test bus.
pub async fn client(bus: &Bus) -> zbus::Connection {
    zbus::connection::Builder::address(bus.address.as_str())
        .expect("address")
        .build()
        .await
        .expect("connect to the test bus")
}

/// A connection that serves fakes and owns `names`.
pub async fn peer(bus: &Bus, names: &[&str]) -> zbus::Connection {
    let conn = client(bus).await;
    for n in names {
        conn.request_name(*n).await.expect("own a fake's name");
    }
    conn
}

/// Wait for a file to exist (written off-thread), up to 5 s.
pub async fn wait_file(path: &Path) -> bool {
    for _ in 0..100 {
        if path.exists() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    false
}

/// PipeWire + WirePlumber + pipewire-pulse, when `HECATE_TEST_PIPEWIRE` names their
/// directories: (processes, `$PULSE_SERVER`, the new `$PATH`).
fn pipewire(run: &Path, bus: &str) -> Option<(Vec<Child>, Option<String>, String)> {
    let dirs = std::env::var("HECATE_TEST_PIPEWIRE").ok()?;
    let path = format!("{dirs}:{}", std::env::var("PATH").unwrap_or_default());
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(run, std::fs::Permissions::from_mode(0o700)).ok()?;
    let mut children = Vec::new();
    for program in ["pipewire", "wireplumber", "pipewire-pulse"] {
        let child = tied(&mut Command::new(program))
            .env("PATH", &path)
            .env("XDG_RUNTIME_DIR", run)
            // WirePlumber remembers volumes and outputs: not into the next run, or the home
            .env("XDG_STATE_HOME", run.with_file_name("state"))
            .env("DBUS_SESSION_BUS_ADDRESS", bus)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        children.push(child);
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    let socket = run.join("pulse/native");
    for _ in 0..50 {
        if socket.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let pulse = format!("unix:{}", socket.display());
    Some((children, Some(pulse), path))
}

/// Where the fake polkit helper writes `<user> <cookie>` per run.
pub fn polkit_log() -> PathBuf {
    let helper = std::env::var_os("HECATE_SHELL_POLKIT_HELPER").expect("bus() first");
    PathBuf::from(helper).with_file_name("polkit-helper.log")
}

/// Write an executable script without this process ever holding it open for writing.
///
/// Tests run on parallel threads that spawn processes. Had this process written the file, a
/// child forked on another thread meanwhile would inherit the write handle until its own exec,
/// and running the script in that window fails with ETXTBSY ("Text file busy"). A separate
/// `sh` writes it instead, and has exited by the time this returns.
pub fn write_script(path: &Path, contents: &str) {
    use std::io::Write;
    let mut sh = Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("sh");
    sh.stdin
        .take()
        .expect("stdin")
        .write_all(contents.as_bytes())
        .expect("write");
    assert!(sh.wait().expect("sh").success(), "writing {}", path.display());
}

/// A `polkit-agent-helper-1` that says hello, asks for a password and takes `hunter2`.
fn fake_polkit_helper(home: &Path) -> std::io::Result<PathBuf> {
    let script = home.join("polkit-agent-helper-1");
    let log = home.join("polkit-helper.log");
    write_script(
        &script,
        &format!(
            r#"#!/bin/sh
read cookie
if [ "$cookie" = broken ]; then exit 1; fi
echo "$1 $cookie" >> '{log}'
if [ "$cookie" = locked ]; then echo 'PAM_TEXT_INFO The account is locked'; echo FAILURE; exit 1; fi
printf 'PAM_TEXT_INFO Hello\\040there\n'
printf 'PAM_PROMPT_ECHO_OFF Password: \n'
read answer || exit 1
if [ "$answer" = hunter2 ]; then echo SUCCESS; exit 0; fi
echo 'PAM_ERROR_MSG Wrong password'
echo FAILURE
"#,
            log = log.display()
        ),
    );
    Ok(script)
}

/// A headless hecate, from `HECATE_TEST_COMPOSITOR`, and the path of its socket.
fn hecate(home: &Path) -> Option<(Child, PathBuf)> {
    let program = std::env::var_os("HECATE_TEST_COMPOSITOR")?;
    let run = home.join("run-hecate");
    std::fs::create_dir_all(&run).ok()?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).ok()?;
    let child = tied(&mut Command::new(program))
        .args(["--backend", "headless"])
        .env("XDG_RUNTIME_DIR", &run)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    for _ in 0..100 {
        let socket = std::fs::read_dir(&run)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                let name = p.file_name().unwrap_or_default().to_string_lossy();
                name.starts_with("wayland-") && !name.ends_with(".lock")
            });
        if let Some(socket) = socket {
            return Some((child, socket));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    None
}

/// A backlight in a fake sysfs (`intel_backlight`, on `card1-eDP-1`) and a fake `ddcutil` with
/// one display on `DP-2`, bus 7, keeping its value in a file.
fn fake_brightness(home: &Path) -> std::io::Result<(PathBuf, PathBuf)> {
    let class = home.join("sys/class/backlight");
    let device = home.join("sys/devices/card1-eDP-1");
    std::fs::create_dir_all(&device)?;
    let bl = class.join("intel_backlight");
    std::fs::create_dir_all(&bl)?;
    std::fs::write(bl.join("brightness"), "600\n")?;
    std::fs::write(bl.join("max_brightness"), "1200\n")?;
    std::os::unix::fs::symlink(&device, bl.join("device"))?;
    let ddc_value = home.join("ddc-value");
    std::fs::write(&ddc_value, "30")?;
    let script = home.join("ddcutil");
    write_script(
        &script,
        &format!(
            r#"#!/bin/sh
case "$*" in
  "detect --brief") printf 'Display 1\n   I2C bus:  /dev/i2c-7\n   DRM connector:  card1-DP-2\n   Monitor:  FAKE\n\n' ;;
  "-b 7 getvcp 10 --brief") echo "VCP 10 C $(cat {v}) 100" ;;
  "-b 7 setvcp 10 "*) echo "$5" > {v}; echo "$*" >> {v}.log ;;
  *) exit 1 ;;
esac
"#,
            v = ddc_value.display()
        ),
    );
    Ok((class, script))
}
