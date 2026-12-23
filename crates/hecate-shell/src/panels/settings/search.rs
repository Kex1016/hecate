//! `SettingsSearchIndex.qml`: every setting on the dashboard's pages, searched by the grep
//! prompt. The index is built from the page data, so it can't drift from the pages.

use super::model::{self, Body, Kind, Page};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub page: &'static str,
    pub section: String,
    pub label: String,
    pub desc: String,
    /// Read-only rows are searchable but not counted.
    pub info: bool,
}

/// What the index holds for a page. The calendars and displays pages build their rows from
/// data, so their fixed rows are listed here by hand (as the QML file's literals were).
pub fn entries_of(page: &Page) -> Vec<Entry> {
    let e = |section: &str, label: &str, desc: &str, info: bool| Entry {
        page: page.id,
        section: section.to_owned(),
        label: label.to_owned(),
        desc: desc.to_owned(),
        info,
    };
    match page.body {
        Body::Columns(cols) => {
            let mut out = Vec::new();
            for col in cols {
                let mut section = "";
                for item in col {
                    match item {
                        model::Item::Section(s) => section = s,
                        model::Item::Row(r) if !r.name.is_empty() => {
                            out.push(e(section, r.name, r.desc, matches!(r.kind, Kind::Info(_))));
                        }
                        _ => {}
                    }
                }
            }
            out
        }
        Body::Displays => vec![
            e("", "mode", "", false),
            e("", "scale", "", false),
            e("", "rotation", "", false),
            e(
                "",
                "variable refresh",
                "fullscreen: only while a fullscreen window is up.",
                false,
            ),
            e("", "position", "Logical pixels, top left of the screen.", false),
        ],
        Body::Gamepad => vec![
            e("gamepad", "gamepad mode", "", false),
            e("gamepad", "shell button", "View + Menu, or Guide.", false),
            e("gamepad", "stick dead zone", "", false),
            e("gamepad", "rumble", "", false),
            e("gamepad", "dither the art", "", false),
            e(
                "binds",
                "new bind",
                "Enter on a bind takes a new chord from a pad.",
                false,
            ),
            e("shell menu", "add a row", "", false),
            e("square menu", "cells", "", false),
            e("what counts as a game", "always a game", "", false),
            e("what counts as a game", "never a game", "", false),
        ],
        Body::Shortcuts => vec![e(
            "global shortcuts",
            "change",
            "Enter on a key, then press the chord.",
            false,
        )],
        Body::Ley(l) => {
            use super::network::LeyPage as L;
            let rows: &[(&str, &str, &str)] = match l {
                L::Wifi => &[
                    (
                        "nearby",
                        "connect",
                        "Enter on a network; a password is asked when it needs one.",
                    ),
                    ("nearby", "a hidden network", ""),
                    (
                        "nearby",
                        "share as a code",
                        "A QR code a phone's camera joins from.",
                    ),
                    ("nearby", "wi-fi", "The radio on or off."),
                ],
                L::Ethernet => &[("profiles", "new wired profile", "")],
                L::Vpn => &[
                    ("tailscale", "up / down", ""),
                    ("tailscale", "exit node", ""),
                    ("tailscale", "lan access", ""),
                    ("wireguard and openvpn", "import a .conf or .ovpn", ""),
                    ("wireguard and openvpn", "new wireguard tunnel", ""),
                ],
                L::Saved => &[
                    ("connection", "connect by itself", ""),
                    ("connection", "priority", ""),
                    ("connection", "metered", ""),
                    ("connection", "mac address", ""),
                    ("addresses", "ipv4", ""),
                    ("addresses", "dns", ""),
                    ("addresses", "proxy", ""),
                ],
                L::Bluetooth => &[
                    ("bluetooth", "power", ""),
                    (
                        "bluetooth",
                        "visible to others",
                        "On for 3 minutes while you pair from the other side.",
                    ),
                    ("devices", "pair", ""),
                    ("devices", "profile", "A2DP for music, HFP for the microphone."),
                    ("devices", "trust", "Trusted devices connect without asking."),
                ],
            };
            rows.iter()
                .map(|(sec, label, desc)| e(sec, label, desc, false))
                .collect()
        }
        Body::Slot(id) => id
            .entries()
            .iter()
            .map(|(sec, label, desc)| e(sec, label, desc, false))
            .collect(),
        Body::Calendars => vec![
            e("sync", "every", "", false),
            e(
                "sync",
                "new events go to",
                "Events you add from the dashboard are written back to that calendar.",
                false,
            ),
        ],
    }
}

pub fn count(page: &Page) -> usize {
    entries_of(page).iter().filter(|e| !e.info).count()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    /// A whole page rather than one setting.
    pub is_page: bool,
    pub page: &'static str,
    pub label: String,
    pub section: String,
    pub score: i32,
}

/// Entries whose words hold every word of the query, best first: the name before its section,
/// page or description.
pub fn search(query: &str, hecate: bool, limit: usize) -> Vec<Hit> {
    let tokens: Vec<String> = query
        .to_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    if tokens.is_empty() {
        return Vec::new();
    }
    let mut results = Vec::new();
    for page in model::pages(hecate) {
        let words = format!("{} {} {}", page.id, model::label(page.id), page.keywords);
        if tokens.iter().all(|t| words.contains(t.as_str())) {
            results.push(Hit {
                is_page: true,
                page: page.id,
                label: String::new(),
                section: String::new(),
                score: 50,
            });
        }
        for e in entries_of(page) {
            let label = e.label.to_lowercase();
            let section = e.section.to_lowercase();
            let desc = e.desc.to_lowercase();
            let hay = [label.as_str(), section.as_str(), page.id, desc.as_str()];
            if !tokens.iter().all(|t| hay.iter().any(|h| h.contains(t.as_str()))) {
                continue;
            }
            let mut score = 0;
            for t in &tokens {
                score += if label == *t {
                    40
                } else if label.starts_with(t.as_str()) {
                    25
                } else if label.contains(t.as_str()) {
                    15
                } else if section.contains(t.as_str()) || page.id.contains(t.as_str()) {
                    6
                } else {
                    2
                };
            }
            results.push(Hit {
                is_page: false,
                page: page.id,
                label: e.label,
                section: e.section,
                score,
            });
        }
    }
    // stable: equal scores keep the rail's order
    results.sort_by_key(|r| std::cmp::Reverse(r.score));
    results.truncate(limit);
    results
}

/// The text of the right-hand column of a hit: a page, or its place.
pub fn meta(hit: &Hit) -> String {
    if hit.is_page {
        return "page".into();
    }
    [hit.page, hit.section.as_str()]
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" › ")
}
