//! Matching and ranking, ported from the QML shell's `LauncherMatch.js` with the same scores,
//! so a query ranks the same apps in the same order in both shells. Pure functions; the tests
//! are the JS file's node tests.

use std::collections::BTreeMap;

use serde_json::Value;

/// A mode the launcher can be in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    Search,
    Run,
    Calc,
    Clipboard,
    Emoji,
    Translate,
    Files,
    Claude,
}

/// One fixed prefix. Letter prefixes need a space after them, so typing "vlc" or
/// "transmission" stays a normal search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prefix {
    pub token: &'static str,
    pub mode: Mode,
    pub text: &'static str,
    pub note: &'static str,
}

const fn px(token: &'static str, mode: Mode, text: &'static str, note: &'static str) -> Prefix {
    Prefix {
        token,
        mode,
        text,
        note,
    }
}

pub const PREFIXES: &[Prefix] = &[
    px(">", Mode::Run, "run a command", ""),
    px("=", Mode::Calc, "calculate", "= 2^10 → 1024"),
    px("v ", Mode::Clipboard, "clipboard", "(Mod+V)"),
    px(":", Mode::Emoji, "emoji", "(Mod+.)"),
    px("tr ", Mode::Translate, "translate", "(was left sidebar)"),
    px("/", Mode::Files, "files under ~", ""),
    px("?", Mode::Claude, "ask claude", ""),
];

/// A query split into its prefix and the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed<'a> {
    pub mode: Mode,
    pub prefix: &'static str,
    pub text: &'a str,
}

/// `"v foo"` -> clipboard, `"v "`, `"foo"`.
pub fn parse(query: &str) -> Parsed<'_> {
    for p in PREFIXES {
        if let Some(rest) = query.strip_prefix(p.token) {
            return Parsed {
                mode: p.mode,
                prefix: p.token,
                text: rest,
            };
        }
    }
    Parsed {
        mode: Mode::Search,
        prefix: "",
        text: query,
    }
}

pub fn prefix_for(mode: Mode) -> &'static str {
    PREFIXES.iter().find(|p| p.mode == mode).map_or("", |p| p.token)
}

pub fn norm(s: &str) -> String {
    s.to_lowercase().trim().to_owned()
}

fn is_sep(c: char) -> bool {
    c.is_whitespace() || matches!(c, '-' | '_' | '.' | '/')
}

/// How well `text` matches `q` (both lower case): 100 exact, 80 prefix, 60 a later word starts
/// with it, 40 substring, under 30 for a scattered subsequence (more for consecutive runs and
/// word starts), 0 no match.
pub fn score(text: &str, q: &str) -> u32 {
    if q.is_empty() || text.is_empty() {
        return 0;
    }
    if text == q {
        return 100;
    }
    if text.starts_with(q) {
        return 80;
    }
    if let Some(at) = text.find(q) {
        let before = text[..at].chars().next_back();
        return if before.is_some_and(is_sep) { 60 } else { 40 };
    }
    // a subsequence, counted in chars
    let t: Vec<char> = text.chars().collect();
    let (mut ti, mut run, mut best, mut bonus) = (0usize, 0usize, 0usize, 0usize);
    for (qi, c) in q.chars().enumerate() {
        let Some(found) = t[ti..].iter().position(|&x| x == c).map(|p| p + ti) else {
            return 0;
        };
        if found == ti && qi > 0 {
            run += 1;
        } else {
            run = 0;
        }
        best = best.max(run);
        if found == 0 || is_sep(t[found - 1]) {
            bonus += 1;
        }
        ti = found + 1;
    }
    let quality = (best + bonus) as f64 / q.chars().count() as f64;
    (5. + quality * 12.).round().clamp(1., 29.) as u32
}

/// `launcher.aliases` from the config: `{ alias: target | [targets] }` or
/// `[{ alias, app | target }]`, as `{ alias (lower case): [target, ...] }`.
pub type Aliases = BTreeMap<String, Vec<String>>;

pub fn normalize_aliases(config: &Value) -> Aliases {
    let mut out = Aliases::new();
    let mut add = |alias: &str, target: &Value| {
        let a = norm(alias);
        if a.is_empty() || target.is_null() {
            return;
        }
        let list: Vec<String> = match target {
            Value::Array(items) => items.iter().map(value_string).collect(),
            other => vec![value_string(other)],
        };
        out.entry(a).or_default().extend(list);
    };
    match config {
        Value::Array(entries) => {
            for e in entries {
                if let Some(alias) = e.get("alias") {
                    let target = e.get("app").or_else(|| e.get("target")).unwrap_or(&Value::Null);
                    add(&value_string(alias), target);
                }
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                add(k, v);
            }
        }
        _ => {}
    }
    out
}

fn value_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// What the matcher sees of an app.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Searchable {
    pub id: String,
    pub name: String,
    pub generic_name: String,
    pub keywords: Vec<String>,
    /// The names of its own actions.
    pub actions: Vec<String>,
}

/// Does an alias target name this app? By desktop id (with or without .desktop, or its last
/// reverse-DNS part) or by name.
pub fn targets(app: &Searchable, target: &str) -> bool {
    let t = norm(target);
    let t = t.strip_suffix(".desktop").unwrap_or(&t);
    if t.is_empty() {
        return false;
    }
    let id = norm(&app.id);
    let id = id.strip_suffix(".desktop").unwrap_or(&id);
    if id == t || norm(&app.name) == t {
        return true;
    }
    let parts: Vec<&str> = id.split('.').collect();
    parts.len() > 1 && parts.last() == Some(&t)
}

/// Which field matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Alias,
    Keyword,
    Generic,
}

/// One ranked app: its index in the list, the score, and the alias or keyword that matched
/// (empty when the name or generic name did).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ranked {
    pub index: usize,
    pub score: u32,
    pub alias: String,
    pub field: Field,
}

/// The lowest score of an exact match: a whole keyword, name or alias.
pub const EXACT: u32 = 850;

/// Ranks apps for a query, best first:
/// exact user alias 1000, exact name 900, exact keyword 850, name prefix 700, alias prefix 650,
/// name word 600, keyword prefix 550, generic name 400-500, name substring 350, keyword/alias
/// word 300, keyword/alias substring 200, scattered name letters 100-129.
pub fn rank(apps: &[Searchable], query: &str, aliases: &Aliases) -> Vec<Ranked> {
    let q = norm(query);
    if q.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (index, app) in apps.iter().enumerate() {
        let mut best: Option<(u32, String, Field)> = None;
        let mut consider = |s: u32, alias: &str, field: Field| {
            if s > best.as_ref().map_or(0, |b| b.0) {
                best = Some((s, alias.to_owned(), field));
            }
        };
        match score(&norm(&app.name), &q) {
            100 => consider(900, "", Field::Name),
            80 => consider(700, "", Field::Name),
            60 => consider(600, "", Field::Name),
            40 => consider(350, "", Field::Name),
            n if n > 0 => consider(100 + n, "", Field::Name),
            _ => {}
        }
        for (a, list) in aliases {
            if !list.iter().any(|t| targets(app, t)) {
                continue;
            }
            match score(a, &q) {
                100 => consider(1000, a, Field::Alias),
                80 => consider(650, a, Field::Alias),
                60 => consider(300, a, Field::Alias),
                40 => consider(200, a, Field::Alias),
                _ => {}
            }
        }
        for kw in &app.keywords {
            let kw = norm(kw);
            match score(&kw, &q) {
                100 => consider(EXACT, &kw, Field::Keyword),
                80 => consider(550, &kw, Field::Keyword),
                60 => consider(300, &kw, Field::Keyword),
                40 => consider(200, &kw, Field::Keyword),
                _ => {}
            }
        }
        match score(&norm(&app.generic_name), &q) {
            100 => consider(500, "", Field::Generic),
            80 => consider(450, "", Field::Generic),
            60 => consider(400, "", Field::Generic),
            _ => {}
        }
        if let Some((score, alias, field)) = best {
            out.push(Ranked {
                index,
                score,
                alias,
                field,
            });
        }
    }
    out.sort_by(|x, y| {
        let (a, b) = (&apps[x.index], &apps[y.index]);
        y.score
            .cmp(&x.score)
            .then(a.name.chars().count().cmp(&b.name.chars().count()))
            .then(norm(&a.name).cmp(&norm(&b.name)))
    });
    out
}

/// The apps' own actions a query names, best first: `(app, action)`. Every word of the query
/// starts a word of the action or of its app, one of them of the action ("private",
/// "zen private").
pub fn rank_actions(apps: &[Searchable], query: &str) -> Vec<(usize, usize)> {
    let q = norm(query);
    let words: Vec<&str> = q.split_whitespace().collect();
    if q.chars().count() < 3 {
        return Vec::new();
    }
    let starts = |text: &str, w: &str| {
        text.split(|c: char| !c.is_alphanumeric())
            .any(|t| t.starts_with(w))
    };
    let mut out: Vec<(u32, usize, usize)> = Vec::new();
    for (i, app) in apps.iter().enumerate() {
        let name = norm(&app.name);
        for (k, action) in app.actions.iter().enumerate() {
            let action = norm(action);
            let of_action = words.iter().filter(|w| starts(&action, w)).count();
            if of_action == 0 || !words.iter().all(|w| starts(&action, w) || starts(&name, w)) {
                continue;
            }
            // the whole query in the action's name goes before words found here and there
            let whole = if of_action == words.len() {
                score(&action, &q)
            } else {
                0
            };
            out.push((whole, i, k));
        }
    }
    out.sort_by_key(|(s, i, k)| (std::cmp::Reverse(*s), *i, *k));
    out.into_iter().map(|(_, i, k)| (i, k)).collect()
}

/// Aliases whose targets are not apps: an exact match runs the target as a command.
/// Returns `(alias, command)`.
pub fn command_aliases(apps: &[Searchable], query: &str, aliases: &Aliases) -> Vec<(String, String)> {
    let q = norm(query);
    aliases
        .get(&q)
        .map(|list| {
            list.iter()
                .filter(|t| !apps.iter().any(|app| targets(app, t)))
                .map(|t| (q.clone(), t.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// "yazi · files" when an alias or keyword matched, else the name.
pub fn label(name: &str, alias: &str) -> String {
    if alias.is_empty() {
        name.to_owned()
    } else {
        format!("{name} · {alias}")
    }
}

/// Seconds ago: "now", "4m", "2h", "yesterday", "2 days ago", "3 months ago".
pub fn age(seconds: f64) -> String {
    let s = seconds.round().max(0.) as u64;
    if s < 60 {
        return "now".into();
    }
    if s < 3600 {
        return format!("{}m", s / 60);
    }
    if s < 86400 {
        return format!("{}h", s / 3600);
    }
    let d = s / 86400;
    match d {
        1 => "yesterday".into(),
        d if d < 60 => format!("{d} days ago"),
        d => format!("{} months ago", d / 30),
    }
}

/// Looks like arithmetic worth a result without the `=` prefix: `2+2`, `3 * (4 - 1)`, `2^10`,
/// `15%`, `10 kg to lb`, `30 eur in huf`.
pub fn looks_like_math(q: &str) -> bool {
    let c: Vec<char> = q.chars().collect();
    // ^\s*[-+(]?\s*\d
    let mut i = 0;
    while i < c.len() && c[i].is_whitespace() {
        i += 1;
    }
    if i < c.len() && matches!(c[i], '-' | '+' | '(') {
        i += 1;
    }
    while i < c.len() && c[i].is_whitespace() {
        i += 1;
    }
    if i >= c.len() || !c[i].is_ascii_digit() {
        return false;
    }
    // [\d)]\s*[-+*/^%×÷]\s*[\d(.]
    for start in 0..c.len() {
        if !(c[start].is_ascii_digit() || c[start] == ')') {
            continue;
        }
        let mut j = start + 1;
        while j < c.len() && c[j].is_whitespace() {
            j += 1;
        }
        if j >= c.len() || !matches!(c[j], '-' | '+' | '*' | '/' | '^' | '%' | '×' | '÷') {
            continue;
        }
        j += 1;
        while j < c.len() && c[j].is_whitespace() {
            j += 1;
        }
        if j < c.len() && (c[j].is_ascii_digit() || c[j] == '(' || c[j] == '.') {
            return true;
        }
    }
    // ^\s*[-+]?[\d.,]+\s*[a-z°$€£]+\s+(to|in)\s+\S  (case-insensitive)
    let s = q.trim_start();
    let s = s.strip_prefix(['-', '+']).unwrap_or(s);
    let num = s
        .find(|ch: char| !(ch.is_ascii_digit() || ch == '.' || ch == ','))
        .unwrap_or(s.len());
    if num == 0 {
        return false;
    }
    let rest = s[num..].trim_start();
    let unit = rest
        .find(|ch: char| !(ch.is_ascii_alphabetic() || matches!(ch, '°' | '$' | '€' | '£')))
        .unwrap_or(rest.len());
    if unit == 0 {
        return false;
    }
    let after = &rest[unit..];
    if !after.starts_with(char::is_whitespace) {
        return false;
    }
    let after = after.trim_start();
    let lower = after.to_lowercase();
    for word in ["to", "in"] {
        if let Some(tail) = lower.strip_prefix(word)
            && tail.starts_with(char::is_whitespace)
            && !tail.trim_start().is_empty()
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn app(id: &str, name: &str, generic: &str, keywords: &[&str]) -> Searchable {
        Searchable {
            id: id.into(),
            name: name.into(),
            generic_name: generic.into(),
            keywords: keywords.iter().map(|s| s.to_string()).collect(),
            actions: Vec::new(),
        }
    }

    fn apps() -> Vec<Searchable> {
        vec![
            app("firefox.desktop", "Firefox", "Web Browser", &["internet", "www"]),
            app(
                "firewall-config.desktop",
                "Firewall",
                "Firewall configuration",
                &[],
            ),
            app("soundfire.desktop", "Soundfire", "Audio", &[]),
            app("yazi.desktop", "yazi", "File Manager", &["files", "fm"]),
            app(
                "org.kde.dolphin.desktop",
                "Dolphin",
                "File Manager",
                &["files", "explorer"],
            ),
            app("zathura.desktop", "Zathura", "Document Viewer", &["pdf"]),
            app("files.desktop", "Files Backup", "Backup", &[]),
        ]
    }

    fn names(apps: &[Searchable], r: &[Ranked]) -> Vec<String> {
        r.iter().map(|x| apps[x.index].name.clone()).collect()
    }

    #[test]
    fn prefixes() {
        assert_eq!(
            parse("v foo"),
            Parsed {
                mode: Mode::Clipboard,
                prefix: "v ",
                text: "foo"
            }
        );
        assert_eq!(parse("vlc").mode, Mode::Search);
        assert_eq!(parse("tr hello").mode, Mode::Translate);
        assert_eq!(parse("transmission").mode, Mode::Search);
        assert_eq!(parse(">ls -la").text, "ls -la");
        assert_eq!(parse("=2^10").mode, Mode::Calc);
        assert_eq!(parse(":star").mode, Mode::Emoji);
        assert_eq!(parse("/notes").mode, Mode::Files);
        assert_eq!(parse("? what").mode, Mode::Claude);
        assert_eq!(parse("").mode, Mode::Search);
        assert_eq!(prefix_for(Mode::Translate), "tr ");
    }

    #[test]
    fn exact_user_alias_ranks_first() {
        let apps = apps();
        let aliases = normalize_aliases(&json!({ "files": "org.kde.dolphin" }));
        let r = rank(&apps, "files", &aliases);
        assert_eq!(apps[r[0].index].name, "Dolphin");
        assert_eq!(r[0].alias, "files");
        assert_eq!(r[0].field, Field::Alias);
        assert_eq!(label(&apps[r[0].index].name, &r[0].alias), "Dolphin · files");
        assert_eq!(apps[r[1].index].name, "yazi");
        assert_eq!(label(&apps[r[1].index].name, &r[1].alias), "yazi · files");
        assert_eq!(apps[r[2].index].name, "Files Backup");
        assert_eq!(r[2].alias, "");
    }

    #[test]
    fn exact_alias_beats_exact_name() {
        let apps = apps();
        let r = rank(
            &apps,
            "firefox",
            &normalize_aliases(&json!({ "firefox": "zathura" })),
        );
        assert_eq!(names(&apps, &r)[..2], ["Zathura", "Firefox"]);
    }

    #[test]
    fn prefix_beats_substring_scattered_last() {
        let apps = apps();
        assert_eq!(
            names(&apps, &rank(&apps, "fir", &Aliases::new())),
            ["Firefox", "Firewall", "Soundfire"]
        );
        assert_eq!(names(&apps, &rank(&apps, "ffx", &Aliases::new()))[0], "Firefox");
    }

    #[test]
    fn keywords_and_generic_names() {
        let apps = apps();
        let r = rank(&apps, "pdf", &Aliases::new());
        assert_eq!(apps[r[0].index].name, "Zathura");
        assert_eq!(r[0].alias, "pdf");
        let r = rank(&apps, "web browser", &Aliases::new());
        assert_eq!(apps[r[0].index].name, "Firefox");
        assert_eq!(r[0].alias, "");
    }

    #[test]
    fn alias_forms_and_targets() {
        let a = normalize_aliases(&json!([
            { "alias": "Music", "app": "spotify" },
            { "alias": "music", "target": "cider.desktop" }
        ]));
        assert_eq!(a["music"], ["spotify", "cider.desktop"]);
        let qb = vec![app("org.qbittorrent.qBittorrent.desktop", "qBittorrent", "", &[])];
        let b = normalize_aliases(&json!({ "dl": ["org.qbittorrent.qBittorrent"] }));
        assert_eq!(rank(&qb, "dl", &b)[0].alias, "dl");
        let c = normalize_aliases(&json!({ "dl": "qbittorrent" }));
        assert_eq!(rank(&qb, "dl", &c).len(), 1);
        assert!(normalize_aliases(&Value::Null).is_empty());
    }

    #[test]
    fn aliases_that_are_not_apps_run_as_commands() {
        let apps = apps();
        let aliases = normalize_aliases(&json!({ "top": "kitty -e btop", "files": "yazi" }));
        assert_eq!(
            command_aliases(&apps, "top", &aliases),
            [("top".to_owned(), "kitty -e btop".to_owned())]
        );
        assert!(command_aliases(&apps, "files", &aliases).is_empty());
    }

    #[test]
    fn no_query_no_results() {
        let apps = apps();
        assert!(rank(&apps, "  ", &Aliases::new()).is_empty());
        assert!(rank(&apps, "qqqq", &Aliases::new()).is_empty());
    }

    #[test]
    fn ages_and_math() {
        assert_eq!(age(5.), "now");
        assert_eq!(age(240.), "4m");
        assert_eq!(age(2. * 86400.), "2 days ago");
        assert!(looks_like_math("2+2"));
        assert!(looks_like_math("3 * (4 - 1)"));
        assert!(looks_like_math("2^10"));
        assert!(looks_like_math("10 kg to lb"));
        assert!(looks_like_math("30 EUR in huf"));
        assert!(!looks_like_math("2048 game"));
        assert!(!looks_like_math("firefox"));
    }
}
