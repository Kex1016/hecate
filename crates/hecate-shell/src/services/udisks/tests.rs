use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zbus::interface;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use super::*;
use crate::services::hub::{Handle, configure};
use crate::services::testing;
use crate::services::value::Props;

// ── pure: the model ────────────────────────────────────────────────────────────────────────

fn props(items: &[(&str, Value<'_>)]) -> Props {
    items
        .iter()
        .map(|(k, v)| {
            (
                k.to_string(),
                OwnedValue::try_from(v.try_clone().unwrap()).unwrap(),
            )
        })
        .collect()
}

fn bytes(s: &str) -> Value<'static> {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    Value::from(b)
}

fn drive(removable: bool, bus: &str, extra: &[(&str, Value<'_>)]) -> BTreeMap<String, Props> {
    let mut p = vec![
        ("Removable", Value::Bool(removable)),
        ("ConnectionBus", Value::from(bus)),
        ("Vendor", Value::from("Kingston")),
        ("Model", Value::from("DataTraveler")),
    ];
    p.extend(extra.iter().map(|(k, v)| (*k, v.try_clone().unwrap())));
    BTreeMap::from([(DRIVE.to_owned(), props(&p))])
}

fn block(
    node: &str,
    drive: &str,
    label: &str,
    uuid: &str,
    id_type: &str,
    fs: bool,
    mounted: Option<&str>,
) -> BTreeMap<String, Props> {
    let mut ifaces = BTreeMap::from([(
        BLOCK.to_owned(),
        props(&[
            ("PreferredDevice", bytes(node)),
            (
                "Drive",
                Value::new(zbus::zvariant::ObjectPath::try_from(drive.to_owned()).unwrap()),
            ),
            ("IdLabel", Value::from(label)),
            ("IdUUID", Value::from(uuid)),
            ("IdType", Value::from(id_type)),
            ("Size", Value::U64(7_300_000_000)),
        ]),
    )]);
    if fs {
        let mp: Vec<Vec<u8>> = mounted
            .map(|m| {
                let mut b = m.as_bytes().to_vec();
                b.push(0);
                vec![b]
            })
            .unwrap_or_default();
        ifaces.insert(FILESYSTEM.to_owned(), props(&[("MountPoints", Value::from(mp))]));
    }
    ifaces
}

#[test]
fn removable_volumes_are_picked_out() {
    let mut o = Objects::new();
    o.insert(
        "/d/stick".into(),
        drive(true, "usb", &[("CanPowerOff", Value::Bool(true))]),
    );
    o.insert("/d/ssd".into(), drive(false, "sata", &[]));
    o.insert(
        "/d/disc".into(),
        drive(
            true,
            "usb",
            &[("Optical", Value::Bool(true)), ("Ejectable", Value::Bool(true))],
        ),
    );
    o.insert("/d/usbhdd".into(), drive(false, "usb", &[]));
    o.insert(
        "/d/card".into(),
        drive(
            true,
            "usb",
            &[("MediaCompatibility", Value::from(vec!["flash_sd"]))],
        ),
    );
    o.insert(
        "/b/sdc1".into(),
        block(
            "/dev/sdc1",
            "/d/stick",
            "CAULDRON",
            "AAAA-1111",
            "iso9660",
            true,
            Some("/run/media/me/CAULDRON"),
        ),
    );
    o.insert(
        "/b/sda1".into(),
        block("/dev/sda1", "/d/ssd", "root", "ROOT", "ext4", true, Some("/")),
    );
    o.insert(
        "/b/sr0".into(),
        block("/dev/sr0", "/d/disc", "", "", "udf", true, None),
    );
    o.insert(
        "/b/sdb1".into(),
        block("/dev/sdb1", "/d/usbhdd", "Backup", "BBBB", "ntfs", true, None),
    );
    o.insert(
        "/b/mmc".into(),
        block("/dev/mmcblk0p1", "/d/card", "SD", "CCCC", "vfat", true, None),
    );
    // A partition table, a loop device, a swap area: no filesystem, nothing to show.
    o.insert(
        "/b/sdc".into(),
        block("/dev/sdc", "/d/stick", "", "", "", false, None),
    );
    // Ignored by udev.
    let mut hidden = block("/dev/sdd1", "/d/stick", "Hidden", "DDDD", "ext4", true, None);
    hidden.get_mut(BLOCK).unwrap().insert(
        "HintIgnore".into(),
        OwnedValue::try_from(Value::Bool(true)).unwrap(),
    );
    o.insert("/b/sdd1".into(), hidden);

    let v = model::volumes(&o);
    let nodes: Vec<&str> = v.iter().map(|d| d.node.as_str()).collect();
    assert_eq!(
        nodes,
        vec!["/dev/mmcblk0p1", "/dev/sdb1", "/dev/sdc1", "/dev/sr0"]
    );
    let by = |n: &str| v.iter().find(|d| d.node == n).unwrap();
    assert_eq!(by("/dev/sdc1").label, "CAULDRON");
    assert_eq!(by("/dev/sdc1").medium, Medium::Usb);
    assert!(by("/dev/sdc1").is_mounted());
    assert_eq!(by("/dev/sdc1").mount_point(), Some("/run/media/me/CAULDRON"));
    assert!(!by("/dev/sdc1").can_mount());
    assert!(by("/dev/sdc1").can_eject);
    assert_eq!(by("/dev/mmcblk0p1").medium, Medium::Card);
    assert_eq!(by("/dev/sr0").medium, Medium::Optical);
    assert_eq!(
        by("/dev/sr0").label,
        "Kingston DataTraveler",
        "no label: the drive's name"
    );
    assert_eq!(by("/dev/sdb1").medium, Medium::Usb, "an external disk counts");
    assert!(by("/dev/sdb1").can_mount());
    assert_eq!(model::release(&o, "/d/stick"), Release::PowerOff);
    assert_eq!(model::release(&o, "/d/disc"), Release::Eject);
    assert_eq!(model::release(&o, "/d/ssd"), Release::None);
}

#[test]
fn a_luks_container_is_one_device_locked_and_its_filesystem_when_open() {
    let mut o = Objects::new();
    o.insert("/d/stick".into(), drive(true, "usb", &[]));
    let mut luks = block(
        "/dev/sdd1",
        "/d/stick",
        "",
        "LUKS-UUID",
        "crypto_LUKS",
        false,
        None,
    );
    luks.insert(ENCRYPTED.to_owned(), Props::new());
    o.insert("/b/sdd1".into(), luks);

    let v = model::volumes(&o);
    assert_eq!(v.len(), 1);
    assert!(v[0].locked);
    assert!(!v[0].can_mount());
    assert_eq!(v[0].label, "Kingston DataTraveler");

    // Unlocked: a block with a filesystem whose backing device is the container.
    let mut clear = block("/dev/dm-0", "/", "Vault", "FS-UUID", "ext4", true, None);
    clear.get_mut(BLOCK).unwrap().insert(
        "CryptoBackingDevice".into(),
        OwnedValue::try_from(Value::new(
            zbus::zvariant::ObjectPath::try_from("/b/sdd1").unwrap(),
        ))
        .unwrap(),
    );
    o.insert("/b/dm_0".into(), clear);
    let v = model::volumes(&o);
    assert_eq!(v.len(), 1, "the container is left out once it is open");
    assert_eq!(v[0].label, "Vault");
    assert_eq!(v[0].container.as_deref(), Some("/b/sdd1"));
    assert_eq!(v[0].drive, "/d/stick", "the drive is the container's");
    assert!(v[0].can_mount());
}

#[test]
fn sizes_read_like_a_box() {
    assert_eq!(model::human_size(500), "500 B");
    assert_eq!(model::human_size(7_300_000_000), "7.3 GB");
    assert_eq!(model::human_size(64_000_000_000), "64.0 GB");
}

#[test]
fn never_comes_from_the_mounts_section() {
    let mut c = Config::default();
    assert!(never_from_config(&c).is_empty());
    c.mounts.never = vec!["ABCD-1234".into(), " ".into(), "ef".into()];
    assert_eq!(
        never_from_config(&c),
        vec!["abcd-1234".to_string(), "ef".to_string()]
    );
}

#[test]
fn holders_are_found_by_open_files_and_working_directories() {
    let dir = tempfile::tempdir().unwrap();
    let mount = dir.path().canonicalize().unwrap();
    let mounts = vec![mount.to_string_lossy().into_owned()];
    assert!(holders::holders(&mounts).is_empty());
    let held = std::fs::File::create(mount.join("held.txt")).unwrap();
    let found = holders::holders(&mounts);
    assert!(found.iter().any(|h| h.pid == std::process::id()), "{found:?}");
    assert!(found.iter().all(|h| !h.name.is_empty()));
    drop(held);
    assert!(holders::holders(&mounts).is_empty());
    // A path that only starts the same is not under the mount.
    let sibling = format!("{}x", mount.display());
    let _held = std::fs::File::create(mount.join("again.txt")).unwrap();
    assert!(holders::holders(&[sibling]).is_empty());
}

#[test]
fn a_passphrase_is_never_printed() {
    let p = Passphrase::new("hunter2".into());
    assert!(!format!("{p:?}").contains("hunter2"));
    let c = Command::Unlock {
        device: "/x".into(),
        passphrase: p,
        remember: true,
    };
    assert!(!format!("{c:?}").contains("hunter2"));
}

// ── the fakes ──────────────────────────────────────────────────────────────────────────────

#[derive(Default)]
struct Log {
    /// The `auth.no_user_interaction` flag each `Mount` came with.
    mounts: Vec<(String, bool)>,
    unmounts: Vec<String>,
    locks: Vec<String>,
    power_offs: Vec<String>,
    /// Unmount answers DeviceBusy while set.
    busy: bool,
    /// uuid -> passphrase, in the fake keyring.
    secrets: HashMap<String, String>,
}

type Shared = Arc<Mutex<Log>>;

#[derive(zbus::DBusError, Debug)]
#[zbus(prefix = "org.freedesktop.UDisks2.Error")]
enum FakeError {
    #[zbus(error)]
    ZBus(zbus::Error),
    DeviceBusy(String),
    Failed(String),
}

struct FakeDrive {
    optical: bool,
    can_power_off: bool,
    path: String,
    log: Shared,
}

#[interface(name = "org.freedesktop.UDisks2.Drive")]
impl FakeDrive {
    #[zbus(property)]
    fn removable(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn optical(&self) -> bool {
        self.optical
    }
    #[zbus(property)]
    fn ejectable(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn can_power_off(&self) -> bool {
        self.can_power_off
    }
    #[zbus(property)]
    fn connection_bus(&self) -> String {
        "usb".into()
    }
    #[zbus(property)]
    fn vendor(&self) -> String {
        "Fake".into()
    }
    #[zbus(property)]
    fn model(&self) -> String {
        "Stick".into()
    }
    fn power_off(&self, _options: HashMap<String, OwnedValue>) {
        self.log.lock().unwrap().power_offs.push(self.path.clone());
    }
    fn eject(&self, _options: HashMap<String, OwnedValue>) {
        self.log
            .lock()
            .unwrap()
            .power_offs
            .push(format!("eject {}", self.path));
    }
}

struct FakeBlock {
    node: String,
    label: String,
    uuid: String,
    id_type: String,
    drive: String,
    backing: String,
}

#[interface(name = "org.freedesktop.UDisks2.Block")]
impl FakeBlock {
    #[zbus(property)]
    fn preferred_device(&self) -> Vec<u8> {
        let mut b = self.node.as_bytes().to_vec();
        b.push(0);
        b
    }
    #[zbus(property)]
    fn drive(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from(self.drive.as_str()).unwrap()
    }
    #[zbus(property)]
    fn crypto_backing_device(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from(self.backing.as_str()).unwrap()
    }
    #[zbus(property)]
    fn id_label(&self) -> String {
        self.label.clone()
    }
    #[zbus(property, name = "IdUUID")]
    fn id_uuid(&self) -> String {
        self.uuid.clone()
    }
    #[zbus(property)]
    fn id_type(&self) -> String {
        self.id_type.clone()
    }
    #[zbus(property)]
    fn size(&self) -> u64 {
        7_300_000_000
    }
}

struct FakeFs {
    path: String,
    /// Where a mount puts it.
    mount_at: String,
    mounted: bool,
    log: Shared,
}

#[interface(name = "org.freedesktop.UDisks2.Filesystem")]
impl FakeFs {
    #[zbus(property)]
    fn mount_points(&self) -> Vec<Vec<u8>> {
        if self.mounted {
            let mut b = self.mount_at.as_bytes().to_vec();
            b.push(0);
            vec![b]
        } else {
            vec![]
        }
    }
    async fn mount(
        &mut self,
        options: HashMap<String, OwnedValue>,
        #[zbus(signal_emitter)] e: SignalEmitter<'_>,
    ) -> Result<String, FakeError> {
        let quiet = options
            .get("auth.no_user_interaction")
            .and_then(|v| bool::try_from(v.try_clone().ok()?).ok())
            .unwrap_or(false);
        self.log.lock().unwrap().mounts.push((self.path.clone(), quiet));
        if self.mounted {
            return Err(FakeError::Failed("already".into()));
        }
        std::fs::create_dir_all(&self.mount_at).map_err(|e| FakeError::Failed(e.to_string()))?;
        self.mounted = true;
        let _ = self.mount_points_changed(&e).await;
        Ok(self.mount_at.clone())
    }
    async fn unmount(
        &mut self,
        _options: HashMap<String, OwnedValue>,
        #[zbus(signal_emitter)] e: SignalEmitter<'_>,
    ) -> Result<(), FakeError> {
        {
            let mut log = self.log.lock().unwrap();
            if log.busy {
                return Err(FakeError::DeviceBusy("Device is busy".into()));
            }
            log.unmounts.push(self.path.clone());
        }
        self.mounted = false;
        let _ = self.mount_points_changed(&e).await;
        Ok(())
    }
}

/// A LUKS container: `Unlock` adds the cleartext device, `Lock` takes it away.
struct FakeEncrypted {
    path: String,
    drive: String,
    mount_at: String,
    log: Shared,
}

#[interface(name = "org.freedesktop.UDisks2.Encrypted")]
impl FakeEncrypted {
    async fn unlock(
        &self,
        passphrase: String,
        _options: HashMap<String, OwnedValue>,
        #[zbus(object_server)] server: &zbus::ObjectServer,
    ) -> Result<OwnedObjectPath, FakeError> {
        if passphrase != "correct horse" {
            return Err(FakeError::Failed(
                "Failed to activate device: Operation not permitted".into(),
            ));
        }
        let clear = format!("{}_clear", self.path);
        server
            .at(
                clear.as_str(),
                FakeBlock {
                    node: "/dev/dm-0".into(),
                    label: "Vault".into(),
                    uuid: "FS-UUID".into(),
                    id_type: "ext4".into(),
                    drive: "/".into(),
                    backing: self.path.clone(),
                },
            )
            .await
            .map_err(FakeError::ZBus)?;
        server
            .at(
                clear.as_str(),
                FakeFs {
                    path: clear.clone(),
                    mount_at: self.mount_at.clone(),
                    mounted: false,
                    log: self.log.clone(),
                },
            )
            .await
            .map_err(FakeError::ZBus)?;
        Ok(OwnedObjectPath::try_from(clear.as_str()).unwrap())
    }
    async fn lock(
        &self,
        _options: HashMap<String, OwnedValue>,
        #[zbus(object_server)] server: &zbus::ObjectServer,
    ) -> Result<(), FakeError> {
        self.log.lock().unwrap().locks.push(self.path.clone());
        let clear = format!("{}_clear", self.path);
        let _ = server.remove::<FakeFs, _>(clear.as_str()).await;
        let _ = server.remove::<FakeBlock, _>(clear.as_str()).await;
        let _ = &self.drive;
        Ok(())
    }
}

struct FakeSecrets {
    log: Shared,
}

#[interface(name = "org.freedesktop.Secret.Service")]
impl FakeSecrets {
    fn open_session(&self, _algorithm: String, _input: OwnedValue) -> (OwnedValue, OwnedObjectPath) {
        (
            OwnedValue::try_from(Value::from("")).unwrap(),
            OwnedObjectPath::try_from("/org/freedesktop/secrets/session/s1").unwrap(),
        )
    }
    fn search_items(
        &self,
        attributes: HashMap<String, String>,
    ) -> (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) {
        let uuid = attributes.get("uuid").cloned().unwrap_or_default();
        let found = self.log.lock().unwrap().secrets.contains_key(&uuid);
        let items = if found {
            vec![
                OwnedObjectPath::try_from(format!(
                    "/org/freedesktop/secrets/item/{}",
                    uuid.replace('-', "_")
                ))
                .unwrap(),
            ]
        } else {
            vec![]
        };
        (items, vec![])
    }
    fn get_secrets(
        &self,
        items: Vec<OwnedObjectPath>,
        session: OwnedObjectPath,
    ) -> HashMap<OwnedObjectPath, (OwnedObjectPath, Vec<u8>, Vec<u8>, String)> {
        let log = self.log.lock().unwrap();
        items
            .into_iter()
            .filter_map(|item| {
                let uuid = item.as_str().rsplit('/').next()?.replace('_', "-");
                let pass = log.secrets.get(&uuid)?.clone();
                Some((
                    item,
                    (session.clone(), vec![], pass.into_bytes(), "text/plain".into()),
                ))
            })
            .collect()
    }
}

struct FakeCollection {
    log: Shared,
}

#[interface(name = "org.freedesktop.Secret.Collection")]
impl FakeCollection {
    fn create_item(
        &self,
        properties: HashMap<String, OwnedValue>,
        secret: (OwnedObjectPath, Vec<u8>, Vec<u8>, String),
        _replace: bool,
    ) -> (OwnedObjectPath, OwnedObjectPath) {
        let attrs: HashMap<String, String> = properties
            .get("org.freedesktop.Secret.Item.Attributes")
            .and_then(|v| HashMap::<String, String>::try_from(v.try_clone().ok()?).ok())
            .unwrap_or_default();
        let uuid = attrs.get("uuid").cloned().unwrap_or_default();
        self.log
            .lock()
            .unwrap()
            .secrets
            .insert(uuid, String::from_utf8(secret.2).unwrap());
        (
            OwnedObjectPath::try_from("/org/freedesktop/secrets/item/new").unwrap(),
            OwnedObjectPath::try_from("/").unwrap(),
        )
    }
}

async fn plug_stick(
    srv: &zbus::ObjectServer,
    log: &Shared,
    name: &str,
    label: &str,
    uuid: &str,
    mount_at: &str,
) -> (String, String) {
    let drive = format!("{ROOT}/drives/{name}");
    let blk = format!("{ROOT}/block_devices/{name}1");
    srv.at(
        drive.as_str(),
        FakeDrive {
            optical: false,
            can_power_off: true,
            path: drive.clone(),
            log: log.clone(),
        },
    )
    .await
    .unwrap();
    srv.at(
        blk.as_str(),
        FakeBlock {
            node: format!("/dev/{name}1"),
            label: label.into(),
            uuid: uuid.into(),
            id_type: "vfat".into(),
            drive: drive.clone(),
            backing: "/".into(),
        },
    )
    .await
    .unwrap();
    srv.at(
        blk.as_str(),
        FakeFs {
            path: blk.clone(),
            mount_at: mount_at.into(),
            mounted: false,
            log: log.clone(),
        },
    )
    .await
    .unwrap();
    (drive, blk)
}

async fn plug_luks(srv: &zbus::ObjectServer, log: &Shared, mount_at: &str) -> (String, String) {
    let drive = format!("{ROOT}/drives/vault");
    let blk = format!("{ROOT}/block_devices/vault1");
    srv.at(
        drive.as_str(),
        FakeDrive {
            optical: false,
            can_power_off: true,
            path: drive.clone(),
            log: log.clone(),
        },
    )
    .await
    .unwrap();
    srv.at(
        blk.as_str(),
        FakeBlock {
            node: "/dev/vault1".into(),
            label: "".into(),
            uuid: "LUKS-1".into(),
            id_type: "crypto_LUKS".into(),
            drive: drive.clone(),
            backing: "/".into(),
        },
    )
    .await
    .unwrap();
    srv.at(
        blk.as_str(),
        FakeEncrypted {
            path: blk.clone(),
            drive: drive.clone(),
            mount_at: mount_at.into(),
            log: log.clone(),
        },
    )
    .await
    .unwrap();
    (drive, blk)
}

// Returns as soon as `f` holds; the deadline leaves room for a loaded CI machine.
async fn wait(h: &Handle<Udisks>, f: impl Fn(&State) -> bool) -> Arc<State> {
    h.wait_for(Duration::from_secs(30), f)
        .await
        .unwrap_or_else(|| panic!("timed out; state: {:#?}", h.state()))
}

/// Mounted, and the service is done with it. Mounted shows (the mount point property) before the
/// mount call returns, and the service ignores a command for a device it is still busy with:
/// wait for both before sending one, or it can be dropped.
fn mounted_and_idle(d: &Device) -> bool {
    d.is_mounted() && !d.busy
}

fn has_notice(s: &State, f: impl Fn(&NoticeKind) -> bool) -> bool {
    s.notices.iter().any(|n| f(&n.kind))
}

/// The service against a fake udisks and a fake keyring on the test bus: auto-mount (quietly,
/// once per plug), `mounts.never`, the lock, LUKS with and without a remembered passphrase,
/// a busy eject naming its holders, and a full eject.
#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)]
async fn mounts_ejects_and_unlocks() {
    // the bus first: starting it takes ENV_LOCK itself
    let Some(bus) = testing::bus() else { return };
    let _env = crate::services::claude::ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let scratch = tempfile::tempdir().unwrap();
    let at = |n: &str| scratch.path().join(n).to_string_lossy().into_owned();

    let log: Shared = Arc::default();
    let conn = testing::client(bus).await;
    let srv = conn.object_server();
    srv.at(ROOT, zbus::fdo::ObjectManager).await.unwrap();
    srv.at("/org/freedesktop/secrets", FakeSecrets { log: log.clone() })
        .await
        .unwrap();
    srv.at(
        "/org/freedesktop/secrets/aliases/default",
        FakeCollection { log: log.clone() },
    )
    .await
    .unwrap();
    conn.request_name("org.freedesktop.secrets").await.unwrap();
    let (_kdrive, kingston) = plug_stick(srv, &log, "sdc", "CAULDRON", "AAAA-1111", &at("cauldron")).await;
    // An internal disk: not removable, left alone.
    srv.at(format!("{ROOT}/drives/internal").as_str(), FakeInternalDrive)
        .await
        .unwrap();
    srv.at(
        format!("{ROOT}/block_devices/sda1").as_str(),
        FakeBlock {
            node: "/dev/sda1".into(),
            label: "root".into(),
            uuid: "ROOT".into(),
            id_type: "ext4".into(),
            drive: format!("{ROOT}/drives/internal"),
            backing: "/".into(),
        },
    )
    .await
    .unwrap();
    srv.at(
        format!("{ROOT}/block_devices/sda1").as_str(),
        FakeFs {
            path: "/internal".into(),
            mount_at: at("never-used"),
            mounted: false,
            log: log.clone(),
        },
    )
    .await
    .unwrap();
    conn.request_name(DEST).await.unwrap();

    let mut config = Config::default();
    config.mounts.never = vec!["bbbb-2222".into()];
    configure(&Arc::new(config));

    // 1. The stick that was there when the service started is mounted, without a prompt.
    let h = Handle::<Udisks>::get();
    let s = wait(&h, |s| {
        s.device(&kingston).is_some_and(mounted_and_idle)
            && has_notice(s, |n| matches!(n, NoticeKind::Mounted { .. }))
    })
    .await;
    assert_eq!(s.devices.len(), 1, "the internal disk is not listed: {s:?}");
    assert_eq!(s.device(&kingston).unwrap().label, "CAULDRON");
    assert!(has_notice(&s, |n| matches!(
        n,
        NoticeKind::Mounted { label, mount_point, .. } if label == "CAULDRON" && *mount_point == at("cauldron")
    )));
    assert_eq!(
        log.lock().unwrap().mounts,
        vec![(kingston.clone(), true)],
        "quiet, once"
    );

    // 2. A volume in `mounts.never` stays as it is.
    let (_d, never) = plug_stick(srv, &log, "sdb", "BACKUP", "BBBB-2222", &at("backup")).await;
    wait(&h, |s| s.device(&never).is_some()).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!h.state().device(&never).unwrap().is_mounted());
    // ... until the user asks.
    h.send(Command::Mount(never.clone()));
    wait(&h, |s| s.device(&never).is_some_and(mounted_and_idle)).await;
    assert_eq!(
        log.lock().unwrap().mounts.last().unwrap(),
        &(never.clone(), false),
        "a user's mount may prompt"
    );

    // 3. Locked session: a new stick waits for the unlock.
    set_locked(true);
    wait(&h, |s| s.paused).await;
    let (_d, later) = plug_stick(srv, &log, "sde", "LATER", "EEEE-5555", &at("later")).await;
    wait(&h, |s| s.device(&later).is_some()).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(
        !h.state().device(&later).unwrap().is_mounted(),
        "mounted while locked"
    );
    set_locked(false);
    wait(&h, |s| s.device(&later).is_some_and(mounted_and_idle)).await;

    // 4. A user unmount is not undone: tried once per plug.
    h.send(Command::Unmount(later.clone()));
    wait(&h, |s| {
        has_notice(
            s,
            |n| matches!(n, NoticeKind::Unmounted { label, .. } if label == "LATER"),
        )
    })
    .await;
    wait(&h, |s| {
        s.device(&later).is_some_and(|d| !d.is_mounted() && !d.busy)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!h.state().device(&later).unwrap().is_mounted());

    // 5. A busy volume says who holds it, and stays mounted.
    let mount = at("cauldron");
    let held = std::fs::File::create(format!("{mount}/held.txt")).unwrap();
    log.lock().unwrap().busy = true;
    h.send(Command::Eject(kingston.clone()));
    let s = wait(&h, |s| {
        has_notice(s, |n| matches!(n, NoticeKind::EjectFailed { .. }))
    })
    .await;
    let failed = s
        .notices
        .iter()
        .find_map(|n| match &n.kind {
            NoticeKind::EjectFailed { holders, reason, .. } => Some((holders.clone(), reason.clone())),
            _ => None,
        })
        .unwrap();
    assert!(failed.0.iter().any(|h| h.pid == std::process::id()), "{failed:?}");
    assert!(failed.1.contains("busy"), "{failed:?}");
    assert!(h.state().device(&kingston).unwrap().is_mounted());
    assert!(log.lock().unwrap().power_offs.is_empty());
    drop(held);
    log.lock().unwrap().busy = false;

    // 6. Eject: unmount, then power off.
    h.send(Command::Eject(kingston.clone()));
    wait(&h, |s| {
        has_notice(
            s,
            |n| matches!(n, NoticeKind::Ejected { label } if label == "CAULDRON"),
        )
    })
    .await;
    {
        let l = log.lock().unwrap();
        assert_eq!(l.unmounts.last().unwrap(), &kingston);
        assert_eq!(l.power_offs, vec![format!("{ROOT}/drives/sdc")]);
    }

    // 7. A LUKS stick with nothing remembered asks; a wrong passphrase says so; the right one
    //    (remembered) unlocks, and its filesystem is mounted like any other.
    let (_vd, vault) = plug_luks(srv, &log, &at("vault")).await;
    let s = wait(&h, |s| {
        has_notice(s, |n| matches!(n, NoticeKind::NeedsUnlock { .. }))
    })
    .await;
    assert!(s.device(&vault).unwrap().locked);
    h.send(Command::Unlock {
        device: vault.clone(),
        passphrase: Passphrase::new("wrong".into()),
        remember: true,
    });
    wait(&h, |s| has_notice(s, |n| matches!(n, NoticeKind::UnlockFailed { reason, .. } if reason.contains("Operation not permitted")))).await;
    assert!(
        log.lock().unwrap().secrets.is_empty(),
        "a wrong passphrase is not remembered"
    );
    wait(&h, |s| s.device(&vault).is_some_and(|d| !d.busy)).await;
    h.send(Command::Unlock {
        device: vault.clone(),
        passphrase: Passphrase::new("correct horse".into()),
        remember: true,
    });
    let clear = format!("{vault}_clear");
    let s = wait(&h, |s| s.device(&clear).is_some_and(mounted_and_idle)).await;
    assert!(
        s.device(&vault).is_none(),
        "the open container is replaced by its filesystem"
    );
    assert_eq!(s.device(&clear).unwrap().label, "Vault");
    // The keyring write runs beside the mount of the new filesystem.
    let mut remembered = None;
    for _ in 0..60 {
        remembered = log.lock().unwrap().secrets.get("LUKS-1").cloned();
        if remembered.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        remembered.as_deref(),
        Some("correct horse"),
        "remembered in the keyring"
    );

    // 8. Eject locks the container again.
    h.send(Command::Eject(clear.clone()));
    wait(&h, |s| {
        has_notice(
            s,
            |n| matches!(n, NoticeKind::Ejected { label } if label == "Vault"),
        )
    })
    .await;
    assert_eq!(log.lock().unwrap().locks, vec![vault.clone()]);
    wait(&h, |s| s.device(&vault).is_some_and(|d| d.locked)).await;

    // 9. Unplugged and plugged again, the remembered passphrase opens it by itself.
    let before = h.state().notices.len();
    for drive_ifaces in [(format!("{ROOT}/block_devices/vault1"), true)] {
        let _ = drive_ifaces;
        srv.remove::<FakeEncrypted, _>(vault.as_str()).await.unwrap();
        srv.remove::<FakeBlock, _>(vault.as_str()).await.unwrap();
    }
    wait(&h, |s| s.device(&vault).is_none()).await;
    srv.at(
        vault.as_str(),
        FakeBlock {
            node: "/dev/vault1".into(),
            label: "".into(),
            uuid: "LUKS-1".into(),
            id_type: "crypto_LUKS".into(),
            drive: format!("{ROOT}/drives/vault"),
            backing: "/".into(),
        },
    )
    .await
    .unwrap();
    srv.at(
        vault.as_str(),
        FakeEncrypted {
            path: vault.clone(),
            drive: format!("{ROOT}/drives/vault"),
            mount_at: at("vault"),
            log: log.clone(),
        },
    )
    .await
    .unwrap();
    let s = wait(&h, |s| s.device(&clear).is_some_and(mounted_and_idle)).await;
    assert!(
        !s.notices[before..]
            .iter()
            .any(|n| matches!(n.kind, NoticeKind::NeedsUnlock { .. })),
        "no question when the passphrase is remembered: {:?}",
        s.notices
    );
    assert!(s.notices.len() <= 8, "the notice list is bounded");
    assert!(s.notices.windows(2).all(|w| w[0].id < w[1].id));

    // 10. A reader keeps its block device when the disc is changed: the next one is mounted too.
    let fs = |label: &str| FakeFs {
        path: kingston.clone(),
        mount_at: at(label),
        mounted: false,
        log: log.clone(),
    };
    let before = log.lock().unwrap().mounts.len();
    srv.remove::<FakeFs, _>(kingston.as_str()).await.unwrap();
    wait(&h, |s| {
        s.device(&kingston)
            .is_none_or(|d| !d.can_mount() && !d.is_mounted())
    })
    .await;
    srv.at(kingston.as_str(), fs("second")).await.unwrap();
    wait(&h, |s| s.device(&kingston).is_some_and(mounted_and_idle)).await;
    assert_eq!(log.lock().unwrap().mounts.len(), before + 1);

    // 11. udisks2 starts again: the next notice is a new one, or nobody is told.
    let last = h.state().notices.last().unwrap().id;
    conn.release_name(DEST).await.unwrap();
    wait(&h, |s| !s.status.is_ready()).await;
    srv.remove::<FakeFs, _>(kingston.as_str()).await.unwrap();
    srv.at(kingston.as_str(), fs("third")).await.unwrap();
    conn.request_name(DEST).await.unwrap();
    wait(&h, |s| {
        s.status.is_ready() && s.device(&kingston).is_some_and(mounted_and_idle)
    })
    .await;
    let s = wait(&h, |s| {
        s.notices.iter().any(
            |n| matches!(&n.kind, NoticeKind::Mounted { mount_point, .. } if *mount_point == at("third")),
        )
    })
    .await;
    assert!(s.notices.last().unwrap().id > last, "{:?}", s.notices);
    assert!(s.notices.windows(2).all(|w| w[0].id < w[1].id), "{:?}", s.notices);
}

struct FakeInternalDrive;

#[interface(name = "org.freedesktop.UDisks2.Drive")]
impl FakeInternalDrive {
    #[zbus(property)]
    fn removable(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn connection_bus(&self) -> String {
        "sata".into()
    }
}
