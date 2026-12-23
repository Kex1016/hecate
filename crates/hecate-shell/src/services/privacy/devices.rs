//! Programs that open a camera or a capture device themselves, past PipeWire. Many do: a browser
//! reads `/dev/video0` directly unless told otherwise, and ALSA programs can take the hardware.
//! PipeWire's graph never shows them.
//!
//! The kernel tells when a device file is opened or closed (inotify); only then is `/proc`
//! searched for who holds it. Nothing polls, and no device is ever opened from here.
//!
//! Opening is not yet watching: programs open every camera for a moment to list them. One counts
//! once the picture is mapped into it (or the sound runs), or once it has kept the device for
//! [`HELD`]. Not seen: a program of another user, root included, whose files we may not read.

use std::collections::HashMap;
use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tokio::io::unix::AsyncFd;
use tokio::sync::mpsc;

use super::Sense;
use super::names::{Proc, Process};

/// How long a program keeps a device open before that alone counts.
pub const HELD: Duration = Duration::from_secs(1);
/// A burst of opens and closes is one look.
const BURST: Duration = Duration::from_millis(80);

/// A program that holds a device now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    pub sense: Sense,
    pub process: Process,
    pub app: String,
    /// The device's name for people.
    pub device: String,
}

/// Where the kernel shows its devices, or stand-ins for a test.
#[derive(Debug, Clone)]
pub struct Roots {
    pub dev: PathBuf,
    pub proc: Proc,
    pub sys: PathBuf,
}

impl Default for Roots {
    fn default() -> Self {
        Roots {
            dev: "/dev".into(),
            proc: Proc::default(),
            sys: "/sys".into(),
        }
    }
}

/// A device file whatever path it is opened by: its number, or the file itself where a test
/// stands in a plain file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Device(u64),
    File(u64, u64),
}

fn key(path: &Path) -> Option<Key> {
    let m = std::fs::metadata(path).ok()?;
    Some(if m.file_type().is_char_device() {
        Key::Device(m.rdev())
    } else {
        Key::File(m.dev(), m.ino())
    })
}

fn is_camera_file(name: &str) -> bool {
    name.strip_prefix("video")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn is_capture_file(name: &str) -> bool {
    name.starts_with("pcmC") && name.ends_with('c')
}

fn line(path: PathBuf) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    v.sort();
    v
}

struct Camera {
    key: Key,
    file: String,
    label: String,
}

/// The cameras there are. A loopback device's picture comes from another program, which is
/// listed itself when that is from a camera.
fn cameras(r: &Roots) -> Vec<Camera> {
    names(&r.dev)
        .into_iter()
        .filter(|n| is_camera_file(n))
        .filter_map(|file| {
            let class = r.sys.join("class/video4linux").join(&file);
            let virt =
                std::fs::canonicalize(&class).is_ok_and(|p| p.starts_with(r.sys.join("devices/virtual")));
            if virt {
                return None;
            }
            let label = line(class.join("name"));
            // "C920: C920" is how the kernel names some: one is enough
            let label = match label.split_once(": ") {
                Some((a, b)) if a.starts_with(b) || b.starts_with(a) => a.to_owned(),
                _ => label,
            };
            Some(Camera {
                key: key(&r.dev.join(&file))?,
                label: if label.is_empty() { file.clone() } else { label },
                file,
            })
        })
        .collect()
}

/// A process with a camera open, and whether its picture is mapped into it.
struct Open {
    pid: i32,
    camera: usize,
    mapped: bool,
}

fn maps_camera(r: &Roots, pid: i32, file: &str) -> bool {
    std::fs::read_to_string(r.proc.dir(pid).join("maps")).is_ok_and(|m| {
        m.lines()
            .filter_map(|l| l.split_once('/'))
            .any(|(_, path)| path.rsplit('/').next() == Some(file))
    })
}

fn open_cameras(r: &Roots, cameras: &[Camera], before: &[(i32, String)]) -> Vec<Open> {
    let mut out: Vec<Open> = Vec::new();
    if cameras.is_empty() {
        return out;
    }
    for pid in names(&r.proc.root).iter().filter_map(|n| n.parse::<i32>().ok()) {
        let fds = r.proc.dir(pid).join("fd");
        let Ok(dir) = std::fs::read_dir(&fds) else {
            continue; // somebody else's
        };
        for fd in dir.flatten() {
            // the link's text first: asking about every open file could wait on a dead mount
            let Ok(target) = std::fs::read_link(fd.path()) else {
                continue;
            };
            let named = target
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| is_camera_file(n.strip_suffix(" (deleted)").unwrap_or(n)));
            if !named {
                continue;
            }
            let Some(at) = key(&fd.path()).and_then(|k| cameras.iter().position(|c| c.key == k)) else {
                continue;
            };
            if !out.iter().any(|o| o.pid == pid && o.camera == at) {
                out.push(Open {
                    pid,
                    camera: at,
                    mapped: maps_camera(r, pid, &cameras[at].file),
                });
            }
        }
    }
    // the file can be closed while its picture stays mapped and running
    for (pid, file) in before {
        if let Some(at) = cameras.iter().position(|c| c.file == *file)
            && !out.iter().any(|o| o.pid == *pid && o.camera == at)
            && maps_camera(r, *pid, file)
        {
            out.push(Open {
                pid: *pid,
                camera: at,
                mapped: true,
            });
        }
    }
    out
}

/// One capture device in use: (who, its name, whether sound runs).
fn open_captures(r: &Roots) -> Vec<(i32, String, bool)> {
    let asound = r.proc.root.join("asound");
    let cards = std::fs::read_to_string(asound.join("cards")).unwrap_or_default();
    let mut out = Vec::new();
    for card in names(&asound) {
        let Some(number) = card.strip_prefix("card").and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        for pcm in names(&asound.join(&card)) {
            if !(pcm.starts_with("pcm") && pcm.ends_with('c')) {
                continue;
            }
            for sub in names(&asound.join(&card).join(&pcm)) {
                if !sub.starts_with("sub") {
                    continue;
                }
                let status = line(asound.join(&card).join(&pcm).join(&sub).join("status"));
                let field = |name: &str| {
                    status.lines().find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        (k.trim() == name).then(|| v.trim().to_owned())
                    })
                };
                if let Some(tid) = field("owner_pid").and_then(|p| p.parse().ok()) {
                    let running = field("state").is_some_and(|s| s == "RUNNING" || s == "DRAINING");
                    out.push((r.proc.leader(tid), card_name(&cards, number), running));
                }
            }
        }
    }
    out
}

/// ` 1 [MV7            ]: USB-Audio - Shure MV7` in `/proc/asound/cards`.
fn card_name(cards: &str, number: u32) -> String {
    cards
        .lines()
        .find_map(|l| {
            let (n, rest) = l.trim_start().split_once(' ')?;
            if n.parse::<u32>().ok()? != number {
                return None;
            }
            let (_, name) = rest.split_once("]:")?;
            Some(name.split_once(" - ").map_or(name, |(_, n)| n).trim().to_owned())
        })
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format!("sound card {number}"))
}

/// Who holds what, and since when it was seen: the memory between two looks.
#[derive(Default)]
struct Watch {
    /// (sense, who, device) to when it was first seen, and whether it counts.
    seen: HashMap<(Sense, Process, String), (Instant, bool)>,
    /// (pid, device file) of the cameras held at the last look.
    cameras: Vec<(i32, String)>,
}

impl Watch {
    /// Look now: who counts, and when to look again if one may come to count.
    fn look(&mut self, r: &Roots, now: Instant) -> (Vec<Holder>, Option<Duration>) {
        let cams = cameras(r);
        let opens = open_cameras(r, &cams, &self.cameras);
        self.cameras = opens
            .iter()
            .map(|o| (o.pid, cams[o.camera].file.clone()))
            .collect();
        let found = opens
            .into_iter()
            .map(|o| (Sense::Camera, o.pid, cams[o.camera].label.clone(), o.mapped))
            .chain(
                open_captures(r)
                    .into_iter()
                    .map(|(pid, name, runs)| (Sense::Microphone, pid, name, runs)),
            );
        let mut seen = HashMap::new();
        let mut holders = Vec::new();
        let mut again: Option<Duration> = None;
        for (sense, pid, device, runs) in found {
            if r.proc.is_daemon(pid) {
                continue; // for somebody in PipeWire's graph
            }
            let Some(process) = r.proc.process(pid) else {
                continue;
            };
            let id = (sense, process, device.clone());
            let (since, counted) = self.seen.get(&id).copied().unwrap_or((now, false));
            let held = now.duration_since(since);
            let counts = counted || runs || held >= HELD;
            if !counts {
                let left = HELD - held;
                again = Some(again.map_or(left, |a| a.min(left)));
            }
            // two files of one camera are one use of it
            if seen.insert(id, (since, counts)).is_none() && counts {
                holders.push(Holder {
                    sense,
                    process,
                    app: r.proc.ident(pid).app(),
                    device,
                });
            }
        }
        self.seen = seen;
        (holders, again)
    }
}

struct Inotify(AsyncFd<OwnedFd>);

const FILES: u32 = libc::IN_OPEN | libc::IN_CLOSE;
const PLACES: u32 = libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_TO | libc::IN_ATTRIB;

impl Inotify {
    fn new() -> std::io::Result<Inotify> {
        // SAFETY: a plain call; the descriptor is checked and owned at once.
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a new descriptor nobody else has.
        Ok(Inotify(AsyncFd::new(unsafe { OwnedFd::from_raw_fd(fd) })?))
    }

    /// Watching a path twice is one watch.
    fn add(&self, path: &Path, mask: u32) -> std::io::Result<()> {
        let c = CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: a valid descriptor and a C string that lives through the call.
        if unsafe { libc::inotify_add_watch(self.0.as_raw_fd(), c.as_ptr(), mask) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// Wait for events: whether any is about a device. The rest is what else happens in `/dev`.
    async fn next(&self) -> std::io::Result<bool> {
        let mut buf = [0u8; 4096];
        let n = self
            .0
            .async_io(tokio::io::Interest::READABLE, |fd| {
                // SAFETY: reads into a buffer of the given length.
                let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                if n < 0 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(n as usize)
                }
            })
            .await?;
        // struct inotify_event: wd, mask, cookie, len (4 bytes each), then the name
        let (mut at, mut ours) = (0, false);
        while at + 16 <= n {
            let word = |o: usize| u32::from_ne_bytes(buf[at + o..at + o + 4].try_into().unwrap());
            let (mask, len) = (word(4), word(12) as usize);
            let name = buf.get(at + 16..at + 16 + len).unwrap_or_default();
            let name = String::from_utf8_lossy(name);
            let name = name.trim_end_matches('\0');
            ours |= name.is_empty()
                || name == "snd"
                || is_camera_file(name)
                || is_capture_file(name)
                || mask & libc::IN_Q_OVERFLOW != 0;
            at += 16 + len;
        }
        Ok(ours)
    }
}

/// Watch every device there is now, and the places new ones come up in.
fn arm(i: &Inotify, r: &Roots) {
    let log = |path: &Path, e: std::io::Error| tracing::debug!("privacy: {}: {e}", path.display());
    if let Err(e) = i.add(&r.dev, PLACES) {
        log(&r.dev, e);
    }
    let snd = r.dev.join("snd");
    if snd.is_dir()
        && let Err(e) = i.add(&snd, PLACES)
    {
        log(&snd, e);
    }
    let files = names(&r.dev)
        .into_iter()
        .filter(|n| is_camera_file(n))
        .map(|n| r.dev.join(n))
        .chain(
            names(&snd)
                .into_iter()
                .filter(|n| is_capture_file(n))
                .map(|n| snd.join(n)),
        );
    for f in files {
        // not ours yet while the login hands the device over; its new rights come as an event
        if let Err(e) = i.add(&f, FILES) {
            log(&f, e);
        }
    }
}

/// Send who holds a device, now and at every change. Ends only when nobody listens or inotify
/// is not to be had.
pub async fn follow(roots: Roots, tx: mpsc::UnboundedSender<Vec<Holder>>) -> std::io::Result<()> {
    let inotify = Inotify::new()?;
    arm(&inotify, &roots);
    let mut watch = Watch::default();
    let mut last = Vec::new();
    loop {
        let r = roots.clone();
        // `/proc` takes a few milliseconds
        let (w, (now, again)) = tokio::task::spawn_blocking(move || {
            let found = watch.look(&r, Instant::now());
            (watch, found)
        })
        .await
        .map_err(std::io::Error::other)?;
        watch = w;
        if now != last {
            if tx.send(now.clone()).is_err() {
                return Ok(());
            }
            last = now;
        }
        let wait = async {
            match again {
                Some(d) => tokio::time::sleep(d).await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(wait);
        loop {
            tokio::select! {
                ours = inotify.next() => {
                    if ours? {
                        tokio::time::sleep(BURST).await;
                        arm(&inotify, &roots);
                        break;
                    }
                }
                _ = &mut wait => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        dir: tempfile::TempDir,
        roots: Roots,
    }

    /// Stand-ins for `/dev` and `/sys`, over the real `/proc` (`real`) or an empty one.
    fn fake(real: bool) -> Fake {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        for d in [
            "dev/snd",
            "proc/asound",
            "sys/class/video4linux",
            "sys/devices/virtual",
        ] {
            std::fs::create_dir_all(p.join(d)).unwrap();
        }
        let roots = Roots {
            dev: p.join("dev"),
            proc: if real {
                Proc::default()
            } else {
                Proc {
                    root: p.join("proc"),
                    me: u32::MAX, // whoever owns the stand-ins, it isn't the user
                }
            },
            sys: std::fs::canonicalize(p.join("sys")).unwrap(),
        };
        Fake { dir, roots }
    }

    impl Fake {
        fn camera(&self, file: &str, name: &str, virt: bool) -> PathBuf {
            let at = self
                .roots
                .sys
                .join(if virt { "devices/virtual" } else { "devices" });
            std::fs::create_dir_all(at.join(file)).unwrap();
            std::fs::write(at.join(file).join("name"), format!("{name}\n")).unwrap();
            std::os::unix::fs::symlink(at.join(file), self.roots.sys.join("class/video4linux").join(file))
                .unwrap();
            let f = self.roots.dev.join(file);
            std::fs::write(&f, vec![0u8; 4096]).unwrap();
            f
        }

        fn process(&self, pid: i32, exe: &str, started: u64) {
            let d = self.dir.path().join("proc").join(pid.to_string());
            std::fs::create_dir_all(d.join("fd")).unwrap();
            let zeros = "0 ".repeat(18);
            std::fs::write(d.join("stat"), format!("{pid} (a ) b) S {zeros}{started} 0")).unwrap();
            std::fs::write(d.join("status"), format!("Name:\tx\nTgid:\t{pid}\n")).unwrap();
            let at = self.dir.path().join(exe.trim_start_matches('/'));
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(&at, "").unwrap();
            std::os::unix::fs::symlink(at, d.join("exe")).unwrap();
        }

        fn capture(&self, owner: &str) {
            let a = self.dir.path().join("proc/asound");
            std::fs::create_dir_all(a.join("card1/pcm0c/sub0")).unwrap();
            std::fs::create_dir_all(a.join("card1/pcm0p/sub0")).unwrap();
            std::fs::write(
                a.join("cards"),
                " 0 [PCH            ]: HDA-Intel - HDA Intel PCH\n                      HDA Intel PCH at 0x1\n 1 [MV7            ]: USB-Audio - Shure MV7\n",
            )
            .unwrap();
            std::fs::write(a.join("card1/pcm0c/sub0/status"), owner).unwrap();
            std::fs::write(
                a.join("card1/pcm0p/sub0/status"),
                "state: RUNNING\nowner_pid   : 40\n",
            )
            .unwrap();
        }
    }

    fn list(h: &[Holder]) -> Vec<(Sense, &str, &str)> {
        h.iter()
            .map(|h| (h.sense, h.app.as_str(), h.device.as_str()))
            .collect()
    }

    #[test]
    fn an_open_camera_counts_after_a_while_and_a_mapped_one_at_once() {
        let f = fake(false);
        let cam = f.camera("video0", "C920: C920", false);
        f.process(40, "/nix/store/x/bin/.zen-wrapped", 7);
        let fd = f.roots.proc.dir(40).join("fd/33");
        std::os::unix::fs::symlink(&cam, &fd).unwrap();
        let t = Instant::now();
        let mut w = Watch::default();
        let (h, again) = w.look(&f.roots, t);
        assert!(h.is_empty(), "listing the cameras is not watching");
        assert_eq!(again, Some(HELD));
        let (h, again) = w.look(&f.roots, t + HELD);
        assert_eq!(list(&h), [(Sense::Camera, "zen", "C920")]);
        assert_eq!(h[0].process, Process { pid: 40, started: 7 });
        assert_eq!(again, None, "nothing left to wait for");

        // closed, but its picture still mapped
        std::fs::remove_file(&fd).unwrap();
        let maps = f.roots.proc.dir(40).join("maps");
        std::fs::write(&maps, "7f0-7f1 rw-s 0 00:05 9   /dev/video0\n").unwrap();
        assert_eq!(w.look(&f.roots, t + 2 * HELD).0.len(), 1);
        std::fs::write(&maps, "").unwrap();
        assert!(w.look(&f.roots, t + 2 * HELD).0.is_empty());

        // mapped: at once
        std::os::unix::fs::symlink(&cam, &fd).unwrap();
        std::fs::write(&maps, "7f0-7f1 rw-s 0 00:05 9   /dev/video0\n").unwrap();
        assert_eq!(Watch::default().look(&f.roots, t).0.len(), 1);
    }

    #[test]
    fn only_the_sound_daemons_and_loopback_devices_are_left_out() {
        let f = fake(false);
        let cam = f.camera("video0", "C920", false);
        let looped = f.camera("video9", "OBS Virtual Camera", true);
        for (pid, exe, file) in [
            (40, "/nix/store/x/bin/pipewire", &cam),
            (41, "/nix/store/x/bin/.wireplumber-wrapped", &cam),
            (42, "/nix/store/x/bin/hecate-shell", &cam),
            (43, "/home/d/bin/pipewire-spy", &cam),
            (44, "/nix/store/x/bin/obs", &looped),
        ] {
            f.process(pid, exe, 1);
            std::os::unix::fs::symlink(file, f.roots.proc.dir(pid).join("fd/3")).unwrap();
        }
        let t = Instant::now();
        let mut w = Watch::default();
        w.look(&f.roots, t);
        let (h, _) = w.look(&f.roots, t + HELD);
        let apps: Vec<&str> = h.iter().map(|h| h.app.as_str()).collect();
        assert_eq!(apps, ["hecate", "pipewire-spy"]);
    }

    #[test]
    fn a_capture_device_taken_past_pipewire_is_listed() {
        let f = fake(false);
        f.capture("closed\n");
        f.process(40, "/nix/store/x/bin/arecord", 1);
        let mut w = Watch::default();
        assert!(w.look(&f.roots, Instant::now()).0.is_empty());
        f.capture("state: RUNNING\nowner_pid   : 40\ntrigger_time: 1.2\n");
        let (h, _) = w.look(&f.roots, Instant::now());
        assert_eq!(list(&h), [(Sense::Microphone, "arecord", "Shure MV7")]);
    }

    #[test]
    fn a_card_without_a_name_has_its_number() {
        assert_eq!(card_name("", 3), "sound card 3");
        assert_eq!(card_name(" 1 [X ]: USB-Audio - A - B\n", 1), "A - B");
    }

    async fn next(rx: &mut mpsc::UnboundedReceiver<Vec<Holder>>) -> Option<Vec<Holder>> {
        tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .ok()?
    }

    /// The real kernel's inotify and `/proc`, on a stand-in camera this test opens itself.
    #[tokio::test]
    async fn opening_and_closing_a_camera_is_noticed() {
        let f = fake(true);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(follow(f.roots.clone(), tx));
        // plugged in after the start
        let cam = f.camera("video0", "C920", false);
        tokio::time::sleep(Duration::from_millis(300)).await;
        let open = std::fs::File::open(&cam).unwrap();
        let h = next(&mut rx).await.expect("the open is noticed");
        assert_eq!(h.len(), 1);
        assert_eq!((h[0].sense, h[0].device.as_str()), (Sense::Camera, "C920"));
        assert_eq!(h[0].process.pid, std::process::id() as i32);
        drop(open);
        let h = next(&mut rx).await.expect("the close is noticed");
        assert!(h.is_empty());
        task.abort();
    }
}
