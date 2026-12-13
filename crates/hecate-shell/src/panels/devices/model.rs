//! What the drives UI says, from the udisks service's devices and notices. Pure, so the words
//! and the rules (which notice is a toast, what a row offers) are tested without a window.

use crate::services::udisks::{Device, Holder, Medium, Notice, NoticeKind};

/// A toast: what the drives UI says about one notice.
#[derive(Debug, Clone, PartialEq)]
pub struct Toast {
    pub notice: u64,
    pub title: String,
    pub body: String,
    /// The device the actions are about, when they are.
    pub device: Option<String>,
    pub mount_point: Option<String>,
    pub tone: Tone,
    /// Offers "open" and "eject" (a fresh mount), or "show them" (a busy eject).
    pub actions: Actions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Actions {
    None,
    OpenEject,
    ShowThem,
}

/// What a notice is: a toast, the unlock dialog, or nothing worth saying.
#[derive(Debug, Clone, PartialEq)]
pub enum Said {
    Toast(Toast),
    Unlock {
        device: String,
        label: String,
    },
    /// An unlock that failed: the dialog for `device` says why.
    UnlockFailed {
        device: String,
        reason: String,
    },
    Nothing,
}

/// The words for one notice. `free` is the free space of the mounted volume, if it was read.
pub fn say(n: &Notice, devices: &[Device], free: Option<(u64, u64)>) -> Said {
    let find = |path: &str| devices.iter().find(|d| d.path == path);
    match &n.kind {
        NoticeKind::Mounted {
            device,
            label,
            mount_point,
        } => {
            let d = find(device);
            let mut parts = Vec::new();
            if let Some(d) = d {
                parts.push(format!("{} {}", size_text(d.size), d.fs_type));
            }
            if let Some((free, _)) = free {
                parts.push(format!("{} free", size_text(free)));
            }
            parts.push(mount_point.clone());
            Said::Toast(Toast {
                notice: n.id,
                title: format!("{label} mounted"),
                body: parts.join(" · "),
                device: Some(device.clone()),
                mount_point: Some(mount_point.clone()),
                tone: Tone::Done,
                actions: Actions::OpenEject,
            })
        }
        // The user did it, or it is on the way to an eject that says so itself.
        NoticeKind::Unmounted { .. } => Said::Nothing,
        NoticeKind::Ejected { label } => Said::Toast(Toast {
            notice: n.id,
            title: format!("{label} can be unplugged"),
            body: "written out and powered off".into(),
            device: None,
            mount_point: None,
            tone: Tone::Done,
            actions: Actions::None,
        }),
        NoticeKind::NeedsUnlock { device, label } => Said::Unlock {
            device: device.clone(),
            label: label.clone(),
        },
        NoticeKind::MountFailed { label, reason, .. } => Said::Toast(Toast {
            notice: n.id,
            title: format!("{label} wouldn't mount"),
            body: reason.clone(),
            device: None,
            mount_point: None,
            tone: Tone::Failed,
            actions: Actions::None,
        }),
        NoticeKind::UnlockFailed { device, reason, .. } => Said::UnlockFailed {
            device: device.clone(),
            reason: reason.clone(),
        },
        NoticeKind::EjectFailed {
            device,
            label,
            holders,
            reason,
        } => Said::Toast(Toast {
            notice: n.id,
            title: format!("{label} is busy"),
            body: if holders.is_empty() {
                reason.clone()
            } else {
                format!(
                    "{} still {} files open there",
                    if holders.len() == 1 {
                        "1 program".to_owned()
                    } else {
                        format!("{} programs", holders.len())
                    },
                    if holders.len() == 1 { "has" } else { "have" }
                )
            },
            device: Some(device.clone()),
            mount_point: None,
            tone: Tone::Failed,
            actions: Actions::ShowThem,
        }),
        NoticeKind::RememberFailed { label, reason } => Said::Toast(Toast {
            notice: n.id,
            title: format!("{label} is open, but the keyring wouldn't keep the passphrase"),
            body: reason.clone(),
            device: None,
            mount_point: None,
            tone: Tone::Failed,
            actions: Actions::None,
        }),
    }
}

/// "29 GiB", "412 MiB".
pub fn size_text(bytes: u64) -> String {
    const GIB: f64 = 1024. * 1024. * 1024.;
    let b = bytes as f64;
    if b >= 1024. * GIB {
        format!("{:.1} TiB", b / (1024. * GIB))
    } else if b >= GIB {
        format!("{} GiB", (b / GIB).round() as u64)
    } else if b >= 1024. * 1024. {
        format!("{} MiB", (b / (1024. * 1024.)).round() as u64)
    } else {
        format!("{} KiB", (b / 1024.).round() as u64)
    }
}

/// `(free, total)` bytes of the file system mounted at `path`.
pub fn free_space(path: &str) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(std::path::Path::new(path).as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs writes only into the struct it is given; `c` is a valid C string.
    let st = unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(c.as_ptr(), &mut st) == 0).then_some(st)?
    };
    let unit = st.f_frsize as u64;
    Some((st.f_bavail as u64 * unit, st.f_blocks as u64 * unit))
}

pub fn medium_word(m: Medium) -> &'static str {
    match m {
        Medium::Usb => "usb",
        Medium::Card => "card",
        Medium::Optical => "disc",
        Medium::Disk => "disk",
    }
}

/// What a row can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Open,
    Mount,
    Unmount,
    Eject,
    Unlock,
}

/// The row's main action (Enter): open a mounted volume, mount an unmounted one, unlock a
/// locked one. `None` while the service is working on it.
pub fn primary(d: &Device) -> Option<Action> {
    if d.busy {
        None
    } else if d.locked {
        Some(Action::Unlock)
    } else if d.is_mounted() {
        Some(Action::Open)
    } else if d.can_mount() {
        Some(Action::Mount)
    } else {
        None
    }
}

/// Whether eject is offered: a mounted volume, or a drive that can be told to eject.
pub fn can_eject(d: &Device) -> bool {
    !d.busy && !d.locked && (d.is_mounted() || d.can_eject)
}

/// The second line of a row: `usb · exfat · 24 of 29 GiB free`.
pub fn detail_line(d: &Device, free: Option<(u64, u64)>) -> String {
    let mut parts = vec![medium_word(d.medium).to_owned()];
    if d.locked {
        parts.push("luks".into());
        parts.push("locked".into());
        return parts.join(" · ");
    }
    if !d.fs_type.is_empty() {
        parts.push(if d.container.is_some() {
            format!("{} on luks", d.fs_type)
        } else {
            d.fs_type.clone()
        });
    }
    match free {
        Some((free, total)) if d.is_mounted() => {
            parts.push(format!("{} of {} free", size_text(free), size_text(total)));
        }
        _ if d.size > 0 => parts.push(size_text(d.size)),
        _ => {}
    }
    if d.read_only {
        parts.push("read-only".into());
    }
    if !d.is_mounted() && !d.locked {
        parts.push("not mounted".into());
    }
    parts.join(" · ")
}

/// "kitty (pid 4412)".
pub fn holder_line(h: &Holder) -> String {
    format!("{} (pid {})", h.name, h.pid)
}

/// `mounts.never` after adding or removing `uuid`; the list keeps what it had, in order, with
/// every entry in lower case.
pub fn never_with(list: &[String], uuid: &str, on: bool) -> Vec<String> {
    let uuid = uuid.trim().to_lowercase();
    let mut out: Vec<String> = list
        .iter()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    out.retain(|s| *s != uuid);
    if on && !uuid.is_empty() {
        out.push(uuid);
    }
    out
}

/// The volumes to list, mounted first, then the rest, each by name.
pub fn listed(devices: &[Device]) -> Vec<&Device> {
    let mut v: Vec<&Device> = devices.iter().collect();
    v.sort_by(|a, b| {
        b.is_mounted()
            .cmp(&a.is_mounted())
            .then(a.label.to_lowercase().cmp(&b.label.to_lowercase()))
            .then(a.path.cmp(&b.path))
    });
    v
}
