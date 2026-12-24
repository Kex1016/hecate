//! A disk that is nearly full. Nothing announces it, so the mounted disks are asked every ten
//! minutes; each is said once, and again only after it has had room in between.

use std::collections::{BTreeMap, HashSet};
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use super::{Notice, Sources, tidy};
use crate::config::Config;
use crate::services::udisks::model::human_size;

const EVERY: Duration = Duration::from_secs(10 * 60);

/// Size and what is free for the user, in bytes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Space {
    pub free: u64,
    pub total: u64,
}

/// Less free than this is nearly full: a tenth, and on big disks 5 GiB.
pub fn threshold(total: u64) -> u64 {
    (total / 10).min(5 << 30)
}

/// The room on the filesystem at `path`. Can block on a sick disk: not for the UI's threads.
pub fn space(path: &Path) -> Option<Space> {
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut s = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the path ends in a NUL and `s` is a statvfs, filled when the call returns 0.
    let s = unsafe {
        if libc::statvfs(path.as_ptr(), s.as_mut_ptr()) != 0 {
            return None;
        }
        s.assume_init()
    };
    #[allow(clippy::unnecessary_cast)] // the fields are narrower on some targets
    Some(Space {
        free: (s.f_bavail as u64).saturating_mul(s.f_frsize as u64),
        total: (s.f_blocks as u64).saturating_mul(s.f_frsize as u64),
    })
}

/// mountinfo writes spaces and such as `\040`.
fn unescape(field: &str) -> String {
    let mut out = Vec::with_capacity(field.len());
    let mut rest = field.as_bytes();
    while let Some((&b, after)) = rest.split_first() {
        if b == b'\\'
            && let Some(code) = after.get(..3)
            && let Ok(code) = u8::from_str_radix(&String::from_utf8_lossy(code), 8)
        {
            out.push(code);
            rest = &after[3..];
        } else {
            out.push(b);
            rest = after;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Where the disks that can fill up are mounted, one place for each: local, writable, and not a
/// stick someone plugged in (the devices list shows those).
pub fn volumes(mountinfo: &str) -> Vec<PathBuf> {
    const KINDS: [&str; 10] = [
        "bcachefs", "btrfs", "exfat", "ext2", "ext3", "ext4", "f2fs", "ntfs3", "vfat", "xfs",
    ];
    // by device, the shortest place it is mounted at
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    for line in mountinfo.lines() {
        let Some((mount, filesystem)) = line.split_once(" - ") else {
            continue;
        };
        let mount: Vec<&str> = mount.split(' ').collect();
        let filesystem: Vec<&str> = filesystem.split(' ').collect();
        let (Some(at), Some(options)) = (mount.get(4), mount.get(5)) else {
            continue;
        };
        let [kind, source, super_options, ..] = filesystem[..] else {
            continue;
        };
        let read_only = |o: &str| o.split(',').any(|o| o == "ro");
        if read_only(options) || read_only(super_options) {
            continue;
        }
        let device = match kind {
            "zfs" => source.split('/').next().unwrap_or(source),
            // ntfs-3g and friends; portals and other FUSE things have no device
            "fuseblk" if source.starts_with("/dev/") => source,
            k if KINDS.contains(&k) => source,
            _ => continue,
        };
        let at = unescape(at);
        if Path::new(&at).starts_with("/run/media") || Path::new(&at).starts_with("/media") {
            continue;
        }
        let place = found.entry(device.to_owned()).or_insert_with(|| at.clone());
        if at.len() < place.len() {
            *place = at;
        }
    }
    let mut places: Vec<PathBuf> = found.into_values().map(PathBuf::from).collect();
    places.sort();
    places
}

/// The notices these readings ask for. `warned` holds what was already said.
pub fn check(warned: &mut HashSet<PathBuf>, readings: &[(PathBuf, Space)]) -> Vec<Notice> {
    warned.retain(|p| readings.iter().any(|(r, _)| r == p));
    let mut say = Vec::new();
    for (path, space) in readings {
        let line = threshold(space.total);
        if space.free >= line.saturating_mul(2) {
            warned.remove(path);
        } else if space.free < line && warned.insert(path.clone()) {
            let place = if path == Path::new("/") {
                "The system disk".to_owned()
            } else {
                tidy(&path.to_string_lossy())
            };
            say.push(Notice {
                app: "storage",
                icon: "drive-harddisk",
                summary: "disk nearly full".into(),
                body: format!(
                    "{place} has {} left of {}.",
                    human_size(space.free),
                    human_size(space.total)
                ),
                critical: false,
                actions: &[],
            });
        }
    }
    say
}

pub async fn run(mut config: watch::Receiver<Arc<Config>>, sources: &Sources) -> anyhow::Result<()> {
    let mut warned = HashSet::new();
    loop {
        let (mountinfo, space) = (sources.mountinfo.clone(), sources.space.clone());
        let readings = tokio::task::spawn_blocking(move || {
            let table = std::fs::read_to_string(mountinfo)?;
            Ok::<_, std::io::Error>(
                volumes(&table)
                    .into_iter()
                    .filter_map(|p| space(&p).map(|s| (p, s)))
                    .collect::<Vec<_>>(),
            )
        })
        .await??;
        for notice in check(&mut warned, &readings) {
            sources.notifier.send(&notice).await;
        }
        tokio::select! {
            _ = tokio::time::sleep(EVERY) => {}
            changed = config.changed() => changed?,
        }
    }
}
