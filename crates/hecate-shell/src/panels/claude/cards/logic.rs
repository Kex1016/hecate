//! What the Apple cards send and how they read the reply (`AppleLogic.js`): which card owns
//! the launcher's words, each card's prompt, and what a card shows before anything is created
//! or played. Times are local wall-clock strings `YYYY-MM-DDTHH:MM` (all-day events
//! `YYYY-MM-DD`), the form the cards show and edit.

use serde_json::Value;

use crate::panels::widgets::time::{Local, Ms};
use crate::services::apple::calendars::Event;
use crate::services::apple::cider::LibTrack;

pub const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
pub const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const HOUR: Ms = 3_600_000;

pub fn date_str(ms: Ms) -> String {
    let l = Local::at(ms);
    format!("{:04}-{:02}-{:02}", l.year, l.month + 1, l.day)
}

pub fn time_str(ms: Ms) -> String {
    let l = Local::at(ms);
    format!("{:02}:{:02}", l.hour, l.minute)
}

pub fn stamp(ms: Ms) -> String {
    format!("{}T{}", date_str(ms), time_str(ms))
}

fn midnight(ms: Ms, days: i32) -> Ms {
    let l = Local::at(ms);
    Local::make(l.year, l.month as i32, l.day as i32 + days, 0, 0)
}

/// `2026-11-21T20:00`, `2026-11-21`, `2026-11-21T20:00:00+01:00` → an instant. Without a zone
/// it is local time.
pub fn parse_time(v: &str) -> Option<Ms> {
    let s = v.trim();
    let b = s.as_bytes();
    let num = |a: usize, n: usize| -> Option<i32> {
        let part = s.get(a..a + n)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let (y, mo, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    if b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') || !(1..=12).contains(&mo) || !(1..=31).contains(&d)
    {
        return None;
    }
    if s.len() == 10 {
        return Some(Local::make(y, mo - 1, d, 0, 0));
    }
    if !matches!(b.get(10), Some(b'T' | b' ')) {
        return None;
    }
    let rest = &s[11..];
    let colon = rest.find(':')?;
    let h: i32 = rest[..colon].parse().ok().filter(|_| (1..=2).contains(&colon))?;
    let mi: i32 = num(11 + colon + 1, 2)?;
    let mut i = colon + 3;
    let mut sec = 0;
    if rest.as_bytes().get(i) == Some(&b':') {
        sec = num(11 + i + 1, 2)?;
        i += 3;
    }
    let zone = &rest[i..];
    let base = Local::make(y, mo - 1, d, h, mi) + sec as Ms * 1000;
    if zone.is_empty() {
        return Some(base);
    }
    let off_min: i64 = if zone == "Z" {
        0
    } else {
        let sign = match zone.as_bytes()[0] {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        let z = zone[1..].replace(':', "");
        if z.len() != 4 || !z.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        sign * (z[..2].parse::<i64>().ok()? * 60 + z[2..].parse::<i64>().ok()?)
    };
    let days = crate::panels::widgets::time::days_from_civil(y, (mo - 1) as u32, d as u32);
    Some(days * 86_400_000 + ((h as i64 * 60 + mi as i64 - off_min) * 60 + sec as i64) * 1000)
}

pub fn is_all_day(v: &str) -> bool {
    let v = v.trim();
    v.len() == 10 && parse_time(v).is_some()
}

/// `sat 21 nov · 20:00–22:00`
pub fn when_line(start: &str, end: &str, all_day: bool) -> String {
    let Some(s) = parse_time(start) else {
        return String::new();
    };
    let l = Local::at(s);
    let day = format!(
        "{} {} {}",
        DAYS[l.weekday as usize], l.day, MONTHS[l.month as usize]
    );
    if all_day || is_all_day(start) {
        return format!("{day} · all day");
    }
    let Some(e) = parse_time(end) else {
        return format!("{day} · {}", time_str(s));
    };
    if date_str(s) != date_str(e) {
        let le = Local::at(e);
        return format!(
            "{day} {} → {} {} {} {}",
            time_str(s),
            DAYS[le.weekday as usize],
            le.day,
            MONTHS[le.month as usize],
            time_str(e)
        );
    }
    format!("{day} · {}–{}", time_str(s), time_str(e))
}

// ── reading the reply ──────────────────────────────────────────────────────────────────────

/// The first JSON object (or array) in model text, fenced or not.
pub fn extract_json(text: &str) -> Option<Value> {
    let mut t = text;
    if let Some(open) = t.find("```") {
        let after = &t[open + 3..];
        let after = after
            .strip_prefix("json")
            .or_else(|| after.strip_prefix("JSON"))
            .unwrap_or(after);
        if let Some(close) = after.find("```") {
            t = &after[..close];
        }
    }
    let start = t.find(['{', '['])?;
    let open = t.as_bytes()[start];
    let close = if open == b'{' { b'}' } else { b']' };
    let (mut depth, mut in_str, mut esc) = (0i32, false, false);
    for (j, &c) in t.as_bytes().iter().enumerate().skip(start) {
        if in_str {
            if esc {
                esc = false;
            } else if c == b'\\' {
                esc = true;
            } else if c == b'"' {
                in_str = false;
            }
            continue;
        }
        if c == b'"' {
            in_str = true;
        } else if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return serde_json::from_str(&t[start..=j]).ok();
            }
        }
    }
    None
}

/// The runner's error, as the cards say it.
pub fn error_text(error: &str) -> String {
    let lower = error.to_lowercase();
    if lower.contains("log in")
        || lower.contains("login")
        || lower.contains("auth")
        || lower.contains("credential")
        || lower.contains("api key")
    {
        "claude is not logged in. run `claude` once in a terminal".into()
    } else {
        error.to_owned()
    }
}

// ── which words go where ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Event,
    Free,
    Queue,
    Note,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Event => "event",
            Kind::Free => "free",
            Kind::Queue => "queue",
            Kind::Note => "note",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "event" => Some(Kind::Event),
            "free" => Some(Kind::Free),
            "queue" => Some(Kind::Queue),
            _ => None,
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The text's words, as JS's `\b` splits them.
fn words(t: &str) -> Vec<&str> {
    t.split(|c: char| !is_word(c)).filter(|w| !w.is_empty()).collect()
}

/// `\b\d{1,2}(:\d{2})?\s?(am|pm)\b`, `\b\d{1,2}:\d{2}\b` and `\bat \d{1,2}\b`.
fn has_time(t: &str) -> bool {
    let b: Vec<char> = t.chars().collect();
    let digit = |i: usize| b.get(i).is_some_and(char::is_ascii_digit);
    let boundary_after = |i: usize| b.get(i).is_none_or(|c| !is_word(*c));
    for i in 0..b.len() {
        if !digit(i) || (i > 0 && is_word(b[i - 1])) {
            continue;
        }
        let mut j = i + 1;
        if digit(j) {
            j += 1;
        }
        if digit(j) {
            continue;
        }
        // at 8
        if boundary_after(j)
            && i >= 3
            && b[i - 1] == ' '
            && b[i - 3..i - 1] == ['a', 't']
            && (i == 3 || !is_word(b[i - 4]))
        {
            return true;
        }
        let mut k = j;
        if b.get(k) == Some(&':') && digit(k + 1) && digit(k + 2) {
            k += 3;
            if boundary_after(k) {
                return true;
            }
        }
        let mut m = k;
        if b.get(m).is_some_and(|c| c.is_whitespace()) {
            m += 1;
        }
        if matches!((b.get(m), b.get(m + 1)), (Some('a' | 'p'), Some('m'))) && boundary_after(m + 2) {
            return true;
        }
    }
    false
}

/// Whether one of the cards owns the launcher's words (`None`: the ask panel does). Only a
/// hint: nothing is sent before the card's own press.
pub fn intent(text: &str) -> Option<Kind> {
    let t = text.trim().to_lowercase();
    if t.is_empty() {
        return None;
    }
    let w = words(&t);
    let at = |i: usize| w.get(i).copied().unwrap_or("");
    let has = |x: &str| w.contains(&x);
    let pair = |a: &[&str], b: &[&str]| (0..w.len()).any(|i| a.contains(&at(i)) && b.contains(&at(i + 1)));
    let after = |a: &[&str], b: &[&str]| {
        w.iter()
            .position(|x| a.contains(x))
            .is_some_and(|i| w[i + 1..].iter().any(|x| b.contains(x)))
    };
    let when_free =
        (has("when") || t.contains("what time")) && after(&["when", "time"], &["free", "available", "open"]);
    if when_free
        || pair(&["am"], &["i"])
            && (0..w.len())
                .any(|i| at(i) == "am" && at(i + 1) == "i" && ["free", "busy"].contains(&at(i + 2)))
        || pair(&["free"], &["time", "slot", "this", "next", "on", "after"])
        || pair(&["any", "anything"], &["free", "on"])
    {
        return Some(Kind::Free);
    }
    let play_some = (0..w.len()).any(|i| {
        let j = if at(i + 1) == "me" { i + 2 } else { i + 1 };
        at(i) == "play" && (at(j).starts_with("some") || at(j) == "a" || at(j) == "an")
    });
    if ["play", "queue", "shuffle"].contains(&at(0))
        || (at(0) == "put" && at(1) == "on")
        || after(&["playlist", "queue"], &["for", "of", "with"])
        || play_some
    {
        return Some(Kind::Queue);
    }
    let day = w.iter().any(|x| {
        x.chars().all(|c| c.is_ascii_lowercase())
            && ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]
                .iter()
                .any(|d| x.starts_with(d))
    });
    let when = day
        || ["today", "tonight", "tomorrow"].iter().any(|x| has(x))
        || pair(&["next"], &["week"])
        || has_time(&t);
    const WHAT: [&str; 20] = [
        "dinner",
        "lunch",
        "breakfast",
        "brunch",
        "meeting",
        "call",
        "meet",
        "appointment",
        "party",
        "visit",
        "trip",
        "dentist",
        "doctor",
        "birthday",
        "gym",
        "class",
        "stream",
        "session",
        "night",
        "date",
    ];
    let what = WHAT.iter().any(|x| has(x)) || has("coffee");
    (when && (what || has("with"))).then_some(Kind::Event)
}

// ── calendars ──────────────────────────────────────────────────────────────────────────────

/// Where an event can go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cal {
    pub id: String,
    pub name: String,
    pub account: String,
}

/// The calendar service's targets: `local` or `<account>: <calendar>`.
pub fn calendar_list(targets: &[String]) -> Vec<Cal> {
    targets
        .iter()
        .map(|c| match c.split_once(": ") {
            Some((a, n)) if !a.is_empty() => Cal {
                id: c.clone(),
                name: n.to_owned(),
                account: a.to_owned(),
            },
            _ => Cal {
                id: c.clone(),
                name: c.clone(),
                account: String::new(),
            },
        })
        .collect()
}

/// One event, read for the cards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ev {
    pub title: String,
    pub start: Ms,
    pub end: Ms,
    pub all_day: bool,
    pub calendar: String,
    pub account: String,
    pub description: String,
}

pub fn event_list(events: &[Event]) -> Vec<Ev> {
    let mut out: Vec<Ev> = events
        .iter()
        .filter_map(|e| {
            let start = parse_time(&e.start)?;
            Some(Ev {
                title: if e.title.is_empty() {
                    "untitled".into()
                } else {
                    e.title.clone()
                },
                start,
                end: parse_time(&e.end).unwrap_or(start),
                all_day: e.all_day || is_all_day(&e.start),
                calendar: e.calendar.clone(),
                account: e.account.clone(),
                description: e.notes.clone(),
            })
        })
        .collect();
    out.sort_by_key(|e| e.start);
    out
}

/// The calendars whose events the service holds: `account: calendar`.
pub fn shown_calendars(events: &[Ev]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in events.iter().filter(|e| !e.calendar.is_empty()) {
        let key = if e.account.is_empty() {
            e.calendar.clone()
        } else {
            format!("{}: {}", e.account, e.calendar)
        };
        if !out.contains(&key) {
            out.push(key);
        }
    }
    out
}

// ── event card ─────────────────────────────────────────────────────────────────────────────

pub fn event_prompt(text: &str, now: Ms, cals: &[Cal]) -> String {
    let names: Vec<&str> = cals.iter().map(|c| c.id.as_str()).collect();
    [
        "You turn a few plain words into one calendar event. Reply with ONLY a JSON object, no prose, no code fence:".to_owned(),
        r#"{"title": string, "start": "YYYY-MM-DDTHH:MM", "end": "YYYY-MM-DDTHH:MM", "allDay": boolean, "calendar": string, "location": string, "invite": [string]}"#.to_owned(),
        format!(
            "Rules: resolve days like \"sat\" or \"tomorrow\" against the current time below. If no end is given make it 2 hours after the start for a meal or night out, otherwise 1 hour. Put the other person's name in `invite` only if the words say with whom. Pick `calendar` from this list only: {}. Use \"\" for anything not stated. Do not invent details.",
            serde_json::to_string(&names).unwrap_or_default()
        ),
        format!("Current local time: {} ({}).", stamp(now), DAYS[Local::at(now).weekday as usize]),
        format!("Words: {}", Value::String(text.to_owned())),
    ]
    .join("\n")
}

/// What the event card shows and later creates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Proposal {
    pub title: String,
    pub start: String,
    pub end: String,
    pub all_day: bool,
    pub calendar: String,
    pub calendar_name: String,
    pub account: String,
    pub location: String,
    pub invite: Vec<String>,
    pub past: bool,
}

fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

fn time_of(v: &Value) -> Option<Ms> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => parse_time(s),
        _ => None,
    }
}

pub fn normalize_event(
    raw: Option<&Value>,
    now: Ms,
    cals: &[Cal],
    default: &str,
) -> Result<Proposal, String> {
    let Some(raw) = raw.filter(|r| r.is_object()) else {
        return Err("claude's reply was not an event".into());
    };
    let title = as_text(&raw["title"]).trim().to_owned();
    if title.is_empty() {
        return Err("no title in the reply".into());
    }
    let Some(mut s) = time_of(&raw["start"]) else {
        return Err("no usable start time in the reply".into());
    };
    let all_day = raw["allDay"].as_bool().unwrap_or(false) || raw["start"].as_str().is_some_and(is_all_day);
    let mut e = time_of(&raw["end"]);
    if all_day {
        s = midnight(s, 0);
        e = Some(match e {
            Some(e) if e > s => midnight(e, 0),
            _ => midnight(s, 1),
        });
    } else if e.is_none_or(|e| e <= s) {
        e = Some(s + HOUR);
    }
    let e = e.unwrap_or(s + HOUR);
    let want = as_text(&raw["calendar"]).to_lowercase();
    let cal = cals
        .iter()
        .find(|c| c.name.to_lowercase() == want || c.id.to_lowercase() == want)
        .or_else(|| {
            (!default.is_empty())
                .then(|| cals.iter().find(|c| c.id == default || c.name == default))
                .flatten()
        })
        .or_else(|| cals.first());
    let invite = raw["invite"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|x| as_text(x).trim().to_owned())
                .filter(|x| !x.is_empty())
                .collect()
        })
        .unwrap_or_default();
    Ok(Proposal {
        title,
        start: if all_day { date_str(s) } else { stamp(s) },
        end: if all_day { date_str(e) } else { stamp(e) },
        all_day,
        calendar: cal.map_or_else(String::new, |c| c.id.clone()),
        calendar_name: cal.map_or_else(|| as_text(&raw["calendar"]), |c| c.name.clone()),
        account: cal.map_or_else(String::new, |c| c.account.clone()),
        location: as_text(&raw["location"]).trim().to_owned(),
        invite,
        past: !all_day && s < now,
    })
}

/// The lines the card shows: title / when / (where) / which calendar.
pub fn event_card_lines(p: &Proposal) -> Vec<String> {
    let mut place = if p.account.is_empty() {
        String::new()
    } else {
        format!("{}: ", p.account)
    };
    place.push_str(if p.calendar_name.is_empty() {
        "no calendar"
    } else {
        &p.calendar_name
    });
    if !p.invite.is_empty() {
        place.push_str(&format!(" · with {}", p.invite.join(", ")));
    }
    let mut lines = vec![p.title.clone(), when_line(&p.start, &p.end, p.all_day)];
    if !p.location.is_empty() {
        lines.push(format!("at {}", p.location));
    }
    lines.push(place);
    lines
}

/// An edit field's text back into the proposal; `None` when it does not parse.
pub fn apply_edit(p: &Proposal, field: &str, value: &str) -> Option<Proposal> {
    let mut out = p.clone();
    let v = value.trim();
    match field {
        "title" => {
            if v.is_empty() {
                return None;
            }
            out.title = v.to_owned();
        }
        "start" | "end" => {
            let d = parse_time(v)?;
            let text = if out.all_day { date_str(d) } else { stamp(d) };
            if field == "start" {
                out.start = text;
            } else {
                out.end = text;
            }
            let s = parse_time(&out.start)?;
            let e = parse_time(&out.end);
            if field == "start" && e.is_some_and(|e| e <= s) {
                out.end = if out.all_day {
                    date_str(midnight(s, 1))
                } else {
                    stamp(s + HOUR)
                };
            }
            if field == "end" && e.is_none_or(|e| e <= s) {
                return None;
            }
        }
        "location" => out.location = v.to_owned(),
        "invite" => {
            out.invite = v
                .split(',')
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(str::to_owned)
                .collect();
        }
        _ => return None,
    }
    Some(out)
}

/// What the calendar service's create takes; whom it is with goes into the notes (the
/// service has no guest list).
pub fn create_payload(p: &Proposal) -> crate::services::apple::calendars::NewEvent {
    crate::services::apple::calendars::NewEvent {
        title: p.title.clone(),
        start: parse_time(&p.start).unwrap_or(0),
        end: parse_time(&p.end).unwrap_or(0),
        all_day: p.all_day,
        location: p.location.clone(),
        notes: if p.invite.is_empty() {
            String::new()
        } else {
            format!("with {}", p.invite.join(", "))
        },
        calendar: p.calendar.clone(),
    }
}

// ── free time ──────────────────────────────────────────────────────────────────────────────

/// What the free-time card reads: this week and the next, from today.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreeContext {
    pub start: Ms,
    pub end: Ms,
    pub events: Vec<Ev>,
    pub calendar_names: Vec<String>,
    pub summary: String,
}

/// Monday 00:00 of the week after the one `now` is in.
fn next_monday(now: Ms) -> Ms {
    let l = Local::at(now);
    let back = (l.weekday as i32 + 6) % 7;
    Local::make(l.year, l.month as i32, l.day as i32 - back + 7, 0, 0)
}

/// Only title, time and calendar name leave the machine, never notes, places or guests.
pub fn free_context(events: &[Ev], now: Ms) -> FreeContext {
    let start = midnight(now, 0);
    let end = midnight(next_monday(now), 7);
    let inside: Vec<Ev> = events
        .iter()
        .filter(|e| e.end > start && e.start < end)
        .cloned()
        .collect();
    let names = shown_calendars(events);
    let summary = format!(
        "reading {} · {} events · {} to {}",
        if names.is_empty() {
            "no calendars".to_owned()
        } else {
            names.join(", ")
        },
        inside.len(),
        &date_str(start)[5..],
        &date_str(end - 1)[5..]
    );
    FreeContext {
        start,
        end,
        events: inside,
        calendar_names: names,
        summary,
    }
}

fn event_line(e: &Ev) -> String {
    let when = if e.all_day {
        format!("{} all day", date_str(e.start))
    } else if date_str(e.start) == date_str(e.end) {
        format!("{}–{}", stamp(e.start), time_str(e.end))
    } else {
        format!("{}–{}", stamp(e.start), stamp(e.end))
    };
    format!(
        "{when} {}{}",
        e.title,
        if e.calendar.is_empty() {
            String::new()
        } else {
            format!(" [{}]", e.calendar)
        }
    )
}

pub fn free_prompt(question: &str, ctx: &FreeContext, now: Ms) -> String {
    [
        "Answer a question about when the user is free, in plain words, two or three short sentences, no lists, no markdown. Use only the events below; the user is free whenever nothing is listed. Name days, not dates, where you can. Say which events get in the way.".to_owned(),
        format!("Current local time: {} ({}). Awake hours are 08:00 to 23:00.", stamp(now), DAYS[Local::at(now).weekday as usize]),
        "Events (local time, [calendar]):".to_owned(),
        if ctx.events.is_empty() {
            "(none)".to_owned()
        } else {
            ctx.events.iter().map(event_line).collect::<Vec<_>>().join("\n")
        },
        format!("Question: {}", Value::String(question.to_owned())),
    ]
    .join("\n")
}

/// The free-time answer, without markdown marks.
pub fn clean_answer(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '`' | '*' | '#'))
        .collect::<String>()
        .trim()
        .to_owned()
}

// ── the note before an event ──────────────────────────────────────────────────────────────

pub const NOTE_TEXT_LIMIT: usize = 6000;

/// The events service keeps no attachments, so the invite text is all a note reads.
pub fn note_summary(ev: &Ev) -> String {
    if ev.description.trim().is_empty() {
        "nothing to read".into()
    } else {
        "reading invite".into()
    }
}

pub fn note_has_content(ev: &Ev) -> bool {
    !ev.description.trim().is_empty()
}

pub fn note_prompt(ev: &Ev) -> String {
    let body: String = ev.description.chars().take(NOTE_TEXT_LIMIT).collect();
    [
        "Write ONE or at most two short sentences for a notification shown just before this event. Say only what the invite and attachments below tell the user to bring, do, or discuss first. If they say nothing useful, reply with exactly: NOTHING. Plain text, no markdown, no greeting.".to_owned(),
        format!(
            "Event: {}{} at {}",
            ev.title,
            if ev.calendar.is_empty() { String::new() } else { format!(" [{}]", ev.calendar) },
            when_line(&stamp(ev.start), &stamp(ev.end), ev.all_day)
        ),
        format!("--- invite ---\n{body}"),
    ]
    .join("\n")
}

pub fn clean_note(text: &str) -> String {
    let t: String = text
        .chars()
        .filter(|c| !matches!(c, '`' | '*' | '_' | '#' | '>'))
        .collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    let bare = t.trim_end_matches('.');
    if t.is_empty() || bare.eq_ignore_ascii_case("nothing") {
        return String::new();
    }
    if t.chars().count() > 280 {
        format!("{}...", t.chars().take(277).collect::<String>())
    } else {
        t
    }
}

// ── the music queue ──────────────────────────────────────────────────────────────────────

pub const LIBRARY_LIMIT: usize = 120;

pub fn library_context(library: &[LibTrack]) -> Vec<LibTrack> {
    library.iter().take(LIBRARY_LIMIT).cloned().collect()
}

pub fn queue_summary(lib: &[LibTrack], total: usize) -> String {
    let shown = lib.len();
    format!(
        "{shown}{} library titles",
        if total > shown {
            format!(" of {total}")
        } else {
            String::new()
        }
    )
}

pub fn queue_prompt(request: &str, lib: &[LibTrack]) -> String {
    [
        "Build a music queue from the user's own Apple Music library for the request below. Reply with ONLY a JSON object, no prose, no code fence:".to_owned(),
        r#"{"name": string, "tracks": [{"id": string, "title": string, "artist": string}]}"#.to_owned(),
        "Rules: choose only tracks from the library list (copy `id` exactly, never invent tracks). 8 to 30 tracks, in the order they should play. `name` is a short playlist name.".to_owned(),
        "Library (id | title | artist | album | seconds):".to_owned(),
        lib.iter()
            .map(|t| format!("{} | {} | {} | {} | {}", t.id, t.title, t.artist, t.album, t.seconds))
            .collect::<Vec<_>>()
            .join("\n"),
        format!("Request: {}", Value::String(request.to_owned())),
    ]
    .join("\n")
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Queue {
    pub name: String,
    pub tracks: Vec<LibTrack>,
    pub seconds: i64,
    pub dropped: usize,
}

/// Keeps only tracks that really are in the library; Claude cannot add songs.
pub fn normalize_queue(raw: Option<&Value>, lib: &[LibTrack]) -> Result<Queue, String> {
    let Some(raw) = raw.filter(|r| r.is_object() || r.is_array()) else {
        return Err("claude's reply was not a queue".into());
    };
    let Some(list) = raw.as_array().or_else(|| raw["tracks"].as_array()) else {
        return Err("no tracks in the reply".into());
    };
    let key = |title: &str, artist: &str| format!("{title}|{artist}").to_lowercase();
    let mut seen: Vec<String> = vec![];
    let (mut tracks, mut dropped) = (vec![], 0);
    for r in list {
        let id = as_text(&r["id"]);
        let hit = lib
            .iter()
            .find(|t| !id.is_empty() && !t.id.is_empty() && t.id == id)
            .or_else(|| {
                let k = key(&as_text(&r["title"]), &as_text(&r["artist"]));
                lib.iter().find(|t| key(&t.title, &t.artist) == k)
            });
        let Some(hit) = hit else {
            dropped += 1;
            continue;
        };
        let k = if hit.id.is_empty() {
            key(&hit.title, &hit.artist)
        } else {
            hit.id.clone()
        };
        if seen.contains(&k) {
            continue;
        }
        seen.push(k);
        tracks.push(hit.clone());
    }
    if tracks.is_empty() {
        return Err("none of the suggested tracks are in your library".into());
    }
    let name = as_text(&raw["name"]).trim().to_owned();
    Ok(Queue {
        name: if name.is_empty() {
            "queue from claude".into()
        } else {
            name
        },
        seconds: tracks.iter().map(|t| t.seconds).sum(),
        tracks,
        dropped,
    })
}

pub fn duration(seconds: i64) -> String {
    let m = (seconds as f64 / 60.).round() as i64;
    if m < 60 {
        format!("{m}m")
    } else {
        format!("{}h {:02}m", m / 60, m % 60)
    }
}

pub fn track_line(t: &LibTrack) -> String {
    if t.artist.is_empty() {
        t.title.clone()
    } else {
        format!("{} · {}", t.artist, t.title)
    }
}
