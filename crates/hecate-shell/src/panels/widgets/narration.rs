//! The narration line the free display clock and the narrator share (`Narration.js`): one
//! line about now, picked from what is true. It only changes when the hour does.

use super::time::{HOUR, Local, Ms};

/// What the line can talk about.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facts {
    /// Whole hours the machine has been up.
    pub uptime_hours: u64,
    /// What the weather is doing ("light rain"), lowercase.
    pub weather: String,
    /// `Battery.isLowAndNotCharging`.
    pub battery_low: bool,
    /// `Battery.isFullAndCharging`.
    pub battery_full: bool,
    /// The next calendar event: title and start.
    pub next_event: Option<(String, Ms)>,
}

pub fn line(now: &Local, facts: &Facts) -> String {
    let hours = facts.uptime_hours;
    let mut options: Vec<String> = Vec::new();
    if hours >= 3 {
        let span = if hours >= 24 {
            format!("{} days", hours / 24)
        } else {
            format!("{hours} hours")
        };
        options.push(format!(
            "You have been at this for {span}. The tea has gone cold."
        ));
    }
    if facts.battery_low {
        options.push("The battery is thin. The charger is somewhere nearby.".into());
    } else if facts.battery_full {
        options.push("The battery is full. It may be unplugged now.".into());
    }
    let w = &facts.weather;
    if w.contains("rain") || w.contains("drizzle") {
        options.push("It is raining out there. A good reason to stay.".into());
    } else if w.contains("snow") {
        options.push("It is snowing. The world has gone quiet.".into());
    }
    if let Some((title, start)) = &facts.next_event {
        let left = start - now.ms;
        if left > 0 && left < 2 * HOUR {
            options.push(format!("{title} is close. It will not wait for you."));
        }
    }
    match now.hour {
        1..=4 => options.push("It is very late. The code will still be there tomorrow.".into()),
        5..=8 => options.push("The day is new. Nothing has gone wrong yet.".into()),
        22.. => options.push("The evening is nearly spent.".into()),
        _ => {}
    }
    if options.is_empty() {
        options.push("Nothing to report. That is also news.".into());
    }
    let seed = now.year as i64 * 1000 + now.ms.div_euclid(HOUR);
    options.swap_remove(seed.rem_euclid(options.len() as i64) as usize)
}

/// "2d, 5h, 3m"-style uptime from `/proc/uptime`'s first figure, as whole hours.
pub fn uptime_hours(proc_uptime: &str) -> u64 {
    proc_uptime
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .map(|s| (s / 3600.) as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_afternoon() {
        let now = Local::at(Local::make(2026, 11, 8, 14, 0));
        assert_eq!(
            line(&now, &Facts::default()),
            "Nothing to report. That is also news."
        );
    }

    #[test]
    fn picks_from_what_is_true_and_holds_for_the_hour() {
        let now = Local::at(Local::make(2026, 11, 8, 23, 10));
        let facts = Facts {
            uptime_hours: 50,
            weather: "light rain".into(),
            ..Facts::default()
        };
        let a = line(&now, &facts);
        let later = Local::at(Local::make(2026, 11, 8, 23, 50));
        assert_eq!(a, line(&later, &facts));
        let options = [
            "You have been at this for 2 days. The tea has gone cold.",
            "It is raining out there. A good reason to stay.",
            "The evening is nearly spent.",
        ];
        assert!(options.contains(&a.as_str()), "{a}");
    }

    #[test]
    fn a_close_event() {
        let now = Local::at(Local::make(2026, 11, 8, 14, 0));
        let facts = Facts {
            next_event: Some(("Standup".into(), now.ms + HOUR)),
            ..Facts::default()
        };
        assert_eq!(line(&now, &facts), "Standup is close. It will not wait for you.");
    }

    #[test]
    fn uptime() {
        assert_eq!(uptime_hours("10800.5 4000.2\n"), 3);
        assert_eq!(uptime_hours(""), 0);
    }
}
