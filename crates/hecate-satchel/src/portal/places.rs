//! The chooser's left column: home, the XDG folders, `/`, the bookmarks KDE's and GTK's
//! dialogs share, and the mounted drives and remotes (plan part 8: "XDG folders, GTK
//! bookmarks, mounted drives from part 5"). Places that aren't folders on disk (trash,
//! recent) are left out: an app can only be handed files.

use std::path::{Path, PathBuf};

use hecate_satchel::core::config::Dirs;
use hecate_satchel::core::places::{Extras, Place as Mark, PlaceKind, Places, Target};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub label: String,
    pub path: PathBuf,
    pub kind: PlaceKind,
}

/// Filesystems that are never drives a person mounted.
const PSEUDO: &[&str] = &[
    "proc",
    "sysfs",
    "devtmpfs",
    "devpts",
    "tmpfs",
    "cgroup",
    "cgroup2",
    "securityfs",
    "pstore",
    "bpf",
    "debugfs",
    "tracefs",
    "configfs",
    "fusectl",
    "mqueue",
    "hugetlbfs",
    "autofs",
    "efivarfs",
    "binfmt_misc",
    "overlay",
    "nsfs",
    "ramfs",
    "rpc_pipefs",
    "squashfs",
];

/// `\040` and friends in mountinfo's paths.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 3 < b.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 4]).unwrap_or("x"), 8)
        {
            out.push(v);
            i += 4;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    use std::os::unix::ffi::OsStringExt;
    std::ffi::OsString::from_vec(out).to_string_lossy().into_owned()
}

/// Drives and remotes from `/proc/self/mountinfo`: mounts under `/run/media/<user>`,
/// `/media` and `/mnt` (udisks and by hand), and GVfs' FUSE folder under the runtime dir.
pub fn mounted(mountinfo: &str, user: &str, runtime: Option<&Path>) -> Extras {
    let mut extras = Extras::default();
    let media = format!("/run/media/{user}/");
    for line in mountinfo.lines() {
        let mut halves = line.splitn(2, " - ");
        let (Some(left), Some(right)) = (halves.next(), halves.next()) else {
            continue;
        };
        let Some(point) = left.split(' ').nth(4).map(unescape) else {
            continue;
        };
        let fstype = right.split(' ').next().unwrap_or("");
        if PSEUDO.contains(&fstype) {
            continue;
        }
        let under = |root: &str| point.starts_with(root) && point.len() > root.len();
        if !(under(&media) || under("/media/") || under("/mnt/")) {
            continue;
        }
        let label = Path::new(&point)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| point.clone());
        let remote = matches!(
            fstype,
            "nfs" | "nfs4" | "cifs" | "smb3" | "sshfs" | "fuse.sshfs" | "fuse.rclone" | "9p"
        );
        let place = Mark {
            label,
            target: Target::Path(PathBuf::from(&point)),
            kind: if remote {
                PlaceKind::Remote
            } else {
                PlaceKind::Drive
            },
            icon: None,
        };
        if remote {
            extras.remotes.push(place);
        } else {
            extras.drives.push(place);
        }
    }
    if let Some(gvfs) = runtime.map(|r| r.join("gvfs"))
        && let Ok(entries) = std::fs::read_dir(&gvfs)
    {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            // `sftp:host=universe,user=k` → `universe`
            let label = name
                .split(',')
                .find_map(|kv| kv.split_once("host=").map(|(_, h)| h.to_owned()))
                .unwrap_or(name.clone());
            extras.remotes.push(Mark {
                label,
                target: Target::Path(e.path()),
                kind: PlaceKind::Remote,
                icon: None,
            });
        }
    }
    extras
}

/// Everything the column lists, in order.
pub fn load(dirs: &Dirs) -> Vec<Place> {
    let places = Places::load(dirs);
    let user = std::env::var("USER").unwrap_or_default();
    let info = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let extras = mounted(&info, &user, dirs.runtime.as_deref());
    from_marks(places.goto(&extras, |p| p.is_dir()))
}

pub fn from_marks(marks: Vec<Mark>) -> Vec<Place> {
    marks
        .into_iter()
        .filter_map(|m| match m.target {
            Target::Path(path) => Some(Place {
                label: m.label.to_lowercase(),
                path,
                kind: m.kind,
            }),
            Target::Uri(_) => None,
        })
        .collect()
}

/// The place `dir` is in: the deepest one that holds it (home for `~/x`, a drive for
/// `/run/media/k/SANDISK/x`), for the column's mark.
pub fn containing(places: &[Place], dir: &Path) -> Option<usize> {
    places
        .iter()
        .enumerate()
        .filter(|(_, p)| dir.starts_with(&p.path))
        .max_by_key(|(_, p)| p.path.components().count())
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = "\
22 1 0:21 / /proc rw - proc proc rw
30 25 8:1 / / rw,relatime - ext4 /dev/sda1 rw
40 30 8:17 / /run/media/k/SANDISK rw,nosuid - vfat /dev/sdb1 rw
41 30 8:33 / /run/media/k/My\\040Disk rw - exfat /dev/sdc1 rw
42 30 0:50 / /mnt/universe rw - nfs4 universe:/srv rw
43 30 0:51 / /mnt rw - tmpfs tmpfs rw
44 30 8:49 / /media/games rw - btrfs /dev/sdd1 rw
45 30 0:52 / /run/media/other/X rw - vfat /dev/sde1 rw
";

    #[test]
    fn mounts() {
        let e = mounted(INFO, "k", None);
        let drives: Vec<&str> = e.drives.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(drives, ["SANDISK", "My Disk", "games"]);
        assert_eq!(e.remotes.len(), 1);
        assert_eq!(e.remotes[0].label, "universe");
        assert_eq!(e.remotes[0].kind, PlaceKind::Remote);
    }

    #[test]
    fn gvfs_and_containing() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("gvfs/sftp:host=universe,user=k")).unwrap();
        let e = mounted("", "k", Some(d.path()));
        assert_eq!(e.remotes[0].label, "universe");
        let places = vec![
            Place {
                label: "home".into(),
                path: "/home/k".into(),
                kind: PlaceKind::Home,
            },
            Place {
                label: "documents".into(),
                path: "/home/k/documents".into(),
                kind: PlaceKind::UserDir,
            },
            Place {
                label: "root".into(),
                path: "/".into(),
                kind: PlaceKind::Root,
            },
        ];
        assert_eq!(containing(&places, Path::new("/home/k/documents/tax")), Some(1));
        assert_eq!(containing(&places, Path::new("/home/k/x")), Some(0));
        assert_eq!(containing(&places, Path::new("/etc")), Some(2));
        let marks = vec![Mark {
            label: "Trash".into(),
            target: Target::Uri("trash:///".into()),
            kind: PlaceKind::Trash,
            icon: None,
        }];
        assert!(from_marks(marks).is_empty());
    }
}
