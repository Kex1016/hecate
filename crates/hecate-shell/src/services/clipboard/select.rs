//! What to keep of a new selection, decided from the types the source offers: no I/O here.
//!
//! One kind per entry, picked in this order: files (`text/uri-list`), text, image. A
//! spreadsheet cell offers text and a picture of itself; the text is what you want back.
//! Primary selection is never looked at (the service doesn't ask for it).

use super::store::{Copy, Kind};

/// Password managers say "this is a secret" by offering this type with the value `secret`
/// (KDE's convention, which KeePassXC, Bitwarden and others follow).
pub const SECRET_HINT: &str = "x-kde-passwordManagerHint";

/// The most one type of one entry may hold. Larger copies are not kept.
pub const MAX_BYTES: usize = 10 * 1024 * 1024;

const URI_LIST: &str = "text/uri-list";
/// Types a file manager adds so a paste knows copy from cut; kept so a put-back pastes the
/// same way.
const FILE_EXTRAS: [&str; 3] = [
    "x-special/gnome-copied-files",
    "application/x-kde-cutselection",
    "text/plain;charset=utf-8",
];
/// Text types, best first.
const TEXT_TYPES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "text/plain",
    "UTF8_STRING",
    "STRING",
    "TEXT",
];
/// What a text entry is offered as when it goes back on the clipboard.
pub const TEXT_ALIASES: [&str; 5] = TEXT_TYPES;

/// The types to read for a selection, the primary one first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub kind: Kind,
    pub mimes: Vec<String>,
}

fn find<'a>(offered: &'a [String], want: &str) -> Option<&'a String> {
    offered.iter().find(|m| m.eq_ignore_ascii_case(want))
}

/// Whether the source marked the copy as a secret (the hint type is offered at all; its value
/// is read by the service and checked with [`is_secret_value`]).
pub fn has_secret_hint(offered: &[String]) -> bool {
    find(offered, SECRET_HINT).is_some()
}

/// The hint's value: `secret` means do not keep it.
pub fn is_secret_value(bytes: &[u8]) -> bool {
    String::from_utf8_lossy(bytes)
        .trim()
        .eq_ignore_ascii_case("secret")
}

/// Whether a hint that was read lets the copy be kept: it has a value and the value isn't
/// `secret`. An empty read is also what a source that went away mid-read gives, so it keeps
/// nothing (fail closed).
pub fn hint_allows(bytes: &[u8]) -> bool {
    !bytes.iter().all(u8::is_ascii_whitespace) && !is_secret_value(bytes)
}

/// What to read, or `None` when none of the offered types is one we keep.
pub fn plan(offered: &[String]) -> Option<Plan> {
    if let Some(uris) = find(offered, URI_LIST) {
        let mut mimes = vec![uris.clone()];
        for extra in FILE_EXTRAS {
            if let Some(m) = find(offered, extra) {
                mimes.push(m.clone());
            }
        }
        return Some(Plan {
            kind: Kind::Uris,
            mimes,
        });
    }
    if let Some(text) = TEXT_TYPES.iter().find_map(|t| find(offered, t)) {
        return Some(Plan {
            kind: Kind::Text,
            mimes: vec![text.clone()],
        });
    }
    let image = find(offered, "image/png").or_else(|| {
        offered
            .iter()
            .find(|m| m.len() > 6 && m.as_bytes()[..6].eq_ignore_ascii_case(b"image/"))
    });
    image.map(|m| Plan {
        kind: Kind::Image,
        mimes: vec![m.clone()],
    })
}

/// Whether the focused app's id is on the ignore list: a case-insensitive match of any list
/// entry as a part of the app id (`keepassxc` matches `org.keepassxc.KeePassXC`).
pub fn ignored(app_id: Option<&str>, list: &[String]) -> bool {
    let Some(app) = app_id.map(str::to_lowercase) else {
        return false;
    };
    list.iter()
        .map(|i| i.trim().to_lowercase())
        .any(|i| !i.is_empty() && app.contains(&i))
}

/// The kept copy from the bytes read for `plan`, or `None` when it is empty or not worth
/// keeping (whitespace only, no file in the list).
pub fn build(plan: &Plan, read: Vec<(String, Vec<u8>)>, time: u64) -> Option<Copy> {
    let (_, primary) = read.first()?;
    let (preview, dimensions) = match plan.kind {
        Kind::Text => {
            let text = String::from_utf8_lossy(primary);
            if text.trim().is_empty() {
                return None;
            }
            (one_line(&text), None)
        }
        Kind::Uris => {
            let names = uri_names(&String::from_utf8_lossy(primary));
            if names.is_empty() {
                return None;
            }
            (names.join(", "), None)
        }
        Kind::Image => {
            if primary.is_empty() {
                return None;
            }
            match png_size(primary) {
                Some((w, h)) => (format!("image {w}×{h}"), Some((w, h))),
                None => ("image".to_owned(), None),
            }
        }
    };
    Some(Copy {
        kind: plan.kind,
        time,
        preview,
        dimensions,
        parts: read,
    })
}

/// The first 200 characters of non-blank lines, whitespace collapsed.
fn one_line(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.chars().take(200).collect()
}

/// The last path component of each `file:` URI (and the whole line of any other scheme),
/// percent-decoded, comments (`#`) skipped.
pub fn uri_names(list: &str) -> Vec<String> {
    list.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let path = l.strip_prefix("file://").unwrap_or(l);
            let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or(path);
            percent_encoding::percent_decode_str(last)
                .decode_utf8_lossy()
                .into_owned()
        })
        .collect()
}

/// An image's size from a PNG's header, without decoding it.
pub fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    if bytes.len() < 24 || bytes[..8] != SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    Some((w, h))
}

/// The types an entry is offered as when it goes back on the clipboard: its own, plus every
/// text alias for a text entry (so a terminal asking for `UTF8_STRING` gets it).
pub fn offer_types(kind: Kind, stored: &[String]) -> Vec<String> {
    let mut out: Vec<String> = stored.to_vec();
    if kind == Kind::Text {
        for alias in TEXT_ALIASES {
            if !out.iter().any(|m| m.eq_ignore_ascii_case(alias)) {
                out.push(alias.to_owned());
            }
        }
    }
    out
}
