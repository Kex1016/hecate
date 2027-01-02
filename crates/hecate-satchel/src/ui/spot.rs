//! The spot (`Tab`, SatchelSpot board): everything about the file under the cursor on one
//! card over the preview, and the keys that change it: permissions (`C`), owner (`O`), tags
//! (`t`), a note (`n`), a rating (`0`-`5`) and checksums (`s`, or `S` for another kind). `h`/`l`
//! go to the previous or next file without closing it.
//!
//! What needs the disk is read on workers and arrives as [`Fact`]s: the tags, the drive, what a
//! folder holds. They stop when the spot closes or goes to another file.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use haiiro_iced::iced::widget::text::{LineHeight, Wrapping};
use haiiro_iced::iced::widget::{Column, column, container, row, text};
use haiiro_iced::iced::{Background, Border, Element, Length, Padding};
use haiiro_iced::tokens::{Ink, Role};
use haiiro_iced::{fonts, rich, seg};

use hecate_satchel::core::meta::{Algo, Checksum, Meta, Rating, Tally, file_digest, tally};
use hecate_satchel::core::ops::ModeSpec;
use hecate_satchel::core::vfs::mounts::Mounts;
use hecate_satchel::core::vfs::{Entry, Extra, Loc, gvfs};

use super::model::Row;
use super::{Event, Message, bus, fmt};

/// A line: label, value and its ink.
pub type Field = (&'static str, String, Ink);

/// What a worker found out.
#[derive(Clone, Debug)]
pub enum Fact {
    Meta(Option<Meta>),
    Disk(Disk),
    /// The folder is on a server: it isn't counted.
    Remote,
    Holds(Tally),
    Sum(Algo, Result<String, String>),
}

/// The filesystem a file is on.
#[derive(Clone, Debug)]
pub struct Disk {
    pub fstype: String,
    pub point: PathBuf,
    /// Free and in all, when it knows.
    pub room: Option<(u64, u64)>,
    pub read_only: bool,
}

/// What the app knows about the file without asking the disk.
#[derive(Default)]
pub struct Around {
    pub git: Option<String>,
    pub opens_in: Option<String>,
    pub media: Vec<(&'static str, String)>,
}

struct Sum {
    algo: Algo,
    /// Tells its worker to stop.
    state: Arc<Checksum>,
    hex: Option<String>,
}

pub struct Spot {
    /// Which spot a [`Fact`] is for.
    pub id: u64,
    pub loc: Loc,
    pub row: Row,
    pub meta: Option<Meta>,
    disk: Option<Disk>,
    holds: Option<Tally>,
    remote: bool,
    sums: Vec<Sum>,
    pub cursor: usize,
    /// Set when it closes.
    closed: Arc<AtomicBool>,
}

impl Drop for Spot {
    fn drop(&mut self) {
        self.closed.store(true, Relaxed);
        for s in &self.sums {
            s.state.cancel.store(true, Relaxed);
        }
    }
}

fn worker(work: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("satchel-spot".into())
        .spawn(work);
}

impl Spot {
    pub fn new(loc: Loc, row: Row) -> Spot {
        static ID: AtomicU64 = AtomicU64::new(0);
        let s = Spot {
            id: ID.fetch_add(1, Relaxed),
            loc,
            row,
            meta: None,
            disk: None,
            holds: None,
            remote: false,
            sums: Vec::new(),
            cursor: 0,
            closed: Arc::default(),
        };
        if let Some(p) = s.path() {
            s.ask_meta(p.clone());
            s.ask_disk(p);
        }
        s
    }

    /// Reads the tags, the rating and the note (again, after a change).
    pub fn ask_meta(&self, p: PathBuf) {
        let id = self.id;
        worker(move || {
            let fact = Fact::Meta(hecate_satchel::core::meta::read(&p).ok());
            bus::send(Event::Spot { id, fact });
        });
    }

    /// The drive it is on, and for a folder what it holds.
    fn ask_disk(&self, p: PathBuf) {
        let (id, closed) = (self.id, self.closed.clone());
        let folder = self.row.entry.is_dir();
        worker(move || {
            let send = move |fact| bus::send(Event::Spot { id, fact });
            let mounts = Mounts::current();
            let mount = mounts.mount_for(&p);
            if let Some(m) = mount {
                let room = rustix::fs::statvfs(&p).ok().filter(|s| s.f_blocks > 0);
                send(Fact::Disk(Disk {
                    fstype: m.fstype.clone(),
                    point: m.point.clone(),
                    room: room.map(|s| {
                        let block = s.f_frsize;
                        (s.f_bavail.saturating_mul(block), s.f_blocks.saturating_mul(block))
                    }),
                    read_only: m.read_only,
                }));
            }
            if !folder {
                return;
            }
            // over the network that is a request for every folder in it
            if mount.is_some_and(|m| m.is_remote()) || gvfs::is_gvfs_path(&p) {
                send(Fact::Remote);
                return;
            }
            // a link to a folder counts what it points to
            let p = std::fs::canonicalize(&p).unwrap_or(p);
            tally(&p, &closed, |t| send(Fact::Holds(t)));
        });
    }

    /// Reads a checksum, unless it is there or on its way.
    pub fn checksum(&mut self, algo: Algo) {
        let Some(p) = self.path() else { return };
        if self.sums.iter().any(|s| s.algo == algo) {
            return;
        }
        let state = Arc::new(Checksum::default());
        self.sums.push(Sum {
            algo,
            state: state.clone(),
            hex: None,
        });
        let id = self.id;
        worker(move || {
            let sum = file_digest(&p, algo, &state).map_err(|e| format!("{}: {e}", algo.name()));
            let fact = Fact::Sum(algo, sum);
            bus::send(Event::Spot { id, fact });
        });
    }

    /// Takes what a worker found out; `Err` is for the status line.
    pub fn learn(&mut self, fact: Fact) -> Result<(), String> {
        match fact {
            Fact::Meta(m) => self.meta = m,
            Fact::Disk(d) => self.disk = Some(d),
            Fact::Remote => self.remote = true,
            Fact::Holds(t) => self.holds = Some(t),
            Fact::Sum(algo, Ok(hex)) => {
                if let Some(s) = self.sums.iter_mut().find(|s| s.algo == algo) {
                    s.hex = Some(hex);
                }
            }
            Fact::Sum(algo, Err(e)) => {
                self.sums.retain(|s| s.algo != algo);
                return Err(e);
            }
        }
        Ok(())
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.loc.as_local().map(PathBuf::from)
    }

    /// The lines of the card.
    pub fn fields(&self, around: Around) -> Vec<Field> {
        let e: &Entry = &self.row.entry;
        let mut out = vec![
            ("name", self.row.shown.clone(), Ink::Iris),
            ("type", self.row.mime.clone(), Ink::Foam),
        ];
        if let Some(app) = around.opens_in {
            out.push(("opens in", app, Ink::Text));
        }
        if !e.is_dir() {
            let mut size = format!("{} ({} bytes)", fmt::size(e.size), fmt::grouped(e.size));
            if e.is_sparse() {
                size.push_str(&format!(", {} on disk", fmt::size(e.allocated)));
            }
            out.push(("size", size, Ink::Text));
        } else {
            if let Some(n) = self.row.items {
                out.push(("holds", fmt::items(n as usize), Ink::Text));
            }
            if let Some(t) = &self.holds {
                out.push(("size", size_of(t), if t.done { Ink::Text } else { Ink::Muted }));
            } else if self.remote {
                out.push(("size", "not counted on a server".into(), Ink::Muted));
            }
        }
        for (label, value) in around.media {
            out.push((label, value, Ink::Text));
        }
        if let Some(t) = &e.link_target {
            let ink = if e.is_broken_link() { Ink::Love } else { Ink::Text };
            let word = if e.is_broken_link() { " (broken)" } else { "" };
            out.push(("link to", format!("{}{word}", fmt::name(t.as_os_str())), ink));
        }
        out.push((
            "where",
            fmt::tilde(&hecate_satchel::core::archive::display(&self.loc)),
            Ink::Subtle,
        ));
        if let Some(d) = &self.disk {
            let room = d.room.map_or(String::new(), |(free, all)| {
                format!(", {} of {} free", fmt::size(free), fmt::size(all))
            });
            let ro = if d.read_only { ", read-only" } else { "" };
            let on = fmt::tilde(&d.point);
            out.push(("disk", format!("{} on {on}{room}{ro}", d.fstype), Ink::Subtle));
        }
        if let Some(git) = around.git {
            out.push(("git", git, Ink::Text));
        }
        out.push((
            "rights",
            format!("{} {:04o}", fmt::perms(e.mode, e.is_symlink()), e.mode & 0o7777),
            Ink::Text,
        ));
        out.push((
            "owner",
            format!("{} : {}", fmt::user_name(e.uid), fmt::group_name(e.gid)),
            Ink::Text,
        ));
        out.push(("modified", fmt::long_time(e.mtime), Ink::Text));
        if e.ctime.is_some() {
            out.push(("changed", fmt::long_time(e.ctime), Ink::Subtle));
        }
        if e.btime.is_some() {
            out.push(("created", fmt::long_time(e.btime), Ink::Text));
        }
        out.push(("opened", fmt::long_time(e.atime), Ink::Subtle));
        if let Extra::Trash {
            original,
            deleted,
            trash_dir,
            ..
        } = &e.extra
        {
            out.push(("was at", fmt::tilde(original), Ink::Text));
            out.push((
                "trashed",
                super::trash::deletion_date(deleted, fmt::civil(std::time::SystemTime::now())),
                Ink::Text,
            ));
            out.push(("trash of", fmt::tilde(trash_dir), Ink::Subtle));
        }
        if let Some(m) = &self.meta {
            let or_none = |v: Option<String>, ink| match v {
                Some(v) => (v, ink),
                None => ("none".into(), Ink::Muted),
            };
            let (tags, ink) = or_none((!m.tags.is_empty()).then(|| m.tags.join(", ")), Ink::Gold);
            out.push(("tags", tags, ink));
            out.push(("rating", stars(m.rating), Ink::Gold));
            let (note, ink) = or_none(m.comment.clone(), Ink::Text);
            out.push(("note", note, ink));
        }
        for s in &self.sums {
            out.push(match &s.hex {
                Some(hex) => (s.algo.id(), hex.clone(), Ink::Foam),
                None => (s.algo.id(), "reading...".into(), Ink::Muted),
            });
        }
        out
    }

    pub fn view<'a>(&self, fields: Vec<Field>, rows: usize) -> Element<'a, Message> {
        let mut col: Column<'a, Message> = column![rich::<Message>([
            seg("spot ", Ink::Gold),
            seg(fmt::fit(&self.row.shown, 40), Ink::Iris),
        ])];
        let start = self.cursor.saturating_sub(rows.saturating_sub(4));
        let wide = fields.iter().map(|(l, ..)| l.len()).max().unwrap_or(0).max(8) + 1;
        for (i, (label, value, ink)) in fields.into_iter().enumerate().skip(start) {
            let on = i == self.cursor;
            col = col.push(
                // a long value (a checksum, a note) breaks under itself, not under its label
                container(row![
                    rich::<Message>([
                        seg(if on { "» " } else { "  " }, Ink::Rose),
                        seg(format!("{:<wide$}", label.to_lowercase()), Ink::Muted),
                    ]),
                    text(value)
                        .font(fonts::MONO)
                        .size(Role::Body.size())
                        .line_height(LineHeight::Absolute(Role::Body.line_box().into()))
                        .color(ink.color())
                        .wrapping(Wrapping::WordOrGlyph)
                        .width(Length::Fill),
                ])
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: on.then(|| Background::Color(Ink::HighlightLow.color())),
                    ..container::Style::default()
                }),
            );
        }
        let keys: &[(&str, &str)] = &[
            ("C", "rights"),
            ("O", "owner"),
            ("t", "tags"),
            ("n", "note"),
            ("0-5", "rating"),
            ("s S", "sums"),
            ("h l", "files"),
        ];
        let mut segs = vec![seg("  ", Ink::Muted)];
        for (k, w) in keys {
            segs.push(seg(format!("{k} "), Ink::Gold));
            segs.push(seg(format!("{w}  "), Ink::Subtle));
        }
        col = col.push(rich::<Message>(segs));
        container(col)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding::from([8., 12.]))
            .style(|_| container::Style {
                background: Some(Background::Color(Ink::Surface.color())),
                border: Border {
                    color: Ink::Pine.color(),
                    width: 1.,
                    radius: 0.into(),
                },
                ..container::Style::default()
            })
            .into()
    }
}

/// `1.2 GB in 3 402 files, 210 folders`.
fn size_of(t: &Tally) -> String {
    let n =
        |n: u64, one: &str, many: &str| format!("{} {}", fmt::grouped(n), if n == 1 { one } else { many });
    let mut s = format!(
        "{} in {}, {}",
        fmt::size(t.bytes),
        n(t.files, "file", "files"),
        n(t.folders, "folder", "folders")
    );
    if t.unread > 0 {
        s.push_str(&format!(", {} not readable", fmt::grouped(t.unread)));
    }
    if t.mounts > 0 {
        s.push_str(", other drives not counted");
    }
    if !t.done {
        s.push_str("...");
    }
    s
}

/// The lines Scry has about a picture, video or sound, short of those the spot has itself.
pub fn media(info: &hecate_scry::Info) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    if let Some(a) = &info.audio {
        let tags = [("title", &a.title), ("artist", &a.artist), ("album", &a.album)];
        out.extend(tags.into_iter().filter_map(|(l, v)| Some((l, v.clone()?))));
    }
    let own = |s: &hecate_scry::Section| s.title != "file";
    for (label, value) in info.sections().into_iter().filter(own).flat_map(|s| s.rows) {
        // how the preview draws it says nothing about the file
        if !matches!(label, "shown" | "drawn by" | "decoded") && value != "none" {
            out.push((label, value));
        }
    }
    out
}

fn stars(r: Rating) -> String {
    let n = r.get().min(5) as usize;
    if n == 0 {
        "none".into()
    } else {
        format!("{}{}", "*".repeat(n), ".".repeat(5 - n))
    }
}

/// Parses what `C` takes: octal (`644`, `0755`) or chmod's symbols (`u+x`, `go-w`, `a+rX`).
pub fn parse_mode(s: &str) -> Result<ModeSpec, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("type octal digits (644) or symbols (u+x, go-w)".into());
    }
    if s.chars().all(|c| c.is_ascii_digit()) {
        return u32::from_str_radix(s, 8)
            .ok()
            .filter(|m| *m <= 0o7777)
            .map(ModeSpec::Set)
            .ok_or_else(|| format!("`{s}` is not an octal mode"));
    }
    let (mut add, mut remove, mut exec_like_x) = (0u32, 0u32, false);
    for clause in s.split(',') {
        let op_at = clause
            .find(['+', '-'])
            .ok_or_else(|| format!("`{clause}` needs + or -"))?;
        let (who, rest) = clause.split_at(op_at);
        let plus = rest.starts_with('+');
        let mut who_mask = 0u32;
        for c in who.chars() {
            who_mask |= match c {
                'u' => 0o4700,
                'g' => 0o2070,
                'o' => 0o1007,
                'a' => 0o7777,
                _ => return Err(format!("`{c}` is not u, g, o or a")),
            };
        }
        if who_mask == 0 {
            who_mask = 0o7777;
        }
        let mut bits = 0u32;
        for c in rest[1..].chars() {
            bits |= match c {
                'r' => 0o444,
                'w' => 0o222,
                'x' => 0o111,
                'X' => {
                    exec_like_x = true;
                    0o111
                }
                's' => 0o6000,
                't' => 0o1000,
                _ => return Err(format!("`{c}` is not r, w, x, X, s or t")),
            };
        }
        let bits = bits & who_mask;
        if plus {
            add |= bits;
        } else {
            remove |= bits;
        }
    }
    Ok(ModeSpec::Change {
        add,
        remove,
        exec_like_x,
    })
}

/// Parses what `O` takes: `user`, `user:group` or `:group`, by name or number.
pub fn parse_owner(s: &str) -> Result<(Option<u32>, Option<u32>), String> {
    let (u, g) = match s.trim().split_once(':') {
        Some((u, g)) => (u, Some(g)),
        None => (s.trim(), None),
    };
    let uid = if u.is_empty() {
        None
    } else {
        Some(lookup(u, true).ok_or_else(|| format!("no user `{u}`"))?)
    };
    let gid = match g {
        None | Some("") => None,
        Some(g) => Some(lookup(g, false).ok_or_else(|| format!("no group `{g}`"))?),
    };
    if uid.is_none() && gid.is_none() {
        return Err("type user, user:group or :group".into());
    }
    Ok((uid, gid))
}

fn lookup(name: &str, user: bool) -> Option<u32> {
    if let Ok(n) = name.parse() {
        return Some(n);
    }
    let c = std::ffi::CString::new(name).ok()?;
    let mut buf = vec![0 as libc::c_char; 16384];
    unsafe {
        if user {
            let mut pw: libc::passwd = std::mem::zeroed();
            let mut out = std::ptr::null_mut();
            let r = libc::getpwnam_r(c.as_ptr(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out);
            (r == 0 && !out.is_null()).then_some(pw.pw_uid)
        } else {
            let mut gr: libc::group = std::mem::zeroed();
            let mut out = std::ptr::null_mut();
            let r = libc::getgrnam_r(c.as_ptr(), &mut gr, buf.as_mut_ptr(), buf.len(), &mut out);
            (r == 0 && !out.is_null()).then_some(gr.gr_gid)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::rig::Rig;
    use super::*;

    fn line(rig: &Rig, label: &str) -> String {
        let f = rig.app.spot_fields();
        let v = f.into_iter().find(|(l, ..)| *l == label);
        v.map(|(_, v, _)| v).unwrap_or_default()
    }

    #[test]
    fn a_folder_is_counted_in_the_background() {
        let mut rig = Rig::new(|d| {
            std::fs::create_dir_all(d.join("dir/sub")).unwrap();
            std::fs::write(d.join("dir/one"), [0; 3000]).unwrap();
            std::fs::write(d.join("dir/sub/two"), [0; 2000]).unwrap();
        });
        rig.on("dir");
        rig.keys("<Tab>");
        rig.until("it is counted", |a| {
            a.spot.as_ref().is_some_and(|s| s.holds.is_some_and(|t| t.done))
        });
        let size = line(&rig, "size");
        assert!(size.ends_with(" in 2 files, 1 folder"), "{size}");
        assert_eq!(rig.app.spot.as_ref().unwrap().holds.unwrap().bytes, 5000);
        // closing it stops what still runs for it
        let closed = rig.app.spot.as_ref().unwrap().closed.clone();
        rig.keys("<Tab>");
        assert!(rig.app.spot.is_none() && closed.load(Relaxed));
    }

    #[test]
    fn a_file_shows_its_disk_and_its_checksums() {
        let mut rig = Rig::new(|d| std::fs::write(d.join("abc"), "abc").unwrap());
        rig.on("abc");
        rig.keys("<Tab> s");
        assert_eq!(line(&rig, "sha256"), "reading...");
        // S asks which: the third is MD5
        rig.keys("S j j <Enter>");
        rig.until("all is read", |a| {
            let s = a.spot.as_ref().unwrap();
            s.disk.is_some() && s.sums.len() == 2 && s.sums.iter().all(|s| s.hex.is_some())
        });
        assert!(line(&rig, "sha256").starts_with("ba7816bf"));
        assert_eq!(line(&rig, "md5"), "900150983cd24fb0d6963f7d28e17f72");
        assert!(line(&rig, "disk").contains(" on /"), "{}", line(&rig, "disk"));
        assert!(!line(&rig, "changed").is_empty());
        // one that can't be read is said, and can be asked for again
        std::fs::remove_file(rig.at("abc")).unwrap();
        rig.app.checksum(Algo::Sha1);
        rig.until("it is said", |a| a.notice.as_ref().is_some_and(|n| n.error));
        assert!(rig.notice().starts_with("SHA-1: "), "{}", rig.notice());
        assert_eq!(line(&rig, "sha1"), "");
    }

    #[test]
    fn the_checksum_can_be_asked_for_from_the_list() {
        let mut rig = Rig::new(|d| std::fs::write(d.join("abc"), "abc").unwrap());
        rig.on("abc");
        let _ = rig
            .app
            .run_command("mgr", hecate_satchel::core::keys::Command::Checksum(None));
        rig.keys("<Enter>");
        rig.until("it is read", |a| {
            a.spot
                .as_ref()
                .is_some_and(|s| s.sums.iter().any(|s| s.hex.is_some()))
        });
        assert!(line(&rig, "sha256").starts_with("ba7816bf"));
    }

    #[test]
    fn the_spot_follows_a_change_to_its_file() {
        let mut rig = Rig::new(|d| std::fs::write(d.join("abc"), "abc").unwrap());
        rig.on("abc");
        rig.keys("<Tab> C");
        rig.answer("600");
        rig.until("the rights change", |a| {
            a.spot.as_ref().is_some_and(|s| s.row.entry.mode & 0o777 == 0o600)
        });
        assert!(line(&rig, "rights").ends_with("0600"));
    }

    #[test]
    fn scrys_facts_are_shown_without_the_spots_own() {
        let info = hecate_scry::Info {
            path: "/a/b.png".into(),
            mime: "image/png".into(),
            kind: Some(hecate_scry::Kind::Still),
            pixels: Some((640, 480)),
            format: Some("PNG"),
            shown: Some("1:1".into()),
            modified: Some(std::time::SystemTime::now()),
            ..Default::default()
        };
        assert_eq!(
            media(&info),
            [("pixels", "640 × 480".to_string()), ("format", "png".to_string())]
        );
    }

    #[test]
    fn octal_and_symbolic_modes() {
        assert_eq!(parse_mode("644"), Ok(ModeSpec::Set(0o644)));
        assert_eq!(parse_mode("0755"), Ok(ModeSpec::Set(0o755)));
        assert!(parse_mode("999").is_err());
        assert_eq!(
            parse_mode("u+x,go-w"),
            Ok(ModeSpec::Change {
                add: 0o100,
                remove: 0o022,
                exec_like_x: false
            })
        );
        assert_eq!(
            parse_mode("a+rX"),
            Ok(ModeSpec::Change {
                add: 0o555,
                remove: 0,
                exec_like_x: true
            })
        );
        assert!(parse_mode("q+x").is_err());
        assert!(parse_mode("u").is_err());
    }

    #[test]
    fn owners_by_number_and_name() {
        assert_eq!(parse_owner("1000:100"), Ok((Some(1000), Some(100))));
        assert_eq!(parse_owner(":100"), Ok((None, Some(100))));
        assert_eq!(parse_owner("root"), Ok((Some(0), None)));
        assert!(parse_owner(":").is_err());
    }
}
