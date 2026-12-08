//! The equalizer's "Auto" (`EqualizerAutoService.qml`): follow the playing track's genre and
//! switch the preset to match. Neither Spotify nor a browser says the genre over MPRIS, so
//! `equalizer.sh` looks the tags up on Last.fm; this maps those (messy, crowdsourced) tags to
//! one of the built-in presets. Every tag votes, so one noisy top tag can't decide alone.

/// Tag substring to preset, in the order a tag is tried: the first key a tag contains is the
/// one that counts, so a compound key goes before a broader one that would disagree.
pub const GENRE_PRESETS: &[(&str, &str)] = &[
    // Rock and its harder/punkier relatives.
    ("metal", "Rock"),
    ("punk", "Rock"),
    ("grunge", "Rock"),
    ("emo", "Rock"),
    ("screamo", "Rock"),
    ("ska", "Rock"),
    ("rock", "Rock"),
    // Orchestral and acoustic-ensemble genres.
    ("classical", "Classic"),
    ("orchestra", "Classic"),
    ("orchestral", "Classic"),
    ("opera", "Classic"),
    ("baroque", "Classic"),
    ("symphony", "Classic"),
    ("soundtrack", "Classic"),
    // Jazz, plus other mellow genres that suit its gentle curve.
    ("jazz", "Jazz"),
    ("blues", "Jazz"),
    ("swing", "Jazz"),
    ("bossa nova", "Jazz"),
    ("lounge", "Jazz"),
    ("trip hop", "Jazz"),
    ("ambient", "Jazz"),
    ("chillout", "Jazz"),
    ("downtempo", "Jazz"),
    ("lo-fi", "Jazz"),
    ("lofi", "Jazz"),
    // Bass-forward and rhythm-driven genres.
    ("hip hop", "Bass"),
    ("hip-hop", "Bass"),
    ("rap", "Bass"),
    ("trap", "Bass"),
    ("edm", "Bass"),
    ("electronic", "Bass"),
    ("house", "Bass"),
    ("techno", "Bass"),
    ("dubstep", "Bass"),
    ("dnb", "Bass"),
    ("d&b", "Bass"),
    ("reggae", "Bass"),
    ("dub", "Bass"),
    ("grime", "Bass"),
    ("funk", "Bass"),
    ("disco", "Bass"),
    ("afrobeat", "Bass"),
    ("synthwave", "Bass"),
    ("bass", "Bass"),
    // Vocal-forward genres.
    ("acoustic", "Vocal"),
    ("folk", "Vocal"),
    ("singer-songwriter", "Vocal"),
    ("a cappella", "Vocal"),
    ("country", "Vocal"),
    ("gospel", "Vocal"),
    ("choir", "Vocal"),
    ("soul", "Vocal"),
    ("r&b", "Vocal"),
    ("rnb", "Vocal"),
    ("vocal", "Vocal"),
    // Catch-all: k-pop, j-pop, synth-pop and so on contain "pop" already.
    ("pop", "Pop"),
];

/// A key that is a risky substring of a very common non-genre tag ("male vocalists", "double
/// bass") skips tags that look like these.
pub const FALSE_POSITIVES: &[(&str, &[&str])] = &[
    ("vocal", &["vocalist"]),
    (
        "bass",
        &[
            "double bass",
            "upright bass",
            "bass guitar",
            "bassist",
            "bass player",
        ],
    ),
];

/// Only these players are reacted to: a random video in some other app doesn't yank the EQ.
pub const ALLOWED_PLAYERS: &[&str] = &["spotify", "firefox"];

/// A browser only counts while its page is from one of these hosts.
pub const RESTRICTED: &[(&str, &[&str])] = &[("firefox", &["youtube.com"])];

/// Whether Auto reacts to this player (`isEligiblePlayer`): its identity is allowed and, for a
/// browser, the page is a music site.
pub fn eligible(identity: &str, url: &str) -> bool {
    let identity = identity.to_lowercase();
    if !ALLOWED_PLAYERS.iter().any(|a| identity.contains(a)) {
        return false;
    }
    let url = url.to_lowercase();
    for (key, hosts) in RESTRICTED {
        if identity.contains(key) {
            return hosts.iter().any(|h| url.contains(h));
        }
    }
    true
}

/// Votes of one tag list: the top tag counts most, decaying down the list. `multiplier` lets
/// the track's own tags outweigh the artist's.
pub fn score_tag_group(tags: &[String], multiplier: i64, scores: &mut Vec<(String, i64)>) {
    for (i, tag) in tags.iter().enumerate() {
        let lower = tag.to_lowercase();
        if lower.is_empty() {
            continue;
        }
        let weight = (tags.len() - i) as i64;
        for (key, preset) in GENRE_PRESETS {
            if !lower.contains(key) {
                continue;
            }
            let excluded = FALSE_POSITIVES
                .iter()
                .find(|(k, _)| k == key)
                .is_some_and(|(_, bad)| bad.iter().any(|b| lower.contains(b)));
            if excluded {
                continue;
            }
            match scores.iter_mut().find(|(p, _)| p == preset) {
                Some((_, s)) => *s += weight * multiplier,
                None => scores.push(((*preset).to_owned(), weight * multiplier)),
            }
            // the first matching keyword per tag only
            break;
        }
    }
}

/// The preset that comes out on top of the blend of track and artist tags, or `None` when
/// nothing matched (no key, unknown artist, no network): the current preset stays.
pub fn preset_for_tags(artist_tags: &[String], track_tags: &[String]) -> Option<String> {
    let mut scores = Vec::new();
    score_tag_group(track_tags, 3, &mut scores);
    score_tag_group(artist_tags, 1, &mut scores);
    let mut best: Option<(String, i64)> = None;
    for (preset, score) in scores {
        if score > best.as_ref().map_or(0, |(_, s)| *s) {
            best = Some((preset, score));
        }
    }
    best.map(|(p, _)| p)
}

/// "Artist - Title" out of a YouTube tab title, as a last resort when the player gives no
/// artist field. A guess, not a signal: a wrong one only makes Last.fm return no tags.
pub fn derive_youtube_artist_track(raw: &str) -> Option<(String, String)> {
    let mut t = raw.trim();
    // a leading unread-count badge "(784) "
    if let Some(rest) = t.strip_prefix('(')
        && let Some(end) = rest.find(')')
        && !rest[..end].is_empty()
        && rest[..end].chars().all(|c| c.is_ascii_digit())
    {
        t = rest[end + 1..].trim_start();
    }
    // the trailing " - YouTube"
    if t.len() >= 7 && t.is_char_boundary(t.len() - 7) && t[t.len() - 7..].eq_ignore_ascii_case("youtube") {
        let head = t[..t.len() - 7].trim_end();
        if let Some(h) = head.strip_suffix('-') {
            t = h.trim_end();
        }
    }
    let t = t.trim();
    if t.is_empty() {
        return None;
    }
    let (artist, rest) = t.split_once(" - ")?;
    let artist = artist.trim();
    let track = strip_noise(rest.trim()).trim().to_owned();
    if artist.is_empty() || track.is_empty() {
        return None;
    }
    Some((artist.to_owned(), track))
}

/// Takes "(Lyrics)", "[Official Music Video]" and the like out of an upload title.
fn strip_noise(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(open) = rest.find(['[', '(']) {
        let after = &rest[open + 1..];
        match after.find([']', ')']) {
            Some(close) if is_noise(&after[..close]) => {
                out.push_str(&rest[..open]);
                rest = &after[close + 1..];
            }
            _ => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn is_noise(inner: &str) -> bool {
    let mut w = inner.trim_end();
    let lower = w.to_lowercase();
    w = lower.as_str();
    if let Some(r) = w.strip_prefix("official") {
        w = r.trim_start();
    }
    if let Some(r) = w.strip_prefix("music") {
        w = r.trim_start();
    }
    ["video", "audio", "lyrics", "lyric", "visualizer", "hd", "4k"].contains(&w)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(t: &[&str]) -> Vec<String> {
        t.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_tag_votes_for_its_first_matching_key() {
        let mut scores = Vec::new();
        score_tag_group(&tags(&["heavy metal", "rock"]), 1, &mut scores);
        // both are Rock: 2 + 1
        assert_eq!(scores, vec![("Rock".to_string(), 3)]);
    }

    #[test]
    fn the_track_outweighs_the_artist() {
        // an artist tagged folk, the track tagged electronic
        let preset = preset_for_tags(&tags(&["folk", "acoustic"]), &tags(&["electronic"]));
        assert_eq!(preset.as_deref(), Some("Bass"));
        // with no track tags the artist decides
        let preset = preset_for_tags(&tags(&["folk", "acoustic"]), &[]);
        assert_eq!(preset.as_deref(), Some("Vocal"));
    }

    #[test]
    fn non_genre_tags_do_not_count() {
        assert_eq!(
            preset_for_tags(&tags(&["female vocalists", "seen live", "1990s"]), &[]),
            None
        );
        assert_eq!(preset_for_tags(&tags(&["double bass", "bassist"]), &[]), None);
        assert_eq!(preset_for_tags(&[], &[]), None);
    }

    #[test]
    fn a_compound_key_is_tried_before_a_broader_one() {
        assert_eq!(
            preset_for_tags(&tags(&["trip hop"]), &[]).as_deref(),
            Some("Jazz")
        );
        assert_eq!(preset_for_tags(&tags(&["hip hop"]), &[]).as_deref(), Some("Bass"));
        assert_eq!(preset_for_tags(&tags(&["k-pop"]), &[]).as_deref(), Some("Pop"));
    }

    #[test]
    fn only_spotify_and_youtube_in_firefox_are_followed() {
        assert!(eligible("Spotify", ""));
        assert!(!eligible("mpv", ""));
        assert!(eligible("Firefox", "https://www.youtube.com/watch?v=x"));
        assert!(!eligible("Mozilla Firefox", "https://soundcloud.com/a"));
    }

    #[test]
    fn youtube_titles_become_artist_and_track() {
        assert_eq!(
            derive_youtube_artist_track("(784) IV Of Spades - Kabisado (Lyrics) - YouTube"),
            Some(("IV Of Spades".into(), "Kabisado".into()))
        );
        assert_eq!(
            derive_youtube_artist_track("Daft Punk - One More Time [Official Music Video] - YouTube"),
            Some(("Daft Punk".into(), "One More Time".into()))
        );
        // a real part of the title in brackets stays
        assert_eq!(
            derive_youtube_artist_track("A - B (Live at Wembley)"),
            Some(("A".into(), "B (Live at Wembley)".into()))
        );
        assert_eq!(derive_youtube_artist_track("Some vlog - YouTube"), None);
        assert_eq!(derive_youtube_artist_track(""), None);
    }
}
