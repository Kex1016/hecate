//! A private bus with a fake polkit and the helper on it, for tests here and in Satchel
//! (feature `testing`). `rig()` is `None` (and says so) where there is no `dbus-daemon`.

use std::collections::{HashMap, HashSet};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use zbus::zvariant::OwnedValue;
use zbus::{Connection, connection::Builder, interface};

pub struct Bus {
    pub address: String,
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

pub fn bus() -> Option<Bus> {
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

/// What polkit was asked: `(who, action)`.
pub type Asked = Arc<Mutex<Vec<(String, String)>>>;
/// What each prompt said (`polkit.message`), empty when the action's own words were left.
pub type Said = Arc<Mutex<Vec<String>>>;

/// Runs while a prompt is open, before the answer.
pub type During = Arc<Mutex<Option<Box<dyn FnMut() + Send>>>>;

pub struct FakePolkit {
    pub during: During,
    pub asked: Asked,
    pub said: Said,
    pub deny: Arc<Mutex<HashSet<String>>>,
}

#[interface(name = "org.freedesktop.PolicyKit1.Authority")]
impl FakePolkit {
    fn check_authorization(
        &self,
        subject: (String, HashMap<String, OwnedValue>),
        action_id: String,
        mut details: HashMap<String, String>,
        flags: u32,
        _cancellation_id: String,
    ) -> (bool, bool, HashMap<String, String>) {
        assert_eq!(subject.0, "system-bus-name");
        assert_eq!(flags, 1, "the agent may ask for the password");
        let who: String = subject.1["name"].clone().try_into().unwrap();
        if let Some(during) = &mut *self.during.lock().unwrap() {
            during();
        }
        let ok = !self.deny.lock().unwrap().contains(&action_id);
        self.asked.lock().unwrap().push((who, action_id));
        let said = details.remove("polkit.message").unwrap_or_default();
        self.said.lock().unwrap().push(said);
        (ok, false, HashMap::new())
    }
}

pub struct Rig {
    pub bus: Bus,
    _helper: Connection,
    _polkit: Connection,
    pub client: Connection,
    pub idle: Arc<crate::Idle>,
    pub during: During,
    pub asked: Asked,
    pub said: Said,
    pub deny: Arc<Mutex<HashSet<String>>>,
}

pub async fn rig() -> Option<Rig> {
    let bus = bus()?;
    let asked = Asked::default();
    let said = Said::default();
    let during = During::default();
    let deny = Arc::new(Mutex::new(HashSet::new()));
    let polkit = Builder::address(bus.address.as_str())
        .unwrap()
        .name("org.freedesktop.PolicyKit1")
        .unwrap()
        .serve_at(
            "/org/freedesktop/PolicyKit1/Authority",
            FakePolkit {
                during: during.clone(),
                asked: asked.clone(),
                said: said.clone(),
                deny: deny.clone(),
            },
        )
        .unwrap()
        .build()
        .await
        .unwrap();
    let idle = Arc::new(crate::Idle::new());
    let helper = crate::serve(Builder::address(bus.address.as_str()).unwrap(), idle.clone())
        .await
        .unwrap();
    let client = Builder::address(bus.address.as_str())
        .unwrap()
        .build()
        .await
        .unwrap();
    Some(Rig {
        bus,
        _helper: helper,
        _polkit: polkit,
        client,
        idle,
        during,
        asked,
        said,
        deny,
    })
}
