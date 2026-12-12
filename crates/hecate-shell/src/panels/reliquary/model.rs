//! What Reliquary lists: the service's entries, filtered by what is typed, pinned ones first.
//! Pure, so the order and the numbers are tested without a window.

use crate::services::clipboard::EntryInfo;
use crate::services::clipboard::store::Kind;

/// One row of the list.
#[derive(Debug, Clone, PartialEq)]
pub struct Row<'a> {
    pub entry: &'a EntryInfo,
    /// 1 to 9 for the first nine unpinned rows (typing the digit with nothing typed picks it);
    /// 0 for a pinned row or one past nine.
    pub number: usize,
    /// Where the typed text matched in the preview, as byte offsets.
    pub matched: Option<(usize, usize)>,
}

/// The rows for `query`: pinned entries first, then the rest, each newest first. An entry
/// matches when its preview contains the query (case-insensitively); an empty query matches
/// everything.
pub fn rows<'a>(entries: &'a [EntryInfo], query: &str) -> Vec<Row<'a>> {
    let query = query.trim();
    let mut found: Vec<Row<'a>> = entries
        .iter()
        .filter_map(|entry| {
            let matched = match_range(&entry.preview, query);
            (query.is_empty() || matched.is_some()).then_some(Row {
                entry,
                number: 0,
                matched,
            })
        })
        .collect();
    found.sort_by(|a, b| {
        b.entry
            .pinned
            .cmp(&a.entry.pinned)
            .then(b.entry.time.cmp(&a.entry.time))
            .then(b.entry.id.cmp(&a.entry.id))
    });
    let mut n = 0;
    for row in &mut found {
        if !row.entry.pinned {
            n += 1;
            if n <= 9 {
                row.number = n;
            }
        }
    }
    found
}

/// Where `needle` is in `text`, ignoring case, as byte offsets into `text`. `None` when it
/// isn't there, or when lower-casing changed a length (the offsets would not line up).
pub fn match_range(text: &str, needle: &str) -> Option<(usize, usize)> {
    if needle.is_empty() {
        return None;
    }
    let (lower, n) = (text.to_lowercase(), needle.to_lowercase());
    if lower.len() != text.len() {
        return None;
    }
    let at = lower.find(&n)?;
    Some((at, at + n.len()))
}

/// "1.8 MiB", "96 KiB", "512 B".
pub fn size_text(bytes: u64) -> String {
    const KIB: f64 = 1024.;
    let b = bytes as f64;
    if b < KIB {
        format!("{bytes} B")
    } else if b < KIB * KIB {
        format!("{} KiB", (b / KIB).round() as u64)
    } else if b < KIB * KIB * KIB {
        format!("{:.1} MiB", b / (KIB * KIB))
    } else {
        format!("{:.1} GiB", b / (KIB * KIB * KIB))
    }
}

/// The row's small print: how long ago, and for a picture how big it is.
pub fn meta(entry: &EntryInfo, now_ms: u64) -> String {
    let ago = crate::panels::launcher::matching::age(now_ms.saturating_sub(entry.time) as f64 / 1000.);
    match entry.kind {
        Kind::Image => format!("{} · {ago}", size_text(entry.size)),
        _ => ago,
    }
}

/// What kind of entry a row is, in words.
pub fn kind_word(kind: Kind) -> &'static str {
    match kind {
        Kind::Text => "text",
        Kind::Uris => "files",
        Kind::Image => "image",
    }
}

/// The "N kept of M" line under the list.
pub fn footer(kept: usize, max: u32, days: u32) -> String {
    format!("{kept} kept of {max} · entries leave after {days} days · pinned ones stay")
}

/// A wrapped copy of at most `limit` characters of `text` for the whole-entry view; the second
/// value is whether anything was cut.
pub fn excerpt(text: &str, limit: usize) -> (String, bool) {
    let mut out: String = text.chars().take(limit).collect();
    let cut = text.chars().nth(limit).is_some();
    if cut {
        out.push('…');
    }
    (out, cut)
}

/// Milliseconds since the epoch, for [`meta`].
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// "today 21:30", "yesterday 08:05", "3 Dec 14:00": when an entry was copied, local time.
pub fn when(time_ms: u64, now_ms: u64) -> String {
    let (day, hm) = local(time_ms);
    let (today, _) = local(now_ms);
    let diff = today.saturating_sub(day);
    let name = match diff {
        0 => "today".to_owned(),
        1 => "yesterday".to_owned(),
        _ => format!("{} days ago", diff),
    };
    format!("{name} {hm}")
}

/// (days since the epoch in local time, "HH:MM").
fn local(ms: u64) -> (u64, String) {
    let secs = (ms / 1000) as libc::time_t;
    // SAFETY: localtime_r writes only into the struct it is given; both pointers are valid.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&secs, &mut tm);
        tm
    };
    let days = (secs as i64 + tm.tm_gmtoff).div_euclid(86_400) as u64;
    (days, format!("{:02}:{:02}", tm.tm_hour, tm.tm_min))
}
