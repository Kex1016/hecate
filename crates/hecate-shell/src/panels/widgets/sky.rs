//! Moon and sun arithmetic for the sky widget (`SkyMath.js`). No network: everything comes
//! from the date and, for sunrise and sunset, a latitude and longitude (without one: sunrise
//! 06:00, sunset 18:00 local).

use std::f64::consts::PI;

use super::time::{DAY, HOUR, Local, Ms};

pub const SYNODIC: f64 = 29.530588853;
const CHALDEAN: [&str; 7] = ["saturn", "jupiter", "mars", "sun", "venus", "mercury", "moon"];
/// The ruler of the first hour of each weekday, Sunday first.
const DAY_RULER: [&str; 7] = ["sun", "moon", "mars", "mercury", "jupiter", "venus", "saturn"];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moon {
    /// Days since the new moon.
    pub age: f64,
    /// 0..1.
    pub illum: f64,
    pub name: &'static str,
}

impl Moon {
    pub fn waxing(&self) -> bool {
        self.age < SYNODIC / 2.
    }

    /// The window form's glyph.
    pub fn glyph(&self) -> &'static str {
        match self.name {
            "new moon" => "○",
            "full moon" => "●",
            _ => "☾",
        }
    }

    /// The window form's line about it.
    pub fn line(&self) -> &'static str {
        match self.name {
            "new moon" => "The sky is dark and the stars are loud.",
            "waxing crescent" => "The moon is a thin smile tonight.",
            "first quarter" => "Half a moon, and the other half is keeping a secret.",
            "waxing gibbous" => "The moon is nearly there. Nearly.",
            "full moon" => "Full moon. Somebody somewhere is howling.",
            "waning gibbous" => "The moon is letting go, slowly.",
            "last quarter" => "Half a moon, drifting off to bed.",
            "waning crescent" => "A last sliver of moon before the dark.",
            _ => "",
        }
    }
}

pub fn moon(ms: Ms) -> Moon {
    let jd = ms as f64 / 86_400_000. + 2_440_587.5;
    let age = ((jd - 2_451_550.1) % SYNODIC + SYNODIC) % SYNODIC;
    let illum = (1. - (2. * PI * age / SYNODIC).cos()) / 2.;
    let name = match age {
        a if a < 1.85 => "new moon",
        a if a < 5.54 => "waxing crescent",
        a if a < 9.22 => "first quarter",
        a if a < 12.91 => "waxing gibbous",
        a if a < 16.61 => "full moon",
        a if a < 20.3 => "waning gibbous",
        a if a < 23.99 => "last quarter",
        a if a < 27.68 => "waning crescent",
        _ => "new moon",
    };
    Moon { age, illum, name }
}

/// Where the sun is reckoned from.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Location {
    pub lat: f64,
    pub lon: f64,
}

/// Sunrise and sunset (NOAA's approximation) for the local calendar day of `day`, or `None`
/// at polar latitudes.
pub fn sun(day: &Local, loc: Location) -> Option<(Ms, Ms)> {
    let n = day.day_of_year() as f64;
    let g = 2. * PI / 365. * (n - 1.);
    let eq = 229.18
        * (0.000075 + 0.001868 * g.cos()
            - 0.032077 * g.sin()
            - 0.014615 * (2. * g).cos()
            - 0.040849 * (2. * g).sin());
    let decl = 0.006918 - 0.399912 * g.cos() + 0.070257 * g.sin() - 0.006758 * (2. * g).cos()
        + 0.000907 * (2. * g).sin()
        - 0.002697 * (3. * g).cos()
        + 0.00148 * (3. * g).sin();
    let r = PI / 180.;
    let c = (90.833 * r).cos() / ((loc.lat * r).cos() * decl.cos()) - (loc.lat * r).tan() * decl.tan();
    if !(-1. ..=1.).contains(&c) {
        return None;
    }
    let ha = c.acos() / r;
    let base = super::time::days_from_civil(day.year, day.month, day.day) * DAY;
    let mut rise = base + ((720. - 4. * (loc.lon + ha) - eq) * 60_000.) as Ms;
    let mut set = base + ((720. - 4. * (loc.lon - ha) - eq) * 60_000.) as Ms;
    // keep both on the calendar day the user is living in
    let day_start = day.day_at(0, 0);
    while rise - day_start > DAY * 3 / 4 {
        rise -= DAY;
        set -= DAY;
    }
    while rise - day_start < -DAY / 4 {
        rise += DAY;
        set += DAY;
    }
    Some((rise, set))
}

/// Sunrise and sunset, or 06:00 and 18:00 without a location (or at polar latitudes).
pub fn sun_day(day: &Local, loc: Option<Location>) -> (Ms, Ms) {
    if let Some(s) = loc.and_then(|l| sun(day, l)) {
        return s;
    }
    (day.day_at(0, 6), day.day_at(0, 18))
}

/// What the sky shows now.
#[derive(Debug, Clone, PartialEq)]
pub struct Sky {
    pub is_day: bool,
    pub planet: &'static str,
    pub planet_until: Ms,
    pub next_set: Ms,
    pub next_rise: Ms,
    /// 0..1 along the arc: sunrise to sunset by day, sunset to sunrise by night.
    pub progress: f32,
}

pub fn sky(now: Ms, loc: Option<Location>) -> Sky {
    let today = Local::at(now);
    let mut events: Vec<(Ms, bool)> = Vec::new();
    for k in -1..=1 {
        let noon = Local::at(today.day_at(k, 12));
        let (rise, set) = sun_day(&noon, loc);
        events.push((rise, true));
        events.push((set, false));
    }
    events.sort_by_key(|e| e.0);
    let mut i = 0;
    while i < events.len() - 2 && events[i + 1].0 <= now {
        i += 1;
    }
    let (from, to) = (events[i], events[i + 1]);
    let is_day = from.1;
    // the weekday that rules the hours is the one the last sunrise fell on
    let sunrise_at = if is_day {
        from.0
    } else if i > 0 {
        events[i - 1].0
    } else {
        from.0 - 12 * HOUR
    };
    let len = (to.0 - from.0) as f64 / 12.;
    let k = (((now - from.0) as f64 / len).floor() as i64).clamp(0, 11);
    let hour_no = if is_day { 0 } else { 12 } + k;
    let ruler = DAY_RULER[Local::at(sunrise_at).weekday as usize];
    let start = CHALDEAN.iter().position(|p| *p == ruler).unwrap_or(0);
    let planet = CHALDEAN[(start + hour_no as usize) % 7];
    let next = |rise: bool| {
        events
            .iter()
            .find(|e| e.0 > now && e.1 == rise)
            .map(|e| e.0)
            .unwrap_or(now)
    };
    let progress = ((now - from.0) as f32 / (to.0 - from.0).max(1) as f32).clamp(0., 1.);
    Sky {
        is_day,
        planet,
        planet_until: from.0 + ((k + 1) as f64 * len) as Ms,
        next_set: next(false),
        next_rise: next(true),
        progress,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moon_phases() {
        // the reference new moon, 2000-01-06 18:14 UTC
        let new = moon(((2_451_550.1 - 2_440_587.5) * 86_400_000.) as i64);
        assert_eq!(new.name, "new moon");
        assert!(new.illum < 0.01);
        let full = moon(((2_451_550.1 + SYNODIC / 2. + 0.5 - 2_440_587.5) * 86_400_000.) as i64);
        assert_eq!(full.name, "full moon");
        assert!(full.illum > 0.98);
        assert!(!full.waxing());
    }

    #[test]
    fn without_a_location_the_day_is_six_to_six() {
        let morning = Local::make(2026, 5, 21, 9, 0);
        let s = sky(morning, None);
        assert!(s.is_day);
        assert_eq!(Local::at(s.next_set).hour, 18);
        assert_eq!(Local::at(s.next_rise).hour, 6);
        // 3 of 12 hours in
        assert!((s.progress - 0.25).abs() < 0.01);
        let night = sky(Local::make(2026, 5, 21, 23, 0), None);
        assert!(!night.is_day);
    }

    #[test]
    fn planetary_hours() {
        // Sunday's first hour after sunrise belongs to the sun
        let sunday = Local::make(2026, 11, 6, 6, 30);
        assert_eq!(Local::at(sunday).weekday, 0);
        assert_eq!(sky(sunday, None).planet, "sun");
        // the next hour is venus (the Chaldean order after the sun)
        assert_eq!(sky(Local::make(2026, 11, 6, 7, 30), None).planet, "venus");
    }

    #[test]
    fn polar_night_falls_back() {
        let day = Local::at(Local::make(2026, 11, 21, 12, 0));
        assert_eq!(sun(&day, Location { lat: 85., lon: 0. }), None);
        let (rise, _) = sun_day(&day, Some(Location { lat: 85., lon: 0. }));
        assert_eq!(Local::at(rise).hour, 6);
    }
}
