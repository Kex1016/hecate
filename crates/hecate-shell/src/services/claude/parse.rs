//! What the ask panel does with text: its answer split into prose and code blocks, the
//! message it sends, and what `claude -p --output-format stream-json` says back. Ported from
//! `AskParse.js`; pure, so the tests need no Claude.

use serde_json::Value;

/// Fences whose contents are commands the gold button may run. Anything else (nix, json, a
/// diff) is shown as code but can only be copied.
const SHELL_LANGS: &[&str] = &[
    "",
    "sh",
    "bash",
    "shell",
    "console",
    "zsh",
    "fish",
    "nu",
    "nushell",
    "terminal",
    "shell-session",
    "bash-session",
];

/// One piece of an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Text(String),
    Code(Code),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    pub lang: String,
    pub lines: Vec<String>,
    /// A shell block the gold button may run.
    pub runnable: bool,
    /// The fence is still being written.
    pub open: bool,
    /// Its number among the runnable blocks.
    pub command: Option<usize>,
}

impl Code {
    /// The command, as one script.
    pub fn script(&self) -> String {
        self.lines.join("\n")
    }
}

/// Text and code blocks out of a Markdown answer. Works on a partial answer too: an unclosed
/// fence is a code block still being written.
pub fn blocks(markdown: &str) -> Vec<Block> {
    let normal = markdown.replace("\r\n", "\n").replace('\r', "\n");
    let mut out: Vec<Block> = Vec::new();
    let mut text: Vec<&str> = Vec::new();
    let mut code: Option<(String, String, Vec<String>)> = None;

    fn flush(text: &mut Vec<&str>, out: &mut Vec<Block>) {
        let joined = text.join("\n");
        text.clear();
        // paragraphs: blank lines split them
        let mut para: Vec<&str> = Vec::new();
        let mut paras: Vec<String> = Vec::new();
        for line in joined.split('\n') {
            if line.trim().is_empty() {
                if !para.is_empty() {
                    paras.push(para.join("\n"));
                    para.clear();
                }
            } else {
                para.push(line);
            }
        }
        if !para.is_empty() {
            paras.push(para.join("\n"));
        }
        for p in paras {
            let p = p.trim_end();
            let p = p.trim_start_matches('\n');
            if !p.is_empty() {
                out.push(Block::Text(p.to_owned()));
            }
        }
    }

    for line in normal.split('\n') {
        let fence = fence_of(line);
        if code.is_none()
            && let Some((marks, lang)) = fence
        {
            flush(&mut text, &mut out);
            code = Some((marks, lang.to_lowercase(), Vec::new()));
            continue;
        }
        if let Some((marks, lang, lines)) = &mut code {
            let t = line.trim();
            if t.starts_with(marks.as_str()) && t.chars().all(|c| c == '`' || c == '~') {
                out.push(Block::Code(finish(lang, std::mem::take(lines), false)));
                code = None;
            } else {
                lines.push(line.to_owned());
            }
            continue;
        }
        text.push(line);
    }
    match code {
        Some((_, lang, lines)) => out.push(Block::Code(finish(&lang, lines, true))),
        None => flush(&mut text, &mut out),
    }
    // runnable blocks are numbered: the gold button runs `command` n
    let mut n = 0;
    for b in &mut out {
        if let Block::Code(c) = b
            && c.runnable
        {
            c.command = Some(n);
            n += 1;
        }
    }
    out
}

/// ```` ```sh ```` -> (the fence, "sh").
fn fence_of(line: &str) -> Option<(String, String)> {
    let t = line.trim_start();
    let c = t.chars().next()?;
    if c != '`' && c != '~' {
        return None;
    }
    let marks: String = t.chars().take_while(|x| *x == c).collect();
    if marks.chars().count() < 3 {
        return None;
    }
    let rest = t[marks.len()..].trim_start();
    let lang: String = rest
        .chars()
        .take_while(|x| x.is_alphanumeric() || matches!(x, '_' | '+' | '-'))
        .collect();
    Some((marks, lang))
}

fn finish(lang: &str, mut lines: Vec<String>, open: bool) -> Code {
    let runnable = SHELL_LANGS.contains(&lang);
    // blank lines at either end go
    while lines.first().is_some_and(|l| l.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    // a console transcript: keep only the commands, without their prompt
    if matches!(lang, "console" | "shell-session" | "bash-session" | "terminal") {
        let cmds: Vec<String> = lines
            .iter()
            .filter_map(|l| {
                let t = l.trim_start();
                let rest = t.strip_prefix(['$', '#', '%', '>'])?;
                rest.strip_prefix(char::is_whitespace)
                    .map(|c| c.trim_start().to_owned())
            })
            .collect();
        if !cmds.is_empty() {
            lines = cmds;
        }
    }
    Code {
        lang: lang.to_owned(),
        runnable: runnable && !lines.is_empty(),
        lines,
        open,
        command: None,
    }
}

/// A piece of a prose paragraph: plain, or `code`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    pub code: bool,
}

/// A paragraph with its `inline code` marked and its `**bold**`/`__bold__` and heading marks
/// dropped (`styled`). An unclosed backtick stays as typed.
pub fn inline(text: &str) -> Vec<Piece> {
    let parts: Vec<&str> = text.split('`').collect();
    let last = parts.len() - 1;
    let mut out = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        if i % 2 == 1 && i < last {
            out.push(Piece {
                text: (*part).to_owned(),
                code: true,
            });
        } else {
            let mut p = unbold(part);
            if i % 2 == 1 {
                p.insert(0, '`');
            }
            let p = p
                .split('\n')
                .map(|l| {
                    let t = l.trim_start_matches('#');
                    if t.len() != l.len() && t.starts_with(' ') && l.len() - t.len() <= 6 {
                        t.trim_start().to_owned()
                    } else {
                        l.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            if !p.is_empty() {
                out.push(Piece { text: p, code: false });
            }
        }
    }
    out
}

/// `**x**` and `__x__` without the marks.
fn unbold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    'outer: while !rest.is_empty() {
        for mark in ["**", "__"] {
            if let Some(after) = rest.strip_prefix(mark)
                && let Some(end) = after.find(mark)
                && end > 0
                && !after[..end].contains(&mark[..1])
            {
                out.push_str(&after[..end]);
                rest = &after[end + mark.len()..];
                continue 'outer;
            }
        }
        let c = rest.chars().next().unwrap();
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

pub fn line_count(text: &str) -> usize {
    let t = text.trim_end_matches('\n');
    if t.is_empty() { 0 } else { t.split('\n').count() }
}

/// Where a window title points, if it reads like a terminal's working directory:
/// `~/src/cakeos`, `cakes@universe: ~/src`, `nvim /etc/nixos`.
pub fn path_from_title(title: &str) -> String {
    let mut prev_ok = true;
    let mut start = None;
    for (i, c) in title.char_indices() {
        if prev_ok && (c == '~' || c == '/') {
            start = Some(i);
            break;
        }
        prev_ok = c.is_whitespace() || c == ':';
    }
    match start {
        Some(i) => title[i..]
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != ':')
            .collect(),
        None => String::new(),
    }
}

/// A chip: what the panel would send with the question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chip {
    /// `window`, `selection`, `clipboard`, `screenshot`, `region`.
    pub id: &'static str,
    pub label: String,
    pub on: bool,
    pub lines: usize,
    pub image: bool,
    pub width: u32,
    pub height: u32,
}

impl Chip {
    pub fn new(id: &'static str, label: impl Into<String>, on: bool) -> Chip {
        Chip {
            id,
            label: label.into(),
            on,
            lines: 0,
            image: false,
            width: 0,
            height: 0,
        }
    }
}

/// The footer's list of what goes (or went) with a question: `window title + 6 lines`,
/// `question only`.
pub fn summary(chips: &[&Chip]) -> String {
    let parts: Vec<String> = chips
        .iter()
        .map(|c| match c.id {
            "window" => "window title".to_owned(),
            "selection" => plural(c.lines, "line", "lines"),
            "screenshot" => "screenshot".to_owned(),
            "region" => {
                if c.width > 0 && c.height > 0 {
                    format!("{}×{} region", c.width, c.height)
                } else {
                    "region".to_owned()
                }
            }
            "clipboard" => {
                if c.image {
                    "clipboard image".to_owned()
                } else {
                    "clipboard".to_owned()
                }
            }
            other => other.to_owned(),
        })
        .collect();
    if parts.is_empty() {
        "question only".to_owned()
    } else {
        parts.join(" + ")
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// What the chips that are on let through.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sent {
    /// (app id, title)
    pub window: Option<(String, String)>,
    pub selection: Option<String>,
    pub clipboard: Option<String>,
    pub screenshot: bool,
    /// (width, height)
    pub region: Option<(u32, u32)>,
    pub clipboard_image: bool,
}

/// The text half of the message: the chosen context, then the question.
pub fn prompt(question: &str, sent: &Sent) -> String {
    let mut out: Vec<String> = Vec::new();
    if let Some((app, title)) = &sent.window {
        let app = if app.is_empty() { "unknown app" } else { app };
        let title = if title.is_empty() {
            String::new()
        } else {
            format!(" - {title}")
        };
        out.push(format!("Focused window: {app}{title}"));
    }
    if let Some(s) = sent.selection.as_ref().filter(|s| !s.is_empty()) {
        out.push(format!(
            "Selected text in that window:\n<selection>\n{s}\n</selection>"
        ));
    }
    if let Some(c) = sent.clipboard.as_ref().filter(|s| !s.is_empty()) {
        out.push(format!("Clipboard:\n<clipboard>\n{c}\n</clipboard>"));
    }
    if sent.screenshot {
        out.push("A screenshot of the screen is attached.".into());
    }
    if let Some((w, h)) = sent.region {
        out.push(format!(
            "A {w}×{h} region the user selected on screen is attached."
        ));
    }
    if sent.clipboard_image {
        out.push("An image from the clipboard is attached.".into());
    }
    let q = question.trim();
    if out.is_empty() {
        return q.to_owned();
    }
    format!(
        "{}\n\nQuestion: {}",
        out.join("\n\n"),
        if q.is_empty() { "What is this?" } else { q }
    )
}

/// What one line of the stream changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Event {
    pub session: Option<String>,
    pub model: Option<String>,
    pub delta: Option<String>,
    pub full: Option<String>,
    pub done: bool,
    pub error: Option<String>,
    pub result: Option<String>,
}

/// Reads one line of `--output-format stream-json`.
pub fn event(line: &str) -> Option<Event> {
    let e: Value = serde_json::from_str(line).ok()?;
    let obj = e.as_object()?;
    let s = |v: &Value| v.as_str().map(str::to_owned);
    let mut r = Event {
        session: obj.get("session_id").and_then(s).filter(|x| !x.is_empty()),
        ..Event::default()
    };
    let ty = obj.get("type").and_then(Value::as_str).unwrap_or("");
    match ty {
        "system" if obj.get("subtype").and_then(Value::as_str) == Some("init") => {
            r.model = Some(obj.get("model").and_then(s).unwrap_or_default());
        }
        "stream_event" => {
            if let Some(ev) = obj.get("event") {
                match ev.get("type").and_then(Value::as_str) {
                    Some("content_block_delta") => {
                        if let Some(d) = ev.get("delta")
                            && d.get("type").and_then(Value::as_str) == Some("text_delta")
                        {
                            r.delta = Some(d.get("text").and_then(s).unwrap_or_default());
                        }
                    }
                    Some("content_block_start") => {
                        if let Some(b) = ev.get("content_block")
                            && b.get("type").and_then(Value::as_str) == Some("text")
                            && let Some(t) = b.get("text").and_then(s).filter(|t| !t.is_empty())
                        {
                            r.delta = Some(t);
                        }
                    }
                    _ => {}
                }
            }
        }
        "assistant" => {
            if let Some(content) = obj
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(Value::as_array)
            {
                let mut text = String::new();
                for b in content {
                    if b.get("type").and_then(Value::as_str) == Some("text") {
                        text.push_str(b.get("text").and_then(Value::as_str).unwrap_or(""));
                    }
                }
                r.full = Some(text);
                if let Some(err) = obj.get("error").filter(|e| !e.is_null()) {
                    r.error = Some(err.as_str().map(str::to_owned).unwrap_or_else(|| err.to_string()));
                }
            }
        }
        "result" => {
            r.done = true;
            let subtype = obj.get("subtype").and_then(Value::as_str).unwrap_or("");
            let is_error = obj.get("is_error").and_then(Value::as_bool).unwrap_or(false);
            let result = obj.get("result").and_then(Value::as_str).unwrap_or("");
            if is_error || (!subtype.is_empty() && subtype != "success") {
                r.error = Some(if !result.is_empty() {
                    result.to_owned()
                } else if let Some(errs) = obj
                    .get("errors")
                    .and_then(Value::as_array)
                    .filter(|e| !e.is_empty())
                {
                    errs.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("\n")
                } else if !subtype.is_empty() {
                    subtype.to_owned()
                } else {
                    "error".to_owned()
                });
            } else if obj.get("result").is_some_and(Value::is_string) {
                r.result = Some(result.to_owned());
            }
        }
        _ => {}
    }
    Some(r)
}

/// A failure the user can fix, in words: not logged in, rate limited, ...
pub fn explain(error: &str) -> &'static str {
    let e = error.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| e.contains(w));
    if has(&[
        "login",
        "log in",
        "not logged",
        "authenticat",
        "credential",
        "api key",
        "oauth",
        "401",
    ]) {
        "Claude Code is not logged in. Run claude in a terminal and log in, then ask again."
    } else if has(&["rate", "limit", "429", "overloaded", "529"]) {
        "Claude is busy or the usage limit is reached. Try again later."
    } else if has(&[
        "enotfound",
        "econnrefused",
        "network",
        "connect",
        "offline",
        "timed out",
        "timeout",
        "time out",
    ]) {
        "Claude could not be reached. Check the network and try again."
    } else {
        ""
    }
}

#[cfg(test)]
mod tests;
