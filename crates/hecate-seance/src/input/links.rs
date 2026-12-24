//! Links: what on the screen names a place, and what may be done with it.
//!
//! A program can put any address behind any words, so the address is what counts and what is shown.
//! Only web addresses and files of this machine are opened. Everything else can be copied.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use url::{Host, Url};

use super::rows::{self, Text, screen};
use crate::vt::Terminal;
use crate::vt::screen::CellWide;
use crate::widget::{Core, plain};

/// Labels are letters, and more places than this aren't told apart with them.
const MOST: usize = 200;
/// The longest address that is one.
const LONGEST: usize = 4096;

/// Where a link goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// `http` or `https`, written out the way a browser reads it: a host with letters that only look
    /// like others is spelled `xn--`.
    Web(String),
    /// A file or a folder here.
    File {
        path: PathBuf,
        line: Option<u32>,
        column: Option<u32>,
    },
    /// Another kind of address, for copying.
    Other(String),
}

impl Target {
    /// The target of an address, `None` when it is none.
    pub fn of(address: &str) -> Option<Target> {
        if address.is_empty() || address.len() > LONGEST || address.chars().any(char::is_control) {
            return None;
        }
        let url = match Url::parse(address) {
            Ok(url) => url,
            Err(_) => return Some(Target::Other(address.to_owned())),
        };
        match url.scheme() {
            "http" | "https" if url.has_host() => Some(Target::Web(url.into())),
            "file" if here(&url) => {
                let line = url
                    .fragment()
                    .and_then(|f| f.trim_start_matches(['L', 'l']).parse().ok());
                match url.to_file_path() {
                    // a name that can't be shown as it is stays an address, with its %0A
                    Ok(path) if path.to_string_lossy() == plain(&path.to_string_lossy(), LONGEST) => {
                        Some(Target::File {
                            path,
                            line,
                            column: None,
                        })
                    }
                    _ => Some(Target::Other(url.into())),
                }
            }
            _ => Some(Target::Other(address.to_owned())),
        }
    }

    /// It can be opened, not only copied.
    pub fn opens(&self) -> bool {
        !matches!(self, Target::Other(_))
    }

    /// What is shown and copied.
    pub fn address(&self) -> String {
        match self {
            Target::Web(url) | Target::Other(url) => url.clone(),
            Target::File { path, line, column } => {
                let mut out = path.to_string_lossy().into_owned();
                for n in [line, column].into_iter().flatten() {
                    out.push_str(&format!(":{n}"));
                }
                out
            }
        }
    }
}

/// An address in parts, to be shown: what counts is the end of the host, or the name of the file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parts {
    /// `https://`, or the folder. May be cut at its beginning.
    pub before: String,
    /// The rest of the host, all of which has to be seen.
    pub host: String,
    /// Whose it is.
    pub core: String,
    /// May be cut at its end.
    pub after: String,
}

impl Target {
    pub fn parts(&self) -> Parts {
        let part = |text: &str| plain(text, LONGEST);
        match self {
            Target::Web(address) => {
                let Ok(url) = Url::parse(address) else {
                    return Parts {
                        core: part(address),
                        ..Parts::default()
                    };
                };
                // what is before the `@` isn't where it goes, and can look like it
                let named = !url.username().is_empty() || url.password().is_some();
                let host = url.host_str().unwrap_or_default();
                let at = match url.host() {
                    Some(Host::Domain(_)) => owner(host),
                    _ => 0,
                };
                let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
                let after = &url[url::Position::BeforePath..];
                Parts {
                    before: format!("{}://{}", url.scheme(), if named { "…@" } else { "" }),
                    host: host[..at].to_owned(),
                    core: format!("{}{port}", &host[at..]),
                    after: if after == "/" { String::new() } else { part(after) },
                }
            }
            Target::File { path, .. } => {
                let whole = path.to_string_lossy();
                let (folder, name) =
                    whole.split_at(whole.trim_end_matches('/').rfind('/').map_or(0, |at| at + 1));
                Parts {
                    before: part(folder),
                    host: String::new(),
                    core: part(name),
                    after: self.address()[whole.len()..].to_owned(),
                }
            }
            // only copied
            Target::Other(address) => Parts {
                after: part(address),
                ..Parts::default()
            },
        }
    }
}

/// Where the part of a host begins that somebody owns: `example.net`, or `example.co.uk`. Without a list of
/// all endings that is a guess, so the whole host is always shown too.
fn owner(host: &str) -> usize {
    let dots: Vec<usize> = host
        .trim_end_matches('.')
        .rmatch_indices('.')
        .map(|(at, _)| at)
        .collect();
    let [first, second, ..] = dots[..] else { return 0 };
    let (last, middle) = (host.len() - first - 1, first - second - 1);
    if last == 2 && middle <= 3 {
        dots.get(2).map_or(0, |at| at + 1)
    } else {
        second + 1
    }
}

/// The machine in a `file` address is this one.
fn here(url: &Url) -> bool {
    match url.host() {
        None => true,
        Some(Host::Domain(host)) => {
            host == "localhost"
                || rustix::system::uname()
                    .nodename()
                    .to_str()
                    .is_ok_and(|name| name.eq_ignore_ascii_case(host))
        }
        Some(_) => false,
    }
}

/// A place on the screen that names another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// Its cells, by the lasting numbers of their rows.
    pub cells: Vec<(u64, Range<u16>)>,
    /// What it says, when a program put the address behind it.
    pub words: String,
    pub target: Target,
    /// It says one place and goes to another.
    pub tricks: bool,
    /// Nobody looked yet if there is such a file.
    pub guess: bool,
}

/// Everything in the rows in view that could be a link.
pub fn on_screen(core: &Core, view: Range<u64>, first: u64) -> Vec<Link> {
    let mut out = given(core, view.clone(), first);
    let vt = core.vt();
    let mut row = rows::line_around(vt, view.start).start;
    while row < view.end && out.len() < MOST {
        let line = row..rows::line_around(vt, row).end.max(row + 1);
        row = line.end;
        let Ok(text) = Text::read(vt, line) else { continue };
        for (part, target, guess) in in_text(&text.text) {
            let cells: Vec<_> = text
                .stretches(part, |row, col| rows::width(vt, row, col))
                .into_iter()
                .filter(|(row, _)| view.contains(row))
                .map(|(row, cols)| (row + first, cols))
                .collect();
            let taken = |row: &u64, cols: &Range<u16>| {
                out.iter().filter(|l: &&Link| !l.guess || !guess).any(|l| {
                    l.cells
                        .iter()
                        .any(|(r, c)| r == row && c.start < cols.end && cols.start < c.end)
                })
            };
            if cells.is_empty() || cells.iter().any(|(row, cols)| taken(row, cols)) {
                continue;
            }
            out.push(Link {
                cells,
                words: String::new(),
                target,
                tricks: false,
                guess,
            });
        }
    }
    out.truncate(MOST);
    out.sort_by_key(|l| l.cells.first().map(|(row, cols)| (*row, cols.start)));
    out
}

/// The links programs made themselves (OSC 8).
fn given(core: &Core, view: Range<u64>, first: u64) -> Vec<Link> {
    let vt = core.vt();
    let cols = rows::cols(vt);
    let mut out: Vec<(String, Link)> = Vec::new();
    let mut last: Option<(u64, u16)> = None;
    for row in view {
        let some = vt
            .grid_ref(screen(0, row))
            .and_then(|at| at.row()?.has_hyperlink());
        if !some.unwrap_or(false) {
            continue;
        }
        for col in 0..cols {
            let Some((letter, has)) = letter(vt, row, col) else {
                continue;
            };
            let Some(address) = has.then(|| core.link(screen(col, row))).flatten() else {
                continue;
            };
            let follows = match last {
                Some((r, c)) => r == row && c == col || r + 1 == row && c >= cols && col == 0,
                None => false,
            };
            let width = rows::width(vt, row, col);
            last = Some((row, col + width));
            let number = row + first;
            if follows && let Some((_, link)) = out.last_mut().filter(|(a, _)| *a == address) {
                link.words.push_str(&letter);
                match link.cells.last_mut().filter(|(r, _)| *r == number) {
                    Some((_, cells)) => cells.end = (col + width).min(cols),
                    None => link.cells.push((number, col..(col + width).min(cols))),
                }
                continue;
            }
            let Some(target) = Target::of(&address) else {
                continue;
            };
            if out.len() >= MOST {
                return finish(out);
            }
            let link = Link {
                cells: vec![(number, col..(col + width).min(cols))],
                words: letter,
                target,
                tricks: false,
                guess: false,
            };
            out.push((address, link));
        }
    }
    finish(out)
}

fn finish(links: Vec<(String, Link)>) -> Vec<Link> {
    links
        .into_iter()
        .map(|(_, mut link)| {
            link.words = crate::widget::plain(link.words.trim(), 200);
            link.tricks = tricks(&link.words, &link.target);
            link
        })
        .collect()
}

/// The letter on a cell, and if there is a link behind it.
fn letter(vt: &Terminal<'static>, row: u64, col: u16) -> Option<(String, bool)> {
    let at = vt.grid_ref(screen(col, row)).ok()?;
    let cell = at.cell().ok()?;
    if matches!(cell.wide(), Ok(CellWide::SpacerTail | CellWide::SpacerHead)) {
        return None;
    }
    let mut letters = ['\0'; 32];
    let some = at.graphemes(&mut letters).unwrap_or(0);
    let mut text: String = letters[..some].iter().filter(|c| **c != '\0').collect();
    if text.is_empty() {
        text.push(' ');
    }
    Some((text, cell.has_hyperlink().unwrap_or(false)))
}

/// The addresses and paths in a line, with `true` for those that only look like a path.
fn in_text(text: &str) -> Vec<(Range<usize>, Target, bool)> {
    static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?ix) \b (?: (?:https?|ftp|gemini|gopher|git|ssh|irc|ircs|magnet|file) :// | mailto: )
                [^\s<>"'`{}|\\^\u{2500}-\u{259f}]+"#,
        )
        .expect("a pattern of ours")
    });
    static WORD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"[^\s<>"'`{}|\\^()\[\]*,;=\u{2500}-\u{259f}]+"#).expect("a pattern of ours")
    });
    let mut out: Vec<(Range<usize>, Target, bool)> = Vec::new();
    for found in ADDRESS.find_iter(text) {
        let end = found.start() + trimmed(found.as_str()).len();
        if let Some(target) = Target::of(&text[found.start()..end]) {
            out.push((found.start()..end, target, false));
        }
    }
    let known = out.len();
    for found in WORD.find_iter(text) {
        let word = found.as_str().trim_end_matches(['.', ':', '!', '?']);
        let part = found.start()..found.start() + word.len();
        if word.len() < 2
            || out[..known]
                .iter()
                .any(|(p, ..)| p.start < part.end && part.start < p.end)
        {
            continue;
        }
        if let Some(path) = path(word) {
            out.push((part.clone(), path, true));
        }
        if let Some(url) = bare(word) {
            out.push((part, url, false));
        }
    }
    out
}

/// An address without the signs that belong to the sentence around it.
fn trimmed(address: &str) -> &str {
    let mut out = address;
    loop {
        let cut = out.trim_end_matches(['.', ',', ';', ':', '!', '?', '*', '_', '…']);
        let count = |c| cut.matches(c).count();
        let cut = match cut.chars().next_back() {
            Some(')') if count(')') > count('(') => &cut[..cut.len() - 1],
            Some(']') if count(']') > count('[') => &cut[..cut.len() - 1],
            _ => cut,
        };
        if cut.len() == out.len() {
            return out;
        }
        out = cut;
    }
}

/// A host with something after it, written without `https`.
fn bare(word: &str) -> Option<Target> {
    let (host, rest) = word.split_once('/').unwrap_or((word, ""));
    if rest.is_empty() && !host.starts_with("www.") || !named_host(host) {
        return None;
    }
    match Target::of(&format!("https://{word}"))? {
        Target::Web(url) => Some(Target::Web(url)),
        _ => None,
    }
}

/// `docs.haiiro.moe`, with a port or without.
fn named_host(host: &str) -> bool {
    let name = match host.split_once(':') {
        Some((name, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => name,
        Some(_) => return false,
        None => host,
    };
    let mut labels = name.split('.');
    let last = labels.next_back().unwrap_or_default();
    let fine = |l: &str| !l.is_empty() && l.chars().all(|c| c.is_alphanumeric() || c == '-');
    let mut some = false;
    let all = labels.all(|l| {
        some = true;
        fine(l)
    });
    some && all && last.chars().count() >= 2 && last.chars().all(char::is_alphabetic)
}

/// What could be a path, with the line compilers put after it.
fn path(word: &str) -> Option<Target> {
    let mut rest = word;
    let mut numbers = Vec::new();
    while numbers.len() < 2
        && let Some((before, number)) = rest.rsplit_once(':')
        && let Ok(number) = number.parse::<u32>()
    {
        numbers.insert(0, number);
        rest = before;
    }
    let looks = rest.contains('/') && rest != "/" && !rest.contains("//")
        || !numbers.is_empty() && rest.contains('.')
        || Path::new(rest).extension().is_some_and(|e| {
            let e = e.to_string_lossy();
            e.len() <= 5 && e.chars().any(char::is_alphabetic)
        });
    (looks && !rest.contains(':')).then(|| Target::File {
        path: rest.into(),
        line: numbers.first().copied(),
        column: numbers.get(1).copied(),
    })
}

/// Whether words name another place than the one they lead to.
pub fn tricks(words: &str, target: &Target) -> bool {
    let Target::Web(target) = target else {
        // words that promise the web and lead to something else
        return matches!(claimed(words), Some(claim) if claim.scheme() != "file") && words.contains("://");
    };
    let Ok(target) = Url::parse(target) else {
        return true;
    };
    if !target.username().is_empty() || target.password().is_some() {
        // `https://github.com@example.net` leads to example.net
        return true;
    }
    let Some(claim) = claimed(words) else { return false };
    let host = |url: &Url| {
        let host = url
            .host_str()
            .unwrap_or_default()
            .trim_end_matches('.')
            .to_owned();
        host.strip_prefix("www.").map(ToOwned::to_owned).unwrap_or(host)
    };
    if host(&claim) != host(&target)
        || claim.port_or_known_default() != target.port_or_known_default() && claim.port().is_some()
    {
        return true;
    }
    // Long addresses are often cut short, so the beginning has to be right.
    let said = claim.path().trim_end_matches('/');
    let said = said.trim_end_matches("%E2%80%A6").trim_end_matches('.');
    !target.path().starts_with(said)
}

/// The address words name, if they look like one.
fn claimed(words: &str) -> Option<Url> {
    // Endings of files that are countries, too. A name of a file isn't an address.
    const FILES: [&str; 12] = [
        "md", "rs", "py", "sh", "pl", "cc", "so", "ps", "mk", "tf", "zip", "mov",
    ];
    // what nobody sees is left out, and a sign that looks like a dot or a slash is one
    let words: String = words
        .chars()
        .filter(|c| c.is_whitespace() || !crate::widget::is_unseen(*c))
        .map(|c| match c {
            '\u{2024}' | '\u{3002}' | '\u{ff0e}' | '\u{ff61}' | '\u{a4f8}' => '.',
            '\\' | '\u{2044}' | '\u{2215}' | '\u{29f8}' | '\u{ff0f}' | '\u{ff3c}' => '/',
            c => c,
        })
        .collect();
    words.split_whitespace().find_map(|word| {
        let word = trimmed(word.trim_start_matches(['(', '[', '<', '"', '\'']));
        if word.contains("://") {
            return Url::parse(word).ok();
        }
        // a dot at the end of a host says that it is a whole one
        let host = word.split('/').next()?;
        let host = host.strip_suffix('.').unwrap_or(host);
        let ending = host.rsplit('.').next()?;
        if !named_host(host) || !word.contains('/') && FILES.contains(&ending) {
            return None;
        }
        Url::parse(&format!("https://{word}")).ok()
    })
}

/// Looks if the paths among the links are there, on another thread than the window's: a folder can be
/// on a machine that doesn't answer. `base` is where the shell is, `None` when that is another machine.
pub fn check(links: Vec<Link>, base: Option<&Path>) -> Vec<Link> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut out: Vec<Link> = Vec::new();
    for mut link in links {
        if let Target::File { path, .. } = &mut link.target {
            let Some(base) = base else {
                if link.guess {
                    continue;
                }
                link.target = Target::Other(link.target.address());
                out.push(link);
                continue;
            };
            if let (Ok(rest), Some(home)) = (path.strip_prefix("~"), &home) {
                *path = home.join(rest);
            }
            *path = base.join(&*path);
            if link.guess && !path.exists() {
                continue;
            }
        }
        // a path that is there is meant more likely than a host of the same name
        let same = |l: &Link| l.cells == link.cells;
        if !out.iter().any(same) {
            link.guess = false;
            out.push(link);
        }
    }
    out
}

/// Where a file is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opens {
    /// The program the desktop has for it.
    Desktop,
    /// The text editor. A file that names a program to start can do no harm there.
    Editor,
}

/// How to open a file.
pub fn opens(path: &Path, line: Option<u32>) -> Opens {
    const SAFE: [&str; 20] = [
        "html", "htm", "pdf", "png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "mp4", "mkv", "webm",
        "mp3", "ogg", "opus", "flac", "wav", "m4a", "epub",
    ];
    let ending = path.extension().map(|e| e.to_string_lossy().to_lowercase());
    let safe = ending.is_some_and(|e| SAFE.contains(&e.as_str()));
    if line.is_none() && (path.is_dir() || safe) {
        Opens::Desktop
    } else {
        Opens::Editor
    }
}

/// Letters for `count` links: the home row first. `y` copies, so it names none.
pub fn labels(count: usize) -> Vec<String> {
    const LETTERS: &str = "asdfgjklhqwertuiopzxcvbnm";
    if count <= LETTERS.len() {
        return LETTERS.chars().take(count).map(String::from).collect();
    }
    // every label as long as the others, so that none is the beginning of another
    LETTERS
        .chars()
        .flat_map(|a| LETTERS.chars().map(move |b| format!("{a}{b}")))
        .take(count)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn web(address: &str) -> Target {
        Target::of(address).unwrap()
    }

    fn told(text: &str) -> Vec<(&str, String)> {
        in_text(text)
            .into_iter()
            .map(|(part, target, _)| (&text[part], target.address()))
            .collect()
    }

    #[test]
    fn addresses_are_found_without_the_sentence_around_them() {
        for (text, words) in [
            ("see https://haiiro.moe/a.", "https://haiiro.moe/a"),
            ("(https://haiiro.moe/a_(b))", "https://haiiro.moe/a_(b)"),
            ("<https://haiiro.moe/?q=1&b=2>,", "https://haiiro.moe/?q=1&b=2"),
            ("│https://haiiro.moe/│", "https://haiiro.moe/"),
        ] {
            assert_eq!(told(text)[0], (words, words.to_owned()), "{text}");
        }
        assert_eq!(
            told("docs.haiiro.moe/builders"),
            [
                ("docs.haiiro.moe/builders", "docs.haiiro.moe/builders".to_owned()),
                (
                    "docs.haiiro.moe/builders",
                    "https://docs.haiiro.moe/builders".to_owned()
                )
            ],
            "a path if there is one, else the web"
        );
        assert!(told("plain words, 12.5 percent").is_empty());
    }

    #[test]
    fn paths_keep_their_line() {
        let text = "panicked at src/widget/grid.rs:214:9:";
        assert_eq!(
            told(text),
            [("src/widget/grid.rs:214:9", "src/widget/grid.rs:214:9".to_owned())]
        );
        let Target::File { path, line, column } = &in_text(text)[0].1 else {
            panic!("a file");
        };
        assert_eq!(
            (path.to_str(), line, column),
            (Some("src/widget/grid.rs"), &Some(214), &Some(9))
        );
    }

    #[test]
    fn only_the_web_and_files_here_are_opened() {
        assert!(web("https://haiiro.moe").opens());
        assert!(web("file:///etc/hosts").opens());
        for address in [
            "mailto:a@haiiro.moe",
            "ssh://builder",
            "javascript:alert(1)",
            "file://elsewhere/etc/hosts",
            "steam://run/1",
            "nothing at all",
        ] {
            assert!(!web(address).opens(), "{address}");
        }
        assert_eq!(Target::of("https://haiiro.moe/\u{1b}[31m"), None);
        assert_eq!(Target::of(""), None);
    }

    #[test]
    fn a_link_that_says_another_place_is_a_trick() {
        let evil = web("https://docs-haiiro.example.net/builders?h=universe");
        for words in [
            "docs.haiiro.moe/builders",
            "https://docs.haiiro.moe/builders",
            "docs.haiiro.moe",
            "see docs.haiiro.moe",
        ] {
            assert!(tricks(words, &evil), "{words}");
        }
        for (words, target) in [
            ("#58", "https://github.com/Kex1016/hecate/pull/58"),
            ("Create a pull request", "https://github.com/"),
            ("github.com/Kex1016", "https://github.com/Kex1016/hecate"),
            (
                "https://github.com/Kex1016/hec…",
                "https://github.com/Kex1016/hecate",
            ),
            ("www.haiiro.moe", "https://haiiro.moe/"),
            (
                "README.md",
                "https://github.com/Kex1016/hecate/blob/master/README.md",
            ),
            ("0.4.1", "https://crates.io/crates/x/0.4.1"),
        ] {
            assert!(!tricks(words, &web(target)), "{words}");
        }
        assert!(tricks(
            "github.com/Kex1016/hecate",
            &web("https://github.com/other/hecate")
        ));
        assert!(tricks("sign in", &web("https://github.com@example.net/")));
        assert!(tricks("https://haiiro.moe", &web("file:///etc/hosts")));
        // letters of another alphabet that look the same
        assert!(tricks("github.com", &web("https://g\u{456}thub.com/")));
        assert_eq!(
            web("https://g\u{456}thub.com/").address(),
            "https://xn--gthub-n2e.com/"
        );
        // signs that look like others
        for words in [
            "github.com\u{2044}login",
            "github\u{2024}com/login",
            "github.com\\login",
            "github.com./login",
            "github.com\u{2024}/login",
            "git\u{ad}hub.com/login",
            "git\u{34f}hub.com/login",
            "git\u{fe0f}hub.com/login",
            "git\u{e0041}hub.com/login",
        ] {
            assert!(tricks(words, &evil), "{words}");
        }
    }

    #[test]
    fn a_dot_at_the_end_is_the_same_host() {
        assert!(!tricks("haiiro.moe./a", &web("https://haiiro.moe/a")));
        assert!(!tricks("haiiro.moe/a", &web("https://haiiro.moe./a")));
    }

    #[test]
    fn the_parts_of_a_file_are_all_of_it() {
        for (path, core) in [
            ("/home/you/evil/", "evil/"),
            ("/home/you/evil", "evil"),
            ("/etc/ssh/..", ".."),
            ("/etc/.", "."),
            ("/etc//", "etc//"),
            ("/", "/"),
        ] {
            let target = Target::File {
                path: path.into(),
                line: None,
                column: None,
            };
            let p = target.parts();
            assert_eq!(p.core, core);
            assert_eq!([p.before, p.host, p.core, p.after].concat(), target.address());
        }
    }

    #[test]
    fn the_host_is_never_what_is_before_it() {
        let parts = |address: &str| {
            let p = web(address).parts();
            [p.before, p.host, p.core, p.after]
        };
        for (address, is) in [
            (
                "https://docs.haiiro.moe/a?b#c",
                ["https://", "docs.", "haiiro.moe", "/a?b#c"],
            ),
            ("http://haiiro.moe:81", ["http://", "", "haiiro.moe:81", ""]),
            (
                "https://github.com%2Fa@evil.example.net/",
                ["https://…@", "evil.", "example.net", ""],
            ),
            (
                "https://a.b.example.co.uk/",
                ["https://", "a.b.", "example.co.uk", ""],
            ),
            ("https://10.0.0.1/x", ["https://", "", "10.0.0.1", "/x"]),
            ("https://localhost/", ["https://", "", "localhost", ""]),
            ("file:///etc/ssh/a.conf#L3", ["/etc/ssh/", "", "a.conf", ":3"]),
            ("mailto:a@b.c", ["", "", "", "mailto:a@b.c"]),
        ] {
            assert_eq!(parts(address), is, "{address}");
        }
    }

    #[test]
    fn a_file_with_a_name_that_hides_something_is_only_copied() {
        for address in ["file:///tmp/a%0Arm%20-r%20x%0A", "file:///tmp/%E2%80%AEfdp.sh"] {
            assert_eq!(web(address), Target::Other(address.to_owned()));
        }
    }

    #[test]
    fn paths_count_only_where_there_is_one() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"));
        let link = |text: &str| {
            in_text(text)
                .into_iter()
                .map(|(part, target, guess)| Link {
                    cells: vec![(0, part.start as u16..part.end as u16)],
                    words: String::new(),
                    target,
                    tricks: false,
                    guess,
                })
                .collect::<Vec<_>>()
        };
        let there = check(link("src/lib.rs:3 src/nothing.rs:3 and/or"), Some(base));
        assert_eq!(there.len(), 1);
        assert_eq!(
            there[0].target.address(),
            format!("{}/src/lib.rs:3", base.display())
        );
        assert!(
            check(link("src/lib.rs:3"), None).is_empty(),
            "a path of another machine isn't one of this"
        );
        let web = check(link("docs.haiiro.moe/builders"), Some(base));
        assert_eq!(web.len(), 1);
        assert!(matches!(web[0].target, Target::Web(_)));
    }

    #[test]
    fn a_program_named_by_a_file_is_never_started() {
        for name in [
            "evil.desktop",
            "run.sh",
            "a.AppImage",
            "noending",
            "a.html.desktop",
        ] {
            assert_eq!(opens(Path::new(name), None), Opens::Editor, "{name}");
        }
        assert_eq!(opens(Path::new("doc/index.HTML"), None), Opens::Desktop);
        assert_eq!(opens(Path::new("doc/index.html"), Some(3)), Opens::Editor);
    }

    #[test]
    fn no_label_is_the_beginning_of_another() {
        for count in [1, 25, 26, MOST] {
            let labels = labels(count);
            assert_eq!(labels.len(), count);
            assert!(
                labels
                    .iter()
                    .all(|l| l.len() == labels[0].len() && !l.contains('y'))
            );
        }
        assert_eq!(labels(3), ["a", "s", "d"]);
    }
}
