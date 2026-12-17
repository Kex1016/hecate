//! The mount table, read from `/proc/self/mountinfo` without touching any mount.
//!
//! Which mount a path is on is decided by its text (longest mount point that prefixes it), never
//! by `stat`: a stalled network mount hangs `stat` and `statfs` of its root (F0).

use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub point: PathBuf,
    pub fstype: String,
    /// What was mounted (`/dev/sdb1`, `server:/export`, `gvfsd-fuse`).
    pub source: OsString,
    pub major: u32,
    pub minor: u32,
    pub read_only: bool,
}

/// Filesystems that live on another machine.
const REMOTE: &[&str] = &[
    "nfs",
    "nfs4",
    "cifs",
    "smb3",
    "smbfs",
    "ncpfs",
    "afs",
    "ceph",
    "glusterfs",
    "davfs",
    "9p",
    "fuse.sshfs",
    "fuse.gvfsd-fuse",
    "fuse.rclone",
    "fuse.s3fs",
    "fuse.davfs2",
    "fuse.smbnetfs",
    "fuse.curlftpfs",
];

impl Mount {
    pub fn is_remote(&self) -> bool {
        REMOTE.contains(&self.fstype.as_str())
    }

    /// inotify doesn't see changes that don't go through this kernel: network filesystems and
    /// FUSE.
    pub fn needs_polling(&self) -> bool {
        self.is_remote() || self.fstype.starts_with("fuse")
    }

    /// A block device that can be unplugged: the disk says it's removable, or it hangs off USB
    /// (many USB SSDs say they aren't removable). Reads sysfs only, never the mount.
    pub fn is_removable(&self) -> bool {
        if self.major == 0 {
            return false;
        }
        let dev = PathBuf::from(format!("/sys/dev/block/{}:{}", self.major, self.minor));
        let Ok(real) = fs::canonicalize(&dev) else {
            return false;
        };
        if real
            .components()
            .any(|c| c.as_os_str().as_bytes().starts_with(b"usb"))
        {
            return true;
        }
        // A partition's `removable` is on its disk, one level up.
        [
            real.join("removable"),
            real.parent().map(|p| p.join("removable")).unwrap_or_default(),
        ]
        .iter()
        .any(|p| fs::read(p).is_ok_and(|b| b.first() == Some(&b'1')))
    }
}

#[derive(Debug, Clone, Default)]
pub struct Mounts {
    pub mounts: Vec<Mount>,
}

impl Mounts {
    /// This process's mount table now.
    pub fn current() -> Self {
        fs::read("/proc/self/mountinfo")
            .map(|b| Self::parse(&b))
            .unwrap_or_default()
    }

    pub fn parse(text: &[u8]) -> Self {
        let mounts = text.split(|&b| b == b'\n').filter_map(parse_line).collect();
        Self { mounts }
    }

    /// The mount `path` is on: the longest mount point that is a prefix of it. `path` should be
    /// absolute and without `..`; symlinks aren't resolved.
    pub fn mount_for(&self, path: &Path) -> Option<&Mount> {
        self.mounts
            .iter()
            .filter(|m| path.starts_with(&m.point))
            .max_by_key(|m| m.point.as_os_str().len())
    }

    /// Mount points at or below `path` (eject waits for tasks on all of them).
    pub fn below<'a>(&'a self, path: &'a Path) -> impl Iterator<Item = &'a Mount> + 'a {
        self.mounts.iter().filter(move |m| m.point.starts_with(path))
    }

    /// The same filesystem by the table alone.
    pub fn same_mount(&self, a: &Path, b: &Path) -> bool {
        match (self.mount_for(a), self.mount_for(b)) {
            (Some(x), Some(y)) => x.point == y.point,
            _ => false,
        }
    }
}

/// mountinfo escapes space, tab, newline and backslash as `\ooo`.
fn unescape(field: &[u8]) -> OsString {
    let mut out = Vec::with_capacity(field.len());
    let mut i = 0;
    while i < field.len() {
        if field[i] == b'\\'
            && i + 3 < field.len()
            && field[i + 1..i + 4].iter().all(|b| (b'0'..=b'7').contains(b))
        {
            let n = (field[i + 1] - b'0') as u32 * 64
                + (field[i + 2] - b'0') as u32 * 8
                + (field[i + 3] - b'0') as u32;
            out.push(n as u8);
            i += 4;
        } else {
            out.push(field[i]);
            i += 1;
        }
    }
    OsString::from_vec(out)
}

fn parse_line(line: &[u8]) -> Option<Mount> {
    let fields: Vec<&[u8]> = line.split(|&b| b == b' ').collect();
    // id parent major:minor root point options [optional...] - fstype source superoptions
    let sep = fields.iter().position(|f| *f == b"-")?;
    if sep < 6 || fields.len() < sep + 3 {
        return None;
    }
    let devno = std::str::from_utf8(fields[2]).ok()?;
    let (major, minor) = devno.split_once(':')?;
    let options = fields[5];
    let read_only = options.split(|&b| b == b',').any(|o| o == b"ro");
    Some(Mount {
        point: PathBuf::from(unescape(fields[4])),
        fstype: String::from_utf8_lossy(fields[sep + 1]).into_owned(),
        source: unescape(fields[sep + 2]),
        major: major.parse().ok()?,
        minor: minor.parse().ok()?,
        read_only,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &[u8] = b"\
22 1 0:21 / / rw,relatime shared:1 - btrfs /dev/nvme0n1p2 rw,ssd
40 22 0:35 / /home rw,relatime shared:20 - btrfs /dev/nvme0n1p2 rw
50 22 8:17 / /run/media/david/MY\\040STICK rw,nosuid - vfat /dev/sdb1 rw,uid=1000
51 22 0:50 / /run/user/1000/gvfs rw,nosuid,nodev - fuse.gvfsd-fuse gvfsd-fuse rw,user_id=1000
52 22 0:51 / /mnt/nas ro,relatime - nfs4 nas:/export ro
";

    #[test]
    fn parses_and_finds_the_longest_prefix() {
        let m = Mounts::parse(SAMPLE);
        assert_eq!(m.mounts.len(), 5);
        assert_eq!(
            m.mount_for(Path::new("/home/david/x")).unwrap().point,
            Path::new("/home")
        );
        assert_eq!(m.mount_for(Path::new("/etc")).unwrap().point, Path::new("/"));
        let stick = m.mount_for(Path::new("/run/media/david/MY STICK/a")).unwrap();
        assert_eq!(stick.fstype, "vfat");
        assert_eq!((stick.major, stick.minor), (8, 17));
        assert!(
            m.mount_for(Path::new("/run/user/1000/gvfs/sftp:host=a"))
                .unwrap()
                .is_remote()
        );
        let nas = m.mount_for(Path::new("/mnt/nas/x")).unwrap();
        assert!(nas.is_remote() && nas.read_only && nas.needs_polling());
        assert!(!m.same_mount(Path::new("/home/a"), Path::new("/tmp/b")));
        assert!(m.same_mount(Path::new("/etc/a"), Path::new("/tmp/b")));
        // "/homework" isn't under "/home"
        assert_eq!(m.mount_for(Path::new("/homework")).unwrap().point, Path::new("/"));
    }

    #[test]
    fn reads_this_process() {
        assert!(Mounts::current().mount_for(Path::new("/")).is_some());
    }
}
