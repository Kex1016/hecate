//! Which player the shell shows: the QML shell's `playerPriority.js`, ported with its checks.
//!
//! Spotify and Cider (an Apple Music frontend) come first, whichever of them played last. A
//! browser, mpv or anything else is only picked when neither is open (on the bus, playing or
//! not). Inside each group: the one playing now, then the one that played most recently, then
//! bus order.

/// What ranking looks at.
pub trait Rankable {
    fn identity(&self) -> &str;
    fn desktop_entry(&self) -> &str;
    fn bus_name(&self) -> &str;
    fn is_playing(&self) -> bool;
    /// ms of its last start or stop, 0 if never.
    fn stamp(&self) -> i64;
    /// Its position on the bus.
    fn order(&self) -> usize;
}

const MUSIC_APPS: [&str; 2] = ["spotify", "cider"];

fn haystack(p: &impl Rankable) -> String {
    format!("{} {} {}", p.identity(), p.desktop_entry(), p.bus_name()).to_lowercase()
}

/// Spotify or Cider, whatever the packaging calls them.
pub fn is_music_app(p: &impl Rankable) -> bool {
    let h = haystack(p);
    MUSIC_APPS.iter().any(|m| h.contains(m))
}

/// Best first.
pub fn rank<P: Rankable>(players: &mut [P]) {
    players.sort_by(|a, b| {
        is_music_app(b)
            .cmp(&is_music_app(a))
            .then(b.is_playing().cmp(&a.is_playing()))
            .then(b.stamp().cmp(&a.stamp()))
            .then(a.order().cmp(&b.order()))
    });
}

/// The short lowercase name on a player chip: `spotify`, `cider`, `zen`, `mpv`.
pub fn short_name(identity: &str, bus_name: &str) -> String {
    let mut name = identity.trim().to_lowercase();
    if name.is_empty() {
        let bus = bus_name.to_lowercase();
        let bus = bus
            .strip_prefix("org.mpris.mediaplayer2.")
            .unwrap_or(&bus)
            .to_owned();
        name = match bus.rfind(".instance") {
            Some(i) if bus[i + 9..].chars().all(|c| c.is_ascii_digit()) => bus[..i].to_owned(),
            _ => bus,
        };
    }
    let name = name.strip_prefix("mozilla ").unwrap_or(&name).to_owned();
    let mut name = name.as_str();
    for suffix in [" web browser", " browser", " media player"] {
        if let Some(s) = name.strip_suffix(suffix) {
            name = s;
            break;
        }
    }
    name.split_whitespace()
        .next()
        .map(str::to_owned)
        .unwrap_or_else(|| "player".into())
}

/// Buses that copy another player or aren't one (the QML shell's `isRealPlayer`).
/// `plasma_integration`: plasma-browser-integration is on the bus, so the browsers' own
/// players are its duplicates.
pub fn is_real_player(bus_name: &str, plasma_integration: bool) -> bool {
    let firefox_or_chromium = bus_name.starts_with("org.mpris.MediaPlayer2.firefox")
        || bus_name.starts_with("org.mpris.MediaPlayer2.chromium");
    !(plasma_integration && firefox_or_chromium)
        && !bus_name.starts_with("org.mpris.MediaPlayer2.playerctld")
        && !(bus_name.ends_with(".mpd") && !bus_name.ends_with("MediaPlayer2.mpd"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone)]
    struct P(&'static str, &'static str, bool, i64, usize);

    impl Rankable for P {
        fn identity(&self) -> &str {
            self.0
        }
        fn desktop_entry(&self) -> &str {
            ""
        }
        fn bus_name(&self) -> &str {
            self.1
        }
        fn is_playing(&self) -> bool {
            self.2
        }
        fn stamp(&self) -> i64 {
            self.3
        }
        fn order(&self) -> usize {
            self.4
        }
    }

    fn names(mut v: Vec<P>) -> Vec<&'static str> {
        rank(&mut v);
        v.iter().map(|p| p.0).collect()
    }

    // The cases of playerPriority.test.mjs.
    #[test]
    fn music_apps_beat_a_playing_browser() {
        let v = vec![
            P("Zen", "org.mpris.MediaPlayer2.zen", true, 50, 0),
            P("Spotify", "org.mpris.MediaPlayer2.spotify", false, 10, 1),
        ];
        assert_eq!(names(v), vec!["Spotify", "Zen"]);
    }

    #[test]
    fn between_music_apps_the_playing_then_latest_wins() {
        let v = vec![
            P("Spotify", "org.mpris.MediaPlayer2.spotify", false, 30, 0),
            P("Cider", "org.mpris.MediaPlayer2.cider", false, 40, 1),
        ];
        assert_eq!(names(v.clone()), vec!["Cider", "Spotify"]);
        let mut v = v;
        v[0].2 = true;
        assert_eq!(names(v), vec!["Spotify", "Cider"]);
    }

    #[test]
    fn others_by_playing_stamp_then_order() {
        let v = vec![
            P("mpv", "org.mpris.MediaPlayer2.mpv", false, 0, 0),
            P("Zen", "org.mpris.MediaPlayer2.zen", false, 0, 1),
            P("VLC", "org.mpris.MediaPlayer2.vlc", false, 5, 2),
        ];
        assert_eq!(names(v), vec!["VLC", "mpv", "Zen"]);
    }

    #[test]
    fn chip_names() {
        assert_eq!(short_name("Spotify", ""), "spotify");
        assert_eq!(short_name("Mozilla Firefox", ""), "firefox");
        assert_eq!(short_name("Zen Browser", ""), "zen");
        assert_eq!(short_name("VLC media player", ""), "vlc");
        assert_eq!(short_name("", "org.mpris.MediaPlayer2.mpv.instance123"), "mpv");
        assert_eq!(short_name("  ", ""), "player");
    }

    #[test]
    fn duplicates_are_filtered() {
        assert!(!is_real_player("org.mpris.MediaPlayer2.playerctld", false));
        assert!(!is_real_player(
            "org.mpris.MediaPlayer2.firefox.instance_1_2",
            true
        ));
        assert!(is_real_player(
            "org.mpris.MediaPlayer2.firefox.instance_1_2",
            false
        ));
        assert!(!is_real_player("org.mpris.MediaPlayer2.foo.mpd", false));
        assert!(is_real_player("org.mpris.MediaPlayer2.mpd", false));
    }
}
