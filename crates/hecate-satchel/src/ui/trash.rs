//! The trash place (`trash:///`, `g t`): restore (`r`), delete for good (`d`, `D`) and empty
//! (`E`), its size on the status line. Rows list where each file was and when it went (the
//! linemode, [`super::model::Row::linemode`]).

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

use hecate_satchel::core::tasks::Job;
use hecate_satchel::core::trash::Trashed;
use hecate_satchel::core::vfs::{Entry, Extra, Loc};

use super::prompt::{ConfirmFor, Prompt};
use super::{App, Event, bus, fmt};

/// The trashed item a top-level trash row stands for.
pub fn trashed_of(entry: &Entry) -> Option<Trashed> {
    let Extra::Trash {
        id,
        original,
        trash_dir,
        ..
    } = &entry.extra
    else {
        return None;
    };
    // the id is `<hash of the trash folder>:<name in files/>`
    let bytes = id.as_bytes();
    let at = bytes.iter().position(|&b| b == b':')?;
    Some(Trashed {
        trash_dir: trash_dir.clone(),
        name: OsString::from_vec(bytes[at + 1..].to_vec()),
        original: original.clone(),
    })
}

/// Whether a location is in the trash place.
pub fn is_trash(loc: &Loc) -> bool {
    matches!(loc, Loc::Trash(_))
}

/// A trash location that is a whole trashed item (not something inside a trashed folder).
fn is_top(loc: &Loc) -> bool {
    matches!(loc, Loc::Trash(p) if p.components().count() == 1)
}

impl App {
    pub fn in_trash(&self) -> bool {
        is_trash(&self.tab().cwd)
    }

    /// The trashed items of `locs`, or why they can't be acted on.
    fn trashed(&self, locs: &[Loc]) -> Result<Vec<Trashed>, &'static str> {
        if locs.iter().any(|l| !is_top(l)) {
            return Err("files inside a trashed folder come back with the folder: restore the folder");
        }
        let f = self.current().ok_or("the trash is still being listed")?;
        locs.iter()
            .map(|l| {
                l.name()
                    .and_then(|n| f.index_of(&n.to_os_string()))
                    .and_then(|i| f.row(i))
                    .and_then(|r| trashed_of(&r.entry))
                    .ok_or("that file left the trash")
            })
            .collect()
    }

    /// `r` in the trash: each item goes back where it was (a conflict asks in the prompt line).
    pub fn restore(&mut self) {
        let locs = self.targets();
        if locs.is_empty() {
            return;
        }
        match self.trashed(&locs) {
            Ok(items) => {
                let n = items.len();
                self.submit(Job::Restore { items });
                self.tab_mut().selected.clear();
                self.say(
                    format!("{} back where they were (u undoes)", fmt::items(n)),
                    false,
                );
            }
            Err(e) => self.say(e, true),
        }
    }

    /// `d` or `D` in the trash: for good, after asking.
    pub fn delete_from_trash(&mut self) {
        let locs = self.targets();
        if locs.is_empty() {
            return;
        }
        match self.trashed(&locs) {
            Ok(items) => {
                let detail = items.iter().take(6).map(|t| fmt::tilde(&t.original)).collect();
                self.prompt = Some(Prompt::Confirm {
                    title: format!(
                        "delete {} from the trash for good? this can't be undone",
                        fmt::items(items.len())
                    ),
                    detail,
                    danger: true,
                    purpose: ConfirmFor::DeleteFromTrash(items),
                });
            }
            Err(e) => self.say(e, true),
        }
    }

    /// `E`: empties every trash, after asking.
    pub fn empty_trash(&mut self) {
        let n = self
            .folders
            .get(&Loc::trash_root())
            .map(|f| f.rows.len())
            .unwrap_or(0);
        let size = self
            .trash_size
            .map(|s| format!(" ({})", fmt::size(s)))
            .unwrap_or_default();
        let what = if n > 0 {
            format!("{}{size}", fmt::items(n))
        } else {
            format!("everything{size}")
        };
        self.prompt = Some(Prompt::Confirm {
            title: format!("empty the trash? {what} go for good; this can't be undone"),
            detail: Vec::new(),
            danger: true,
            purpose: ConfirmFor::EmptyTrash,
        });
    }

    /// Measures the trash off the UI thread (walks every trashed folder).
    pub fn refresh_trash_size(&self) {
        std::thread::Builder::new()
            .name("satchel-trash-size".into())
            .spawn(|| bus::send(Event::TrashSize(hecate_satchel::core::trash::size())))
            .ok();
    }
}

/// `today 21:02`, `yesterday`, `10 dec`, `10 dec 2025`, from a trash info's `DeletionDate`
/// (`2026-12-12T15:30:00`, local time). Anything else is shown as written.
pub fn deletion_date(deleted: &str, now: fmt::Civil) -> String {
    let parse = || -> Option<(i64, u32, u32, u32, u32)> {
        let (d, t) = deleted.split_once('T')?;
        let mut d = d.split('-');
        let y = d.next()?.parse().ok()?;
        let m: u32 = d.next()?.parse().ok()?;
        let day = d.next()?.parse().ok()?;
        let mut t = t.split(':');
        let h = t.next()?.parse().ok()?;
        let min = t.next()?.parse().ok()?;
        (1..=12).contains(&m).then_some((y, m - 1, day, h, min))
    };
    let Some((y, m, d, h, min)) = parse() else {
        return deleted.to_string();
    };
    let days = |y: i64, m: u32, d: u32| days_from_civil(y, m + 1, d);
    let ago = days(now.year, now.month, now.day) - days(y, m, d);
    match ago {
        0 => format!("today {h:02}:{min:02}"),
        1 => "yesterday".into(),
        _ if y == now.year => format!("{d} {}", fmt::MONTHS[m as usize]),
        _ => format!("{d} {} {y}", fmt::MONTHS[m as usize]),
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (month 1-12).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The folder an item was trashed from, short (`~/pictures/wallpapers`).
pub fn origin(original: &std::path::Path) -> String {
    let parent = original.parent().map(PathBuf::from).unwrap_or_else(|| "/".into());
    fmt::tilde(&parent)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> fmt::Civil {
        fmt::Civil {
            year: 2026,
            month: 11, // december
            day: 13,
            hour: 10,
            minute: 0,
            second: 0,
            weekday: 0,
        }
    }

    #[test]
    fn deletion_dates_read_like_the_board() {
        assert_eq!(deletion_date("2026-12-13T09:05:00", now()), "today 09:05");
        assert_eq!(deletion_date("2026-12-12T23:59:59", now()), "yesterday");
        assert_eq!(deletion_date("2026-12-10T08:00:00", now()), "10 dec");
        assert_eq!(deletion_date("2025-12-10T08:00:00", now()), "10 dec 2025");
        // a year boundary: 31 dec is yesterday on 1 jan
        let jan1 = fmt::Civil {
            year: 2027,
            month: 0,
            day: 1,
            ..now()
        };
        assert_eq!(deletion_date("2026-12-31T12:00:00", jan1), "yesterday");
        assert_eq!(deletion_date("garbage", now()), "garbage");
        assert_eq!(deletion_date("2026-13-01T00:00:00", now()), "2026-13-01T00:00:00");
    }

    #[test]
    fn a_trash_row_knows_its_item() {
        let mut e = Entry::from_path(std::path::Path::new("/")).unwrap();
        assert!(trashed_of(&e).is_none());
        e.extra = Extra::Trash {
            id: OsString::from_vec(b"00ff:na\xffme:x".to_vec()),
            original: "/home/a/name".into(),
            deleted: String::new(),
            trash_dir: "/home/a/.local/share/Trash".into(),
        };
        let t = trashed_of(&e).unwrap();
        assert_eq!(t.name.as_bytes(), b"na\xffme:x");
        assert_eq!(
            t.file(),
            PathBuf::from("/home/a/.local/share/Trash/files").join(&t.name)
        );
    }

    #[test]
    fn only_whole_items_are_acted_on() {
        assert!(is_top(&Loc::Trash("abc:x".into())));
        assert!(!is_top(&Loc::Trash("abc:x/inner".into())));
        assert!(!is_top(&Loc::trash_root()));
    }
}
