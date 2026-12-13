//! How numbers, times, modes and names read on screen: yazi's short forms in haiiro's lower
//! case ("1.6 MiB", "9 dec 22:41", "-rw-r--r--").

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::time::{SystemTime, UNIX_EPOCH};

use unicode_width::UnicodeWidthChar;

/// `1.6 MiB`, `412 B`.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut v = bytes as f64 / 1024.;
    let mut unit = 0;
    while v >= 1024. && unit + 1 < UNITS.len() {
        v /= 1024.;
        unit += 1;
    }
    if v < 10. {
        format!("{v:.1} {}", UNITS[unit])
    } else {
        format!("{v:.0} {}", UNITS[unit])
    }
}

/// `1 677 312` (bytes in the spot).
pub fn grouped(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// `14 items`, `1 item`.
pub fn items(n: usize) -> String {
    if n == 1 {
        "1 item".into()
    } else {
        format!("{n} items")
    }
}

pub const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

/// A broken-down local time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Civil {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub weekday: usize,
}

/// The local time of `t` (through libc, so the zone is the system's).
pub fn civil(t: SystemTime) -> Civil {
    let secs = match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as libc::time_t,
        Err(e) => -(e.duration().as_secs() as libc::time_t),
    };
    // SAFETY: localtime_r writes into the tm we own.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut tm) };
    Civil {
        year: tm.tm_year as i64 + 1900,
        month: tm.tm_mon as u32,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        second: tm.tm_sec as u32,
        weekday: tm.tm_wday.clamp(0, 6) as usize,
    }
}

/// `9 dec 22:41` this year, `14 aug 2024` before.
pub fn short_time(t: Option<SystemTime>) -> String {
    let Some(t) = t else { return "-".into() };
    let c = civil(t);
    let now = civil(SystemTime::now());
    if c.year == now.year {
        format!(
            "{} {} {:02}:{:02}",
            c.day, MONTHS[c.month as usize], c.hour, c.minute
        )
    } else {
        format!("{} {} {}", c.day, MONTHS[c.month as usize], c.year)
    }
}

/// `3 nov 2026` (the created linemode).
pub fn date(t: Option<SystemTime>) -> String {
    let Some(t) = t else { return "-".into() };
    let c = civil(t);
    format!("{} {} {}", c.day, MONTHS[c.month as usize], c.year)
}

/// `wed 9 dec 2026, 22:41:07`, or `today, 21:30:12`.
pub fn long_time(t: Option<SystemTime>) -> String {
    let Some(t) = t else { return "unknown".into() };
    let c = civil(t);
    let now = civil(SystemTime::now());
    if (c.year, c.month, c.day) == (now.year, now.month, now.day) {
        return format!("today, {:02}:{:02}:{:02}", c.hour, c.minute, c.second);
    }
    format!(
        "{} {} {} {}, {:02}:{:02}:{:02}",
        DAYS[c.weekday], c.day, MONTHS[c.month as usize], c.year, c.hour, c.minute, c.second
    )
}

/// `drwxr-xr-x`, with `l` for a link and the special bits as `s`, `t`.
pub fn perms(mode: u32, link: bool) -> String {
    let kind = match mode & libc::S_IFMT {
        libc::S_IFDIR => 'd',
        libc::S_IFLNK => 'l',
        libc::S_IFIFO => 'p',
        libc::S_IFSOCK => 's',
        libc::S_IFCHR => 'c',
        libc::S_IFBLK => 'b',
        _ if link => 'l',
        _ => '-',
    };
    let mut s = String::with_capacity(10);
    s.push(kind);
    let bit = |m: u32, c: char| if mode & m != 0 { c } else { '-' };
    s.push(bit(0o400, 'r'));
    s.push(bit(0o200, 'w'));
    s.push(match (mode & 0o100 != 0, mode & 0o4000 != 0) {
        (true, true) => 's',
        (false, true) => 'S',
        (true, false) => 'x',
        _ => '-',
    });
    s.push(bit(0o040, 'r'));
    s.push(bit(0o020, 'w'));
    s.push(match (mode & 0o010 != 0, mode & 0o2000 != 0) {
        (true, true) => 's',
        (false, true) => 'S',
        (true, false) => 'x',
        _ => '-',
    });
    s.push(bit(0o004, 'r'));
    s.push(bit(0o002, 'w'));
    s.push(match (mode & 0o001 != 0, mode & 0o1000 != 0) {
        (true, true) => 't',
        (false, true) => 'T',
        (true, false) => 'x',
        _ => '-',
    });
    s
}

/// A name for the screen: valid UTF-8 as it is, other bytes as `\xNN`, control characters as
/// `\n`-style escapes, so a non-UTF-8 name still lists and can be told apart.
pub fn name(name: &OsStr) -> String {
    let bytes = name.as_bytes();
    let mut out = String::with_capacity(bytes.len());
    let mut rest = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(s) => {
                push_escaped(&mut out, s);
                break;
            }
            Err(e) => {
                let (good, bad) = rest.split_at(e.valid_up_to());
                push_escaped(&mut out, std::str::from_utf8(good).unwrap_or_default());
                let n = e.error_len().unwrap_or(bad.len()).max(1);
                for b in &bad[..n] {
                    out.push_str(&format!("\\x{b:02x}"));
                }
                rest = &bad[n..];
            }
        }
    }
    out
}

fn push_escaped(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
}

/// How many 8px cells a string takes (wide glyphs take two).
pub fn cells(s: &str) -> usize {
    s.chars().map(|c| c.width().unwrap_or(0)).sum()
}

/// `s` cut to `max` cells, ending in `...` when it was cut (the boards' `originals.ta...`).
/// `s` with spaces after it to `width` cells.
pub fn pad(s: &str, width: usize) -> String {
    format!("{s}{}", " ".repeat(width.saturating_sub(cells(s))))
}

pub fn fit(s: &str, max: usize) -> String {
    if cells(s) <= max {
        return s.to_string();
    }
    if max <= 3 {
        return ".".repeat(max);
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > max - 3 {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push_str("...");
    out
}

/// `s` cut from the left: `...src/hecate` (paths that keep their end).
pub fn fit_left(s: &str, max: usize) -> String {
    if cells(s) <= max {
        return s.to_string();
    }
    if max <= 3 {
        return ".".repeat(max);
    }
    let mut kept: Vec<char> = Vec::new();
    let mut used = 0;
    for c in s.chars().rev() {
        let w = c.width().unwrap_or(0);
        if used + w > max - 3 {
            break;
        }
        kept.push(c);
        used += w;
    }
    kept.reverse();
    format!("...{}", kept.into_iter().collect::<String>())
}

/// A path with the home folder as `~`.
pub fn tilde(path: &std::path::Path) -> String {
    let shown = name(path.as_os_str());
    if let Some(home) = std::env::var_os("HOME") {
        let home = name(&home);
        if !home.is_empty() && home != "/" {
            if shown == home {
                return "~".into();
            }
            if let Some(rest) = shown.strip_prefix(&format!("{home}/")) {
                return format!("~/{rest}");
            }
        }
    }
    shown
}

/// The user or group name for an id, from the system's databases.
pub fn user_name(uid: u32) -> String {
    // SAFETY: getpwuid_r writes into our buffers; the result points into them.
    unsafe {
        let mut pw: libc::passwd = std::mem::zeroed();
        let mut buf = vec![0 as libc::c_char; 1024];
        let mut out: *mut libc::passwd = std::ptr::null_mut();
        if libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) == 0 && !out.is_null() {
            return std::ffi::CStr::from_ptr(pw.pw_name)
                .to_string_lossy()
                .into_owned();
        }
    }
    uid.to_string()
}

pub fn group_name(gid: u32) -> String {
    // SAFETY: as in user_name.
    unsafe {
        let mut gr: libc::group = std::mem::zeroed();
        let mut buf = vec![0 as libc::c_char; 4096];
        let mut out: *mut libc::group = std::ptr::null_mut();
        if libc::getgrgid_r(gid, &mut gr, buf.as_mut_ptr(), buf.len(), &mut out) == 0 && !out.is_null() {
            return std::ffi::CStr::from_ptr(gr.gr_name)
                .to_string_lossy()
                .into_owned();
        }
    }
    gid.to_string()
}

/// `2.1 s`, `4 min`, `1 h 20 min`.
pub fn duration(d: std::time::Duration) -> String {
    let s = d.as_secs();
    if s < 10 {
        format!("{:.1} s", d.as_secs_f64())
    } else if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min", s / 60)
    } else {
        format!("{} h {} min", s / 3600, (s % 3600) / 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn sizes_read_like_the_boards() {
        assert_eq!(size(412), "412 B");
        assert_eq!(size(1_677_312), "1.6 MiB");
        assert_eq!(size(18 * 1024), "18 KiB");
        assert_eq!(size(2_254_857_830), "2.1 GiB");
        assert_eq!(grouped(1_677_312), "1 677 312");
    }

    #[test]
    fn modes_read_like_ls() {
        assert_eq!(perms(0o100644, false), "-rw-r--r--");
        assert_eq!(perms(0o040755, false), "drwxr-xr-x");
        assert_eq!(perms(0o120777, true), "lrwxrwxrwx");
        assert_eq!(perms(0o104755, false), "-rwsr-xr-x");
        assert_eq!(perms(0o041777, false), "drwxrwxrwt");
    }

    #[test]
    fn non_utf8_names_are_escaped_not_lost() {
        let n = OsStr::from_bytes(b"caf\xe9\n.txt");
        assert_eq!(name(n), "caf\\xe9\\n.txt");
        assert_eq!(name(OsStr::new("tarn.png")), "tarn.png");
    }

    #[test]
    fn fitting_cuts_with_dots() {
        assert_eq!(fit("originals.tar.zst", 12), "originals...");
        assert_eq!(fit("short", 12), "short");
        assert_eq!(fit_left("crates/hecate/src", 10), "...ate/src");
        assert_eq!(cells("日本"), 4);
    }
}
