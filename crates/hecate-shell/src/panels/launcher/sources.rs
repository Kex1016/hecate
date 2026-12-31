//! What the launcher lists for a query: `LauncherSearch.qml`'s groups, as plain rows. The
//! slow sources (qalc, trans, file search) run as processes in the panel; their last
//! answers come in through [`Inputs`].

use std::sync::{Arc, LazyLock};

use haiiro_iced::Ink;

use super::apps::App;
use super::matching::{self, Aliases, Mode, Searchable};
use crate::services::apple::contacts::{self, Contact};

/// What a row does on Enter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// Start the app at this index of [`Inputs::apps`].
    App(usize),
    /// Run an action of the app: its index, and the action's.
    Action(usize, usize),
    /// `>`: a command, in a terminal when it starts with sudo.
    Run(String),
    /// `>`'s second row, and command aliases in a terminal.
    Terminal(String),
    /// A command alias, detached.
    Sh(String),
    /// Put text on the clipboard.
    Copy(String),
    /// A history entry (`<id>\t<text>`): put it back on the clipboard through the service.
    Clip(String),
    /// Copy the glyph and type it into the focused window (Shift+Enter only copies).
    Emoji { glyph: String, name: String },
    /// Open a URL.
    Url(String),
    /// A path under `~`.
    File(String),
    /// `?`: hand the question to Claude's ask panel.
    Claude(String),
    /// Nothing (a placeholder).
    Nothing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub key: String,
    pub text: String,
    /// The part of `text` painted foam (what matched).
    pub matched: String,
    pub meta: String,
    pub ink: Ink,
    /// The footer's word for Enter.
    pub hint: &'static str,
    /// A gold word before the text (`search the web` for "fir").
    pub verb: String,
    pub act: Act,
    /// Clipboard rows: the pin star, and whether it is a picture.
    pub pinned: bool,
    pub image: Option<String>,
    pub placeholder: bool,
    /// An app's own actions: how many, and whether they are listed under it.
    pub actions: usize,
    pub unfolded: bool,
    /// One of the actions listed under the app above.
    pub nested: bool,
}

impl Row {
    fn new(key: impl Into<String>, text: impl Into<String>, act: Act) -> Row {
        Row {
            key: key.into(),
            text: text.into(),
            matched: String::new(),
            meta: String::new(),
            ink: Ink::Text,
            hint: "open",
            verb: String::new(),
            act,
            pinned: false,
            image: None,
            placeholder: false,
            actions: 0,
            unfolded: false,
            nested: false,
        }
    }

    /// The press that does what this row does. It names the row: the list changes by itself.
    pub fn activate(&self) -> super::Message {
        super::Message::Activate(self.key.clone(), self.act.clone(), false)
    }

    fn meta(mut self, meta: impl Into<String>) -> Row {
        self.meta = meta.into();
        self
    }

    fn hint(mut self, hint: &'static str) -> Row {
        self.hint = hint;
        self
    }

    fn ink(mut self, ink: Ink) -> Row {
        self.ink = ink;
        self
    }

    fn matched(mut self, m: impl Into<String>) -> Row {
        self.matched = m.into();
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    /// Emoji and symbols, in lines.
    pub grid: bool,
    pub rows: Vec<Row>,
}

/// One file search answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHit {
    /// Relative to `~`.
    pub path: String,
    pub age: String,
}

/// Everything the groups are made from.
#[derive(Debug, Default, Clone)]
pub struct Inputs {
    pub apps: Arc<Vec<App>>,
    pub searchable: Arc<Vec<Searchable>>,
    /// The apps opened last, by id, newest first ([`super::recent`]).
    pub recent: Vec<String>,
    /// Gamepad mode, which has a list of its own ([`super::pad`]): B closes it while nothing is
    /// typed, so nothing is listed then.
    pub pad: bool,
    /// The app whose own actions are listed under it, by id.
    pub unfolded: Option<String>,
    pub aliases: Aliases,
    /// The clipboard history, newest first (`<id>\t<text>`, from Reliquary's service).
    pub clips: Vec<String>,
    /// The pinned entries: `(id, text)`.
    pub pins: Vec<(String, String)>,
    pub recent_emoji: Vec<(String, String)>,
    /// `(expression, result)` of the last qalc run.
    pub math: Option<(String, String)>,
    /// `(source, translation)` of the last trans run, and whether one runs.
    pub translation: Option<(String, String)>,
    pub translating: bool,
    /// `(needle, hits)` of the last file search.
    pub files: Option<(String, Vec<FileHit>)>,
    pub engine_base_url: String,
    pub excluded_sites: Vec<String>,
    /// Whether Claude's ask panel takes questions (`claude.enable`).
    pub claude_ready: bool,
    /// The calendar accounts' contacts (`contacts.json`), read when the launcher opens.
    pub contacts: Arc<Vec<Contact>>,
}

/// The symbols under the emoji grid.
pub const SYMBOLS: &[(&str, &str)] = &[
    ("★", "black star"),
    ("☆", "white star"),
    ("☼", "sun"),
    ("✦", "four pointed star"),
    ("✧", "white four pointed star"),
    ("⁂", "asterism"),
    ("»", "right guillemet"),
    ("«", "left guillemet"),
    ("♪", "eighth note"),
    ("♫", "beamed notes"),
    ("→", "right arrow"),
    ("←", "left arrow"),
    ("↑", "up arrow"),
    ("↓", "down arrow"),
    ("•", "bullet"),
    ("·", "middle dot"),
    ("…", "ellipsis"),
    ("—", "em dash"),
    ("°", "degree"),
    ("×", "multiplication"),
    ("÷", "division"),
    ("±", "plus minus"),
    ("≈", "almost equal"),
    ("≠", "not equal"),
    ("∞", "infinity"),
    ("♥", "heart suit"),
    ("♦", "diamond suit"),
    ("♣", "club suit"),
    ("♠", "spade suit"),
    ("☺", "smiling face"),
];

/// Unicode's emoji (fully qualified, no skin tones), as the QML shell's `assets/emoji.txt`.
pub static EMOJI: LazyLock<Vec<(String, String)>> = LazyLock::new(|| {
    let text = include_str!("emoji.txt");
    let data = text.split_once("### DATA ###\n").map_or("", |(_, d)| d);
    data.lines()
        .filter_map(|l| {
            let l = l.trim();
            let (g, n) = l.split_once(' ')?;
            Some((g.to_owned(), n.to_owned()))
        })
        .collect()
});

/// Fuzzy filter standing in for fuzzysort: every entry whose text has the query's letters in
/// order, best first, ties in list order.
pub fn fuzzy<'a, T>(items: &'a [T], q: &str, text: impl Fn(&T) -> &str) -> Vec<&'a T> {
    let q = matching::norm(q);
    let mut scored: Vec<(u32, usize, &T)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| {
            let s = matching::score(&text(it).to_lowercase(), &q);
            (s > 0).then_some((s, i, it))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, t)| t).collect()
}

/// A history line: `<id>\t<text>`.
pub fn clip_id(entry: &str) -> &str {
    entry.split('\t').next().unwrap_or("")
}

pub fn clip_text(entry: &str) -> &str {
    entry
        .split_once(char::is_whitespace)
        .map_or("", |(_, t)| t.trim_start())
}

/// `[[ binary data 12 KiB png 1920x1080 ]]` -> `1920×1080 png`.
pub fn clip_image(entry: &str) -> Option<String> {
    let t = clip_text(entry);
    if !(t.starts_with("[[") && t.ends_with("]]") && t.contains("binary data")) {
        return None;
    }
    let words: Vec<&str> = t.trim_matches(['[', ']', ' ']).split_whitespace().collect();
    let size = words.iter().position(|w| {
        w.split_once('x')
            .is_some_and(|(a, b)| a.parse::<u32>().is_ok() && b.parse::<u32>().is_ok())
    })?;
    let kind = if size > 0 { words[size - 1] } else { "" };
    Some(
        format!("{} {kind}", words[size].replace('x', "×"))
            .trim()
            .to_owned(),
    )
}

/// The id of a clipboard entry in the list format (`<id>\t<text>`), as the service numbers it.
pub fn clip_number_id(entry: &str) -> Option<u64> {
    clip_id(entry).parse().ok()
}

/// The clipboard service's entries in the list's format (`<id>\t<text>`; a picture's text is
/// cliphist's `[[ binary data <size> <type> <w>x<h> ]]`, which the list turns into a picture
/// row), newest first, and its pins as `(id, text)`.
pub fn clips_from_state(state: &crate::services::clipboard::State) -> (Vec<String>, Vec<(String, String)>) {
    use crate::services::clipboard::store::Kind;
    let mut clips = Vec::new();
    let mut pins = Vec::new();
    for e in &state.entries {
        let text = match e.kind {
            Kind::Image => {
                let kind = e.mime.rsplit('/').next().unwrap_or("png");
                match e.dimensions {
                    Some((w, h)) => format!("[[ binary data {} bytes {kind} {w}x{h} ]]", e.size),
                    None => format!("[[ binary data {} bytes {kind} 0x0 ]]", e.size),
                }
            }
            _ => e.preview.clone(),
        };
        if e.pinned {
            pins.push((
                e.id.to_string(),
                if e.kind == Kind::Image {
                    String::new()
                } else {
                    text.clone()
                },
            ));
        }
        clips.push(format!("{}\t{text}", e.id));
    }
    (clips, pins)
}

pub fn is_pinned(pins: &[(String, String)], entry: &str) -> bool {
    pin_index(pins, entry).is_some()
}

pub fn pin_index(pins: &[(String, String)], entry: &str) -> Option<usize> {
    let id = clip_id(entry);
    let text = clip_text(entry);
    let image = clip_image(entry).is_some();
    pins.iter()
        .position(|(pid, ptext)| pid == id || (!image && !ptext.is_empty() && ptext == text))
}

/// What the QML `StringUtils.cleanCliphistEntry` showed: the text without its id, on one line.
fn clean_clip(entry: &str) -> String {
    clip_text(entry).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The groups for a query.
pub fn groups(query: &str, inputs: &Inputs) -> Vec<Group> {
    let parsed = matching::parse(query);
    let t = parsed.text.trim();
    let one = |name: &str, rows: Vec<Row>| {
        vec![Group {
            name: name.into(),
            grid: false,
            rows,
        }]
    };
    match parsed.mode {
        Mode::Run => {
            if t.is_empty() {
                return vec![];
            }
            one(
                "run",
                vec![
                    Row::new(format!("run:{t}"), t, Act::Run(t.into()))
                        .ink(Ink::Gold)
                        .meta("sh")
                        .hint("run"),
                    Row::new("run:term", t, Act::Terminal(t.into()))
                        .meta("in a terminal")
                        .hint("run"),
                ],
            )
        }
        Mode::Calc => {
            if t.is_empty() {
                return vec![];
            }
            let result = inputs.math.as_ref().filter(|(f, r)| f == t && !r.is_empty());
            let text = result.map_or_else(|| t.to_owned(), |(_, r)| format!("{t} → {r}"));
            let act = result.map_or(Act::Nothing, |(_, r)| Act::Copy(r.clone()));
            one(
                "calculate",
                vec![
                    Row::new(format!("calculate:{t}"), text, act)
                        .meta("qalc")
                        .hint("copy"),
                ],
            )
        }
        Mode::Clipboard => {
            let entries: Vec<&String> = if t.is_empty() {
                inputs.clips.iter().collect()
            } else if inputs.clips.is_empty() {
                vec![]
            } else {
                fuzzy(&inputs.clips, t, |e| clip_text(e))
            };
            let (mut pinned, mut rest) = (vec![], vec![]);
            for e in entries.into_iter().take(60) {
                if is_pinned(&inputs.pins, e) {
                    pinned.push(e);
                } else {
                    rest.push(e);
                }
            }
            let rows = pinned
                .into_iter()
                .chain(rest)
                .map(|e| {
                    let image = clip_image(e);
                    let pin = is_pinned(&inputs.pins, e);
                    let mut r = Row::new(
                        format!("clip:{e}"),
                        if image.is_some() {
                            String::new()
                        } else {
                            clean_clip(e)
                        },
                        Act::Clip(e.clone()),
                    )
                    .matched(t)
                    .meta(if pin { "pinned" } else { "" })
                    .hint("paste");
                    r.pinned = pin;
                    r.image = image;
                    r
                })
                .collect();
            one("clipboard", rows)
        }
        Mode::Emoji => emoji_groups(t, inputs),
        Mode::Translate => {
            if t.is_empty() {
                return vec![];
            }
            let ready = inputs
                .translation
                .as_ref()
                .filter(|(s, r)| s == t && !r.is_empty());
            let row = match ready {
                Some((_, r)) => Row::new("translate", r.clone(), Act::Copy(r.clone())),
                None => Row::new(
                    "translate",
                    if inputs.translating {
                        "translating…".to_owned()
                    } else {
                        t.to_owned()
                    },
                    Act::Nothing,
                )
                .ink(Ink::InkMuted),
            };
            one("translate", vec![row.meta("trans").hint("copy")])
        }
        Mode::Files => file_group(t, 40, inputs),
        Mode::Claude => {
            let ready = inputs.claude_ready;
            let mut r = Row::new(
                "claude:ask",
                if t.is_empty() {
                    "ask claude".to_owned()
                } else {
                    format!("ask claude: {t}")
                },
                if ready {
                    Act::Claude(t.into())
                } else {
                    Act::Nothing
                },
            )
            .ink(if ready { Ink::Text } else { Ink::InkMuted })
            .meta(if ready { "Mod+/" } else { "not set up yet" })
            .hint("ask");
            r.placeholder = !ready;
            one("claude", vec![r])
        }
        Mode::Search => search_groups(t, inputs),
    }
}

fn emoji_row(glyph: &str, name: &str, group: &str) -> Row {
    Row::new(
        format!("{group}:{glyph}"),
        glyph,
        Act::Emoji {
            glyph: glyph.into(),
            name: name.into(),
        },
    )
    .meta(name)
    .hint("type it")
}

fn emoji_groups(t: &str, inputs: &Inputs) -> Vec<Group> {
    let mut out = vec![];
    if t.is_empty() && !inputs.recent_emoji.is_empty() {
        out.push(Group {
            name: "recent".into(),
            grid: true,
            rows: inputs
                .recent_emoji
                .iter()
                .map(|(g, n)| emoji_row(g, n, "recent"))
                .collect(),
        });
    }
    let found: Vec<&(String, String)> = if t.is_empty() {
        EMOJI.iter().collect()
    } else {
        fuzzy(&EMOJI, t, |e| e.1.as_str())
    };
    if !found.is_empty() {
        out.push(Group {
            name: if t.is_empty() { "all" } else { "emoji" }.into(),
            grid: true,
            rows: found
                .into_iter()
                .take(80)
                .map(|(g, n)| emoji_row(g, n, "emoji"))
                .collect(),
        });
    }
    let lower = t.to_lowercase();
    let sym: Vec<Row> = SYMBOLS
        .iter()
        .filter(|(_, n)| t.is_empty() || n.contains(&lower))
        .map(|(g, n)| emoji_row(g, n, "symbols"))
        .collect();
    if !sym.is_empty() {
        out.push(Group {
            name: "symbols".into(),
            grid: true,
            rows: sym,
        });
    }
    out
}

fn file_group(t: &str, limit: usize, inputs: &Inputs) -> Vec<Group> {
    let Some((needle, hits)) = &inputs.files else {
        return vec![];
    };
    if t.is_empty() || needle != t || hits.is_empty() {
        return vec![];
    }
    vec![Group {
        name: "files".into(),
        grid: false,
        rows: hits
            .iter()
            .take(limit)
            .map(|h| {
                Row::new(
                    format!("file:{}", h.path),
                    format!("~/{}", h.path),
                    Act::File(h.path.clone()),
                )
                .matched(t)
                .ink(Ink::Iris)
                .meta(h.age.clone())
            })
            .collect(),
    }]
}

/// `duckduckgo` -> `ddg`, else the host's first word.
pub fn engine_name(base: &str) -> String {
    let rest = base
        .strip_prefix("https://")
        .or_else(|| base.strip_prefix("http://"))
        .unwrap_or("");
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let host: String = rest.chars().take_while(|c| *c != '.' && *c != '/').collect();
    match host.as_str() {
        "" => "web".into(),
        "duckduckgo" => "ddg".into(),
        _ => host,
    }
}

/// The web search URL for `t`, sites excluded.
pub fn web_url(t: &str, base: &str, excluded: &[String]) -> String {
    use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
    // encodeURIComponent leaves these unescaped
    const SET: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'!')
        .remove(b'~')
        .remove(b'*')
        .remove(b'\'')
        .remove(b'(')
        .remove(b')');
    let mut url = format!("{base}{}", utf8_percent_encode(t, SET));
    for site in excluded {
        url.push_str(&utf8_percent_encode(&format!(" -site:{site}"), SET).to_string());
    }
    url
}

/// An app's row, and its own actions after it while they are unfolded.
fn app_rows(inputs: &Inputs, index: usize, alias: &str, t: &str) -> Vec<Row> {
    let app = &inputs.apps[index];
    let mut row = Row::new(
        format!("app:{}", app.id),
        matching::label(&app.name, alias),
        Act::App(index),
    )
    .matched(if alias.is_empty() {
        t.to_owned()
    } else {
        format!("· {alias}")
    })
    .meta(app.meta());
    row.actions = app.actions.len();
    row.unfolded = inputs.unfolded.as_ref() == Some(&app.id);
    let unfolded = row.unfolded;
    let nested = app.actions.iter().enumerate().filter(|_| unfolded);
    let nested = nested.map(|(k, a)| {
        let act = Act::Action(index, k);
        let mut row = Row::new(format!("action:{}:{}", app.id, a.id), a.name.clone(), act);
        row.nested = true;
        row.hint("run it")
    });
    std::iter::once(row).chain(nested).collect()
}

fn search_groups(t: &str, inputs: &Inputs) -> Vec<Group> {
    if t.is_empty() {
        let shown = if inputs.pad {
            vec![]
        } else {
            super::recent::shown(&inputs.recent, &inputs.apps)
        };
        if shown.is_empty() {
            return vec![];
        }
        let rows = shown.into_iter().flat_map(|i| app_rows(inputs, i, "", ""));
        return vec![Group {
            name: "apps".into(),
            grid: false,
            rows: rows.collect(),
        }];
    }
    let mut out = vec![];
    let commands = matching::command_aliases(&inputs.searchable, t, &inputs.aliases)
        .into_iter()
        .map(|(alias, command)| {
            Row::new(
                format!("alias:{command}"),
                matching::label(&command, &alias),
                Act::Sh(command.clone()),
            )
            .matched(format!("· {alias}"))
            .meta("command")
            .hint("run")
        });
    let apps = matching::rank(&inputs.searchable, t, &inputs.aliases)
        .into_iter()
        .enumerate()
        .take_while(|(i, r)| *i < 8 || r.score >= matching::EXACT)
        .flat_map(|(_, r)| app_rows(inputs, r.index, &r.alias, t));
    let named = matching::rank_actions(&inputs.searchable, t)
        .into_iter()
        .filter(|(i, _)| inputs.unfolded.as_ref() != Some(&inputs.apps[*i].id))
        .take(4)
        .map(|(i, k)| {
            let (app, a) = (&inputs.apps[i], &inputs.apps[i].actions[k]);
            Row::new(
                format!("named:{}:{}", app.id, a.id),
                format!("{} › {}", app.name, a.name),
                Act::Action(i, k),
            )
            .matched(t)
            .hint("run it")
        });
    let rows: Vec<Row> = commands.chain(apps).chain(named).collect();
    if !rows.is_empty() {
        out.push(Group {
            name: "apps".into(),
            grid: false,
            rows,
        });
    }
    out.extend(file_group(t, 3, inputs));
    out.extend(contact_group(t, inputs));

    let mut actions = vec![];
    if matching::looks_like_math(t)
        && let Some((f, r)) = &inputs.math
        && f == t
        && !r.is_empty()
    {
        actions.push(
            Row::new("act:math", format!("{t} → {r}"), Act::Copy(r.clone()))
                .meta("qalc")
                .hint("copy"),
        );
    }
    let mut web = Row::new(
        "act:web",
        format!("for \"{t}\""),
        Act::Url(web_url(t, &inputs.engine_base_url, &inputs.excluded_sites)),
    )
    .meta(engine_name(&inputs.engine_base_url))
    .hint("search");
    web.verb = "search the web".into();
    actions.push(web);
    out.push(Group {
        name: "actions".into(),
        grid: false,
        rows: actions,
    });
    out
}

/// Up to three contacts; Enter copies the number, or the e-mail when there is no number.
fn contact_group(t: &str, inputs: &Inputs) -> Option<Group> {
    let rows: Vec<Row> = contacts::search(&inputs.contacts, t, 3)
        .into_iter()
        .map(|c| {
            let phone = c.phones.first().map_or("", |p| p.value.as_str());
            let email = c.emails.first().map_or("", |e| e.value.as_str());
            let copy = if phone.is_empty() { email } else { phone };
            let key = if c.uid.is_empty() { &c.name } else { &c.uid };
            Row::new(
                format!("contact:{key}"),
                c.name.clone(),
                if copy.is_empty() {
                    Act::Nothing
                } else {
                    Act::Copy(copy.to_owned())
                },
            )
            .matched(t)
            .meta(if c.account.is_empty() {
                "contacts".to_owned()
            } else {
                format!("{} contacts", c.account.to_lowercase())
            })
            .hint(if !phone.is_empty() {
                "copy number"
            } else if !email.is_empty() {
                "copy email"
            } else {
                ""
            })
        })
        .collect();
    (!rows.is_empty()).then(|| Group {
        name: "contacts".into(),
        grid: false,
        rows,
    })
}

/// The groups' rows in display order, each with its group's index.
pub fn flatten(groups: &[Group]) -> Vec<(usize, &Row)> {
    groups
        .iter()
        .enumerate()
        .flat_map(|(gi, g)| g.rows.iter().map(move |r| (gi, r)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::apps::Action;
    use super::*;

    fn inputs() -> Inputs {
        let apps = vec![
            App {
                id: "firefox.desktop".into(),
                name: "Firefox".into(),
                generic_name: "Web Browser".into(),
                exec: "firefox %u".into(),
                actions: ["New Window", "New Private Window"]
                    .map(|n| Action {
                        id: n.to_lowercase().replace(' ', "-"),
                        name: n.into(),
                        exec: "firefox".into(),
                        ..Action::default()
                    })
                    .into(),
                ..App::default()
            },
            App {
                id: "kitty.desktop".into(),
                name: "kitty".into(),
                exec: "kitty".into(),
                ..App::default()
            },
        ];
        Inputs {
            searchable: Arc::new(apps.iter().map(App::searchable).collect()),
            apps: Arc::new(apps),
            engine_base_url: "https://duckduckgo.com/?q=".into(),
            excluded_sites: vec!["quora.com".into()],
            ..Inputs::default()
        }
    }

    #[test]
    fn search_lists_apps_then_the_web() {
        let g = groups("fire", &inputs());
        assert_eq!(g[0].name, "apps");
        assert_eq!(g[0].rows[0].text, "Firefox");
        assert_eq!(g[0].rows[0].meta, "web browser");
        let web = &g.last().unwrap().rows[0];
        assert_eq!(web.verb, "search the web");
        assert_eq!(web.text, "for \"fire\"");
        assert_eq!(web.meta, "ddg");
        assert_eq!(
            web.act,
            Act::Url("https://duckduckgo.com/?q=fire%20-site%3Aquora.com".into())
        );
    }

    #[test]
    fn with_nothing_typed_the_last_apps_are_there() {
        let mut i = inputs();
        i.recent = vec!["kitty.desktop".into()];
        let names = |i: &Inputs| {
            let g = groups("", i);
            g.iter()
                .flat_map(|g| &g.rows)
                .map(|r| r.text.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&i), ["kitty", "Firefox"]);
        i.unfolded = Some("firefox.desktop".into());
        assert_eq!(names(&i)[1..], ["Firefox", "New Window", "New Private Window"]);
        i.pad = true;
        assert!(groups("", &i).is_empty());
    }

    #[test]
    fn an_app_lists_its_actions_and_a_name_finds_one() {
        let mut i = inputs();
        let g = groups("fire", &i);
        assert_eq!((g[0].rows.len(), g[0].rows[0].actions), (1, 2));
        i.unfolded = Some("firefox.desktop".into());
        let g = groups("fire", &i);
        assert!(g[0].rows[0].unfolded && !g[0].rows[0].nested);
        let nested: Vec<_> = g[0].rows[1..]
            .iter()
            .map(|r| (&*r.text, r.nested, &r.act))
            .collect();
        assert_eq!(
            nested,
            [
                ("New Window", true, &Act::Action(0, 0)),
                ("New Private Window", true, &Act::Action(0, 1))
            ]
        );
        i.unfolded = None;
        for q in ["private", "firefox priv"] {
            let g = groups(q, &i);
            let row = g[0].rows.last().unwrap();
            assert_eq!(row.text, "Firefox › New Private Window", "{q}");
            assert_eq!((row.nested, &row.act), (false, &Act::Action(0, 1)));
        }
        // too short to mean an action, and the app's own name isn't one
        assert_eq!(groups("ne", &i)[0].name, "actions");
        assert_eq!(groups("firefox", &i)[0].rows.len(), 1);
    }

    /// "hecate" is a keyword of every one of hecate's own apps, more than a search otherwise shows.
    #[test]
    fn hecate_finds_every_app_of_its_own() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut apps = vec![];
        for dir in [
            "hecate-lectern/data",
            "hecate-satchel/data",
            "hecate-scribe/dist",
            "hecate-scry/data",
            "hecate-seance/data",
            "hecate-shell/data",
        ] {
            for file in std::fs::read_dir(root.join(dir)).unwrap() {
                let file = file.unwrap().path();
                if file.extension().is_none_or(|e| e != "desktop") {
                    continue;
                }
                let text = std::fs::read_to_string(&file).unwrap();
                let id = file.file_name().unwrap().to_str().unwrap();
                apps.push(super::super::apps::parse(id, &text, &Default::default(), &file).unwrap());
            }
        }
        assert!(apps.len() > 8, "{}", apps.len());
        let mut want: Vec<String> = apps.iter().map(|a| format!("{} · hecate", a.name)).collect();
        let i = Inputs {
            searchable: Arc::new(apps.iter().map(App::searchable).collect()),
            apps: Arc::new(apps),
            ..Inputs::default()
        };
        let mut found: Vec<String> = groups("hecate", &i)[0]
            .rows
            .iter()
            .map(|r| r.text.clone())
            .collect();
        want.sort();
        found.sort();
        assert_eq!(found, want);
    }

    #[test]
    fn contacts_come_after_apps_and_copy_the_number() {
        let mut i = inputs();
        i.contacts = Arc::new(contacts::read(
            r#"[{"uid": "1", "name": "Kovács Anna", "first": "Anna", "account": "iCloud",
                 "phones": [{"type": "cell", "value": "+36 30 123 4567"}]},
                {"uid": "2", "name": "Anna Kuro", "emails": [{"type": "home", "value": "a@k.org"}]}]"#,
        ));
        let g = groups("anna", &i);
        let c = g.iter().find(|g| g.name == "contacts").unwrap();
        assert_eq!(c.rows.len(), 2);
        assert_eq!(c.rows[0].meta, "icloud contacts");
        assert_eq!(c.rows[0].hint, "copy number");
        assert_eq!(c.rows[0].act, Act::Copy("+36 30 123 4567".into()));
        assert_eq!(c.rows[1].meta, "contacts");
        assert_eq!(c.rows[1].hint, "copy email");
        assert_eq!(g.last().unwrap().name, "actions");
    }

    #[test]
    fn modes() {
        let i = inputs();
        let run = groups(">ls -la", &i);
        assert_eq!(run[0].rows[0].act, Act::Run("ls -la".into()));
        assert_eq!(run[0].rows[1].act, Act::Terminal("ls -la".into()));
        let mut calc = i.clone();
        calc.math = Some(("2+2".into(), "4".into()));
        assert_eq!(groups("=2+2", &calc)[0].rows[0].text, "2+2 → 4");
        // math shows in a plain search too, above the web
        let s = groups("2+2", &calc);
        assert_eq!(s.last().unwrap().rows[0].act, Act::Copy("4".into()));
        let claude = groups("? hi", &i);
        assert!(claude[0].rows[0].placeholder);
        assert_eq!(claude[0].rows[0].meta, "not set up yet");
    }

    #[test]
    fn emoji_and_symbols() {
        let g = groups(":star", &inputs());
        assert!(g.iter().all(|g| g.grid));
        assert!(
            g.iter()
                .any(|g| g.name == "symbols" && g.rows.iter().any(|r| r.text == "★"))
        );
        assert!(EMOJI.len() > 1000);
    }

    #[test]
    fn clipboard_pins_first_and_images() {
        let mut i = inputs();
        i.clips = vec![
            "3\thello world".into(),
            "2\t[[ binary data 12 KiB png 1920x1080 ]]".into(),
            "1\tpinned thing".into(),
        ];
        i.pins = vec![("1".into(), "pinned thing".into())];
        let g = groups("v ", &i);
        let rows = &g[0].rows;
        assert!(rows[0].pinned);
        assert_eq!(rows[0].text, "pinned thing");
        assert_eq!(rows[2].image.as_deref(), Some("1920×1080 png"));
        assert_eq!(groups("v hel", &i)[0].rows.len(), 1);
    }

    #[test]
    fn engine_names() {
        assert_eq!(engine_name("https://www.google.com/search?q="), "google");
        assert_eq!(engine_name("https://duckduckgo.com/?q="), "ddg");
        assert_eq!(engine_name(""), "web");
    }
}
