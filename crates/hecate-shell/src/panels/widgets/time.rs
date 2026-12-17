//! Local time for the widgets: an instant (milliseconds since the epoch, like a JS `Date`) and
//! its calendar fields in the machine's time zone, through `localtime_r` and `mktime`.

/// Milliseconds since the epoch.
pub type Ms = i64;

pub const HOUR: Ms = 3_600_000;
pub const DAY: Ms = 24 * HOUR;

/// The calendar fields of an instant in local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Local {
    pub ms: Ms,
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
    /// Seconds east of UTC.
    pub offset: i64,
}

pub fn now_ms() -> Ms {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as Ms)
        .unwrap_or(0)
}

impl Local {
    pub fn now() -> Local {
        Local::at(now_ms())
    }

    pub fn at(ms: Ms) -> Local {
        let t = ms.div_euclid(1000) as libc::time_t;
        // SAFETY: `localtime_r` only writes the `tm` we own.
        unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&t, &mut tm).is_null() {
                return Local {
                    ms,
                    ..Local::default()
                };
            }
            Local {
                ms,
                year: tm.tm_year + 1900,
                month: tm.tm_mon.clamp(0, 11) as u32,
                day: tm.tm_mday.max(1) as u32,
                weekday: tm.tm_wday.clamp(0, 6) as u32,
                hour: tm.tm_hour.max(0) as u32,
                minute: tm.tm_min.max(0) as u32,
                second: tm.tm_sec.clamp(0, 59) as u32,
                offset: tm.tm_gmtoff,
            }
        }
    }

    /// `new Date(y, m, d, h, mi)`: local fields to an instant; out-of-range fields roll over.
    pub fn make(year: i32, month: i32, day: i32, hour: i32, minute: i32) -> Ms {
        // SAFETY: `mktime` reads and normalises the `tm` we own.
        unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            tm.tm_year = year - 1900;
            tm.tm_mon = month;
            tm.tm_mday = day;
            tm.tm_hour = hour;
            tm.tm_min = minute;
            tm.tm_isdst = -1;
            let t = libc::mktime(&mut tm);
            t as Ms * 1000
        }
    }

    /// Midnight of this day, plus `days` days, at `hour`:00.
    pub fn day_at(&self, days: i32, hour: i32) -> Ms {
        Local::make(self.year, self.month as i32, self.day as i32 + days, hour, 0)
    }

    /// Seconds into the day, over a day (`SkyMath.dayProgress`).
    pub fn day_progress(&self) -> f32 {
        (self.hour * 3600 + self.minute * 60 + self.second) as f32 / 86400.
    }

    /// `HH:MM`, or `h:MM` with `h12`.
    pub fn hhmm(&self, h12: bool) -> String {
        format!("{}:{:02}", self.hh(h12), self.minute)
    }

    /// The hour, zero-padded, in 12 or 24 hours.
    pub fn hh(&self, h12: bool) -> String {
        let h = if h12 {
            match self.hour % 12 {
                0 => 12,
                h => h,
            }
        } else {
            self.hour
        };
        format!("{h:02}")
    }

    pub fn am(&self) -> bool {
        self.hour < 12
    }

    pub fn weekday_name(&self) -> &'static str {
        DAYS[self.weekday as usize % 7]
    }

    pub fn month_name(&self) -> &'static str {
        MONTHS[self.month as usize % 12]
    }

    /// "tuesday, 8 december" (Qt's "dddd, d MMMM", lowercased).
    pub fn long_date(&self) -> String {
        format!("{}, {} {}", self.weekday_name(), self.day, self.month_name())
    }

    /// "tue 8 dec" (Qt's "ddd d MMM", lowercased).
    pub fn short_date(&self) -> String {
        format!(
            "{} {} {}",
            &self.weekday_name()[..3],
            self.day,
            &self.month_name()[..3]
        )
    }

    /// The day of the year, 1-based (`SkyMath.dayOfYear`).
    pub fn day_of_year(&self) -> u32 {
        let jan0 = Local::make(self.year, 0, 0, 0, 0);
        let today = Local::make(self.year, self.month as i32, self.day as i32, 0, 0);
        ((today - jan0 + HOUR) / DAY) as u32
    }

    pub fn days_in_year(&self) -> u32 {
        let y = self.year;
        if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
            366
        } else {
            365
        }
    }

    /// The ISO 8601 week number (`SkyMath.isoWeek`).
    pub fn iso_week(&self) -> u32 {
        iso_week(self.year, self.month, self.day)
    }
}

const DAYS: [&str; 7] = [
    "sunday",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
];
const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// Days since 1970-01-01 of a proleptic Gregorian date (`month` 0..11).
pub fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let (y, m) = if month < 2 {
        (year as i64 - 1, month as i64 + 13)
    } else {
        (year as i64, month as i64 + 1)
    };
    // Howard Hinnant's algorithm, with March as the first month
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn iso_week(year: i32, month: u32, day: u32) -> u32 {
    let days = days_from_civil(year, month, day);
    // 1970-01-01 was a Thursday: ISO weekday 1 = Monday .. 7 = Sunday
    let weekday = (days + 3).rem_euclid(7) + 1;
    let thursday = days + 4 - weekday;
    // the year that Thursday is in
    let (ty, _, _) = civil_from_days(thursday);
    let jan1 = days_from_civil(ty, 0, 1);
    ((thursday - jan1) / 7 + 1) as u32
}

/// The inverse of [`days_from_civil`]: (year, month 0..11, day).
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, (m - 1) as u32, d as u32)
}

/// "2d 3h", "4h 12m", "7m" (the countdown's span).
pub fn span(ms: Ms) -> String {
    let m = (ms / 60_000).max(0);
    let (d, h, mi) = (m / 1440, m % 1440 / 60, m % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {mi}m")
    } else {
        format!("{mi}m")
    }
}

/// "m:ss" (`TimerService.formatSeconds`).
pub fn mmss(seconds: i64) -> String {
    let s = seconds.max(0);
    format!("{}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_weeks() {
        // 2026-12-08 is a Tuesday in week 50
        assert_eq!(iso_week(2026, 11, 8), 50);
        // 2021-01-01 belongs to 2020's week 53
        assert_eq!(iso_week(2021, 0, 1), 53);
        // 2024-12-30 is week 1 of 2025
        assert_eq!(iso_week(2024, 11, 30), 1);
        assert_eq!(civil_from_days(days_from_civil(2026, 11, 8)), (2026, 11, 8));
        assert_eq!(days_from_civil(1970, 0, 1), 0);
    }

    #[test]
    fn spans() {
        assert_eq!(span(3 * DAY + 2 * HOUR + 59_000), "3d 2h");
        assert_eq!(span(4 * HOUR + 12 * 60_000 + 5_000), "4h 12m");
        assert_eq!(span(7 * 60_000), "7m");
        assert_eq!(span(-5), "0m");
        assert_eq!(mmss(1500), "25:00");
        assert_eq!(mmss(61), "1:01");
    }

    #[test]
    fn local_fields_round_trip() {
        let t = Local::make(2026, 11, 8, 9, 15);
        let l = Local::at(t);
        assert_eq!((l.year, l.month, l.day, l.hour, l.minute), (2026, 11, 8, 9, 15));
        assert_eq!(l.day_of_year(), 342);
        assert_eq!(l.days_in_year(), 365);
        assert_eq!(l.long_date(), "tuesday, 8 december");
        assert_eq!(l.short_date(), "tue 8 dec");
        assert_eq!(l.hhmm(false), "09:15");
        let pm = Local::at(Local::make(2026, 11, 8, 0, 5));
        assert_eq!(pm.hh(true), "12");
        assert!(pm.am());
    }
}
