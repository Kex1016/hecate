use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, watch};
use zbus::interface;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::OwnedValue;

use super::disks::{Space, check, threshold, volumes};
use super::*;
use crate::config::Config;
use crate::services::testing;

const T: Duration = Duration::from_secs(5);
const GIB: u64 = 1 << 30;

#[test]
fn nearly_full_is_a_tenth_and_at_most_five_gib() {
    assert_eq!(threshold(20 * GIB), 2 * GIB);
    assert_eq!(threshold(2000 * GIB), 5 * GIB);
}

#[test]
fn a_full_disk_is_said_once_until_it_has_room_again() {
    let at = |free| {
        vec![(
            PathBuf::from("/home"),
            Space {
                free,
                total: 100 * GIB,
            },
        )]
    };
    let mut warned = HashSet::new();
    assert_eq!(check(&mut warned, &at(6 * GIB)), []);
    let said = check(&mut warned, &at(4 * GIB));
    assert_eq!(said.len(), 1);
    assert_eq!(said[0].app, "storage");
    assert_eq!(said[0].summary, "disk nearly full");
    assert_eq!(said[0].body, "/home has 4.3 GB left of 107.4 GB.");
    assert_eq!(check(&mut warned, &at(GIB)), [], "not again");
    // hovering at the line says nothing new
    assert_eq!(check(&mut warned, &at(6 * GIB)), []);
    assert_eq!(check(&mut warned, &at(4 * GIB)), []);
    assert_eq!(check(&mut warned, &at(11 * GIB)), []);
    assert_eq!(check(&mut warned, &at(4 * GIB)).len(), 1);
}

#[test]
fn the_system_disk_is_called_that_and_an_outside_name_is_tamed() {
    let full = |p: &str| {
        check(
            &mut HashSet::new(),
            &[(PathBuf::from(p), Space { free: 0, total: GIB })],
        )[0]
        .body
        .clone()
    };
    assert_eq!(full("/"), "The system disk has 0 B left of 1.1 GB.");
    assert_eq!(full("/mnt/<b>a\u{202e}b"), "/mnt/bab has 0 B left of 1.1 GB.");
}

#[test]
fn only_disks_that_can_fill_are_looked_at() {
    let mountinfo = "\
22 1 259:2 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw
23 22 259:2 /nix/store /nix/store ro,relatime shared:2 - ext4 /dev/nvme0n1p2 rw
24 22 259:1 / /boot rw,relatime shared:3 - vfat /dev/nvme0n1p1 rw
25 22 0:23 / /tmp rw shared:4 - tmpfs tmpfs rw
26 22 0:31 /@home /home rw shared:5 - btrfs /dev/sda1 rw,subvol=/@home
27 22 0:31 /@data /home/me/data rw shared:6 - btrfs /dev/sda1 rw,subvol=/@data
28 22 8:33 / /run/media/me/STICK rw shared:7 - vfat /dev/sdc1 rw
29 22 0:40 / /net rw shared:8 - nfs4 server:/x rw
30 22 8:49 / /mnt/cd ro shared:9 - ext4 /dev/sdd1 rw
31 22 8:65 / /mnt/broke rw shared:10 - ext4 /dev/sde1 ro
32 22 8:81 / /mnt/My\\040Disk rw - fuseblk /dev/sdf1 rw
33 22 0:50 / /run/user/1000/doc rw - fuse.portal portal rw
34 22 0:51 / /tank rw - zfs tank rw
35 22 0:52 / /tank/home rw - zfs tank/home rw
";
    assert_eq!(
        volumes(mountinfo),
        ["/", "/boot", "/home", "/mnt/My Disk", "/tank"].map(PathBuf::from)
    );
}

#[test]
fn a_core_dumps_name_says_whose_it_is() {
    let core = crashes::parse(
        "core.My\\x2eApp\\x20x.1000.0123456789abcdef0123456789abcdef.4242.1766000000000000.zst",
    )
    .unwrap();
    assert_eq!((core.comm.as_str(), core.uid), ("My.App x", 1000));
    assert!(crashes::parse("core.firefox.1000.0123456789abcdef0123456789abcdef.1.2").is_some());
    assert!(crashes::parse(".#core.firefox.1000.0123456789abcdef0123456789abcdef.1.2").is_none());
    assert!(crashes::parse("note.txt").is_none());
    assert!(crashes::parse("core.firefox.me.0123.1.2").is_none());
}

#[test]
fn a_program_is_named_by_its_file_unless_that_is_a_runner() {
    assert_eq!(
        crashes::name(Some("/nix/store/x/bin/.Discord-wrapped"), "Chrome_IOThread"),
        "discord"
    );
    assert_eq!(
        crashes::name(Some("/usr/bin/python3.13"), "syncthing-gtk"),
        "syncthing-gtk"
    );
    assert_eq!(crashes::name(None, "a<i>\u{200b}b"), "aib");
}

#[test]
fn a_crash_loop_does_not_flood() {
    let mut limit = crashes::Limit::default();
    let t = Instant::now();
    let s = Duration::from_secs;
    assert!(limit.allow("a", t));
    assert!(!limit.allow("a", t + s(1)), "the same program");
    assert!(limit.allow("b", t + s(2)));
    assert!(limit.allow("c", t + s(3)));
    assert!(!limit.allow("d", t + s(4)), "three a minute");
    assert!(limit.allow("d", t + s(61)));
    assert!(!limit.allow("a", t + s(599)));
    assert!(limit.allow("a", t + s(600)));
}

#[test]
fn only_an_http_check_page_is_opened() {
    let default = "http://nmcheck.gnome.org/";
    assert_eq!(
        portal::page(Some("http://example.org/check")),
        "http://example.org/check"
    );
    assert_eq!(portal::page(Some("https://example.org/")), default);
    assert_eq!(portal::page(Some("file:///etc/passwd")), default);
    assert_eq!(portal::page(Some("")), default);
    assert_eq!(portal::page(None), default);
}

// ---- against stand-ins on a private bus ----

#[derive(Debug, PartialEq)]
enum Heard {
    Notify {
        id: u32,
        app: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        urgency: u8,
    },
    Close(u32),
    Open(Vec<String>),
}

struct Notifications {
    heard: mpsc::UnboundedSender<Heard>,
    next: u32,
}

#[interface(name = "org.freedesktop.Notifications")]
impl Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &mut self,
        app: String,
        _replaces: u32,
        _icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        _timeout: i32,
    ) -> u32 {
        self.next += 1;
        let urgency = hints
            .get("urgency")
            .and_then(|v| u8::try_from(v).ok())
            .unwrap_or(9);
        let _ = self.heard.send(Heard::Notify {
            id: self.next,
            app,
            summary,
            body,
            actions,
            urgency,
        });
        self.next
    }

    fn close_notification(&self, id: u32) {
        let _ = self.heard.send(Heard::Close(id));
    }

    #[zbus(signal)]
    async fn action_invoked(e: &SignalEmitter<'_>, id: u32, key: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn activation_token(e: &SignalEmitter<'_>, id: u32, token: &str) -> zbus::Result<()>;
}

fn name(what: &str) -> &'static str {
    Box::leak(format!("test.health.{what}{}", std::process::id()).into_boxed_str())
}

const SERVER: &str = "/org/freedesktop/Notifications";

struct Rig {
    heard: mpsc::UnboundedReceiver<Heard>,
    server: zbus::Connection,
    config: watch::Sender<Arc<Config>>,
    sources: Sources,
    dir: tempfile::TempDir,
    space: Arc<Mutex<HashMap<PathBuf, Space>>>,
}

impl Rig {
    /// A notification server of its own and sources that point nowhere; every switch off.
    async fn new(bus: &testing::Bus, what: &str) -> Rig {
        let (tx, heard) = mpsc::unbounded_channel();
        let dest = name(&format!("{what}.notify"));
        let server = testing::client(bus).await;
        server
            .object_server()
            .at(
                SERVER,
                Notifications {
                    heard: tx.clone(),
                    next: 0,
                },
            )
            .await
            .unwrap();
        server.request_name(dest).await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let space: Arc<Mutex<HashMap<PathBuf, Space>>> = Default::default();
        let readings = space.clone();
        let mut config = Config::default();
        config.health.disk = false;
        config.health.drives = false;
        config.health.crashes = false;
        config.health.portal = false;
        let sources = Sources {
            notifier: Notifier::new(testing::client(bus).await, dest),
            system: Some(testing::client(bus).await),
            udisks: name(&format!("{what}.udisks")),
            network: name(&format!("{what}.network")),
            mountinfo: dir.path().join("mountinfo"),
            space: Arc::new(move |p: &Path| readings.lock().unwrap().get(p).copied()),
            coredumps: dir.path().to_path_buf(),
            uid: 1000,
            config_error: Arc::new(|| Box::pin(async { None })),
            open: Arc::new(move |argv| {
                let _ = tx.send(Heard::Open(argv));
            }),
        };
        Rig {
            heard,
            server,
            config: watch::channel(Arc::new(config)).0,
            sources,
            dir,
            space,
        }
    }

    fn start(&self) -> tokio::task::JoinHandle<()> {
        tokio::spawn(super::watch(self.config.subscribe(), self.sources.clone()))
    }

    fn change(&self, f: impl FnOnce(&mut Config)) {
        self.config.send_modify(|c| f(Arc::make_mut(c)));
    }

    async fn next(&mut self) -> Heard {
        tokio::time::timeout(T, self.heard.recv())
            .await
            .expect("something said")
            .unwrap()
    }

    /// Nothing more for a moment.
    async fn quiet(&mut self) {
        let more = tokio::time::timeout(Duration::from_millis(400), self.heard.recv()).await;
        assert!(more.is_err(), "{more:?}");
    }
}

fn summary(h: &Heard) -> &str {
    match h {
        Heard::Notify { summary, .. } => summary,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disk_is_watched_while_its_switch_is_on() {
    let Some(bus) = testing::bus() else { return };
    let mut rig = Rig::new(bus, "disk").await;
    std::fs::write(&rig.sources.mountinfo, "22 1 259:2 / / rw - ext4 /dev/a rw\n").unwrap();
    let set = |free| {
        rig.space.lock().unwrap().insert(
            "/".into(),
            Space {
                free,
                total: 100 * GIB,
            },
        );
    };
    set(GIB);
    let task = rig.start();
    rig.quiet().await;
    rig.change(|c| c.health.disk = true);
    assert_eq!(summary(&rig.next().await), "disk nearly full");
    // another look (the config changed) says nothing new
    rig.change(|c| c.battery.low = 21);
    rig.quiet().await;
    task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_config_hecate_does_not_use_all_of_is_said_at_the_start() {
    let Some(bus) = testing::bus() else { return };
    let mut rig = Rig::new(bus, "config").await;
    let task = rig.start();
    rig.quiet().await;
    task.abort();
    rig.sources.config_error =
        Arc::new(|| Box::pin(async { Some("left out keybinds.toml: spawn [\"secret\"]".into()) }));
    let task = rig.start();
    let Heard::Notify {
        app, summary, body, ..
    } = rig.next().await
    else {
        panic!("not a notice");
    };
    assert_eq!(
        (app.as_str(), summary.as_str()),
        ("hecate", "some settings are not in use")
    );
    assert!(!body.contains("secret"), "it may show on the lock screen: {body}");
    // once
    rig.quiet().await;
    task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notice_waits_for_the_notification_server() {
    let Some(bus) = testing::bus() else { return };
    let mut rig = Rig::new(bus, "late").await;
    let dest = name("late.notify");
    rig.server.release_name(dest).await.unwrap();
    std::fs::write(&rig.sources.mountinfo, "22 1 259:2 / / rw - ext4 /dev/a rw\n").unwrap();
    rig.space
        .lock()
        .unwrap()
        .insert("/".into(), Space { free: 0, total: GIB });
    rig.change(|c| c.health.disk = true);
    let task = rig.start();
    rig.quiet().await;
    rig.server.request_name(dest).await.unwrap();
    assert_eq!(summary(&rig.next().await), "disk nearly full");
    task.abort();
}

struct Drive(&'static str);

#[interface(name = "org.freedesktop.UDisks2.Drive")]
impl Drive {
    #[zbus(property)]
    fn vendor(&self) -> String {
        String::new()
    }
    #[zbus(property)]
    fn model(&self) -> String {
        self.0.into()
    }
}

struct Ata {
    updated: u64,
    failing: bool,
}

#[interface(name = "org.freedesktop.UDisks2.Drive.Ata")]
impl Ata {
    #[zbus(property)]
    fn smart_updated(&self) -> u64 {
        self.updated
    }
    #[zbus(property)]
    fn smart_failing(&self) -> bool {
        self.failing
    }
}

struct Nvme(Vec<String>);

#[interface(name = "org.freedesktop.UDisks2.NVMe.Controller")]
impl Nvme {
    #[zbus(property)]
    fn smart_updated(&self) -> u64 {
        1
    }
    #[zbus(property)]
    fn smart_critical_warning(&self) -> Vec<String> {
        self.0.clone()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_drive_is_said_once() {
    let Some(bus) = testing::bus() else { return };
    let mut rig = Rig::new(bus, "drives").await;
    let udisks = testing::client(bus).await;
    let srv = udisks.object_server();
    let root = "/org/freedesktop/UDisks2";
    srv.at(root, zbus::fdo::ObjectManager).await.unwrap();
    let sda = "/org/freedesktop/UDisks2/drives/Old_Spinner";
    srv.at(sda, Drive("Old Spinner")).await.unwrap();
    // never read, so what it says means nothing
    srv.at(
        sda,
        Ata {
            updated: 0,
            failing: true,
        },
    )
    .await
    .unwrap();
    let nvme = "/org/freedesktop/UDisks2/drives/Hot_Stick";
    srv.at(nvme, Drive("Hot Stick")).await.unwrap();
    srv.at(nvme, Nvme(vec!["temperature".into()])).await.unwrap();
    udisks.request_name(rig.sources.udisks).await.unwrap();
    rig.change(|c| c.health.drives = true);
    let task = rig.start();
    rig.quiet().await;

    let ata = srv.interface::<_, Ata>(sda).await.unwrap();
    ata.get_mut().await.updated = 1;
    ata.get()
        .await
        .smart_updated_changed(ata.signal_emitter())
        .await
        .unwrap();
    let said = rig.next().await;
    let Heard::Notify {
        app, body, urgency, ..
    } = &said
    else {
        panic!("{said:?}")
    };
    assert_eq!((app.as_str(), *urgency), ("storage", 2));
    assert_eq!(
        body,
        "Old Spinner reports a hardware fault. Copy what matters off it."
    );
    // the next SMART reading of the same drive says nothing new
    ata.get_mut().await.updated = 2;
    ata.get()
        .await
        .smart_updated_changed(ata.signal_emitter())
        .await
        .unwrap();
    rig.quiet().await;
    // a drive that appears already failing
    let third = "/org/freedesktop/UDisks2/drives/Worn";
    srv.at(third, Nvme(vec!["spare".into()])).await.unwrap();
    assert!(matches!(rig.next().await, Heard::Notify { body, .. } if body.starts_with("A drive ")));
    task.abort();
}

struct Network {
    connectivity: u32,
}

#[interface(name = "org.freedesktop.NetworkManager")]
impl Network {
    #[zbus(property)]
    fn connectivity(&self) -> u32 {
        self.connectivity
    }
    #[zbus(property)]
    fn connectivity_check_uri(&self) -> String {
        "http://check.example/".into()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_page_opens_only_on_a_click() {
    let Some(bus) = testing::bus() else { return };
    let mut rig = Rig::new(bus, "portal").await;
    let nm = testing::client(bus).await;
    let path = "/org/freedesktop/NetworkManager";
    nm.object_server()
        .at(path, Network { connectivity: 4 })
        .await
        .unwrap();
    nm.request_name(rig.sources.network).await.unwrap();
    rig.change(|c| c.health.portal = true);
    let task = rig.start();
    rig.quiet().await;
    let iface = nm.object_server().interface::<_, Network>(path).await.unwrap();
    let go = async |to: u32| {
        iface.get_mut().await.connectivity = to;
        iface
            .get()
            .await
            .connectivity_changed(iface.signal_emitter())
            .await
            .unwrap();
    };

    go(2).await;
    let said = rig.next().await;
    let Heard::Notify {
        id,
        app,
        actions,
        body,
        ..
    } = &said
    else {
        panic!("{said:?}")
    };
    assert_eq!(app, "network");
    assert!(!body.contains("example"), "nothing from the network");
    assert_eq!(actions, &["default", "sign in", "sign-in", "sign in"]);
    let id = *id;
    rig.quiet().await; // nothing opens by itself

    let server = rig
        .server
        .object_server()
        .interface::<_, Notifications>(SERVER)
        .await
        .unwrap();
    let e = server.signal_emitter();
    Notifications::action_invoked(e, id + 7, "default").await.unwrap(); // someone else's
    rig.quiet().await;
    Notifications::activation_token(e, id, "tok-1").await.unwrap();
    Notifications::action_invoked(e, id, "sign-in").await.unwrap();
    assert_eq!(
        rig.next().await,
        Heard::Open(
            [
                "env",
                "XDG_ACTIVATION_TOKEN=tok-1",
                "xdg-open",
                "http://check.example/"
            ]
            .map(String::from)
            .to_vec()
        )
    );
    // still on the portal: no second notice. Signed in: the notice goes.
    go(2).await;
    rig.quiet().await;
    go(4).await;
    assert_eq!(rig.next().await, Heard::Close(id));
    // the next such network is said again
    go(2).await;
    assert_eq!(summary(&rig.next().await), "sign in to the network");
    task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_core_dump_of_ours_is_said() {
    let Some(bus) = testing::bus() else { return };
    let mut rig = Rig::new(bus, "crash").await;
    let dir = rig.dir.path().to_path_buf();
    let core = |comm: &str, uid: u32| {
        format!("core.{comm}.{uid}.0123456789abcdef0123456789abcdef.42.1766000000000000.zst")
    };
    std::fs::write(dir.join(core("old", 1000)), "x").unwrap();
    rig.change(|c| c.health.crashes = true);
    let task = rig.start();
    rig.quiet().await;
    // someone else's
    std::fs::write(dir.join(core("root-thing", 0)), "x").unwrap();
    // ours, appearing as systemd-coredump does it: complete, under its name at once
    let tmp = dir.join(".#core.tmp");
    std::fs::write(&tmp, "x").unwrap();
    std::fs::rename(&tmp, dir.join(core("firefox", 1000))).unwrap();
    let said = rig.next().await;
    let Heard::Notify {
        app, summary, body, ..
    } = &said
    else {
        panic!("{said:?}")
    };
    assert_eq!(app, "crashes");
    assert_eq!(summary, "firefox crashed");
    assert_eq!(body, "It stopped unexpectedly. coredumpctl has the details.");
    rig.quiet().await;
    task.abort();
}
