//! Drives in goto (`g`), straight from UDisks2 on the system bus: mount, unmount, eject and
//! unlock LUKS. The rules for what a volume is follow the shell's udisks service
//! (`hecate-shell/src/services/udisks/model.rs`, S1), widened to what a file manager shows:
//! removable volumes, plus filesystems on internal disks that aren't the system's own (a games
//! disk at `/mnt/games`).
//!
//! Calls block: they run on a worker thread ([`run`]) and report through the UI's bus.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::ui::{Event, bus};

const DEST: &str = "org.freedesktop.UDisks2";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
const ENCRYPTED: &str = "org.freedesktop.UDisks2.Encrypted";

type Props = HashMap<String, OwnedValue>;
/// Every object udisks has: path, then interface, then its properties.
pub type Objects = BTreeMap<String, BTreeMap<String, Props>>;

fn inner<'a>(v: &'a Value<'a>) -> &'a Value<'a> {
    match v {
        Value::Value(b) => inner(b),
        v => v,
    }
}

fn s(p: &Props, k: &str) -> String {
    match p.get(k).map(|v| inner(v)) {
        Some(Value::Str(s)) => s.to_string(),
        Some(Value::ObjectPath(o)) => o.to_string(),
        _ => String::new(),
    }
}

fn b(p: &Props, k: &str) -> bool {
    matches!(p.get(k).map(|v| inner(v)), Some(Value::Bool(true)))
}

fn u(p: &Props, k: &str) -> u64 {
    match p.get(k).map(|v| inner(v)) {
        Some(Value::U64(n)) => *n,
        Some(Value::I64(n)) => (*n).max(0) as u64,
        Some(Value::U32(n)) => *n as u64,
        _ => 0,
    }
}

/// A byte string (`ay`, NUL-terminated by convention).
fn bytes(v: &Value<'_>) -> Option<Vec<u8>> {
    let Value::Array(a) = inner(v) else { return None };
    let mut out: Vec<u8> = a
        .iter()
        .map(|b| match b {
            Value::U8(b) => Some(*b),
            _ => None,
        })
        .collect::<Option<_>>()?;
    if let Some(end) = out.iter().position(|b| *b == 0) {
        out.truncate(end);
    }
    Some(out)
}

fn mount_points(fs: &Props) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let Some(Value::Array(a)) = fs.get("MountPoints").map(|v| inner(v)) else {
        return Vec::new();
    };
    a.iter()
        .filter_map(bytes)
        .filter(|b| !b.is_empty())
        .map(|b| PathBuf::from(std::ffi::OsString::from_vec(b)))
        .collect()
}

fn none_path(p: String) -> Option<String> {
    (!p.is_empty() && p != "/").then_some(p)
}

/// One volume: a filesystem, or a LUKS container waiting for its passphrase.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Drive {
    /// The udisks object path: the volume's id.
    pub path: String,
    pub label: String,
    pub uuid: String,
    pub size: u64,
    /// The drive object path.
    pub drive: String,
    pub mount_points: Vec<PathBuf>,
    pub locked: bool,
    /// The LUKS container a filesystem is inside.
    pub container: Option<String>,
    pub removable: bool,
    pub can_eject: bool,
    /// A phone or tablet (MTP) is a GVfs place, not a drive: never set here.
    pub kind: Kind,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Disk,
    Usb,
    Card,
    Optical,
}

impl Drive {
    pub fn mount_point(&self) -> Option<&PathBuf> {
        self.mount_points.first()
    }
}

/// Whether a drive counts as removable: sticks, cards, discs and external disks.
fn removable(d: &Props) -> bool {
    b(d, "Removable")
        || b(d, "MediaRemovable")
        || b(d, "Optical")
        || matches!(s(d, "ConnectionBus").as_str(), "usb" | "ieee1394" | "sdio")
}

fn kind(d: &Props) -> Kind {
    if b(d, "Optical") {
        return Kind::Optical;
    }
    match s(d, "ConnectionBus").as_str() {
        "sdio" => Kind::Card,
        "usb" => Kind::Usb,
        _ => Kind::Disk,
    }
}

/// Where a system's own filesystems are mounted: never listed as drives.
fn is_system_mount(p: &std::path::Path) -> bool {
    let s = p.as_os_str().as_encoded_bytes();
    s == b"/"
        || [
            &b"/boot"[..],
            b"/nix",
            b"/efi",
            b"/home",
            b"/var",
            b"/usr",
            b"/etc",
            b"/persist",
            b"/tmp",
        ]
        .iter()
        .any(|pre| s == *pre || (s.starts_with(pre) && s.get(pre.len()) == Some(&b'/')))
}

/// The volumes goto lists, sorted by label.
pub fn drives(objects: &Objects) -> Vec<Drive> {
    let mut out = Vec::new();
    for (path, ifaces) in objects {
        let Some(block) = ifaces.get(BLOCK) else { continue };
        if b(block, "HintIgnore") {
            continue;
        }
        let backing = none_path(s(block, "CryptoBackingDevice"));
        let drive_path = none_path(s(block, "Drive")).or_else(|| {
            let bp = backing.as_deref()?;
            none_path(s(objects.get(bp)?.get(BLOCK)?, "Drive"))
        });
        let drive = drive_path.as_deref().and_then(|d| objects.get(d)?.get(DRIVE));
        let is_removable = drive.is_some_and(removable);
        let fs = ifaces.get(FILESYSTEM);
        let mounts = fs.map(mount_points).unwrap_or_default();
        let luks = ifaces.contains_key(ENCRYPTED) && s(block, "IdType") == "crypto_LUKS";
        let locked = if luks {
            let open = objects.values().any(|i| {
                i.get(BLOCK)
                    .is_some_and(|b| none_path(s(b, "CryptoBackingDevice")).as_deref() == Some(path))
            });
            if open {
                continue;
            }
            true
        } else {
            false
        };
        if fs.is_none() && !locked {
            continue;
        }
        if s(block, "IdUsage") == "other" && !locked {
            // swap and the like
            continue;
        }
        let system = b(block, "HintSystem");
        let shown =
            is_removable || mounts.iter().any(|m| !is_system_mount(m)) || (!system && mounts.is_empty());
        if !shown || mounts.iter().any(|m| is_system_mount(m)) {
            continue;
        }
        let label = [s(block, "IdLabel"), s(block, "HintName")]
            .into_iter()
            .find(|l| !l.is_empty())
            .or_else(|| {
                let d = drive?;
                let n = format!("{} {}", s(d, "Vendor").trim(), s(d, "Model").trim());
                let n = n.trim().to_string();
                (!n.is_empty()).then_some(n)
            })
            .unwrap_or_else(|| {
                block
                    .get("PreferredDevice")
                    .and_then(|v| bytes(v))
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path).to_string())
            });
        out.push(Drive {
            path: path.clone(),
            label,
            uuid: s(block, "IdUUID"),
            size: u(block, "Size"),
            drive: drive_path.clone().unwrap_or_default(),
            mount_points: mounts,
            locked,
            container: backing,
            removable: is_removable,
            can_eject: drive.is_some_and(|d| b(d, "CanPowerOff") || b(d, "Ejectable")),
            kind: drive.map(kind).unwrap_or_default(),
        });
    }
    out.sort_by(|a, b| {
        a.label
            .to_lowercase()
            .cmp(&b.label.to_lowercase())
            .then(a.path.cmp(&b.path))
    });
    out
}

/// What to ask udisks.
#[derive(Debug, Clone)]
pub enum Op {
    /// Read the volumes again.
    List,
    /// Mount (if needed) and go there.
    Open(Drive),
    Unmount(Drive),
    /// Unmount every volume of the drive, lock its containers, then power it off or eject.
    Eject(Drive),
    /// Unlock a container with this passphrase, then mount what's inside and go there.
    Unlock(Drive, String),
}

fn options() -> HashMap<&'static str, Value<'static>> {
    // the user's own volumes: polkit may ask for the password (an internal disk), the
    // allow_active rules let removable ones through without asking
    HashMap::new()
}

fn objects(conn: &Connection) -> zbus::Result<Objects> {
    let reply = conn.call_method(
        Some(DEST),
        "/org/freedesktop/UDisks2",
        Some("org.freedesktop.DBus.ObjectManager"),
        "GetManagedObjects",
        &(),
    )?;
    let raw: HashMap<OwnedObjectPath, HashMap<String, Props>> = reply.body().deserialize()?;
    Ok(raw
        .into_iter()
        .map(|(p, i)| (p.to_string(), i.into_iter().collect()))
        .collect())
}

fn reason(e: &zbus::Error) -> String {
    match e {
        zbus::Error::MethodError(_, Some(m), _) => m.clone(),
        e => e.to_string(),
    }
}

fn call(
    conn: &Connection,
    path: &str,
    iface: &str,
    method: &str,
    body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
) -> Result<zbus::message::Message, String> {
    conn.call_method(Some(DEST), path, Some(iface), method, body)
        .map_err(|e| reason(&e))
}

fn mount(conn: &Connection, path: &str) -> Result<PathBuf, String> {
    match call(conn, path, FILESYSTEM, "Mount", &(options(),)) {
        Ok(r) => r
            .body()
            .deserialize::<String>()
            .map(PathBuf::from)
            .map_err(|e| e.to_string()),
        Err(e) => Err(e),
    }
}

fn unmount(conn: &Connection, d: &Drive) -> Result<(), String> {
    if d.mount_points.is_empty() {
        return Ok(());
    }
    call(conn, &d.path, FILESYSTEM, "Unmount", &(options(),)).map(|_| ())
}

fn op(conn: &Connection, op: Op) -> Result<Option<PathBuf>, String> {
    match op {
        Op::List => Ok(None),
        Op::Open(d) => match d.mount_point() {
            Some(m) => Ok(Some(m.clone())),
            None => mount(conn, &d.path).map(Some),
        },
        Op::Unmount(d) => unmount(conn, &d).map(|_| None),
        Op::Eject(d) => {
            let all = drives(&objects(conn).map_err(|e| reason(&e))?);
            let group: Vec<Drive> = all
                .into_iter()
                .filter(|x| !d.drive.is_empty() && x.drive == d.drive || x.path == d.path)
                .collect();
            for v in &group {
                unmount(conn, v)?;
            }
            for c in group.iter().filter_map(|v| v.container.clone()) {
                call(conn, &c, ENCRYPTED, "Lock", &(options(),))?;
            }
            if d.can_eject && !d.drive.is_empty() {
                let o = objects(conn).map_err(|e| reason(&e))?;
                let props = o.get(&d.drive).and_then(|i| i.get(DRIVE));
                let optical = props.is_some_and(|p| b(p, "Optical"));
                let power = props.is_some_and(|p| b(p, "CanPowerOff"));
                let method = if power && !optical { "PowerOff" } else { "Eject" };
                call(conn, &d.drive, DRIVE, method, &(options(),))?;
            }
            Ok(None)
        }
        Op::Unlock(d, pass) => {
            let r = call(conn, &d.path, ENCRYPTED, "Unlock", &(pass.as_str(), options()))?;
            let clear: OwnedObjectPath = r.body().deserialize().map_err(|e| e.to_string())?;
            mount(conn, clear.as_str()).map(Some)
        }
    }
}

/// What tests asked udisks for: they never touch a real drive.
#[cfg(test)]
pub static ASKED: std::sync::Mutex<Vec<Op>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
fn only_noted(o: &Op) -> bool {
    ASKED.lock().unwrap().push(o.clone());
    true
}

#[cfg(not(test))]
fn only_noted(_: &Op) -> bool {
    false
}

/// Runs `o` on a worker: the result comes back as [`Event::Drives`] (the new list) and, for an
/// open or unlock, [`Event::DriveOpened`].
pub fn run(o: Op) {
    if only_noted(&o) {
        return;
    }
    std::thread::Builder::new()
        .name("satchel-udisks".into())
        .spawn(move || {
            let conn = match Connection::system() {
                Ok(c) => c,
                Err(e) => {
                    tracing::debug!("udisks: no system bus: {e}");
                    return;
                }
            };
            let what = match &o {
                Op::List => None,
                Op::Open(d) | Op::Unlock(d, _) => Some(("open", d.label.clone())),
                Op::Unmount(d) => Some(("unmount", d.label.clone())),
                Op::Eject(d) => Some(("eject", d.label.clone())),
            };
            let opened = matches!(o, Op::Open(_) | Op::Unlock(..));
            let ejected = matches!(o, Op::Eject(_) | Op::Unmount(_));
            match op(&conn, o) {
                Ok(Some(p)) if opened => bus::send(Event::DriveOpened(p)),
                Ok(_) => {
                    if let (true, Some((_, label))) = (ejected, &what) {
                        bus::send(Event::Notice(format!("{label} can be unplugged now"), false));
                    }
                }
                Err(e) => {
                    if let Some((verb, label)) = what {
                        bus::send(Event::Notice(format!("{verb} {label}: {e}"), true));
                    }
                }
            }
            match objects(&conn) {
                Ok(o) => bus::send(Event::Drives(drives(&o))),
                Err(e) => tracing::debug!("udisks: {e}"),
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: impl Into<Value<'static>>) -> OwnedValue {
        OwnedValue::try_from(x.into()).unwrap()
    }

    fn ay(s: &str) -> OwnedValue {
        let mut b = s.as_bytes().to_vec();
        b.push(0);
        v(b)
    }

    fn props(kv: Vec<(&str, OwnedValue)>) -> Props {
        kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
    }

    #[test]
    fn sticks_games_disks_and_locked_containers_show_the_system_does_not() {
        let mut o = Objects::new();
        let path = |p: &str| {
            OwnedValue::try_from(Value::from(
                zbus::zvariant::ObjectPath::try_from(p.to_string()).unwrap(),
            ))
            .unwrap()
        };
        o.insert(
            "/d/usb".into(),
            BTreeMap::from([(
                DRIVE.into(),
                props(vec![("ConnectionBus", v("usb")), ("CanPowerOff", v(true))]),
            )]),
        );
        o.insert(
            "/d/nvme".into(),
            BTreeMap::from([(DRIVE.into(), props(vec![("ConnectionBus", v(""))]))]),
        );
        let fs = |mount: Option<&str>| {
            let mps: Vec<Vec<u8>> = mount
                .map(|m| {
                    let mut b = m.as_bytes().to_vec();
                    b.push(0);
                    vec![b]
                })
                .unwrap_or_default();
            props(vec![("MountPoints", v(mps))])
        };
        let block = |drive: &str, label: &str, system: bool| {
            props(vec![
                ("Drive", path(drive)),
                ("IdLabel", v(label.to_string())),
                ("IdUsage", v("filesystem")),
                ("IdType", v("ext4")),
                ("HintSystem", v(system)),
                ("Size", v(29u64 << 30)),
            ])
        };
        o.insert(
            "/b/sdc1".into(),
            BTreeMap::from([
                (BLOCK.into(), block("/d/usb", "SANDISK", false)),
                (FILESYSTEM.into(), fs(None)),
            ]),
        );
        o.insert(
            "/b/root".into(),
            BTreeMap::from([
                (BLOCK.into(), block("/d/nvme", "nixos", true)),
                (FILESYSTEM.into(), fs(Some("/"))),
            ]),
        );
        o.insert(
            "/b/games".into(),
            BTreeMap::from([
                (BLOCK.into(), block("/d/nvme", "games", true)),
                (FILESYSTEM.into(), fs(Some("/mnt/games"))),
            ]),
        );
        let mut luks = block("/d/usb", "backup", false);
        luks.insert("IdType".into(), v("crypto_LUKS"));
        luks.insert("IdUsage".into(), v("crypto"));
        o.insert(
            "/b/sdc2".into(),
            BTreeMap::from([(BLOCK.into(), luks), (ENCRYPTED.into(), props(vec![]))]),
        );
        let _ = ay;
        let d = drives(&o);
        let labels: Vec<_> = d
            .iter()
            .map(|d| (d.label.as_str(), d.locked, d.removable))
            .collect();
        assert_eq!(
            labels,
            [
                ("backup", true, true),
                ("games", false, false),
                ("SANDISK", false, true)
            ]
        );
        assert_eq!(d[1].mount_point(), Some(&PathBuf::from("/mnt/games")));
        assert!(d[2].can_eject);
    }

    #[test]
    fn system_mounts_are_known() {
        for p in ["/", "/boot", "/nix/store", "/home"] {
            assert!(is_system_mount(std::path::Path::new(p)), "{p}");
        }
        for p in ["/mnt/games", "/run/media/me/STICK", "/homes"] {
            assert!(!is_system_mount(std::path::Path::new(p)), "{p}");
        }
    }
}
