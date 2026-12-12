//! What udisks says, as the volumes the shell shows: no D-Bus calls here, only the managed
//! objects udisks hands out, so the rules (what counts as removable, what a LUKS container
//! looks like locked and unlocked) can be tested on plain data.

use std::collections::BTreeMap;

use zbus::zvariant::Value;

use crate::services::value::{Props, PropsExt};

pub const BLOCK: &str = "org.freedesktop.UDisks2.Block";
pub const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
pub const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
pub const ENCRYPTED: &str = "org.freedesktop.UDisks2.Encrypted";

/// Every object udisks has: path, then interface, then its properties.
pub type Objects = BTreeMap<String, BTreeMap<String, Props>>;

/// What the volume is on, for the icon.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Medium {
    /// An external disk on some other bus, or one we can't tell.
    #[default]
    Disk,
    Usb,
    /// An SD or similar card.
    Card,
    Optical,
}

/// One volume: a filesystem to mount, or a LUKS container waiting for its passphrase.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Device {
    /// The udisks object path, this volume's id in commands.
    pub path: String,
    /// `/dev/sdc1`.
    pub node: String,
    pub label: String,
    pub uuid: String,
    pub fs_type: String,
    pub size: u64,
    /// The drive's object path (`/` for none).
    pub drive: String,
    pub medium: Medium,
    pub mount_points: Vec<String>,
    /// A locked LUKS container: unlock it, then its filesystem shows up as a volume.
    pub locked: bool,
    /// For the filesystem inside an unlocked container: the container's object path.
    pub container: Option<String>,
    pub read_only: bool,
    /// The drive can be told to eject or power off once the volumes are unmounted.
    pub can_eject: bool,
    /// A mount, unmount, unlock or eject this service started is running.
    pub busy: bool,
}

impl Device {
    pub fn is_mounted(&self) -> bool {
        !self.mount_points.is_empty()
    }

    pub fn mount_point(&self) -> Option<&str> {
        self.mount_points.first().map(String::as_str)
    }

    /// A filesystem that isn't mounted.
    pub fn can_mount(&self) -> bool {
        !self.locked && !self.fs_type.is_empty() && !self.is_mounted()
    }
}

fn prop<'a>(objects: &'a Objects, path: &str, iface: &str) -> Option<&'a Props> {
    objects.get(path)?.get(iface)
}

/// A byte string property (`ay`, NUL-terminated by convention) as text.
pub fn byte_string(v: &Value<'_>) -> Option<String> {
    let Value::Array(a) = v else { return None };
    let bytes: Vec<u8> = a
        .iter()
        .map(|b| match b {
            Value::U8(b) => Some(*b),
            _ => None,
        })
        .collect::<Option<_>>()?;
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

/// `MountPoints` (`aay`).
pub fn mount_points(props: &Props) -> Vec<String> {
    let Some(v) = props.get("MountPoints") else {
        return Vec::new();
    };
    let Value::Array(a) = &**v else { return Vec::new() };
    a.iter()
        .filter_map(byte_string)
        .filter(|s| !s.is_empty())
        .collect()
}

fn byte_prop(props: &Props, key: &str) -> String {
    props.get(key).and_then(|v| byte_string(v)).unwrap_or_default()
}

fn none_path(p: Option<String>) -> Option<String> {
    p.filter(|p| !p.is_empty() && p != "/")
}

/// Whether a drive counts as removable: sticks, cards, discs and external disks (USB or
/// FireWire, which udisks doesn't call removable).
fn removable(drive: &Props) -> bool {
    drive.bool("Removable").unwrap_or(false)
        || drive.bool("MediaRemovable").unwrap_or(false)
        || drive.bool("Optical").unwrap_or(false)
        || matches!(
            drive.str("ConnectionBus").as_deref(),
            Some("usb" | "ieee1394" | "sdio")
        )
}

fn medium(drive: &Props) -> Medium {
    if drive.bool("Optical").unwrap_or(false) {
        return Medium::Optical;
    }
    let bus = drive.str("ConnectionBus").unwrap_or_default();
    let flash = drive
        .strs("MediaCompatibility")
        .iter()
        .any(|c| c.starts_with("flash_"));
    if bus == "sdio" || flash {
        Medium::Card
    } else if bus == "usb" {
        Medium::Usb
    } else {
        Medium::Disk
    }
}

/// The removable volumes: a filesystem on a removable drive, and a locked LUKS container on
/// one. A container that is unlocked is left out, its filesystem stands for it. Sorted by
/// device node.
pub fn volumes(objects: &Objects) -> Vec<Device> {
    let mut out = Vec::new();
    for (path, ifaces) in objects {
        let Some(block) = ifaces.get(BLOCK) else { continue };
        if block.bool("HintIgnore").unwrap_or(false) {
            continue;
        }
        let backing = none_path(block.str("CryptoBackingDevice"));
        let drive_path = none_path(block.str("Drive")).or_else(|| {
            let b = backing.as_deref()?;
            none_path(prop(objects, b, BLOCK)?.str("Drive"))
        });
        let Some(drive_path) = drive_path else { continue };
        let Some(drive) = prop(objects, &drive_path, DRIVE) else {
            continue;
        };
        if !removable(drive) {
            continue;
        }
        let fs = ifaces.get(FILESYSTEM);
        let is_luks = ifaces.contains_key(ENCRYPTED) && block.str("IdType").as_deref() == Some("crypto_LUKS");
        let locked = if is_luks {
            // Unlocked when some block names this one as its backing device.
            let open = objects.iter().any(|(_, i)| {
                i.get(BLOCK)
                    .is_some_and(|b| none_path(b.str("CryptoBackingDevice")).as_deref() == Some(path))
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
        let label = {
            let l = block.str("IdLabel").unwrap_or_default();
            if !l.is_empty() {
                l
            } else {
                let name = block.str("HintName").unwrap_or_default();
                if !name.is_empty() {
                    name
                } else {
                    let drive_name = format!(
                        "{} {}",
                        drive.str("Vendor").unwrap_or_default().trim(),
                        drive.str("Model").unwrap_or_default().trim()
                    );
                    let drive_name = drive_name.trim().to_owned();
                    if drive_name.is_empty() {
                        human_size(block.i64("Size").unwrap_or(0).max(0) as u64)
                    } else {
                        drive_name
                    }
                }
            }
        };
        out.push(Device {
            path: path.clone(),
            node: {
                let n = byte_prop(block, "PreferredDevice");
                if n.is_empty() {
                    byte_prop(block, "Device")
                } else {
                    n
                }
            },
            label,
            uuid: block.str("IdUUID").unwrap_or_default(),
            fs_type: if locked {
                "crypto_LUKS".into()
            } else {
                block.str("IdType").unwrap_or_default()
            },
            size: block.i64("Size").unwrap_or(0).max(0) as u64,
            drive: drive_path.clone(),
            medium: medium(drive),
            mount_points: fs.map(mount_points).unwrap_or_default(),
            locked,
            container: backing,
            read_only: block.bool("ReadOnly").unwrap_or(false),
            can_eject: drive.bool("CanPowerOff").unwrap_or(false) || drive.bool("Ejectable").unwrap_or(false),
            busy: false,
        });
    }
    out.sort_by(|a, b| a.node.cmp(&b.node).then(a.path.cmp(&b.path)));
    out
}

/// What to do about a drive when its volumes are unmounted: optical drives eject (the tray
/// opens), anything that can power off does, the rest ejects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Release {
    Eject,
    PowerOff,
    /// Nothing to tell the drive: unmounting is all there is.
    None,
}

pub fn release(objects: &Objects, drive_path: &str) -> Release {
    let Some(d) = prop(objects, drive_path, DRIVE) else {
        return Release::None;
    };
    let ejectable = d.bool("Ejectable").unwrap_or(false);
    let power = d.bool("CanPowerOff").unwrap_or(false);
    if d.bool("Optical").unwrap_or(false) && ejectable {
        Release::Eject
    } else if power {
        Release::PowerOff
    } else if ejectable {
        Release::Eject
    } else {
        Release::None
    }
}

/// `7.3 GB`, decimal like the drive's box.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1000.0 && u < UNITS.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}
