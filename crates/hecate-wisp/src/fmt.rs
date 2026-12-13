//! How numbers read: the same words and thresholds the bar's ☼ window and the meters widgets use,
//! so a number means the same thing wherever it is drawn.

use haiiro_iced::Ink;
use haiiro_iced::text::cells;

/// Bars turn gold from here...
pub const GOLD_FROM: f32 = 0.70;
/// ...and love from here.
pub const LOVE_FROM: f32 = 0.90;

/// The ink of a bar or a graph cell filled to `fraction`: text, gold from 70%, love from 90%.
pub fn tone(fraction: f32) -> Ink {
    if fraction >= LOVE_FROM {
        Ink::Love
    } else if fraction >= GOLD_FROM {
        Ink::Gold
    } else {
        Ink::Text
    }
}

/// Temperatures: gold from 60°, love from 85°.
pub fn temp_ink(celsius: f32) -> Ink {
    if celsius >= 85. {
        Ink::Love
    } else if celsius >= 60. {
        Ink::Gold
    } else {
        Ink::Text
    }
}

/// `12 K`, `5.2 G`, `212 M`: one letter, a decimal only under ten.
pub fn size(bytes: f64) -> String {
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    let (mut v, mut i) = (bytes.max(0.), 0);
    while v >= 1024. && i < UNITS.len() - 1 {
        v /= 1024.;
        i += 1;
    }
    if i == 0 {
        return format!("{v:.0} B");
    }
    let s = if v < 9.95 {
        format!("{v:.1}")
    } else {
        format!("{v:.0}")
    };
    format!("{} {}", s.strip_suffix(".0").unwrap_or(&s), UNITS[i])
}

/// A size given in KiB (what `/proc` and the sampler use).
pub fn kib(kib: u64) -> String {
    size(kib as f64 * 1024.)
}

/// A disk rate in a table: `210 M/s`, or `0`.
pub fn rate_short(bps: f64) -> String {
    if bps < 512. {
        "0".into()
    } else {
        format!("{}/s", size(bps))
    }
}

/// A network rate: `4.2 MiB/s`, `310 KiB/s`.
pub fn rate_long(bps: f64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let (mut v, mut i) = (bps.max(0.), 0);
    while v >= 1024. && i < UNITS.len() - 1 {
        v /= 1024.;
        i += 1;
    }
    let s = if i == 0 || v >= 9.95 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    };
    format!("{} {}/s", s.strip_suffix(".0").unwrap_or(&s), UNITS[i])
}

/// `38%` from a 0..1 fraction.
pub fn percent(f: f32) -> String {
    format!("{:.0}%", f.clamp(0., 1.) * 100.)
}

/// A process's CPU share in percent of one core, one decimal: `41.2`.
pub fn share(cpu: f32) -> String {
    format!("{:.1}", cpu.max(0.) * 100.)
}

/// `4.6 GHz`.
pub fn ghz(mhz: u32) -> String {
    format!("{:.1} GHz", mhz as f32 / 1000.)
}

/// How long the machine has been up: `3 d 04:12`, or `04:12` within a day.
pub fn uptime(seconds: f64) -> String {
    let s = seconds.max(0.) as u64;
    let (d, h, m) = (s / 86_400, s / 3600 % 24, s / 60 % 60);
    if d > 0 {
        format!("{d} d {h:02}:{m:02}")
    } else {
        format!("{h:02}:{m:02}")
    }
}

/// How long ago: `1 h 32 min`, `5 min`, `12 s`.
pub fn age(seconds: f64) -> String {
    let s = seconds.max(0.) as u64;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s / 60),
        3600..=86_399 => format!("{} h {:02} min", s / 3600, s / 60 % 60),
        _ => format!("{} d {} h", s / 86_400, s / 3600 % 24),
    }
}

/// Cut to `n` cells, ending in `…` when something was cut.
pub fn fit(s: &str, n: usize) -> String {
    if cells(s) <= n {
        return s.to_owned();
    }
    let mut out = String::new();
    for c in s.chars() {
        if cells(&out) + cells(&c.to_string()) + 1 > n {
            break;
        }
        out.push(c);
    }
    if n > 0 {
        out.push('…');
    }
    out
}

/// Padded on the right to `n` cells (cut when longer).
pub fn pad(s: &str, n: usize) -> String {
    let s = fit(s, n);
    let w = cells(&s);
    format!("{s}{}", " ".repeat(n.saturating_sub(w)))
}

/// Padded on the left to `n` cells (cut when longer).
pub fn pad_left(s: &str, n: usize) -> String {
    let s = fit(s, n);
    let w = cells(&s);
    format!("{}{s}", " ".repeat(n.saturating_sub(w)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_like_the_boards() {
        assert_eq!(size(5.2 * 1024. * 1024. * 1024.), "5.2 G");
        assert_eq!(size(212. * 1024. * 1024.), "212 M");
        assert_eq!(size(2. * 1024. * 1024.), "2 M");
        assert_eq!(kib(612 * 1024), "612 M");
        assert_eq!(size(0.), "0 B");
        assert_eq!(size(9.97 * 1024.), "10 K");
    }

    #[test]
    fn rates() {
        assert_eq!(rate_short(0.), "0");
        assert_eq!(rate_short(210. * 1024. * 1024.), "210 M/s");
        assert_eq!(rate_long(4.2 * 1024. * 1024.), "4.2 MiB/s");
        assert_eq!(rate_long(310. * 1024.), "310 KiB/s");
    }

    #[test]
    fn tones_turn_at_70_and_90() {
        assert_eq!(tone(0.69), Ink::Text);
        assert_eq!(tone(0.70), Ink::Gold);
        assert_eq!(tone(0.89), Ink::Gold);
        assert_eq!(tone(0.90), Ink::Love);
    }

    #[test]
    fn times() {
        assert_eq!(uptime(3. * 86_400. + 4. * 3600. + 12. * 60.), "3 d 04:12");
        assert_eq!(uptime(3_600.), "01:00");
        assert_eq!(age(5520.), "1 h 32 min");
        assert_eq!(age(42.), "42 s");
    }

    #[test]
    fn fitting() {
        assert_eq!(fit("deepwell.x86_64", 8), "deepwel…");
        assert_eq!(pad("ab", 4), "ab  ");
        assert_eq!(pad_left("ab", 4), "  ab");
        assert_eq!(share(0.412), "41.2");
    }
}
