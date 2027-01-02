//! What the helper does to files, done so a path can't be steered (X1's gate): every folder is
//! opened with `openat2(RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS)` from `/`, so a symlink
//! anywhere in it (one swapped in after Satchel looked) is refused, never followed; the entry
//! itself is reached with `*at` calls that don't follow it either. A tree is removed through
//! the folder descriptors it is walked with, and never past a mount point.
//!
//! Nix-managed paths are refused with the reason, the way Scribe points them out: the store,
//! and what NixOS writes into `/etc` (links into `/etc/static` or the store, the copied files
//! listed in `/etc/.clean`). `/etc/cakeos` is allowed.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, RenameFlags, ResolveFlags};

/// Why a call is refused before anything is touched.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Managed(String),
}

/// Why it failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Refused(#[from] Refused),
    #[error("{what}: {err}{}", note(err))]
    Io { what: String, err: io::Error },
}

/// A link where a folder was expected is the steering this module refuses: say so.
fn note(err: &io::Error) -> &'static str {
    match err.raw_os_error() {
        Some(libc::ELOOP) => " (a symlink is in the way: refused, not followed)",
        _ => "",
    }
}

impl Error {
    fn io(what: impl AsRef<Path>, err: impl Into<io::Error>) -> Error {
        Error::Io {
            what: what.as_ref().display().to_string(),
            err: err.into(),
        }
    }

    pub fn os_error(&self) -> Option<i32> {
        match self {
            Error::Io { err, .. } => err.raw_os_error(),
            Error::Refused(_) => None,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// A folder given as bytes: absolute, with no `.`, `..` or empty parts.
pub fn folder(bytes: &[u8]) -> std::result::Result<PathBuf, Refused> {
    if bytes.contains(&0) {
        return Err(Refused::Invalid("a path with a NUL in it".into()));
    }
    let p = PathBuf::from(OsStr::from_bytes(bytes));
    if !p.is_absolute() {
        return Err(Refused::Invalid(format!(
            "{} is not an absolute path",
            p.display()
        )));
    }
    if p.components()
        .any(|c| !matches!(c, Component::RootDir | Component::Normal(_)))
        || bytes.windows(2).any(|w| w == b"//")
        || bytes
            .split(|b| *b == b'/')
            .any(|part| part == b"." || part == b"..")
    {
        return Err(Refused::Invalid(format!("{} is not a plain path", p.display())));
    }
    Ok(p)
}

/// One name in a folder: not empty, `.` or `..`, no `/` or NUL.
pub fn name(bytes: &[u8]) -> std::result::Result<OsString, Refused> {
    if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.contains(&b'/') || bytes.contains(&0) {
        return Err(Refused::Invalid(format!(
            "{:?} is not a file name",
            String::from_utf8_lossy(bytes)
        )));
    }
    Ok(OsStr::from_bytes(bytes).to_os_string())
}

/// What the managed check needs from the disk, so it can be tested without one.
pub trait Disk {
    /// The target of `p` if it is a symlink.
    fn link(&self, p: &Path) -> Option<PathBuf>;
    /// `/etc/.clean`: the files NixOS copied into `/etc` (relative to it), one per line.
    fn etc_clean(&self) -> Vec<String>;
}

/// The real disk.
pub struct Real;

impl Disk for Real {
    fn link(&self, p: &Path) -> Option<PathBuf> {
        std::fs::read_link(p).ok()
    }

    fn etc_clean(&self) -> Vec<String> {
        std::fs::read_to_string("/etc/.clean")
            .map(|t| t.lines().map(str::to_owned).filter(|l| !l.is_empty()).collect())
            .unwrap_or_default()
    }
}

fn under(p: &Path, root: &str) -> bool {
    p.starts_with(root)
}

/// Whether `p` (folder and name together) is Nix's or the kernel's, and why.
pub fn managed(p: &Path, disk: &dyn Disk) -> Option<String> {
    if under(p, "/nix") {
        return Some(format!(
            "{} is in the Nix store: change the configuration, not the store",
            p.display()
        ));
    }
    for root in ["/proc", "/sys", "/dev"] {
        if under(p, root) {
            return Some(format!("{} is the kernel's, not a file to change", p.display()));
        }
    }
    if p == Path::new("/") || p == Path::new("/etc") {
        return Some(format!("{} itself can't be changed here", p.display()));
    }
    if under(p, "/etc/cakeos") {
        return None;
    }
    let generated = |what: &Path| {
        Some(format!(
            "NixOS writes {} from the configuration: change it there",
            what.display()
        ))
    };
    if under(p, "/etc/static") {
        return generated(p);
    }
    // the entry, and each folder above it, may be a link NixOS made
    let system_dirs = ["/etc", "/bin", "/usr", "/run", "/boot", "/lib", "/lib64", "/sbin"];
    if system_dirs.iter().any(|d| under(p, d)) {
        for a in p.ancestors().take_while(|a| a.as_os_str().len() > 1) {
            if let Some(t) = disk.link(a)
                && (t.starts_with("/nix/store") || t.starts_with("/etc/static"))
            {
                return generated(a);
            }
        }
    }
    if let Ok(rel) = p.strip_prefix("/etc") {
        let clean = disk.etc_clean();
        if clean.iter().any(|c| {
            let c = Path::new(c.trim_start_matches("./"));
            rel == c || rel.starts_with(c)
        }) {
            return generated(p);
        }
    }
    None
}

fn check(dir: &Path, name: &OsStr, disk: &dyn Disk) -> std::result::Result<PathBuf, Refused> {
    let full = dir.join(name);
    match managed(&full, disk) {
        Some(why) => Err(Refused::Managed(why)),
        None => Ok(full),
    }
}

/// Opens a folder, refusing a link anywhere on the way.
pub fn open_dir(dir: &Path) -> Result<OwnedFd> {
    rustix::fs::openat2(
        CWD,
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS,
    )
    .map_err(|e| Error::io(dir, e))
}

/// Keeps the start of `name`, which may already be as long as a name can be.
fn temp_name(name: &OsStr) -> OsString {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let mut t = OsString::from(".");
    let name = name.as_bytes();
    // not inside a character: FAT takes UTF-8 only
    let mut end = name.len().min(200);
    while end < name.len() && end > 196 && name[end] & 0xc0 == 0x80 {
        end -= 1;
    }
    t.push(OsStr::from_bytes(&name[..end]));
    t.push(format!(
        ".satchel-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    t
}

/// Copies the file behind `source` (opened by the caller, with the caller's own rights) to
/// `dir/name`: written to a temporary name first, then renamed over (or next to, unless
/// `replace`). The mode is the source's permission bits without setuid, setgid or sticky; the
/// owner is root, as with any file root makes. Returns the bytes written.
pub fn copy(dir: &Path, name: &OsStr, source: OwnedFd, replace: bool, disk: &dyn Disk) -> Result<u64> {
    let full = check(dir, name, disk)?;
    let st = rustix::fs::fstat(&source).map_err(|e| Error::io(&full, e))?;
    if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile {
        return Err(Refused::Invalid("only a regular file can be copied as root".into()).into());
    }
    let d = open_dir(dir)?;
    if replace
        && let Ok(old) = rustix::fs::statat(&d, name, AtFlags::SYMLINK_NOFOLLOW)
        && FileType::from_raw_mode(old.st_mode) == FileType::Directory
    {
        return Err(Error::io(&full, io::Error::from_raw_os_error(libc::EISDIR)));
    }
    let tmp = temp_name(name);
    let fd = rustix::fs::openat(
        &d,
        tmp.as_os_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )
    .map_err(|e| Error::io(&full, e))?;
    let written = (|| -> io::Result<u64> {
        let mut from = File::from(source);
        let mut to = File::from(fd);
        let n = io::copy(&mut from, &mut to)?;
        rustix::fs::fchmod(&to, Mode::from_raw_mode(st.st_mode & 0o777))?;
        to.sync_all()?;
        Ok(n)
    })();
    let done = written.and_then(|n| {
        let flags = if replace {
            RenameFlags::empty()
        } else {
            RenameFlags::NOREPLACE
        };
        rustix::fs::renameat_with(&d, tmp.as_os_str(), &d, name, flags)?;
        Ok(n)
    });
    if done.is_err() {
        let _ = rustix::fs::unlinkat(&d, tmp.as_os_str(), AtFlags::empty());
    }
    done.map_err(|e| Error::io(&full, e))
}

/// Makes the folder `dir/name`.
pub fn mkdir(dir: &Path, name: &OsStr, mode: u32, disk: &dyn Disk) -> Result<()> {
    let full = check(dir, name, disk)?;
    let d = open_dir(dir)?;
    rustix::fs::mkdirat(&d, name, Mode::from_raw_mode(mode & 0o777)).map_err(|e| Error::io(&full, e))
}

/// Renames `from_dir/from` to `to_dir/to` (one file system: across two it fails with EXDEV and
/// the caller copies instead). The entry itself is renamed, a link as a link.
pub fn rename(
    from_dir: &Path,
    from: &OsStr,
    to_dir: &Path,
    to: &OsStr,
    replace: bool,
    disk: &dyn Disk,
) -> Result<()> {
    let a = check(from_dir, from, disk)?;
    check(to_dir, to, disk)?;
    let fd = open_dir(from_dir)?;
    let td = open_dir(to_dir)?;
    let flags = if replace {
        RenameFlags::empty()
    } else {
        RenameFlags::NOREPLACE
    };
    rustix::fs::renameat_with(&fd, from, &td, to, flags).map_err(|e| Error::io(&a, e))
}

/// Removes `dir/name`, a folder with everything in it. Links are removed, never followed; a
/// folder on another file system (a mount point) is refused. Returns how many entries went.
pub fn remove(dir: &Path, name: &OsStr, disk: &dyn Disk) -> Result<u64> {
    let full = check(dir, name, disk)?;
    let d = open_dir(dir)?;
    let st = rustix::fs::fstat(&d).map_err(|e| Error::io(dir, e))?;
    remove_at(d.as_fd(), name, st.st_dev, &full)
}

fn remove_at(dir: BorrowedFd<'_>, name: &OsStr, dev: u64, path: &Path) -> Result<u64> {
    let st = rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|e| Error::io(path, e))?;
    if FileType::from_raw_mode(st.st_mode) != FileType::Directory {
        rustix::fs::unlinkat(dir, name, AtFlags::empty()).map_err(|e| Error::io(path, e))?;
        return Ok(1);
    }
    if st.st_dev != dev {
        return Err(Error::io(path, io::Error::from_raw_os_error(libc::EXDEV)));
    }
    let sub = rustix::fs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| Error::io(path, e))?;
    // the folder opened must be the one looked at
    let opened = rustix::fs::fstat(&sub).map_err(|e| Error::io(path, e))?;
    if (opened.st_dev, opened.st_ino) != (st.st_dev, st.st_ino) {
        return Err(Error::io(
            path,
            io::Error::other("it changed while being removed"),
        ));
    }
    let mut names: Vec<OsString> = Vec::new();
    for e in Dir::read_from(&sub).map_err(|e| Error::io(path, e))? {
        let e = e.map_err(|e| Error::io(path, e))?;
        let n = e.file_name().to_bytes();
        if n != b"." && n != b".." {
            names.push(OsStr::from_bytes(n).to_os_string());
        }
    }
    let mut count = 0;
    for n in names {
        count += remove_at(sub.as_fd(), &n, dev, &path.join(&n))?;
    }
    rustix::fs::unlinkat(dir, name, AtFlags::REMOVEDIR).map_err(|e| Error::io(path, e))?;
    Ok(count + 1)
}

/// Opens the entry itself (`O_PATH`, not following it): a link is refused.
fn entry(dir: &Path, name: &OsStr, full: &Path) -> Result<OwnedFd> {
    let d = open_dir(dir)?;
    let fd = rustix::fs::openat(
        &d,
        name,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| Error::io(full, e))?;
    let st = rustix::fs::fstat(&fd).map_err(|e| Error::io(full, e))?;
    if FileType::from_raw_mode(st.st_mode) == FileType::Symlink {
        return Err(Refused::Invalid(format!(
            "{} is a link: change what it points to instead",
            full.display()
        ))
        .into());
    }
    Ok(fd)
}

/// Sets `dir/name`'s permission bits (`0o7777` at most).
pub fn chmod(dir: &Path, name: &OsStr, mode: u32, disk: &dyn Disk) -> Result<()> {
    let full = check(dir, name, disk)?;
    if mode > 0o7777 {
        return Err(Refused::Invalid(format!("{mode:o} is not a mode")).into());
    }
    let fd = entry(dir, name, &full)?;
    // the descriptor's own inode, through procfs: no name is looked up again
    let proc = PathBuf::from(format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(&fd)));
    rustix::fs::chmodat(CWD, &proc, Mode::from_raw_mode(mode), AtFlags::empty())
        .map_err(|e| Error::io(&full, e))
}

/// Sets `dir/name`'s owner and group (`None` keeps one). A link's own owner is what changes.
pub fn chown(dir: &Path, name: &OsStr, uid: Option<u32>, gid: Option<u32>, disk: &dyn Disk) -> Result<()> {
    let full = check(dir, name, disk)?;
    let d = open_dir(dir)?;
    rustix::fs::chownat(
        &d,
        name,
        uid.map(rustix::fs::Uid::from_raw),
        gid.map(rustix::fs::Gid::from_raw),
        AtFlags::SYMLINK_NOFOLLOW,
    )
    .map_err(|e| Error::io(&full, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::os::unix::fs::PermissionsExt;

    struct Fake {
        links: HashMap<PathBuf, PathBuf>,
        clean: Vec<String>,
    }

    impl Disk for Fake {
        fn link(&self, p: &Path) -> Option<PathBuf> {
            self.links.get(p).cloned()
        }
        fn etc_clean(&self) -> Vec<String> {
            self.clean.clone()
        }
    }

    fn fake() -> Fake {
        Fake {
            links: HashMap::from([
                ("/etc/hosts".into(), "/etc/static/hosts".into()),
                ("/etc/ssh".into(), "/etc/static/ssh".into()),
                ("/bin/sh".into(), "/nix/store/abc-bash/bin/sh".into()),
                ("/etc/cakeos/link".into(), "/nix/store/x".into()),
            ]),
            clean: vec!["sudoers".into(), "NIXOS".into()],
        }
    }

    #[test]
    fn a_temporary_name_is_not_cut_inside_a_character() {
        for lead in ["", "a", "aa", "aaa"] {
            for c in ["é", "語", "🎂"] {
                let name = format!("{lead}{}", c.repeat(250 / c.len()));
                let t = temp_name(OsStr::new(&name));
                assert!(t.to_str().is_some() && t.len() < 255, "{t:?}");
            }
        }
    }

    #[test]
    fn nix_managed_paths_are_refused_with_the_reason() {
        let f = fake();
        for p in [
            "/nix/store/abc-hello",
            "/nix/var/nix/db",
            "/etc/static/hosts",
            "/etc/hosts",
            "/etc/ssh/sshd_config",
            "/etc/sudoers",
            "/bin/sh",
            "/proc/1/environ",
            "/sys/class",
            "/dev/sda",
            "/",
            "/etc",
        ] {
            assert!(managed(Path::new(p), &f).is_some(), "{p}");
        }
        assert!(
            managed(Path::new("/etc/hosts"), &f)
                .unwrap()
                .contains("NixOS writes /etc/hosts")
        );
        for p in [
            "/etc/cakeos/gen/cakeos.nix",
            "/etc/cakeos/link",
            "/etc/my-own.conf",
            "/srv/www/index.html",
            "/home/other/file",
            "/mnt/games/x",
            "/etc/sudoers.bak",
        ] {
            assert_eq!(managed(Path::new(p), &f), None, "{p}");
        }
    }

    #[test]
    fn paths_and_names_must_be_plain() {
        assert!(folder(b"/srv/www").is_ok());
        for bad in [
            &b"srv/www"[..],
            b"/srv/../etc",
            b"/srv/./www",
            b"/srv//www",
            b"/srv/\0x",
            b"",
        ] {
            assert!(folder(bad).is_err(), "{:?}", String::from_utf8_lossy(bad));
        }
        assert!(name(b"index.html").is_ok());
        for bad in [&b""[..], b".", b"..", b"a/b", b"a\0"] {
            assert!(name(bad).is_err());
        }
    }

    struct None_;
    impl Disk for None_ {
        fn link(&self, _: &Path) -> Option<PathBuf> {
            None
        }
        fn etc_clean(&self) -> Vec<String> {
            Vec::new()
        }
    }

    fn src(dir: &Path, text: &str, mode: u32) -> OwnedFd {
        let p = dir.join("source");
        std::fs::write(&p, text).unwrap();
        if let Err(e) = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)) {
            // the Nix build sandbox refuses setuid/setgid bits with EPERM
            assert_eq!(e.raw_os_error(), Some(libc::EPERM), "{e}");
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode & 0o777)).unwrap();
        }
        File::open(&p).unwrap().into()
    }

    #[test]
    fn copies_land_whole_with_the_source_mode_and_never_clobber_unless_asked() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().canonicalize().unwrap();
        let n = copy(
            &dir,
            OsStr::new("a.txt"),
            src(&dir, "hello", 0o4755),
            false,
            &None_,
        )
        .unwrap();
        assert_eq!(n, 5);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "hello");
        let mode = std::fs::metadata(dir.join("a.txt")).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode, 0o755, "setuid is dropped");
        let e = copy(
            &dir,
            OsStr::new("a.txt"),
            src(&dir, "again", 0o644),
            false,
            &None_,
        )
        .unwrap_err();
        assert_eq!(e.os_error(), Some(libc::EEXIST));
        copy(&dir, OsStr::new("a.txt"), src(&dir, "again", 0o644), true, &None_).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "again");
        // no temporary files are left
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".satchel-"))
            .collect();
        assert!(left.is_empty());
    }

    #[test]
    fn a_symlink_in_the_folder_path_is_refused_not_followed() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().canonicalize().unwrap();
        let real = base.join("real");
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir(&real).unwrap();
        std::fs::create_dir(&elsewhere).unwrap();
        // "real" is swapped for a link after the caller looked
        std::fs::rename(&real, base.join("old")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &real).unwrap();
        // the link as the folder itself (O_NOFOLLOW: not a directory) ...
        let e = copy(&real, OsStr::new("x"), src(&base, "x", 0o644), false, &None_).unwrap_err();
        assert_eq!(e.os_error(), Some(libc::ENOTDIR), "{e}");
        assert!(!elsewhere.join("x").exists());
        // ... and further up the path (RESOLVE_NO_SYMLINKS)
        std::fs::create_dir(elsewhere.join("sub")).unwrap();
        let e = copy(
            &real.join("sub"),
            OsStr::new("x"),
            src(&base, "x", 0o644),
            false,
            &None_,
        )
        .unwrap_err();
        assert_eq!(e.os_error(), Some(libc::ELOOP), "{e}");
        assert!(e.to_string().contains("refused, not followed"));
        assert!(!elsewhere.join("sub/x").exists());
        assert!(mkdir(&real, OsStr::new("d"), 0o755, &None_).is_err());
        assert!(remove(&real, OsStr::new("x"), &None_).is_err());
        assert!(!elsewhere.join("d").exists());
    }

    #[test]
    fn remove_takes_links_not_their_targets() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().canonicalize().unwrap();
        let keep = base.join("keep");
        std::fs::create_dir(&keep).unwrap();
        std::fs::write(keep.join("precious"), "x").unwrap();
        let tree = base.join("tree");
        std::fs::create_dir_all(tree.join("a/b")).unwrap();
        std::fs::write(tree.join("a/b/f"), "x").unwrap();
        std::os::unix::fs::symlink(&keep, tree.join("a/link")).unwrap();
        let n = remove(&base, OsStr::new("tree"), &None_).unwrap();
        assert_eq!(n, 5);
        assert!(!tree.exists());
        assert!(keep.join("precious").exists());
    }

    #[test]
    fn chmod_refuses_a_link_and_chown_changes_the_link_itself() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().canonicalize().unwrap();
        std::fs::write(base.join("f"), "x").unwrap();
        std::os::unix::fs::symlink(base.join("f"), base.join("l")).unwrap();
        chmod(&base, OsStr::new("f"), 0o600, &None_).unwrap();
        assert_eq!(
            std::fs::metadata(base.join("f")).unwrap().permissions().mode() & 0o7777,
            0o600
        );
        assert!(chmod(&base, OsStr::new("l"), 0o777, &None_).is_err());
        assert_eq!(
            std::fs::metadata(base.join("f")).unwrap().permissions().mode() & 0o7777,
            0o600
        );
        assert!(chmod(&base, OsStr::new("f"), 0o17777, &None_).is_err());
        // chown to ourselves always works and touches only the link
        let me = rustix::process::geteuid().as_raw();
        chown(&base, OsStr::new("l"), Some(me), None, &None_).unwrap();
    }

    #[test]
    fn rename_keeps_what_is_there_unless_told() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().canonicalize().unwrap();
        std::fs::write(base.join("a"), "a").unwrap();
        std::fs::write(base.join("b"), "b").unwrap();
        let e = rename(&base, OsStr::new("a"), &base, OsStr::new("b"), false, &None_).unwrap_err();
        assert_eq!(e.os_error(), Some(libc::EEXIST));
        rename(&base, OsStr::new("a"), &base, OsStr::new("b"), true, &None_).unwrap();
        assert_eq!(std::fs::read_to_string(base.join("b")).unwrap(), "a");
    }
}
