//! The Claude widgets, free (`widgets/free/Claude*Free.qml`) and in a window
//! (`widgets/Claude*Widget.qml`). Both forms draw the same body; only the frame and the text
//! shadow differ. What a widget sends to Claude is always shown behind its "sent" button.

use haiiro_iced::iced;
use haiiro_iced::pixel;
use haiiro_iced::shell::code_block;
use haiiro_iced::text::{Seg, seg};
use haiiro_iced::{FreeWidget, Ink, InkButton, Role, TextInput, display, frame};
use iced::widget::{Column, Space, mouse_area, row};
use iced::{Alignment, Element, Length};

use super::claude::{self, CLIP_ACTIONS, Msg, Source, Which};
use super::desk::tap;
use super::views::V;
use super::{Field, Message, sources};
use crate::panels::claude::format;
use crate::panels::claude::sessions::code_lines;
use crate::panels::common;

type El<'a> = Element<'a, Message>;

/// Text in a free widget (with its shadow) or a window.
fn ln(free: bool, role: Role, s: impl Into<String>) -> haiiro_iced::text::Line {
    if free {
        haiiro_iced::free(role, s)
    } else {
        haiiro_iced::text(role, s)
    }
}

/// Cells of code across the narrowest of these widgets.
const CELLS: usize = 40;

fn m(msg: Msg) -> Message {
    Message::Claude(msg)
}

fn shell<'a>(free: bool, clearing: bool, labels: (&str, &str), width: f32, kids: Vec<El<'a>>) -> El<'a> {
    if free {
        let mut f = FreeWidget::new(labels.0).clearing(clearing).width(width);
        for k in kids {
            f = f.push(k);
        }
        f.into()
    } else {
        let mut f = frame(labels.1).widget().width(width);
        for k in kids {
            f = f.push(k);
        }
        f.into()
    }
}

pub fn view<'a>(v: &V<'a>, key: &str, free: bool, clearing: bool) -> Option<El<'a>> {
    Some(match key {
        "claudeUsage" => usage(v, free, clearing),
        "claudeSessions" => sessions(v, free, clearing),
        "claudeBrief" => brief(v, free, clearing),
        "claudeUpdates" => notes(v, free, clearing),
        "claudeDigest" => digest(v, free, clearing),
        "claudeSettings" => settings(v, free, clearing),
        "claudeClipboard" => clipboard(v, free, clearing),
        _ => return None,
    })
}

/// The "sent" toggle, a caption button.
fn sent_button<'a>(v: &V<'a>, w: Which) -> El<'a> {
    InkButton::new("sent")
        .flat()
        .on(v.w.claude.context.contains(claude::which_key(w)))
        .on_press(m(Msg::Sent(w)))
        .into()
}

fn shows_sent(v: &V, w: Which) -> bool {
    v.w.claude.context.contains(claude::which_key(w))
}

fn comment_block<'a>(lines: impl IntoIterator<Item = String>) -> El<'a> {
    code_block(
        lines
            .into_iter()
            .map(|l| vec![seg(format!("# {l}"), Ink::Muted)])
            .collect::<Vec<Vec<Seg>>>(),
    )
}

fn buttons<'a>(items: Vec<El<'a>>) -> El<'a> {
    row(items).spacing(8).align_y(Alignment::Center).into()
}

// ── usage ───────────────────────────────────────────────────────────────────────────────────

fn usage<'a>(v: &V<'a>, free: bool, clearing: bool) -> El<'a> {
    let c = &v.w.claude;
    let fraction = c.usage.as_ref().map_or(0., |u| u.fraction());
    let percent = (fraction * 100.).round() as i64;
    let ink = if fraction >= 0.9 {
        Ink::Love
    } else if fraction >= 0.7 {
        Ink::Gold
    } else {
        Ink::Text
    };
    let resets = c.usage.as_ref().map_or(0, |u| u.resets_at);
    let live: Vec<_> = c
        .bridge
        .as_ref()
        .map(|b| b.sessions.iter().filter(|s| !s.ended).collect())
        .unwrap_or_default();
    let waiting = live.iter().filter(|s| s.state == "waiting").count();
    let n = live.len();
    let mut words = format!(
        "{} · {n} session{} today",
        if resets > 0 {
            format!("resets {}", v.clock(resets * 1000))
        } else {
            "no window open".into()
        },
        if n == 1 { "" } else { "s" }
    );
    if waiting > 0 {
        words.push_str(&format!(" · {waiting} waiting"));
    }
    let big: El = if free {
        display(format!("{percent}%"), 72.).ink(ink).shadow(2.).into()
    } else {
        ln(false, Role::Nav, format!("{percent}%")).ink(ink).into()
    };
    let top = row![big, ln(free, Role::Caption, "of this window").ink(Ink::Subtle)]
        .spacing(14)
        .align_y(Alignment::End);
    shell(
        free,
        clearing,
        ("claude /usage", "claude: usage"),
        if free { 238. } else { 400. },
        vec![
            top.into(),
            pixel::cells(20, (fraction * 20.).round() as usize)
                .large()
                .ink(Ink::Foam)
                .into(),
            ln(free, Role::Caption, words).ink(Ink::Muted).into(),
        ],
    )
}

// ── sessions ────────────────────────────────────────────────────────────────────────────────

const ROWS: usize = 5;

struct Row {
    cwd: String,
    name: String,
    state: &'static str,
    extra: String,
}

fn age(ms: i64, now: i64) -> String {
    let m = ((now - ms) / 60_000).max(0);
    if m < 60 {
        format!("{m}m")
    } else {
        format!("{}h {:02}m", m / 60, m % 60)
    }
}

fn rows(v: &V) -> Vec<Row> {
    let Some(b) = &v.w.claude.bridge else {
        return vec![];
    };
    let now = super::time::now_ms();
    b.sessions
        .iter()
        .filter(|s| !s.ended || s.state != "idle")
        .map(|s| {
            let failed = !s.error.is_empty();
            let state = if failed {
                "failed"
            } else {
                match s.state.as_str() {
                    "waiting" => "waiting",
                    "working" => "working",
                    _ => "done",
                }
            };
            let extra = match state {
                "waiting" => {
                    if s.waiting_for == "permission" {
                        let verb = b
                            .requests
                            .iter()
                            .find(|r| r.session_id == s.id)
                            .map(|r| r.verb.clone())
                            .unwrap_or_default();
                        format!("allow {verb}?").replace("  ", " ")
                    } else {
                        "answer it".into()
                    }
                }
                "working" if s.turn_started_at > 0 => age(s.turn_started_at, now),
                "failed" => s.error.replace('_', " "),
                _ => String::new(),
            };
            Row {
                cwd: s.cwd.clone(),
                name: if s.name.is_empty() {
                    "session".into()
                } else {
                    s.name.to_lowercase()
                },
                state,
                extra,
            }
        })
        .collect()
}

fn state_ink(state: &str) -> Ink {
    match state {
        "waiting" => Ink::Gold,
        "working" => Ink::Pine,
        "failed" => Ink::Love,
        _ => Ink::Muted,
    }
}

fn sessions<'a>(v: &V<'a>, free: bool, clearing: bool) -> El<'a> {
    let list = rows(v);
    let mut kids: Vec<El<'a>> = Vec::new();
    if list.is_empty() {
        kids.push(
            ln(free, Role::Code, "no claude code sessions are open")
                .ink(Ink::Subtle)
                .into(),
        );
    }
    let terminal = v.ctx.config.apps.terminal.clone();
    for r in list.iter().take(ROWS) {
        let text_ink = match r.state {
            "waiting" => Ink::Gold,
            "failed" => Ink::Love,
            "working" => Ink::Text,
            _ => Ink::Subtle,
        };
        let mut line = row![
            pixel::cells(1, usize::from(r.state != "done")).ink(state_ink(r.state)),
            ln(free, Role::Code, r.name.clone()).ink(Ink::Foam).width(100),
            ln(free, Role::Code, r.state).ink(text_ink),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if !r.extra.is_empty() {
            let sep = if r.state == "working" { " " } else { " · " };
            line = line.push(ln(free, Role::Code, format!("{sep}{}", r.extra)).ink(
                if r.state == "waiting" {
                    Ink::Gold
                } else if r.state == "failed" {
                    Ink::Love
                } else {
                    Ink::Subtle
                },
            ));
        }
        kids.push(
            mouse_area(line)
                .on_press(m(Msg::Terminal(terminal.clone(), r.cwd.clone())))
                .interaction(iced::mouse::Interaction::Pointer)
                .into(),
        );
    }
    if list.len() > ROWS {
        kids.push(
            ln(free, Role::Caption, format!("and {} more", list.len() - ROWS))
                .ink(Ink::Muted)
                .into(),
        );
    }
    // the first waiting session's request: answered from here, never by itself
    if let Some(r) = v.w.claude.bridge.as_deref().and_then(claude::waiting_request) {
        let (s, id) = (r.session_id.clone(), r.id.clone());
        let asked = v.w.claude.request_wait.asked;
        let mut ask: Vec<El<'a>> = vec![Space::new().height(4).into()];
        // the words under the buttons are the short form: what runs is all of this
        let whole = if r.detail.is_empty() {
            &r.subject
        } else {
            &r.detail
        };
        let (shown, more) = format::shown(whole, 400, CELLS);
        if !shown.is_empty() {
            ask.push(code_block(code_lines(shown)));
        }
        if more > 0 {
            ask.push(
                ln(
                    free,
                    Role::Caption,
                    format!(
                        "{}: answer in the terminal to see all of it",
                        format::more_lines(more)
                    ),
                )
                .ink(Ink::Gold)
                .width(Length::Fill)
                .wrap()
                .into(),
            );
        }
        ask.push(buttons(vec![
            InkButton::new("allow")
                .gold()
                .on_press(m(Msg::Answer(s.clone(), id.clone(), true)))
                .into(),
            InkButton::new("deny")
                .love()
                .on_press(m(Msg::Answer(s, id, false)))
                .into(),
            ln(
                free,
                Role::Caption,
                format!("{} · {} {}", r.name, r.verb, r.subject),
            )
            .ink(Ink::Muted)
            .into(),
        ]));
        kids.push(common::drawn(
            Column::with_children(ask).spacing(8),
            asked,
            m(Msg::RequestDrawn(asked)),
        ));
    }
    shell(
        free,
        clearing,
        ("claude ps", "claude: sessions"),
        if free { 360. } else { 400. },
        kids,
    )
}

// ── brief ───────────────────────────────────────────────────────────────────────────────────

fn stamp(ms: i64) -> String {
    super::time::Local::at(ms).hhmm(false)
}

fn brief<'a>(v: &V<'a>, free: bool, clearing: bool) -> El<'a> {
    let b = &v.w.claude.brief;
    let words = if b.run.running {
        "writing…".to_owned()
    } else if !b.run.error.is_empty() {
        b.run.error.clone()
    } else if b.written_at == 0 {
        "not written yet".into()
    } else if b.scheduled {
        format!("written {} · next at {}", stamp(b.written_at), stamp(b.next_at()))
    } else {
        format!("written {}", stamp(b.written_at))
    };
    let mut kids: Vec<El<'a>> = vec![
        ln(
            free,
            Role::Body,
            if b.text.is_empty() {
                "no brief yet".to_owned()
            } else {
                b.text.clone()
            },
        )
        .ink(if b.text.is_empty() { Ink::Subtle } else { Ink::Rose })
        .width(Length::Fill)
        .wrap()
        .into(),
        ln(free, Role::Caption, words)
            .ink(if b.run.error.is_empty() {
                Ink::Muted
            } else {
                Ink::Love
            })
            .width(Length::Fill)
            .truncate()
            .into(),
    ];
    if shows_sent(v, Which::Brief) {
        kids.push(comment_block(v.w.brief_lines()));
    }
    kids.push(buttons(vec![
        InkButton::new(if b.run.running {
            "writing…"
        } else if b.text.is_empty() {
            "write"
        } else {
            "write again"
        })
        .flat()
        .disabled(b.run.running)
        .on_press(m(Msg::Write(Source::Brief)))
        .into(),
        InkButton::new("hourly")
            .flat()
            .on(b.scheduled)
            .on_press(m(Msg::Scheduled(!b.scheduled)))
            .into(),
        sent_button(v, Which::Brief),
    ]));
    shell(
        free,
        clearing,
        ("claude: brief", "claude: brief"),
        if free { 400. } else { 420. },
        kids,
    )
}

// ── update notes ────────────────────────────────────────────────────────────────────────────

fn notes<'a>(v: &V<'a>, free: bool, clearing: bool) -> El<'a> {
    let c = &v.w.claude;
    let list = v.w.commits();
    let cakeos = matches!(&v.w.data.updates, Some(sources::Updates::CakeOs { .. }));
    let behind = cakeos && !list.is_empty();
    let sent = v.w.notes_lines();
    let mut kids: Vec<El<'a>> = Vec::new();
    if c.notes.answered() {
        for (tag, text) in claude::parse_notes(&c.notes.result) {
            kids.push(
                row![
                    ln(free, Role::Code, "*").ink(Ink::Gold),
                    ln(free, Role::Code, tag).ink(Ink::Gold).width(60),
                    ln(free, Role::Code, text).width(Length::Fill).wrap(),
                ]
                .spacing(8)
                .into(),
            );
        }
    } else if !c.notes.running {
        let words = if !cakeos {
            "no cakeos updater on this system".to_owned()
        } else if behind {
            format!(
                "{} commit{} waiting. Nothing explained yet.",
                list.len(),
                if list.len() == 1 { "" } else { "s" }
            )
        } else {
            "cakeos is up to date".into()
        };
        kids.push(
            ln(free, Role::Code, words)
                .ink(Ink::Subtle)
                .width(Length::Fill)
                .wrap()
                .into(),
        );
    }
    if c.notes.running || !c.notes.error.is_empty() {
        kids.push(
            ln(
                free,
                Role::Caption,
                if c.notes.running {
                    "reading the commits…".to_owned()
                } else {
                    c.notes.error.clone()
                },
            )
            .ink(if c.notes.error.is_empty() {
                Ink::Muted
            } else {
                Ink::Love
            })
            .into(),
        );
    }
    if shows_sent(v, Which::Notes) && !sent.is_empty() {
        kids.push(comment_block(sent));
    }
    if behind {
        let mut bs: Vec<El<'a>> = Vec::new();
        if c.notes.answered() {
            bs.push(
                InkButton::new(format!("update · {}", list.len()))
                    .gold()
                    .on_press(Message::OpenUpdater)
                    .into(),
            );
        }
        bs.push(
            {
                let b = InkButton::new(if c.notes.running {
                    "reading…"
                } else if c.notes.done {
                    "explain again"
                } else {
                    "explain"
                })
                .disabled(c.notes.running)
                .on_press(m(Msg::Write(Source::Notes)));
                if c.notes.answered() { b.flat() } else { b.gold() }
            }
            .into(),
        );
        bs.push(sent_button(v, Which::Notes));
        kids.push(buttons(bs));
    }
    shell(
        free,
        clearing,
        ("update-cakeos --explain", "update-cakeos: what changed"),
        if free { 380. } else { 420. },
        kids,
    )
}

// ── digest ──────────────────────────────────────────────────────────────────────────────────

fn digest<'a>(v: &V<'a>, free: bool, clearing: bool) -> El<'a> {
    let c = &v.w.claude;
    let missed = v.w.missed();
    let picks: Vec<_> = c
        .picks
        .iter()
        .filter_map(|(id, why)| Some((*missed.iter().find(|n| n.id == *id)?, why)))
        .collect();
    let picked = c.digest.answered();
    // what came in since the question was not looked at: it is neither picked nor cleared
    let fresh = missed.iter().any(|n| !c.digest_ids.contains(&n.id));
    let input = claude::digest_input(&missed);
    let mut title = vec![
        ln(
            free,
            Role::Caption,
            if missed.is_empty() {
                "nothing came in while you were away"
            } else {
                "while you were away"
            },
        )
        .ink(Ink::Subtle)
        .into(),
    ];
    if picked && !missed.is_empty() {
        title.push(
            ln(
                free,
                Role::Caption,
                format!(
                    " · {} matter{}",
                    picks.len(),
                    if picks.len() == 1 { "s" } else { "" }
                ),
            )
            .ink(Ink::Gold)
            .into(),
        );
    }
    let big: El = if free {
        display(missed.len().to_string(), 72.).shadow(2.).into()
    } else {
        ln(false, Role::Nav, missed.len().to_string()).into()
    };
    let mut kids: Vec<El<'a>> = vec![row![big, row(title)].spacing(16).align_y(Alignment::End).into()];
    for (note, why) in &picks {
        let name = if note.summary.is_empty() {
            note.app_name.clone()
        } else {
            note.summary.clone()
        };
        kids.push(
            row![
                ln(free, Role::Body, "»").ink(Ink::Gold),
                ln(
                    free,
                    Role::Body,
                    if why.is_empty() {
                        name
                    } else {
                        format!("{name} · {why}")
                    }
                )
                .width(Length::Fill)
                .truncate(),
            ]
            .spacing(8)
            .into(),
        );
    }
    if c.digest.running || !c.digest.error.is_empty() || (!missed.is_empty() && !c.digest.done) {
        kids.push(
            ln(
                free,
                Role::Caption,
                if c.digest.running {
                    "reading them…".to_owned()
                } else if !c.digest.error.is_empty() {
                    c.digest.error.clone()
                } else {
                    "pick what matters sends app, title and start of each".into()
                },
            )
            .ink(if c.digest.error.is_empty() {
                Ink::Muted
            } else {
                Ink::Love
            })
            .into(),
        );
    }
    if shows_sent(v, Which::Digest) && !missed.is_empty() {
        kids.push(comment_block(
            input.lines().map(str::to_owned).collect::<Vec<_>>(),
        ));
    }
    if !missed.is_empty() {
        let rest: Vec<u32> = missed
            .iter()
            .map(|n| n.id)
            .filter(|id| c.digest_ids.contains(id) && !c.picks.iter().any(|(p, _)| p == id))
            .collect();
        let mut bs: Vec<El<'a>> = Vec::new();
        if !picked || fresh {
            bs.push(
                InkButton::new(if c.digest.running {
                    "reading…"
                } else {
                    "pick what matters"
                })
                .gold()
                .disabled(c.digest.running)
                .on_press(m(Msg::Write(Source::Digest)))
                .into(),
            );
        }
        if picked && !rest.is_empty() {
            bs.push(
                InkButton::new(format!("clear the other {}", rest.len()))
                    .love()
                    .on_press(Message::ClearDigest(rest))
                    .into(),
            );
        }
        bs.push(sent_button(v, Which::Digest));
        kids.push(buttons(bs));
    }
    shell(
        free,
        clearing,
        ("notify: digest", "notify: digest"),
        if free { 400. } else { 420. },
        kids,
    )
}

// ── settings ────────────────────────────────────────────────────────────────────────────────

fn settings<'a>(v: &V<'a>, free: bool, clearing: bool) -> El<'a> {
    let c = &v.w.claude;
    let list = claude::settings_list(&c.flat);
    let name = crate::config::path()
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let prompt = mouse_area(tap(
        TextInput::new(&c.prompt)
            .placeholder("say it in plain words, then enter")
            .on_input(|s| m(Msg::Prompt(s)))
            .on_submit(m(Msg::Ask(list.join("\n"))))
            .id("widgets-claude-prompt")
            .show_focus(false),
        Message::Edit(Some(Field::Prompt)),
    ))
    .on_enter(Message::HoverField(true))
    .on_exit(Message::HoverField(false))
    .interaction(iced::mouse::Interaction::Text);
    let mut kids: Vec<El<'a>> = vec![
        row![ln(free, Role::Code, "?").ink(Ink::Gold), prompt]
            .spacing(8)
            .into(),
    ];
    if let Some(p) = &c.proposal {
        let old = c.flat.get(&p.key).map(ToString::to_string).unwrap_or_default();
        kids.push(ln(free, Role::Code, name).ink(Ink::Subtle).into());
        // all of both lines: this is what "apply" agrees to
        let line = |text: String, ink| {
            let text = format::wrap_lines(&text, CELLS).join("\n");
            ln(free, Role::Code, text).ink(ink).width(Length::Fill).wrap()
        };
        let change = Column::new()
            .spacing(4)
            .push(line(format!("- {} = {old}", p.key), Ink::Love))
            .push(line(format!("+ {} = {}", p.key, p.value), Ink::Foam));
        let asked = c.proposal_wait.asked;
        kids.push(common::drawn(change, asked, m(Msg::ProposalDrawn(asked))));
    } else if c.settings.running || !c.problem.is_empty() || !c.applied.is_empty() {
        kids.push(
            ln(
                free,
                Role::Caption,
                if c.settings.running {
                    "asking…".to_owned()
                } else if !c.problem.is_empty() {
                    c.problem.clone()
                } else {
                    c.applied.clone()
                },
            )
            .ink(if c.problem.is_empty() {
                Ink::Muted
            } else {
                Ink::Love
            })
            .width(Length::Fill)
            .truncate()
            .into(),
        );
    }
    if shows_sent(v, Which::Settings) {
        let mut lines = vec![
            format!("request: {}", c.prompt.trim()),
            format!("and {} settings, key = value", list.len()),
        ];
        lines.extend(list.iter().take(12).cloned());
        if list.len() > 12 {
            lines.push("…".into());
        }
        kids.push(comment_block(lines));
    }
    let mut bs: Vec<El<'a>> = Vec::new();
    if c.proposal.is_some() {
        bs.push(InkButton::new("apply").gold().on_press(m(Msg::Apply)).into());
        bs.push(InkButton::new("no").love().on_press(m(Msg::No)).into());
    } else {
        bs.push(
            InkButton::new(if c.settings.running { "asking…" } else { "ask" })
                .gold()
                .disabled(c.settings.running || c.prompt.trim().is_empty())
                .on_press(m(Msg::Ask(list.join("\n"))))
                .into(),
        );
    }
    bs.push(sent_button(v, Which::Settings));
    kids.push(buttons(bs));
    if c.proposal.is_some() {
        kids.push(
            ln(free, Role::Caption, "nothing changes until you press apply")
                .ink(Ink::Muted)
                .into(),
        );
    }
    shell(
        free,
        clearing,
        (
            "claude: ~/settings",
            &format!(
                "cat {}",
                crate::config::path()
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ),
        ),
        if free { 400. } else { 420. },
        kids,
    )
}

// ── clipboard ───────────────────────────────────────────────────────────────────────────────

fn clipboard<'a>(v: &V<'a>, free: bool, clearing: bool) -> El<'a> {
    let c = &v.w.claude;
    let (image, body) = c
        .clip_entry
        .as_ref()
        .map_or((false, String::new()), |e| (e.image, e.body.clone()));
    let has = !body.is_empty();
    let shown = if image {
        "[image]".to_owned()
    } else if has {
        body.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(120)
            .collect()
    } else {
        "clipboard is empty".into()
    };
    let mut kids: Vec<El<'a>> = vec![
        ln(free, Role::Code, shown)
            .ink(Ink::Foam)
            .width(Length::Fill)
            .truncate()
            .into(),
    ];
    if c.clip.answered() && !c.clip.result.is_empty() {
        kids.push(
            ln(free, Role::Body, c.clip.result.clone())
                .ink(Ink::Rose)
                .width(Length::Fill)
                .wrap()
                .into(),
        );
    }
    if c.clip.running || !c.clip.error.is_empty() || (!c.clip.answered() && has) || image {
        kids.push(
            ln(
                free,
                Role::Caption,
                if c.clip.running {
                    format!("{}…", c.clip_action)
                } else if !c.clip.error.is_empty() {
                    c.clip.error.clone()
                } else if image {
                    "an image: not sent".into()
                } else {
                    format!("sends this entry: {} characters", body.chars().count())
                },
            )
            .ink(if c.clip.error.is_empty() {
                Ink::Muted
            } else {
                Ink::Love
            })
            .into(),
        );
    }
    if shows_sent(v, Which::Clip) && has {
        let (lines, more) = format::shown_lines(&body, usize::MAX, 8, CELLS - 2);
        kids.push(comment_block(lines));
        if more > 0 {
            kids.push(
                ln(free, Role::Caption, format!("{} sent", format::more_lines(more)))
                    .ink(Ink::Muted)
                    .into(),
            );
        }
    }
    let actions: Vec<El<'a>> = CLIP_ACTIONS
        .iter()
        .map(|a| {
            let current = c.clip_action == *a && (c.clip.running || c.clip.done);
            let b = InkButton::new(*a)
                .disabled(!has)
                .on_press(m(Msg::ClipPick(a, body.clone())));
            if current { b.gold().into() } else { b.flat().into() }
        })
        .collect();
    kids.push(row(actions).spacing(4).into());
    if c.clip.answered() || c.clip.done || has {
        let mut bs: Vec<El<'a>> = Vec::new();
        if c.clip.answered() {
            bs.push(
                InkButton::new("copy")
                    .gold()
                    .on_press(Message::CopyText(c.clip.result.clone()))
                    .into(),
            );
        }
        if c.clip.done {
            bs.push(
                InkButton::new("dismiss")
                    .flat()
                    .on_press(m(Msg::ClipDismiss))
                    .into(),
            );
        }
        bs.push(sent_button(v, Which::Clip));
        kids.push(row(bs).spacing(4).into());
    }
    shell(
        free,
        clearing,
        ("wl-paste | claude explain", "hecate: ~/clipboard"),
        if free { 400. } else { 420. },
        kids,
    )
}
