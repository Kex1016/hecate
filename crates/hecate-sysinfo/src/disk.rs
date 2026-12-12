//! Disks (`/proc/diskstats`) and mounted file systems (`/proc/self/mounts` + `statvfs`).

use std::ffi::CString;

use serde::{Deserialize, Serialize};

use crate::fs::{Roots, list, read};

/// The counters of one block device.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Counters {
    pub name: String,
    /// Bytes.
    pub read: u64,
    pub written: u64,
    /// Milliseconds the device had work queued.
    pub busy_ms: u64,
    pub in_flight: u64,
}

/// `/proc/diskstats`. A sector is 512 bytes there whatever the device says.
pub fn parse_diskstats(text: &str) -> Vec<Counters> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 14 {
                return None;
            }
            let n = |i: usize| f[i].parse::<u64>().unwrap_or(0);
            Some(Counters {
                name: f[2].to_owned(),
                read: n(5) * 512,
                written: n(9) * 512,
                in_flight: n(11),
                busy_ms: n(12),
            })
        })
        .collect()
}

/// Whether a block device is a disk worth a row: whole devices, not loop, ram or zram ones.
pub(crate) fn wanted(name: &str) -> bool {
    !["loop", "ram", "zram", "fd"].iter().any(|p| name.starts_with(p))
}

/// The whole block devices (the ones `/sys/block` lists, partitions are not there).
pub(crate) fn block_devices(roots: &Roots) -> Vec<String> {
    list(roots.sys.join("block"))
        .into_iter()
        .filter(|n| wanted(n))
        .collect()
}

pub(crate) fn read_stats(roots: &Roots) -> Vec<Counters> {
    let whole = block_devices(roots);
    parse_diskstats(&read(roots.proc.join("diskstats")).unwrap_or_default())
        .into_iter()
        .filter(|c| whole.contains(&c.name))
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DiskIo {
    pub name: String,
    pub read_bps: f64,
    pub write_bps: f64,
    pub read_total: u64,
    pub write_total: u64,
    /// 0..1, the share of the interval the device had work.
    pub busy: f32,
    pub in_flight: u64,
}

/// A mounted file system on a real disk.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Mount {
    pub source: String,
    pub fstype: String,
    pub path: String,
    /// KiB, as `df -k` shows them.
    pub total: u64,
    pub used: u64,
    pub avail: u64,
}

impl Mount {
    /// What `df` shows as Use%: used out of what the user can fill, 0..1.
    pub fn fraction(&self) -> f32 {
        self.used as f32 / (self.used + self.avail).max(1) as f32
    }
}

/// Unescapes the octal sequences `/proc/mounts` uses (`\040` is a space).
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            let v = (b[i + 1] - b'0') as u32 * 64 + (b[i + 2] - b'0') as u32 * 8 + (b[i + 3] - b'0') as u32;
            out.push(v as u8);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `(source, fstype, mount point)` of the mounts that are real disks: a device under `/dev`, not
/// a loop device, not a file system that only looks like one, not the boot partition. One per
/// device (the shortest mount point: a btrfs subvolume mounted five times is one disk), `/` first.
pub fn parse_mounts(text: &str) -> Vec<(String, String, String)> {
    const SKIP: [&str; 7] = [
        "squashfs", "iso9660", "overlay", "tmpfs", "devtmpfs", "efivarfs", "ramfs",
    ];
    let mut by_source: Vec<(String, String, String)> = Vec::new();
    for line in text.lines() {
        let mut f = line.split_whitespace();
        let (Some(source), Some(mount), Some(fstype)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        let mount = unescape(mount);
        if !source.starts_with("/dev/") || source.starts_with("/dev/loop") || SKIP.contains(&fstype) {
            continue;
        }
        if mount == "/boot" || mount.starts_with("/boot/") || mount == "/efi" {
            continue;
        }
        match by_source.iter_mut().find(|(s, _, _)| s == source) {
            Some((_, _, prev)) if prev.len() <= mount.len() => {}
            Some(e) => *e = (source.to_owned(), fstype.to_owned(), mount),
            None => by_source.push((source.to_owned(), fstype.to_owned(), mount)),
        }
    }
    by_source.sort_by(|a, b| match (a.2 == "/", b.2 == "/") {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.2.cmp(&b.2),
    });
    by_source
}

// the field types differ between libcs
#[allow(clippy::unnecessary_cast)]
fn statvfs(path: &str) -> Option<(u64, u64, u64)> {
    let c = CString::new(path).ok()?;
    let mut s = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: `c` is a NUL-terminated path and `s` is a buffer of the right type.
    if unsafe { libc::statvfs(c.as_ptr(), s.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: statvfs returned 0, so it filled the struct.
    let s = unsafe { s.assume_init() };
    let unit = s.f_frsize as u64;
    let kib = |blocks: u64| blocks * unit / 1024;
    Some((
        kib(s.f_blocks as u64),
        kib((s.f_blocks as u64).saturating_sub(s.f_bfree as u64)),
        kib(s.f_bavail as u64),
    ))
}

/// The real disks with their usage.
pub(crate) fn mounts(roots: &Roots) -> Vec<Mount> {
    let text = read(roots.proc.join("self/mounts")).unwrap_or_default();
    parse_mounts(&text)
        .into_iter()
        .filter_map(|(source, fstype, path)| {
            let (total, used, avail) = statvfs(&path)?;
            (total > 0).then_some(Mount {
                source,
                fstype,
                path,
                total,
                used,
                avail,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diskstats() {
        let t = "   8       0 sda 100 0 2000 50 200 0 4000 80 3 120 130 0 0 0 0\n   8       1 sda1 1 0 8 0 0 0 0 0 0 0 0 0 0 0 0\n";
        let d = parse_diskstats(t);
        assert_eq!(d[0].name, "sda");
        assert_eq!((d[0].read, d[0].written), (2000 * 512, 4000 * 512));
        assert_eq!((d[0].in_flight, d[0].busy_ms), (3, 120));
    }

    #[test]
    fn real_disks_only_one_per_device_root_first() {
        let t = "\
sysfs /sys sysfs rw 0 0
/dev/nvme0n1p2 /nix btrfs rw 0 0
/dev/nvme0n1p2 / btrfs rw 0 0
/dev/nvme0n1p2 /home btrfs rw 0 0
/dev/nvme0n1p1 /boot vfat rw 0 0
/dev/loop3 /snap/x squashfs ro 0 0
/dev/sdb1 /run/media/me/My\\040Stick exfat rw 0 0
tmpfs /tmp tmpfs rw 0 0
/dev/sr0 /run/media/me/disc iso9660 ro 0 0
";
        let m = parse_mounts(t);
        let got: Vec<(&str, &str)> = m.iter().map(|(s, _, p)| (s.as_str(), p.as_str())).collect();
        assert_eq!(
            got,
            vec![("/dev/nvme0n1p2", "/"), ("/dev/sdb1", "/run/media/me/My Stick"),]
        );
    }

    #[test]
    fn statvfs_of_root_works() {
        let (total, used, avail) = statvfs("/").unwrap();
        assert!(total > 0 && used <= total && avail <= total);
    }

    #[test]
    fn fraction_is_used_over_what_can_be_filled() {
        let m = Mount {
            total: 100,
            used: 50,
            avail: 25,
            ..Default::default()
        };
        assert!((m.fraction() - 50. / 75.).abs() < 1e-6);
    }
}
