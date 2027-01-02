//! The sessions panel's words (`SessionsFormat.js`).

use crate::services::claude::bridge::{Request, Session};

/// `/home/k/src/cakeos` -> `~/src/cakeos`.
pub fn short_path(cwd: &str, home: &str) -> String {
    if !home.is_empty()
        && home != "/"
        && (cwd == home || cwd.strip_prefix(home).is_some_and(|r| r.starts_with('/')))
    {
        format!("~{}", &cwd[home.len()..])
    } else {
        cwd.to_owned()
    }
}

/// `now`, `3m`, `2h`, `1d`: the toast stack's ages.
pub fn age(since_ms: i64, now_ms: i64) -> String {
    let s = ((now_ms - since_ms) / 1000).max(0);
    if s < 60 {
        "now".into()
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else if s < 86_400 {
        format!("{}h", s / 3600)
    } else {
        format!("{}d", s / 86_400)
    }
}

/// `12m` for how long a session has been going.
pub fn span(since_ms: i64, now_ms: i64) -> String {
    let s = ((now_ms - since_ms) / 1000).max(0);
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else {
        format!("{}h {}m", s / 3600, (s % 3600) / 60)
    }
}

fn rank(state: &str) -> u8 {
    match state {
        "waiting" => 0,
        "working" => 1,
        "done" => 2,
        _ => 3,
    }
}

/// Waiting first, then working, then done; newest activity first within each.
pub fn order<'a>(sessions: impl IntoIterator<Item = &'a Session>) -> Vec<&'a Session> {
    let mut v: Vec<&Session> = sessions.into_iter().collect();
    v.sort_by(|a, b| {
        rank(&a.state)
            .cmp(&rank(&b.state))
            .then(b.updated_at.cmp(&a.updated_at))
    });
    v
}

/// The first line of a done summary, cut to `max` characters.
pub fn first_line(text: &str, max: usize) -> String {
    let line = text.split('\n').next().unwrap_or("").trim();
    if line.chars().count() > max {
        let cut: String = line.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    } else {
        line.to_owned()
    }
}

/// A command for a toast: the whole of it up to `max` characters, and how much was left out.
pub fn clip(command: &str, max: usize) -> (String, usize) {
    let c = command.trim();
    let n = c.chars().count();
    if n > max {
        (c.chars().take(max).collect(), n - max)
    } else {
        (c.to_owned(), 0)
    }
}

/// A command cut into lines of at most `cells` cells: at the last space when there is one,
/// anywhere when a word is longer than the line (a code block does not wrap by itself).
pub fn wrap_lines(text: &str, cells: usize) -> Vec<String> {
    haiiro_iced::text::wrapped(text, cells.max(1), 0, usize::MAX)
}

/// The most lines shown of a command that asks for an answer.
const MAX_LINES: usize = 10;

/// What a place shows of a command: whole lines only, up to about `max` characters and never
/// more than [`MAX_LINES`], and how many lines are not shown. Whoever draws it has to say so.
pub fn shown(command: &str, max: usize, cells: usize) -> (Vec<String>, usize) {
    shown_lines(command.trim(), max, MAX_LINES, cells)
}

pub fn shown_lines(text: &str, max: usize, max_lines: usize, cells: usize) -> (Vec<String>, usize) {
    let mut lines = wrap_lines(text, cells);
    let mut room = max;
    let fit = lines
        .iter()
        .take(max_lines)
        .take_while(|l| {
            let any = room > 0;
            room = room.saturating_sub(l.chars().count());
            any
        })
        .count();
    let more = lines.len() - fit;
    lines.truncate(fit);
    (lines, more)
}

/// `+3 more lines`.
pub fn more_lines(n: usize) -> String {
    format!("+{n} more line{}", if n == 1 { "" } else { "s" })
}

/// The button that allows and stops asking, by where its rule is written down.
pub fn always_words(place: &str) -> &'static str {
    match place {
        "session" => "always this session",
        "localSettings" => "always in this repo",
        "projectSettings" => "always, for everyone",
        "userSettings" => "always, everywhere",
        _ => "always",
    }
}

/// The request a session waits on (the oldest one).
pub fn request_of<'a>(session: &Session, requests: &'a [Request]) -> Option<&'a Request> {
    requests.iter().find(|r| r.session_id == session.id)
}

/// `14:05` in the local time zone.
pub fn clock(epoch_secs: i64) -> String {
    // SAFETY: localtime_r writes the `tm` we own.
    unsafe {
        let t = epoch_secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return String::new();
        }
        format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
    }
}

/// How the session's name reads on a toast or card: `~/src/cakeos`.
pub fn repo(dir: &str, cwd: &str) -> String {
    if dir.is_empty() {
        cwd.to_owned()
    } else {
        dir.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(id: &str, state: &str, updated: i64) -> Session {
        Session {
            id: id.into(),
            state: state.into(),
            updated_at: updated,
            ..Session::default()
        }
    }

    #[test]
    fn paths_lose_the_home() {
        assert_eq!(short_path("/home/k/src/x", "/home/k"), "~/src/x");
        assert_eq!(short_path("/home/k", "/home/k"), "~");
        assert_eq!(short_path("/home/kk/x", "/home/k"), "/home/kk/x");
        assert_eq!(short_path("/srv/x", "/"), "/srv/x");
        assert_eq!(short_path("/srv/x", ""), "/srv/x");
    }

    #[test]
    fn ages_and_spans() {
        assert_eq!(age(0, 5_000), "now");
        assert_eq!(age(0, 3 * 60_000), "3m");
        assert_eq!(age(0, 2 * 3_600_000), "2h");
        assert_eq!(age(0, 86_400_000), "1d");
        assert_eq!(age(10_000, 0), "now");
        assert_eq!(span(0, 5_000), "5s");
        assert_eq!(span(0, 12 * 60_000), "12m");
        assert_eq!(span(0, 3_900_000), "1h 5m");
    }

    #[test]
    fn waiting_first_then_newest() {
        let list = [
            s("a", "done", 9),
            s("b", "working", 1),
            s("c", "waiting", 2),
            s("d", "working", 5),
            s("e", "idle", 99),
        ];
        let ids: Vec<&str> = order(&list).iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, ["c", "d", "b", "a", "e"]);
    }

    #[test]
    fn long_commands_are_cut_into_lines() {
        assert_eq!(wrap_lines("nix build x", 20), ["nix build x"]);
        assert_eq!(wrap_lines("aaa bbb ccc", 7), ["aaa bbb", "ccc"]);
        assert_eq!(wrap_lines("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap_lines("a\n\nb", 4), ["a", "", "b"]);
        assert!(
            wrap_lines(&"x".repeat(100), 30)
                .iter()
                .all(|l| l.chars().count() <= 30)
        );
    }

    /// Eleven short lines are few characters, and a wide glyph takes two cells.
    #[test]
    fn what_is_left_out_of_a_command_is_counted() {
        let ten = ["echo"; 10].join("\n");
        assert_eq!(shown(&ten, 600, 76).1, 0);
        let (lines, more) = shown(&format!("{ten}\nrm -rf x"), 600, 76);
        assert_eq!((lines.len(), more), (10, 1));
        let (lines, more) = shown(&"x".repeat(400), 240, 50);
        assert_eq!((lines.len(), more), (5, 3));
        let (lines, _) = shown(&"漢".repeat(60), 600, 50);
        assert!(
            lines.iter().all(|l| haiiro_iced::text::cells(l) <= 50),
            "{lines:?}"
        );
        assert_eq!(shown("", 600, 76), (vec![], 0));
        assert_eq!(
            (more_lines(1), more_lines(2)),
            ("+1 more line".into(), "+2 more lines".into())
        );
    }

    /// A rule for every project must not read as one for this repository.
    #[test]
    fn the_always_button_says_where() {
        assert_eq!(always_words("localSettings"), "always in this repo");
        for other in ["session", "projectSettings", "userSettings", ""] {
            assert!(!always_words(other).contains("this repo"), "{other}");
        }
    }

    #[test]
    fn cutting() {
        assert_eq!(first_line("one\ntwo", 90), "one");
        assert_eq!(first_line("abcdefgh", 5), "abcd…");
        assert_eq!(first_line("  hi  ", 5), "hi");
        assert_eq!(clip("abcdef", 4), ("abcd".into(), 2));
        assert_eq!(clip(" ab ", 4), ("ab".into(), 0));
        assert_eq!(clip("ééé", 2), ("éé".into(), 1));
    }
}
