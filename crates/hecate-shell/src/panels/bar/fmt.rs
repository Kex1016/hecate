//! The bar's words: app names as hecate's frames write them, window labels, durations, and
//! the clock in Qt's format strings (`time.format` is shared with the QML shell). Plain
//! functions, so they are tested without a display.

/// The local time, split up (from `localtime_r`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Now {
    pub year: i32,
    /// 0..11.
    pub month: u32,
    /// 1..31.
    pub day: u32,
    /// 0 = Sunday.
    pub weekday: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl Now {
    /// The clock now, in the machine's time zone.
    pub fn local() -> Now {
        // SAFETY: `time` with a null pointer only returns.
        Now::at(unsafe { libc::time(std::ptr::null_mut()) })
    }

    /// The clock at a moment in Unix seconds.
    pub fn at(t: i64) -> Now {
        // SAFETY: `localtime_r` writes the `tm` we own.
        unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&t, &mut tm).is_null() {
                return Now::default();
            }
            Now {
                year: tm.tm_year + 1900,
                month: tm.tm_mon.clamp(0, 11) as u32,
                day: tm.tm_mday.max(1) as u32,
                weekday: tm.tm_wday.clamp(0, 6) as u32,
                hour: tm.tm_hour.max(0) as u32,
                minute: tm.tm_min.max(0) as u32,
                second: tm.tm_sec.clamp(0, 59) as u32,
            }
        }
    }
}

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const DAYS_LONG: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const MONTHS_LONG: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// A time or date in one of Qt's format strings (`hh:mm`, `h:mm AP`, `ddd d MMM`), as
/// `QLocale("en_GB").toString(date, format)` writes it. Text in single quotes is copied.
pub fn qt_format(now: &Now, format: &str) -> String {
    let twelve =
        format.contains("AP") || format.contains("ap") || format.contains('A') || format.contains('a');
    let hour = if twelve {
        match now.hour % 12 {
            0 => 12,
            h => h,
        }
    } else {
        now.hour
    };
    let chars: Vec<char> = format.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' {
            let mut j = i + 1;
            while j < chars.len() && chars[j] != '\'' {
                out.push(chars[j]);
                j += 1;
            }
            i = j + 1;
            continue;
        }
        let mut n = 1;
        while i + n < chars.len() && chars[i + n] == c {
            n += 1;
        }
        let pad = |v: u32| format!("{v:02}");
        match (c, n) {
            ('h' | 'H', 1) => out.push_str(&(if c == 'H' { now.hour } else { hour }).to_string()),
            ('h' | 'H', _) => out.push_str(&pad(if c == 'H' { now.hour } else { hour })),
            ('m', 1) => out.push_str(&now.minute.to_string()),
            ('m', _) => out.push_str(&pad(now.minute)),
            ('s', 1) => out.push_str(&now.second.to_string()),
            ('s', _) => out.push_str(&pad(now.second)),
            ('A', _) => out.push_str(if now.hour < 12 { "AM" } else { "PM" }),
            ('a', _) => out.push_str(if now.hour < 12 { "am" } else { "pm" }),
            ('d', 1) => out.push_str(&now.day.to_string()),
            ('d', 2) => out.push_str(&pad(now.day)),
            ('d', 3) => out.push_str(DAYS[now.weekday as usize]),
            ('d', _) => out.push_str(DAYS_LONG[now.weekday as usize]),
            ('M', 1) => out.push_str(&(now.month + 1).to_string()),
            ('M', 2) => out.push_str(&pad(now.month + 1)),
            ('M', 3) => out.push_str(MONTHS[now.month as usize]),
            ('M', _) => out.push_str(MONTHS_LONG[now.month as usize]),
            ('y', 2) => out.push_str(&format!("{:02}", now.year.rem_euclid(100))),
            ('y', _) => out.push_str(&now.year.to_string()),
            _ => {
                for _ in 0..n {
                    out.push(c);
                }
            }
        }
        // "AP" and "ap" are one token.
        if (c == 'A' && chars.get(i + n) == Some(&'P')) || (c == 'a' && chars.get(i + n) == Some(&'p')) {
            n += 1;
        }
        i += n;
    }
    out
}

/// The bar's clock format: `time.format`, with `:ss` added after the minutes when
/// `time.secondPrecision` is on and the format has no seconds.
pub fn clock_format(format: &str, seconds: bool) -> String {
    let f = if format.is_empty() { "hh:mm" } else { format };
    if seconds && !f.contains("ss") {
        f.replacen("mm", "mm:ss", 1)
    } else {
        f.to_owned()
    }
}

/// `s` kept to its last `max` characters, `…` in front when cut (QML's `Text.ElideLeft`: the
/// end of a path says the most).
pub fn elide_left(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max || max == 0 {
        return s.to_owned();
    }
    let tail: String = s.chars().skip(n - (max - 1)).collect();
    format!("…{tail}")
}

/// Control characters and runs of white space become single spaces (`BarState.oneLine`).
pub fn one_line(s: &str) -> String {
    s.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The last part of a reverse-DNS app id in lower case (`org.gnome.Nautilus` is `nautilus`),
/// as hecate's `render/label.rs` names windows.
pub fn app_name(app_id: &str) -> String {
    let id = app_id.strip_suffix(".desktop").unwrap_or(app_id);
    let parts: Vec<&str> = id.split('.').collect();
    let last = parts.last().copied().unwrap_or("");
    let letter = last
        .chars()
        .next()
        .is_some_and(|c| c.is_alphabetic() && c.to_lowercase().ne(c.to_uppercase()));
    let name = if parts.len() >= 3 && letter { last } else { id };
    one_line(name).to_lowercase()
}

/// A window as its frame labels it: `app: title`, or whichever is there.
pub fn window_label(app_id: &str, title: &str) -> String {
    let app = app_name(app_id);
    let t = one_line(title);
    if !app.is_empty() && !t.is_empty() && t.to_lowercase() != app {
        format!("{app}: {t}")
    } else if !app.is_empty() {
        app
    } else {
        t
    }
}

/// `5h 40m`, `12m`.
pub fn duration(seconds: i64) -> String {
    let s = seconds.max(0);
    let (h, m) = (s / 3600, (s % 3600) / 60);
    if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    }
}

/// `1:23`.
pub fn clock(seconds: i64) -> String {
    let s = seconds.max(0);
    format!("{}:{:02}", s / 60, s % 60)
}

/// The month grid for the calendar window, Monday first: `(day, in this month)` for 6 weeks
/// or fewer, whole weeks only.
pub fn month_grid(year: i32, month: u32) -> Vec<(u32, bool)> {
    let days_in = |y: i32, m: u32| -> u32 {
        match m {
            1 => {
                if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                    29
                } else {
                    28
                }
            }
            3 | 5 | 8 | 10 => 30,
            _ => 31,
        }
    };
    // Weekday of the 1st (0 = Monday), Sakamoto's method.
    let t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if month < 2 { year - 1 } else { year };
    let sunday0 = (y + y / 4 - y / 100 + y / 400 + t[month as usize] + 1).rem_euclid(7) as u32;
    let first = (sunday0 + 6) % 7;
    let (py, pm) = if month == 0 {
        (year - 1, 11)
    } else {
        (year, month - 1)
    };
    let prev = days_in(py, pm);
    let this = days_in(year, month);
    let mut out: Vec<(u32, bool)> = (0..first).map(|i| (prev - first + 1 + i, false)).collect();
    out.extend((1..=this).map(|d| (d, true)));
    let mut next = 1;
    while !out.len().is_multiple_of(7) {
        out.push((next, false));
        next += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(h: u32, m: u32, s: u32) -> Now {
        Now {
            year: 2026,
            month: 11,
            day: 8,
            weekday: 2,
            hour: h,
            minute: m,
            second: s,
        }
    }

    #[test]
    fn qt_formats() {
        assert_eq!(qt_format(&at(9, 5, 7), "hh:mm"), "09:05");
        assert_eq!(qt_format(&at(21, 34, 0), "h:mm AP"), "9:34 PM");
        assert_eq!(qt_format(&at(0, 1, 0), "h:mm ap"), "12:01 am");
        assert_eq!(qt_format(&at(9, 5, 7), "hh:mm:ss"), "09:05:07");
        assert_eq!(qt_format(&at(9, 5, 7), "ddd d MMM").to_lowercase(), "tue 8 dec");
        assert_eq!(qt_format(&at(9, 5, 7), "dd/MM/yyyy"), "08/12/2026");
        assert_eq!(qt_format(&at(9, 5, 7), "'at' hh"), "at 09");
    }

    #[test]
    fn seconds_added_once() {
        assert_eq!(clock_format("hh:mm", true), "hh:mm:ss");
        assert_eq!(clock_format("hh:mm:ss", true), "hh:mm:ss");
        assert_eq!(clock_format("", false), "hh:mm");
    }

    #[test]
    fn names_like_the_frames() {
        assert_eq!(app_name("org.gnome.Nautilus"), "nautilus");
        assert_eq!(app_name("kitty"), "kitty");
        assert_eq!(app_name("zen.desktop"), "zen");
        assert_eq!(app_name("com.github.x.1"), "com.github.x.1");
        assert_eq!(window_label("kitty", "~/src/hecate"), "kitty: ~/src/hecate");
        assert_eq!(window_label("kitty", "Kitty"), "kitty");
        assert_eq!(window_label("", "a\n b"), "a b");
    }

    #[test]
    fn durations() {
        assert_eq!(duration(20_400), "5h 40m");
        assert_eq!(duration(720), "12m");
        assert_eq!(clock(83), "1:23");
    }

    #[test]
    fn december_2026_starts_on_tuesday() {
        let g = month_grid(2026, 11);
        assert_eq!(g[0], (30, false));
        assert_eq!(g[1], (1, true));
        assert_eq!(g.len() % 7, 0);
        assert_eq!(g.iter().filter(|(_, m)| *m).count(), 31);
        let feb = month_grid(2028, 1);
        assert_eq!(feb.iter().filter(|(_, m)| *m).count(), 29);
    }
}
