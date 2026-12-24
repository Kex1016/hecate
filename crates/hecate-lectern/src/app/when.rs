//! Dates as Lectern writes them: "21 dec, 23:10".

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

fn local(secs: i64) -> libc::tm {
    // SAFETY: `localtime_r` writes only the struct it is given, and an empty one is a valid one.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&(secs as libc::time_t), &mut tm);
        tm
    }
}

fn month(index: i32) -> &'static str {
    MONTHS[index.clamp(0, 11) as usize]
}

/// "21 dec, 23:10" in the local time, with the year when it isn't this one.
pub fn moment(secs: i64, now: i64) -> String {
    let t = local(secs);
    format!("{}, {:02}:{:02}", day(secs, now), t.tm_hour, t.tm_min)
}

/// "21 dec", or "21 dec 2025".
pub fn day(secs: i64, now: i64) -> String {
    let (t, today) = (local(secs), local(now));
    let day = format!("{} {}", t.tm_mday, month(t.tm_mon));
    if t.tm_year == today.tm_year {
        day
    } else {
        format!("{day} {}", t.tm_year + 1900)
    }
}

/// A date as a PDF has it, `D:20261221231000+01'00'`, in the words above. What isn't one is shown
/// as it is.
pub fn from_pdf(date: &str) -> String {
    let digits: Vec<i32> = date
        .strip_prefix("D:")
        .unwrap_or(date)
        .chars()
        .map_while(|c| c.to_digit(10))
        .map(|d| d as i32)
        .collect();
    let number = |from: usize, len: usize| {
        let part = digits.get(from..from + len)?;
        Some(part.iter().fold(0, |n, d| n * 10 + d))
    };
    let (Some(year), Some(m @ 1..=12), Some(d @ 1..=31)) = (number(0, 4), number(4, 2), number(6, 2)) else {
        return match number(0, 4) {
            Some(year) if digits.len() < 6 => year.to_string(),
            _ => date.to_owned(),
        };
    };
    let day = format!("{d} {} {year}", month(m - 1));
    match (number(8, 2), number(10, 2)) {
        (Some(h @ 0..=23), Some(min @ 0..=59)) => format!("{day}, {h:02}:{min:02}"),
        _ => day,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_from_a_pdf() {
        assert_eq!(from_pdf("D:20261221231000+01'00'"), "21 dec 2026, 23:10");
        assert_eq!(from_pdf("D:20260102"), "2 jan 2026");
        assert_eq!(from_pdf("20260102"), "2 jan 2026");
        assert_eq!(from_pdf("D:2026"), "2026");
        assert_eq!(from_pdf("D:20269999"), "D:20269999");
        assert_eq!(from_pdf("yesterday"), "yesterday");
    }

    #[test]
    fn the_year_is_only_said_when_it_is_another() {
        let now = 1_798_000_000;
        assert!(!day(now, now).contains("2026"));
        assert!(day(now - 800 * 86_400, now).contains("202"));
        assert!(moment(now, now).contains(", "));
    }
}
