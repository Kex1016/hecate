//! Contacts (`services/apple/Contacts.qml`): the CardDAV address books of the calendar
//! accounts, fetched by the calendar sync (`calendars.rs`, `scripts/apple/dav.py`) into
//! `~/.local/state/quickshell/user/contacts/contacts.json`. Read-only. The launcher searches
//! them ([`search`]).

use std::path::Path;

use serde::Deserialize;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Entry {
    #[serde(rename = "type")]
    pub kind: String,
    pub value: String,
}

/// One contact of `contacts.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Contact {
    pub uid: String,
    pub name: String,
    pub first: String,
    pub last: String,
    pub nickname: String,
    pub org: String,
    pub title: String,
    pub emails: Vec<Entry>,
    pub phones: Vec<Entry>,
    pub birthday: String,
    pub note: String,
    pub account: String,
    pub account_id: String,
    pub addressbook: String,
}

/// `contacts.json`; anything unreadable is an empty list.
pub fn read(text: &str) -> Vec<Contact> {
    serde_json::from_str::<Vec<serde_json::Value>>(text)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect()
}

pub fn load(path: &Path) -> Vec<Contact> {
    std::fs::read_to_string(path)
        .map(|t| read(&t))
        .unwrap_or_default()
}

/// Lower case, accents off, one space: "Kovács  Ánna" → "kovacs anna". JS's `normalize("NFD")`
/// and a combining-mark strip, for the Latin letters that carry them.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        out.push(match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
            'ď' => 'd',
            'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
            'ĥ' => 'h',
            'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' => 'i',
            'ĵ' => 'j',
            'ķ' => 'k',
            'ĺ' | 'ļ' | 'ľ' => 'l',
            'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
            'ò'..='ö' | 'ō' | 'ŏ' | 'ő' => 'o',
            'ŕ' | 'ŗ' | 'ř' => 'r',
            'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => 's',
            'ţ' | 'ť' | 'ț' => 't',
            'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
            'ŵ' => 'w',
            'ý' | 'ÿ' | 'ŷ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            '\u{300}'..='\u{36f}' => continue,
            c => c,
        });
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn digits(s: &str) -> String {
    s.chars().filter(char::is_ascii_digit).collect()
}

/// How well `c` matches the folded query `q` (and its words), 0 for not at all.
pub fn score(c: &Contact, q: &str, words: &[&str]) -> i32 {
    let name = fold(&c.name);
    let first = fold(&c.first);
    let last = fold(&c.last);
    let nick = fold(&c.nickname);
    let org = fold(&c.org);
    if q == name || (!nick.is_empty() && q == nick) {
        return 100;
    }
    // "anna kovacs" against "Kovács Anna"
    let parts: Vec<&str> = name
        .split(' ')
        .chain(nick.split(' '))
        .filter(|p| !p.is_empty())
        .collect();
    if words.len() > 1 && words.iter().all(|w| parts.contains(w)) {
        return 95;
    }
    if q == first {
        return 90;
    }
    if q == last {
        return 85;
    }
    if words.iter().all(|w| parts.iter().any(|p| p.starts_with(w))) {
        let diff = (name.chars().count() as i32 - q.chars().count() as i32).abs();
        return 70 - diff.min(20);
    }
    if name.contains(q) || (!nick.is_empty() && nick.contains(q)) {
        return 50;
    }
    if !org.is_empty() && (org == q || org.starts_with(q)) {
        return 40;
    }
    if q.contains('@') && c.emails.iter().any(|e| e.value.to_lowercase().starts_with(q)) {
        return 60;
    }
    let d = digits(q);
    let bare = q
        .chars()
        .filter(|ch| !matches!(ch, ' ' | '+' | '(' | ')' | '-'))
        .count();
    if d.len() >= 6 && d.len() == bare {
        let tail = &d[d.len().saturating_sub(9)..];
        if c.phones.iter().any(|p| digits(&p.value).ends_with(tail)) {
            return 60;
        }
    }
    0
}

/// Contacts matching a name, nickname, organisation, e-mail or phone, best first.
pub fn search<'a>(contacts: &'a [Contact], query: &str, count: usize) -> Vec<&'a Contact> {
    let q = fold(query);
    if q.is_empty() {
        return vec![];
    }
    let words: Vec<&str> = q.split(' ').collect();
    let mut scored: Vec<(i32, &Contact)> = contacts
        .iter()
        .map(|c| (score(c, &q, &words), c))
        .filter(|(s, _)| *s > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    scored.into_iter().take(count).map(|(_, c)| c).collect()
}

#[cfg(test)]
mod tests;
