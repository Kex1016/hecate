//! What the popover says: the words of its parts, broken into lines of cells. Nothing here is asked of a
//! disk or of the shell, so it can be made for every key.

use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use haiiro_iced::Ink;
use haiiro_iced::text::{cells, wrapped};

use crate::suggest::model::words::parts;
use crate::suggest::{
    Arguments, Kind, Parameter, ParameterKind, Popover, Ran, Row, Signature, Suggestion, Words,
};

/// The most lines of what a command takes.
const TAKES: usize = 3;
/// The most lines of the sentence, and of one fact.
const SENTENCE: usize = 4;
const FACT: usize = 2;
/// The most types named for what goes in and what comes out.
const TYPES: usize = 6;
/// Blanks between a fact's word and what it says.
const GAP: usize = 2;

/// Words in one ink that stay together in a line.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub text: String,
    pub ink: Ink,
    /// The parameter the cursor is at.
    pub now: bool,
}

/// What stands in a line, each from its cell on.
pub type Line = Vec<(usize, Piece)>;
/// Lines that belong together. There is room between one block and the next.
pub type Block = Vec<Line>;

fn piece(text: impl Into<String>, ink: Ink) -> Piece {
    Piece {
        text: text.into(),
        ink,
        now: false,
    }
}

/// `text` in at most `cols` cells, with `…` at its end if something is missing.
pub fn cut(text: &str, cols: usize) -> String {
    if cells(text) <= cols {
        return text.to_owned();
    }
    let mut out = wrapped(text, cols.saturating_sub(1).max(1), 0, 1)
        .pop()
        .unwrap_or_default();
    out.push('…');
    out
}

/// Pieces one after the other with a blank between, in lines of `cols` cells.
fn flow(pieces: impl IntoIterator<Item = Piece>, cols: usize) -> Block {
    let mut lines: Block = vec![vec![]];
    let mut used = 0;
    for mut piece in pieces {
        piece.text = cut(&piece.text, cols);
        let wide = cells(&piece.text);
        if used > 0 && used + 1 + wide > cols {
            lines.push(vec![]);
            used = 0;
        }
        let at = if used > 0 { used + 1 } else { 0 };
        used = at + wide;
        lines.last_mut().expect("one at least").push((at, piece));
    }
    lines
}

/// `most` of the lines, with the one that `now` is in, and a mark where the rest is missing.
fn few(mut lines: Block, most: usize, cols: usize) -> Block {
    if lines.len() <= most {
        return lines;
    }
    let now = lines.iter().position(|l| l.iter().any(|(_, p)| p.now));
    let first = now.map_or(0, |now| (now + 1).saturating_sub(most));
    let more = first + most < lines.len();
    lines.drain(..first);
    lines.truncate(most);
    let mark = piece("…", Ink::Subtle);
    if more && let Some(line) = lines.last_mut() {
        let end = |line: &Line| line.last().map_or(0, |(at, p)| at + cells(&p.text) + 1);
        while end(line) >= cols && line.len() > 1 && !line[line.len() - 1].1.now {
            line.pop();
        }
        if end(line) < cols {
            line.push((end(line), mark));
        }
    }
    lines
}

/// Plain words in lines, no more than `most` of them.
fn sentence(text: &str, cols: usize, most: usize) -> Vec<String> {
    let mut lines = wrapped(text, cols, 0, most + 1);
    if lines.len() > most {
        lines.truncate(most);
        if let Some(last) = lines.last_mut() {
            *last = cut(&format!("{last} …"), cols);
        }
    }
    lines
}

/// A parameter as it is written in a line: `...rest`, `--all -a`.
fn parameter(p: &Parameter) -> String {
    match (p.kind, p.short) {
        (ParameterKind::Positional, _) if p.optional => format!("({})", &*p.name),
        (ParameterKind::Positional, _) => p.name.to_string(),
        (ParameterKind::Rest, _) => format!("...{}", &*p.name),
        // a flag that has only its letter
        (_, Some(short)) if p.name.is_empty() => format!("-{short}"),
        (_, Some(short)) => format!("--{} -{short}", &*p.name),
        (_, None) => format!("--{}", &*p.name),
    }
}

fn signature(of: &Signature, at: Option<usize>, cols: usize) -> Block {
    let takes = of.parameters.iter().enumerate().map(|(n, p)| Piece {
        text: parameter(p),
        ink: if at == Some(n) { Ink::Text } else { Ink::Subtle },
        now: at == Some(n),
    });
    let all = std::iter::once(piece(&*of.name, Ink::Foam)).chain(takes);
    few(flow(all, cols), TAKES, cols)
}

/// The line above the rows: what the command takes.
pub fn arguments(of: &Arguments, cols: usize) -> Block {
    signature(&of.signature, of.at, cols)
}

/// The parameter a row names.
fn flag<'a>(list: &'a Popover, row: &Suggestion) -> Option<&'a Parameter> {
    let name = row.text.trim_end();
    let parameters = &list.arguments.as_ref()?.signature.parameters;
    parameters.iter().find(|p| match name.strip_prefix("--") {
        _ if !matches!(p.kind, ParameterKind::Named | ParameterKind::Switch) => false,
        Some(name) => *p.name == *name,
        None => p
            .short
            .is_some_and(|short| name.strip_prefix('-') == Some(short.encode_utf8(&mut [0; 4]))),
    })
}

/// What stands behind the name of a row: the short form of a flag.
pub fn behind(list: &Popover, row: &Row) -> String {
    let long = row.suggestion.kind == Kind::Flag && row.suggestion.text.starts_with("--");
    flag(list, &row.suggestion)
        .filter(|_| long)
        .and_then(|p| p.short)
        .map_or_else(String::new, |short| format!(" -{short}"))
}

/// What a row is, in the word at its right.
pub fn kind(list: &Popover, row: &Row) -> &'static str {
    match row.suggestion.kind {
        // `test` of `cargo`: the program is the word before it
        Kind::Program if !before(list, &row.suggestion).1.is_empty() => "command",
        Kind::Command => "command",
        Kind::Keyword => "keyword",
        Kind::Alias => "alias",
        Kind::Program => "program",
        Kind::Flag => "flag",
        Kind::File => "file",
        Kind::Folder => "folder",
        Kind::Variable => "variable",
        Kind::Field => "field",
        Kind::Module => "module",
        Kind::Operator => "operator",
        Kind::Branch => "branch",
        Kind::Tag => "tag",
        Kind::Remote => "remote",
        Kind::Target => "target",
        Kind::History => "history",
        Kind::Value => "value",
    }
}

/// What stands in the line before a row's text: the word it goes on with (`$env.`), and the command with
/// its other words.
fn before<'a>(list: &'a Popover, row: &Suggestion) -> (&'a str, &'a str) {
    let line = list.told.before().get(..row.replaces.start).unwrap_or_default();
    let parts = parts(line);
    let words = &parts[parts.len() - 1];
    let (first, last) = (words[0].start, words[words.len() - 1].start);
    (&line[last..], &line[first..last])
}

/// `path` with `~` for the home folder.
fn short(path: &str, home: &Path) -> String {
    match Path::new(path).strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) if home.parent().is_some() => format!("~/{}", rest.display()),
        _ => path.to_owned(),
    }
}

/// The whole path of a row, without asking the disk.
fn path(list: &Popover, row: &Suggestion, home: &Path) -> String {
    let name = row.label.trim_end();
    let quoted = ['"', '\'', '`']
        .into_iter()
        .find_map(|q| name.strip_prefix(q)?.strip_suffix(q));
    let name = quoted.unwrap_or(name);
    if name.starts_with('~') {
        return name.to_owned();
    }
    let mut out = PathBuf::new();
    for part in list.told.folder.join(name).components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            part => out.push(part),
        }
    }
    let end = if name.ends_with('/') { "/" } else { "" };
    let out = Words::new(&out.to_string_lossy(), 2 * Suggestion::LABEL);
    format!("{}{end}", short(&out, home))
}

/// A shape or a type in nushell's words, in plainer ones: `oneof<cell-path, closure(any)>` is
/// `cell path or closure`.
fn plainly(words: &str) -> String {
    let words = words.trim();
    if let Some(inner) = words.strip_prefix("oneof<").and_then(|w| w.strip_suffix('>')) {
        let mut out: Vec<String> = vec![];
        let (mut depth, mut from) = (0, 0);
        for (at, c) in inner.char_indices().chain([(inner.len(), ',')]) {
            match c {
                '<' | '(' => depth += 1,
                '>' | ')' => depth -= 1,
                ',' if depth <= 0 => {
                    let one = plainly(&inner[from..at]);
                    if !one.is_empty() && !out.contains(&one) {
                        out.push(one);
                    }
                    from = at + 1;
                }
                _ => {}
            }
        }
        return out.join(" or ");
    }
    let end = words.find(['<', '(']).unwrap_or(words.len());
    words[..end].replace('-', " ")
}

fn types<'a>(all: impl Iterator<Item = &'a Words>) -> String {
    let mut out: Vec<String> = vec![];
    for one in all.map(|w| plainly(w)) {
        if !out.contains(&one) {
            out.push(one);
        }
    }
    if out.len() > TYPES {
        out.truncate(TYPES);
        out.push("more".into());
    }
    out.join(", ")
}

fn count(n: u64, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// How long ago `then` was. Nothing if the clock says it is still to come.
fn ago(then: SystemTime, now: SystemTime) -> Option<String> {
    let s = now.duration_since(then).ok()?.as_secs();
    const DAY: u64 = 86400;
    Some(
        match s {
            0..60 => return Some("just now".into()),
            60..3600 => count(s / 60, "minute"),
            3600..DAY => count(s / 3600, "hour"),
            _ if s < 14 * DAY => count(s / DAY, "day"),
            _ if s < 60 * DAY => count(s / (7 * DAY), "week"),
            _ if s < 730 * DAY => count(s / (30 * DAY), "month"),
            _ => count(s / (365 * DAY), "year"),
        } + " ago",
    )
}

fn lasted(took: Duration) -> String {
    let s = took.as_secs();
    match s {
        0 => format!("{:.1} s", (took.as_secs_f32() * 10.).floor().max(1.) / 10.),
        1..60 => format!("{s} s"),
        60..3600 => format!("{} min {} s", s / 60, s % 60),
        _ => format!("{} h {} min", s / 3600, s / 60 % 60),
    }
}

type Facts = Vec<(String, String)>;

fn ran(ran: &Ran, home: &Path, now: SystemTime) -> Facts {
    let took = ran.took.map(lasted);
    let how = ran.status.map(|status| match status {
        0 => "well".to_owned(),
        code => format!("with {code}"),
    });
    let ended = match (how, took) {
        (Some(how), Some(took)) => Some(format!("{how}, after {took}")),
        (None, Some(took)) => Some(format!("after {took}")),
        (how, None) => how,
    };
    let when = ran.when.and_then(|then| ago(then, now));
    let folder = ran.folder.as_ref().map(|folder| short(folder, home));
    [("ran", when), ("in", folder), ("ended", ended)]
        .into_iter()
        .filter_map(|(word, says)| Some((word.to_owned(), says?)))
        .collect()
}

fn of_command(of: &Signature) -> Facts {
    let mut out: Facts = vec![];
    for p in &of.parameters {
        let many = match p.kind {
            ParameterKind::Positional if p.optional => ", or nothing",
            ParameterKind::Positional => "",
            ParameterKind::Rest => ", any number",
            _ => continue,
        };
        let shape = p.shape.as_ref().map_or("any".into(), |shape| plainly(shape));
        out.push((p.name.to_string(), format!("{shape}{many}")));
    }
    out.truncate(3);
    if !of.types.is_empty() {
        let takes = types(of.types.iter().map(|t| &t.0));
        let same = of.types.iter().all(|t| plainly(&t.0) == plainly(&t.1));
        let gives = if same && !matches!(&*takes, "any" | "nothing") {
            "the same type".into()
        } else {
            types(of.types.iter().map(|t| &t.1))
        };
        out.push(("takes".into(), takes));
        out.push(("gives".into(), gives));
    }
    out
}

/// What is known of the chosen row. `brief` is for a list that has the details under it: only the
/// first two blocks.
pub fn details(list: &Popover, home: &Path, now: SystemTime, cols: usize, brief: bool) -> Vec<Block> {
    let Some(row) = list.chosen().map(|row| &row.suggestion) else {
        return vec![];
    };
    let label = row.label.trim_end();
    let (word, command) = before(list, row);
    let drawn = |text: &str| Words::new(text, 2 * Suggestion::LABEL).to_string();
    let whole = |text: &str| {
        let lines = sentence(text, cols, FACT);
        let line = |text| vec![(0, piece(text, Ink::Subtle))];
        lines.into_iter().map(line).collect::<Block>()
    };
    let parameter_ = flag(list, row).filter(|_| row.kind == Kind::Flag);
    let about = |default: &str| {
        let text = if row.about.is_empty() { default } else { &row.about };
        vec![piece(text, Ink::Text)]
    };
    let mut facts: Facts = vec![];
    let (head, mut says) = match row.kind {
        Kind::Command | Kind::Keyword | Kind::Alias | Kind::Program => {
            let head = match &row.signature {
                Some(of) => signature(of, None, cols),
                None => flow(
                    [piece(drawn(&format!("{command}{word}{label}")), Ink::Foam)],
                    cols,
                ),
            };
            facts.extend(row.signature.iter().flat_map(|of| of_command(of)));
            let on_path = row.kind == Kind::Program && command.is_empty();
            (head, about(if on_path { "A program on your PATH." } else { "" }))
        }
        Kind::Target => {
            let head = flow(
                [piece(drawn(&format!("{command}{word}{label}")), Ink::Foam)],
                cols,
            );
            (head, about("A target of the Makefile in this folder."))
        }
        Kind::Flag => {
            let name = parameter_.map_or(label.to_owned(), parameter);
            let mut of = command.trim_end();
            if let Some(p) = parameter_ {
                facts.push((
                    "takes".into(),
                    match (&p.shape, p.kind) {
                        (Some(shape), ParameterKind::Named) => plainly(shape),
                        (None, ParameterKind::Named) => "a value".into(),
                        _ => "nothing: it is a switch".into(),
                    },
                ));
                of = &list
                    .arguments
                    .as_ref()
                    .expect("it has the parameter")
                    .signature
                    .name;
            }
            // what was typed to the program, up to its first flag
            let of = of.split(" -").next().unwrap_or_default();
            if !of.is_empty() {
                facts.push(("of".into(), drawn(of)));
            }
            let mut says = about("");
            if let Some(p) = parameter_.filter(|_| row.about.is_empty()) {
                says = vec![piece(&*p.about, Ink::Text)];
            }
            (flow([piece(name, Ink::Foam)], cols), says)
        }
        Kind::File => {
            let here = !label.trim_end_matches('/').contains('/');
            let says = about(if here { "A file in this folder." } else { "A file." });
            (whole(&path(list, row, home)), says)
        }
        Kind::Folder => {
            let here = !label.trim_end_matches('/').contains('/');
            let says = about(if here {
                "A folder inside this one."
            } else {
                "A folder."
            });
            (whole(&path(list, row, home)), says)
        }
        Kind::Field => {
            // nushell says the type where others have a sentence
            if !row.about.is_empty() {
                facts.push(("type".into(), plainly(&row.about)));
            }
            facts.push(("value".into(), "not shown: it may be a secret".into()));
            let all = label.strip_prefix(word).unwrap_or(label);
            let all = drawn(&format!("{word}{all}"));
            let of = all.rsplit_once('.').map_or("", |(of, _)| of).to_owned();
            let says = if of.is_empty() {
                vec![piece("A field.", Ink::Text)]
            } else {
                vec![
                    piece("A field of", Ink::Text),
                    piece(of, Ink::Foam),
                    piece(".", Ink::Text),
                ]
            };
            (whole(&all), says)
        }
        Kind::History => {
            facts = row.ran.as_ref().map_or(vec![], |r| ran(r, home, now));
            let line = drawn(&format!("{command}{word}{label}"));
            (whole(&line), about("A line you ran before."))
        }
        Kind::Branch => (whole(label), about("A branch of this folder’s repository.")),
        Kind::Tag => (whole(label), about("A tag of this folder’s repository.")),
        Kind::Remote => (whole(label), about("A remote of this folder’s repository.")),
        Kind::Variable => (whole(label), about("A variable.")),
        Kind::Module => (whole(label), about("A module.")),
        Kind::Operator | Kind::Value => (whole(label), about("")),
    };
    let mut blocks = vec![head];
    says.retain(|p| !p.text.is_empty());
    if let [only] = &*says {
        let lines = sentence(&only.text, cols, SENTENCE);
        let line = |text| vec![(0, piece(text, only.ink))];
        blocks.push(lines.into_iter().map(line).collect());
    } else if !says.is_empty() {
        let mut lines = flow(says, cols);
        // the full stop belongs to the word before it
        if let Some((at, _)) = lines.last_mut().and_then(|l| l.last_mut()) {
            *at = at.saturating_sub(1);
        }
        blocks.push(lines);
    }
    if !brief {
        let known = row
            .facts
            .iter()
            .map(|(word, says)| (word.to_string(), says.to_string()));
        facts.extend(known);
        blocks.push(table(&facts, cols));
    }
    blocks.retain(|block| !block.is_empty());
    blocks
}

fn table(facts: &Facts, cols: usize) -> Block {
    let wide = facts.iter().map(|(word, _)| cells(word)).max().unwrap_or(0);
    let wide = wide.min(cols / 3);
    let from = wide + GAP;
    let mut out = vec![];
    for (word, says) in facts {
        for (n, text) in sentence(says, cols - from, FACT).into_iter().enumerate() {
            let mut line = vec![];
            if n == 0 {
                line.push((0, piece(cut(word, wide), Ink::Subtle)));
            }
            line.push((from, piece(text, Ink::Text)));
            out.push(line);
        }
    }
    out
}
