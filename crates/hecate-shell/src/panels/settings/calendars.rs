//! `CalendarAccounts.qml`: iCloud (CalDAV at caldav.icloud.com with an app-specific password),
//! any other CalDAV server, and read-only `.ics` URLs.
//!
//! Accounts and the calendars picked from them are in `~/.config/hecate/calendars.toml`.
//! Passwords never are: each one is a keyring item
//! (`secret-tool lookup application hecate service calendars account <id>`). This side signs in,
//! lists an account's calendars and keeps the picks; the calendar service syncs the events and
//! writes them, already filtered to the shown calendars, to
//! `~/.local/state/quickshell/user/calendars/events.json`, and may record `synced` per account
//! id in `status.json` there. The file formats are the QML ones, byte for byte.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const ICLOUD_URL: &str = "https://caldav.icloud.com/";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Calendar {
    pub href: String,
    pub name: String,
    pub color: String,
    pub shown: bool,
    pub writable: bool,
    pub components: Vec<String>,
}

impl Calendar {
    /// A list of reminders, with no events in it.
    pub fn reminders(&self) -> bool {
        !self.components.iter().any(|c| c == "VEVENT")
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Account {
    pub id: String,
    /// `icloud`, `caldav` or `ics`.
    pub kind: String,
    pub name: String,
    pub user: String,
    pub url: String,
    pub home: String,
    pub refresh: i64,
    pub calendars: Vec<Calendar>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Status {
    /// `ok`, `checking` or `error`.
    pub state: String,
    pub message: String,
    pub checked: String,
    pub synced: String,
}

pub fn state_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("HECATE_SHELL_STATE_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d).join("calendars");
    }
    std::env::var_os("XDG_STATE_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".local/state")
        })
        .join("quickshell/user/calendars")
}

pub fn toml_path() -> PathBuf {
    super::hecate::dir().join("calendars.toml")
}

pub fn status_path() -> PathBuf {
    state_dir().join("status.json")
}

// ── calendars.toml ────────────────────────────────────────────────────────────────────

/// The subset this file uses: `[[account]]`, `[[account.calendar]]`, and
/// `key = "string" | true | false | number | ["strings"]`.
pub fn parse(text: &str) -> Vec<Account> {
    read(text).0
}

/// [`parse`], and whether all of it was understood.
fn read(text: &str) -> (Vec<Account>, bool) {
    let mut whole = true;
    let mut accounts: Vec<Account> = Vec::new();
    #[derive(PartialEq)]
    enum At {
        None,
        Account,
        Calendar,
    }
    let mut at = At::None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "[[account]]" {
            accounts.push(Account::default());
            at = At::Account;
        } else if line == "[[account.calendar]]" {
            match accounts.last_mut() {
                Some(a) => {
                    a.calendars.push(Calendar::default());
                    at = At::Calendar;
                }
                None => {
                    whole = false;
                    continue;
                }
            }
        } else if at == At::None {
            whole = false;
        } else {
            let Some((k, v)) = line.split_once('=') else {
                whole = false;
                continue;
            };
            let (k, v) = (k.trim(), v.trim());
            if k.is_empty()
                || !k
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                whole = false;
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(v) else {
                // not the line: it may hold an address with a key in it
                tracing::warn!("calendars: cannot read {k}");
                whole = false;
                continue;
            };
            let Some(a) = accounts.last_mut() else { continue };
            let s = || v.as_str().unwrap_or_default().to_owned();
            if at == At::Account {
                match k {
                    "id" => a.id = s(),
                    "kind" => a.kind = s(),
                    "name" => a.name = s(),
                    "user" => a.user = s(),
                    "url" => a.url = s(),
                    "home" => a.home = s(),
                    "refresh" => a.refresh = v.as_i64().unwrap_or(0),
                    _ => whole = false,
                }
            } else if let Some(c) = a.calendars.last_mut() {
                match k {
                    "href" => c.href = s(),
                    "name" => c.name = s(),
                    "color" => c.color = s(),
                    "shown" => c.shown = v.as_bool().unwrap_or(false),
                    "writable" => c.writable = v.as_bool().unwrap_or(false),
                    "components" => {
                        c.components = v
                            .as_array()
                            .map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_owned)).collect())
                            .unwrap_or_default()
                    }
                    _ => whole = false,
                }
            }
        }
    }
    let all = accounts.len();
    accounts.retain(|a| !a.id.is_empty() && !a.kind.is_empty());
    whole &= accounts.len() == all;
    for a in &mut accounts {
        for c in &mut a.calendars {
            if c.components.is_empty() {
                c.components = vec!["VEVENT".into()];
            }
        }
    }
    (accounts, whole)
}

fn j(v: impl serde::Serialize) -> String {
    super::hecate::toml_string(&v)
}

/// `CalendarAccounts.toToml`.
pub fn to_toml(accounts: &[Account]) -> String {
    let mut out = String::from(
        "# Calendar accounts, written by the dashboard's calendars page.\n\
         # Passwords are not here but in the keyring:\n\
         #   secret-tool lookup application hecate service calendars account <id>\n",
    );
    for a in accounts {
        out.push_str(&format!(
            "\n[[account]]\nid = {}\nkind = {}\nname = {}\n",
            j(&a.id),
            j(&a.kind),
            j(&a.name)
        ));
        if !a.user.is_empty() {
            out.push_str(&format!("user = {}\n", j(&a.user)));
        }
        out.push_str(&format!("url = {}\n", j(&a.url)));
        if !a.home.is_empty() {
            out.push_str(&format!("home = {}\n", j(&a.home)));
        }
        if a.refresh != 0 {
            out.push_str(&format!("refresh = {}\n", a.refresh));
        }
        for c in &a.calendars {
            let comps = j(&c.components);
            out.push_str(&format!(
                "\n[[account.calendar]]\nhref = {}\nname = {}\ncolor = {}\nshown = {}\nwritable = {}\ncomponents = {}\n",
                j(&c.href),
                j(&c.name),
                j(&c.color),
                c.shown,
                c.writable,
                comps
            ));
        }
    }
    out
}

pub fn load() -> Vec<Account> {
    load_from(&toml_path())
}

fn load_from(path: &Path) -> Vec<Account> {
    std::fs::read_to_string(path)
        .map(|t| parse(&t))
        .unwrap_or_default()
}

/// Writes the accounts, or says why not.
pub fn save(accounts: &[Account]) -> Result<(), String> {
    save_to(&toml_path(), accounts)
}

fn save_to(path: &Path, accounts: &[Account]) -> Result<(), String> {
    writable(path)?;
    crate::config::replace(path, to_toml(accounts).as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

/// Whether the accounts can be written without losing any: a file that was not understood whole
/// holds more than the page shows.
pub fn can_save() -> Result<(), String> {
    writable(&toml_path())
}

fn writable(path: &Path) -> Result<(), String> {
    let say = |why: &str| Err(format!("{}: {why}", path.display()));
    match std::fs::read(path).map(String::from_utf8) {
        Ok(Ok(text)) if read(&text).1 => match std::fs::metadata(path) {
            Ok(m) if m.permissions().readonly() => say("the file is read-only"),
            _ => Ok(()),
        },
        Ok(_) => say("the file has lines this page doesn't understand"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => say(&e.to_string()),
    }
}

// ── status.json ───────────────────────────────────────────────────────────────────────

pub fn load_status() -> BTreeMap<String, Value> {
    std::fs::read_to_string(status_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_status(status: &BTreeMap<String, Value>) {
    let _ = std::fs::create_dir_all(state_dir());
    let text = serde_json::to_string_pretty(status).unwrap_or_default();
    if let Err(e) = std::fs::write(status_path(), text) {
        tracing::warn!("calendars: status: {e}");
    }
}

pub fn status_of(status: &BTreeMap<String, Value>, id: &str) -> Status {
    let s = status.get(id);
    let get = |k: &str| {
        s.and_then(|s| s.get(k))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    Status {
        state: get("state"),
        message: get("message"),
        checked: get("checked"),
        synced: get("synced"),
    }
}

/// Patches one account's status and writes the file.
pub fn set_status(status: &mut BTreeMap<String, Value>, id: &str, patch: Value) {
    let entry = status.entry(id.to_owned()).or_insert_with(|| json!({}));
    if let (Some(e), Some(p)) = (entry.as_object_mut(), patch.as_object()) {
        for (k, v) in p {
            e.insert(k.clone(), v.clone());
        }
    }
    save_status(status);
}

pub fn drop_status(status: &mut BTreeMap<String, Value>, id: &str) {
    if status.remove(id).is_some() {
        save_status(status);
    }
}

/// The calendar service watches `status.json`'s `syncRequested`.
pub fn request_sync(status: &mut BTreeMap<String, Value>) {
    status.insert("syncRequested".into(), json!(now_iso()));
    save_status(status);
}

// ── the picks ─────────────────────────────────────────────────────────────────────────

/// `local`, then every shown calendar that takes events, as `<account>: <calendar>`.
pub fn new_event_targets(accounts: &[Account]) -> Vec<String> {
    let mut out = vec!["local".to_owned()];
    for a in accounts {
        for c in &a.calendars {
            if c.writable && c.shown && c.components.iter().any(|x| x == "VEVENT") {
                out.push(format!("{}: {}", a.name, c.name));
            }
        }
    }
    out
}

/// Keeps the shown/hidden picks of calendars that are still there. Reminders lists start
/// hidden: CalDAV only reaches the old ones.
pub fn merge_calendars(old: &[Calendar], found: Vec<Calendar>) -> Vec<Calendar> {
    found
        .into_iter()
        .map(|mut c| {
            c.shown = match old.iter().find(|o| o.href == c.href) {
                Some(before) => before.shown,
                None => c.components.iter().any(|x| x == "VEVENT"),
            };
            c
        })
        .collect()
}

/// `me@icloud.com` as `········@icloud.com`.
pub fn masked(user: &str) -> String {
    match user.find('@') {
        Some(at) if at > 0 => format!("{}{}", "·".repeat(at.min(8)), &user[at..]),
        _ => user.to_owned(),
    }
}

pub fn host_name(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or("");
    let host = rest.split(['/', ':']).next().unwrap_or("");
    if host.is_empty() {
        return "calendar".into();
    }
    for p in ["www.", "caldav.", "cal.", "dav."] {
        if let Some(h) = host.strip_prefix(p) {
            return h.to_owned();
        }
    }
    host.to_owned()
}

pub fn new_id(kind: &str) -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    format!("{kind}-{}", to_base36(ms))
}

fn to_base36(mut n: u128) -> String {
    if n == 0 {
        return "0".into();
    }
    let mut out = Vec::new();
    while n > 0 {
        out.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

pub fn now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    iso(secs)
}

/// `2026-12-08T09:15:04.000Z`, as JS `toISOString`.
pub fn iso(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    // civil from days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

// ── CalDAV discovery (RFC 4791, 6764): principal, calendar home, calendars ────────────

const BODY_PRINCIPAL: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:current-user-principal/></d:prop></d:propfind>"#;
const BODY_HOME: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><c:calendar-home-set/></d:prop></d:propfind>"#;
const BODY_LIST: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:a="http://apple.com/ns/ical/"><d:prop><d:displayname/><d:resourcetype/><a:calendar-color/><c:supported-calendar-component-set/><d:current-user-privilege-set/></d:prop></d:propfind>"#;

/// What discovery found.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub home: String,
    pub calendars: Vec<Calendar>,
}

/// Signs in and lists the calendars, or says why not.
pub async fn discover(url: &str, user: &str, password: &str) -> Result<Found, String> {
    let fail = |code: u32, what: &str| match code {
        401 | 403 => "The server refused the user name or password.".to_owned(),
        0 => "Could not reach the server.".to_owned(),
        c => format!("The server answered {c} while looking for {what}."),
    };
    let (code, body, effective) = propfind(url, 0, BODY_PRINCIPAL, user, password).await;
    if code != 207 {
        return Err(fail(code, "your account"));
    }
    let principal = first_href(&body, "current-user-principal");
    let principal_url = if principal.is_empty() {
        effective.clone()
    } else {
        resolve(&effective, &principal)
    };
    let (code, body, effective) = propfind(&principal_url, 0, BODY_HOME, user, password).await;
    if code != 207 {
        return Err(fail(code, "your calendars"));
    }
    let home = first_href(&body, "calendar-home-set");
    // No home set: the address may already be the calendar home.
    let home_url = if home.is_empty() {
        principal_url
    } else {
        resolve(&effective, &home)
    };
    let (code, body, effective) = propfind(&home_url, 1, BODY_LIST, user, password).await;
    if code != 207 {
        return Err(fail(code, "your calendars"));
    }
    let calendars = parse_calendars(&body, &effective);
    if calendars.is_empty() {
        return Err("Signed in, but the account has no calendars.".into());
    }
    Ok(Found {
        home: home_url,
        calendars,
    })
}

/// Namespace prefixes off, so `<d:href>`, `<D:href>` and `<href xmlns=...>` all read alike.
pub fn plain(xml: &str) -> String {
    // CDATA first: its text becomes escaped text.
    let mut s = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(i) = rest.find("<![CDATA[") {
        s.push_str(&rest[..i]);
        let after = &rest[i + 9..];
        match after.find("]]>") {
            Some(end) => {
                s.push_str(&xml_escape(&after[..end]));
                rest = &after[end + 3..];
            }
            None => {
                rest = "";
                s.push_str(after);
            }
        }
    }
    s.push_str(rest);
    // `<prefix:` and `</prefix:` lose the prefix
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'<' {
            let mut j = i + 1;
            if j < b.len() && b[j] == b'/' {
                j += 1;
            }
            if j < b.len() && b[j].is_ascii_alphabetic() {
                let mut k = j;
                while k < b.len() && (b[k].is_ascii_alphanumeric() || matches!(b[k], b'_' | b'.' | b'-')) {
                    k += 1;
                }
                if k < b.len() && b[k] == b':' {
                    out.push_str(&s[i..j]);
                    i = k + 1;
                    continue;
                }
            }
        }
        // copy one char
        let ch = s[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn xml_unescape(s: &str) -> String {
    let mut out = s
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'");
    // numeric references
    let mut res = String::new();
    let mut rest = out.as_str();
    while let Some(i) = rest.find("&#") {
        res.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let end = after.find(';');
        match end.and_then(|e| {
            after[..e]
                .parse::<u32>()
                .ok()
                .and_then(char::from_u32)
                .map(|c| (e, c))
        }) {
            Some((e, c)) => {
                res.push(c);
                rest = &after[e + 1..];
            }
            None => {
                res.push_str("&#");
                rest = after;
            }
        }
    }
    res.push_str(rest);
    out = res.replace("&amp;", "&");
    out
}

/// The text of the first `<tag ...>...</tag>`.
pub fn inner<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let mut from = 0;
    while let Some(i) = xml[from..].find(&open) {
        let at = from + i + open.len();
        let next = xml[at..].chars().next()?;
        if next == '>' || next.is_whitespace() {
            let gt = xml[at..].find('>')? + at;
            // a self-closing tag has no inner text
            if xml[..gt].ends_with('/') {
                return Some("");
            }
            let close = format!("</{tag}>");
            let end = xml[gt + 1..].find(&close)? + gt + 1;
            return Some(&xml[gt + 1..end]);
        }
        from = at;
    }
    None
}

/// Every `<tag ...>...</tag>` block, whole.
fn blocks<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = xml[from..].find(&open) {
        let start = from + i;
        let at = start + open.len();
        let Some(next) = xml[at..].chars().next() else {
            break;
        };
        if !(next == '>' || next.is_whitespace()) {
            from = at;
            continue;
        }
        let Some(e) = xml[at..].find(&close) else { break };
        let end = at + e + close.len();
        out.push(&xml[start..end]);
        from = end;
    }
    out
}

pub fn first_href(xml: &str, prop: &str) -> String {
    let doc = plain(xml);
    inner(&doc, prop)
        .and_then(|b| inner(b, "href"))
        .map(|h| xml_unescape(h.trim()))
        .unwrap_or_default()
}

pub fn parse_calendars(xml: &str, base: &str) -> Vec<Calendar> {
    let doc = plain(xml);
    let mut out = Vec::new();
    for r in blocks(&doc, "response") {
        // Properties that came back 200; a 404 propstat lists what the server lacks.
        let ok: String = blocks(r, "propstat")
            .into_iter()
            .filter(|p| inner(p, "status").is_some_and(|s| s.split_whitespace().any(|w| w == "200")))
            .collect();
        let rtype = inner(&ok, "resourcetype").unwrap_or("");
        let is_calendar = rtype.match_indices("<calendar").any(|(i, _)| {
            rtype[i + 9..]
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || c == '/' || c == '>')
        });
        if !is_calendar {
            continue;
        }
        let href = xml_unescape(inner(r, "href").unwrap_or("").trim());
        if href.is_empty() {
            continue;
        }
        let comps_xml = inner(&ok, "supported-calendar-component-set").unwrap_or("");
        let mut comps: Vec<String> = Vec::new();
        for (i, _) in comps_xml.match_indices("name=\"") {
            let rest = &comps_xml[i + 6..];
            if let Some(end) = rest.find('"') {
                let name = &rest[..end];
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_uppercase()) {
                    comps.push(name.to_owned());
                }
            }
        }
        if comps.is_empty() {
            comps.push("VEVENT".into());
        }
        let privs = inner(&ok, "current-user-privilege-set").unwrap_or("");
        let has_priv = ["write", "write-content", "all", "bind"].iter().any(|p| {
            privs.match_indices(&format!("<{p}")).any(|(i, _)| {
                privs[i + 1 + p.len()..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_whitespace() || c == '/' || c == '>')
            })
        });
        let writable = privs.is_empty() || has_priv;
        let url = resolve(base, &href);
        let display = xml_unescape(inner(&ok, "displayname").unwrap_or("").trim());
        let name = if display.is_empty() {
            percent_decode(href.trim_end_matches('/').rsplit('/').next().unwrap_or(""))
        } else {
            display
        };
        let color = match inner(&ok, "calendar-color").unwrap_or("").trim() {
            c if matches!(c.len(), 7 | 9) && is_colour(c) => c[..7].to_owned(),
            _ => String::new(),
        };
        out.push(Calendar {
            href: url,
            name,
            color,
            shown: true,
            writable,
            components: comps,
        });
    }
    out
}

/// `#` and hex digits.
fn is_colour(c: &str) -> bool {
    c.strip_prefix('#')
        .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn percent_decode(s: &str) -> String {
    percent_encoding::percent_decode_str(s)
        .decode_utf8_lossy()
        .into_owned()
}

/// `href` against the URL it was found at.
pub fn resolve(base: &str, href: &str) -> String {
    let lower = href.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return href.to_owned();
    }
    let Some(scheme_end) = base.find("://") else {
        return href.to_owned();
    };
    let after = &base[scheme_end + 3..];
    let host_end = after.find('/').map_or(base.len(), |i| scheme_end + 3 + i);
    let origin = &base[..host_end];
    if href.starts_with('/') {
        return format!("{origin}{href}");
    }
    let path = if host_end < base.len() {
        &base[host_end..]
    } else {
        "/"
    };
    let dir = &path[..path.rfind('/').map_or(0, |i| i + 1)];
    format!("{origin}{dir}{href}")
}

// ── curl and secret-tool, with secrets only ever on stdin ─────────────────────────────

/// curl reads its whole config from stdin (`-K -`), so neither the password nor the request
/// body is on a command line.
pub fn curl_config(lines: &[(&str, Option<&str>)]) -> String {
    let mut out = String::new();
    for (k, v) in lines {
        match v {
            None => out.push_str(k),
            Some(v) => {
                let v = v
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('\n', "\\n")
                    .replace('\r', "\\r")
                    .replace('\t', "\\t");
                out.push_str(&format!("{k} = \"{v}\""));
            }
        }
        out.push('\n');
    }
    out
}

/// The password goes out with Basic auth, so only over https (or to this machine).
pub fn is_local(url: &str) -> bool {
    let rest = url.split("://").nth(1).unwrap_or("");
    let host = rest.split('/').next().unwrap_or("");
    let host = host.rsplit_once(':').map_or(host, |(h, p)| {
        if p.chars().all(|c| c.is_ascii_digit()) {
            h
        } else {
            host
        }
    });
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

async fn propfind(url: &str, depth: u8, body: &str, user: &str, password: &str) -> (u32, String, String) {
    let local = is_local(url);
    let creds = format!("{user}:{password}");
    let depth = format!("Depth: {depth}");
    let mut lines: Vec<(&str, Option<&str>)> = Vec::new();
    if !local {
        lines.push(("proto", Some("=https")));
        lines.push(("proto-redir", Some("=https")));
    }
    lines.extend([
        ("url", Some(url)),
        ("request", Some("PROPFIND")),
        ("header", Some(depth.as_str())),
        ("header", Some("Content-Type: application/xml; charset=utf-8")),
        ("data-binary", Some(body)),
        ("user", Some(creds.as_str())),
        ("location", None),
        ("silent", None),
        // an address is one address, whatever braces are in it
        ("globoff", None),
        ("max-time", Some("20")),
        ("write-out", Some("\n%{http_code} %{url_effective}")),
    ]);
    let config = curl_config(&lines);
    let (_, out) = run(&["curl", "-K", "-"], &config).await;
    split_curl(&out, url)
}

/// A plain GET.
pub async fn fetch(url: &str) -> (u32, String) {
    let config = curl_config(&[
        ("url", Some(url)),
        ("location", None),
        ("silent", None),
        // an address is one address, whatever braces are in it
        ("globoff", None),
        ("max-time", Some("20")),
        ("write-out", Some("\n%{http_code} %{url_effective}")),
    ]);
    let (_, out) = run(&["curl", "-K", "-"], &config).await;
    let (code, body, _) = split_curl(&out, url);
    (code, body)
}

/// The last line of curl's output is `<code> <url>`.
pub fn split_curl(out: &str, url: &str) -> (u32, String, String) {
    let nl = out.rfind('\n');
    let tail = nl.map_or(out, |i| &out[i + 1..]).trim();
    let mut parts = tail.split(' ');
    let code = parts.next().and_then(|c| c.parse().ok()).unwrap_or(0);
    let effective = parts.next().filter(|u| !u.is_empty()).unwrap_or(url).to_owned();
    (code, nl.map_or(String::new(), |i| out[..i].to_owned()), effective)
}

pub async fn store_secret(id: &str, label: &str, password: &str) -> bool {
    let label = format!("--label={label}");
    let (exit, _) = run(
        &[
            "secret-tool",
            "store",
            &label,
            "application",
            "hecate",
            "service",
            "calendars",
            "account",
            id,
        ],
        password,
    )
    .await;
    exit == 0
}

pub async fn lookup_secret(id: &str) -> String {
    let (exit, out) = run(
        &[
            "secret-tool",
            "lookup",
            "application",
            "hecate",
            "service",
            "calendars",
            "account",
            id,
        ],
        "",
    )
    .await;
    if exit == 0 { out } else { String::new() }
}

pub async fn clear_secret(id: &str) {
    run(
        &[
            "secret-tool",
            "clear",
            "application",
            "hecate",
            "service",
            "calendars",
            "account",
            id,
        ],
        "",
    )
    .await;
}

/// The most a server may answer with. A large calendar is a few megabytes.
const MOST: u64 = 32 * 1024 * 1024;
/// curl gives up after 20 s by itself.
const CURL_FOR: std::time::Duration = std::time::Duration::from_secs(30);

/// Through `sh`, so a missing binary still ends the job (exit 127). The input goes to stdin.
async fn run(command: &[&str], input: &str) -> (i32, String) {
    let argv: Vec<String> = [
        "sh",
        "-c",
        "command -v \"$1\" >/dev/null 2>&1 || exit 127; exec \"$@\"",
        "sh",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain(command.iter().map(|s| (*s).to_owned()))
    .collect();
    let input = input.to_owned();
    let limited = command.first() == Some(&"curl");
    let fut = async move {
        let mut child = tokio::process::Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(input.as_bytes()).await;
        }
        let mut out = Vec::new();
        let mut stdout = child.stdout.take()?.take(MOST + 1);
        stdout.read_to_end(&mut out).await.ok()?;
        if out.len() as u64 > MOST {
            tracing::warn!("calendars: an answer of more than {MOST} bytes is not read");
            return None;
        }
        // nothing reads it from here on
        drop(stdout);
        let status = child.wait().await.ok()?;
        Some((
            status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out).into_owned(),
        ))
    };
    // the keyring may wait for somebody to type its password, a server may not
    let fut = async move {
        if limited {
            tokio::time::timeout(CURL_FOR, fut).await.ok().flatten()
        } else {
            fut.await
        }
    };
    crate::services::hub::runtime()
        .spawn(fut)
        .await
        .ok()
        .flatten()
        .unwrap_or((-1, String::new()))
}

// ── the sign-in forms ─────────────────────────────────────────────────────────────────

/// Signs in, lists the calendars and builds the account; the password goes to the keyring
/// only once the server took it. `keep_secret`: re-check an account with the password it has.
pub async fn add_caldav(
    kind: String,
    url: String,
    user: String,
    password: String,
    existing: Option<Account>,
    keep_secret: bool,
) -> Result<Account, String> {
    let id = existing.as_ref().map_or_else(|| new_id(&kind), |a| a.id.clone());
    let found = discover(&url, &user, &password).await?;
    let name = if kind == "icloud" {
        "icloud".to_owned()
    } else {
        host_name(&url)
    };
    if !keep_secret {
        let label = format!("hecate calendar {name} ({user})");
        if !store_secret(&id, &label, &password).await {
            return Err("The keyring would not take the password. Is a Secret Service (GNOME Keyring, KWallet) running, and secret-tool installed?".into());
        }
    }
    let old = existing.map(|a| a.calendars).unwrap_or_default();
    Ok(Account {
        id,
        kind,
        name,
        user,
        url,
        home: found.home,
        refresh: 0,
        calendars: merge_calendars(&old, found.calendars),
    })
}

/// `webcal://` is https in a calendar's clothes.
fn web_address(url: &str) -> String {
    let url = url.trim();
    match url.split_at_checked(9) {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("webcal://") => format!("https://{rest}"),
        _ => url.to_owned(),
    }
}

pub async fn add_ics(name: String, url: String) -> Result<Account, String> {
    let id = new_id("ics");
    let u = web_address(&url);
    let (code, body) = fetch(&u).await;
    if !(200..300).contains(&code) || !body.contains("BEGIN:VCALENDAR") {
        return Err(if code == 0 {
            "Could not reach that address.".into()
        } else {
            format!("That address did not answer with a calendar (HTTP {code}).")
        });
    }
    let shown = if name.trim().is_empty() {
        host_name(&u)
    } else {
        name.trim().to_owned()
    };
    Ok(Account {
        id,
        kind: "ics".into(),
        name: shown.clone(),
        user: String::new(),
        url: u.clone(),
        home: String::new(),
        refresh: 1440,
        calendars: vec![Calendar {
            href: u,
            name: shown,
            color: String::new(),
            shown: true,
            writable: false,
            components: vec!["VEVENT".into()],
        }],
    })
}

/// Checks an account again: calendars added or removed upstream, a changed password.
pub async fn recheck(account: Account) -> Result<Option<Account>, String> {
    if account.kind == "ics" {
        let (code, body) = fetch(&account.url).await;
        return if (200..300).contains(&code) && body.contains("BEGIN:VCALENDAR") {
            Ok(None)
        } else if code == 0 {
            Err("Could not reach that address.".into())
        } else {
            Err(format!("HTTP {code}"))
        };
    }
    let password = lookup_secret(&account.id).await;
    if password.is_empty() {
        return Err("No password in the keyring. Edit the account to sign in again.".into());
    }
    add_caldav(
        account.kind.clone(),
        account.url.clone(),
        account.user.clone(),
        password,
        Some(account),
        true,
    )
    .await
    .map(Some)
}

/// The haiiro ink nearest a calendar's own colour, for its ■.
pub fn calendar_ink(hex: &str) -> haiiro_iced::Ink {
    use haiiro_iced::Ink;
    let Some(hex) = hex.get(..7).filter(|c| is_colour(c)) else {
        return Ink::Foam;
    };
    let want: Vec<f64> = (0..3)
        .map(|i| f64::from(u8::from_str_radix(&hex[1 + 2 * i..3 + 2 * i], 16).unwrap_or(0)))
        .collect();
    let mut best = (Ink::Foam, f64::INFINITY);
    for ink in [Ink::Love, Ink::Gold, Ink::Rose, Ink::Pine, Ink::Foam, Ink::Iris] {
        let c = ink.color();
        let have = [
            f64::from(c.r) * 255.0,
            f64::from(c.g) * 255.0,
            f64::from(c.b) * 255.0,
        ];
        let d: f64 = have.iter().zip(&want).map(|(h, w)| (h - w).powi(2)).sum();
        if d < best.1 {
            best = (ink, d);
        }
    }
    best.0
}

/// When a sync happened: `hh:mm` today, else `d MMM`, lowercase.
pub fn when(iso_time: &str) -> String {
    if iso_time.len() < 16 || !iso_time.is_ascii() {
        return String::new();
    }
    let today = now_iso();
    let local_date = &iso_time[..10];
    if local_date == &today[..10] {
        return iso_time[11..16].to_owned();
    }
    let months = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let m: usize = iso_time[5..7].parse().unwrap_or(1);
    let d: u32 = iso_time[8..10].parse().unwrap_or(1);
    format!("{d} {}", months[m.clamp(1, 12) - 1])
}

#[cfg(test)]
#[path = "calendars/tests.rs"]
mod tests;
