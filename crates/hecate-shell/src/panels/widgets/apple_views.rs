//! The Apple widgets, free and in a window. As with the Claude ones, both forms draw the
//! same body.

use haiiro_iced::iced;
use haiiro_iced::pixel::{self, Glyph, pixel_art};
use haiiro_iced::text::seg;
use haiiro_iced::{FreeWidget, Ink, InkButton, Role, display, frame, rich_role};
use iced::widget::{Space, image, mouse_area, row};
use iced::{Alignment, Element, Length};

use super::apple::Msg;
use super::views::V;
use super::{Message, time};
use crate::services::apple::{airpods, cider};

type El<'a> = Element<'a, Message>;

fn ln(free: bool, role: Role, s: impl Into<String>) -> haiiro_iced::text::Line {
    if free {
        haiiro_iced::free(role, s)
    } else {
        haiiro_iced::text(role, s)
    }
}

fn m(msg: Msg) -> Message {
    Message::Apple(msg)
}

fn shell<'a>(
    free: bool,
    clearing: bool,
    labels: (String, String),
    width: f32,
    mark: Option<&str>,
    kids: Vec<El<'a>>,
) -> El<'a> {
    if free {
        let mut f = FreeWidget::new(labels.0).clearing(clearing).width(width);
        if let Some(mk) = mark {
            f = f.mark(mk);
        }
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
        "airpods" => airpods_view(v, free, clearing),
        "icloudDrive" => drive_view(v, free, clearing),
        "lyrics" => lyrics_view(v, free, clearing),
        "queue" => queue_view(v, free, clearing),
        "applePhotos" => photos_view(v, free, clearing),
        _ => return None,
    })
}

// ── icloud photos ───────────────────────────────────────────────────────────────────────────

fn photos_view<'a>(v: &V<'a>, free: bool, clearing: bool) -> El<'a> {
    let kids =
        v.w.photos
            .rows(v.ctx, free)
            .into_iter()
            .map(|e| e.map(Message::Photos))
            .collect();
    shell(
        free,
        clearing,
        ("wallpapers.toml".into(), "cat wallpapers.toml".into()),
        360.,
        None,
        kids,
    )
}

// ── airpods ─────────────────────────────────────────────────────────────────────────────────

const LOW_AT: i32 = 20;

const BUD: [&str; 16] = [
    "  #####    ",
    " #######hh ",
    "########hhh",
    "#..#####hhh",
    "########hh ",
    "#######++  ",
    " #####++   ",
    " ###+      ",
    " ###+      ",
    " ###+      ",
    " ###+      ",
    " ###+      ",
    " ###+      ",
    " ###+      ",
    " ###+      ",
    " mmm+      ",
];
const CASE: [&str; 13] = [
    "  ####################+  ",
    " ######################+ ",
    "########################+",
    "########################+",
    "+++++++++++++++++++++++++",
    "########################+",
    "########################+",
    "###########FF###########+",
    "########################+",
    "########################+",
    "########################+",
    " ######################+ ",
    "  +++++++++++++++++++++  ",
];
const MAX: [&str; 15] = [
    "      ############      ",
    "    ###++++++++++++###  ",
    "   ##+              +## ",
    "  ##+                +##",
    "  #+                  +#",
    " ##+                  +#",
    " #+                    +",
    "####                  ##",
    "#####                ###",
    "##..#                #..",
    "##..#                #..",
    "##..#                #..",
    "##..#                #..",
    "#####                ###",
    " ###+                +##",
];

fn buds<'a>(part: &str, cell: f32, dim: bool) -> El<'a> {
    let rows: Vec<&str> = match part {
        "case" => CASE.to_vec(),
        "max" => MAX.to_vec(),
        _ => BUD.to_vec(),
    };
    pixel_art(rows).cell(cell).dim(dim).mirror(part == "right").into()
}

fn percent(v: i32) -> String {
    if v >= 0 { format!("{v}%") } else { "--".into() }
}

fn model(name: &str) -> String {
    let lower = name.to_lowercase();
    if let Some(at) = lower.find("airpods") {
        let rest = lower[at + 7..].trim_start();
        let word: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '(')
            .collect();
        let word = word.trim_start_matches('(');
        if word == "pro" || word == "max" || word.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return word.to_owned();
        }
    }
    if lower.is_empty() { "airpods".into() } else { lower }
}

#[allow(clippy::too_many_arguments)]
fn part<'a>(
    free: bool,
    which: &str,
    value: i32,
    out: bool,
    ink: Ink,
    caption: String,
    raised: bool,
) -> El<'a> {
    let low = (0..=LOW_AT).contains(&value) && !out;
    let art_ink = if out {
        Ink::Muted
    } else if low {
        Ink::Love
    } else if which == "case" {
        Ink::Gold
    } else {
        Ink::Text
    };
    let top = if which == "case" {
        20.
    } else if raised {
        12.
    } else {
        0.
    };
    let art = iced::widget::column![Space::new().height(top), buds(which, 6., out)];
    iced::widget::column![
        iced::widget::container(art).height(108),
        ln(
            free,
            Role::Nav,
            if out { "out".to_owned() } else { percent(value) }
        )
        .ink(art_ink),
        pixel::cells(
            10,
            if value < 0 {
                0
            } else {
                (value as f32 / 10.).round() as usize
            }
        )
        .ink(if out {
            Ink::Text
        } else if low {
            Ink::Love
        } else if which == "case" {
            Ink::Gold
        } else {
            ink
        }),
        ln(free, Role::Caption, caption).ink(Ink::Subtle),
    ]
    .spacing(6)
    .align_x(Alignment::Center)
    .into()
}

fn airpods_view<'a>(v: &V<'a>, free: bool, clearing: bool) -> El<'a> {
    let d = v.w.apple.airpods.clone().unwrap_or_default();
    let (left_out, right_out) = (d.left_state == "out", d.right_state == "out");
    let pause = v.ctx.config.apple.airpods.pause_on_remove;
    let mut kids: Vec<El<'a>> = Vec::new();
    if d.connected && !d.is_headset() {
        let cap = |side: &str, out: bool, level: i32| {
            if out && level >= 0 {
                format!("{side} · {level}%")
            } else {
                side.to_owned()
            }
        };
        let mut r = row![part(
            free,
            "left",
            d.left,
            left_out,
            Ink::Foam,
            cap("left", left_out, d.left),
            right_out
        )]
        .spacing(36);
        if !(left_out || right_out) {
            r = r.push(part(
                free,
                "case",
                d.case_level,
                false,
                Ink::Gold,
                "case".into(),
                false,
            ));
        }
        r = r.push(part(
            free,
            "right",
            d.right,
            right_out,
            Ink::Foam,
            cap("right", right_out, d.right),
            left_out,
        ));
        kids.push(r.into());
    } else if d.connected {
        let low = d.headset >= 0 && d.headset <= LOW_AT;
        let big: El<'a> = if free {
            display(percent(d.headset), 48.).shadow(2.).into()
        } else {
            ln(false, Role::Nav, percent(d.headset)).into()
        };
        kids.push(
            row![
                buds("max", 5., false),
                iced::widget::column![
                    big,
                    pixel::cells(
                        10,
                        if d.headset < 0 {
                            0
                        } else {
                            (d.headset as f32 / 10.).round() as usize
                        }
                    )
                    .ink(if low { Ink::Love } else { Ink::Foam }),
                ]
                .spacing(6)
            ]
            .spacing(24)
            .into(),
        );
    }
    let low_bud = d.connected
        && !d.is_headset()
        && ((d.left >= 0 && d.left <= LOW_AT && !left_out)
            || (d.right >= 0 && d.right <= LOW_AT && !right_out));
    if low_bud {
        let side = if d.left >= 0 && d.left <= LOW_AT {
            "left"
        } else {
            "right"
        };
        kids.push(
            ln(free, Role::Caption, format!("{side} bud low"))
                .ink(Ink::Love)
                .into(),
        );
    }
    if d.connected || d.external {
        let chips: Vec<El<'a>> = airpods::MODES
            .iter()
            .map(|(id, label, _)| {
                let on = d.noise_mode == *id;
                let t = ln(free && !on, Role::Code, *label).ink(if on { Ink::Text } else { Ink::Muted });
                let cell = iced::widget::container(t).padding([2, 8]);
                let cell: El<'a> = if on {
                    haiiro_iced::deco(cell)
                        .under(|r, b| haiiro_iced::draw::rect(r, b, Ink::Pine))
                        .into()
                } else {
                    cell.into()
                };
                mouse_area(cell)
                    .on_press(m(Msg::Noise((*id).to_owned())))
                    .interaction(iced::mouse::Interaction::Pointer)
                    .into()
            })
            .collect();
        kids.push(row(chips).spacing(8).into());
    }
    if d.connected && !left_out && !right_out {
        kids.push(
            ln(
                free,
                Role::Caption,
                format!(
                    "{} · the bar shows the lower bud",
                    if pause {
                        "take one out to pause"
                    } else {
                        "taking one out keeps playing"
                    }
                ),
            )
            .ink(Ink::Subtle)
            .into(),
        );
    }
    if d.connected && (left_out || right_out) && pause {
        kids.push(
            ln(free, Role::Body, "The music waits until it is back in.")
                .ink(Ink::Rose)
                .width(Length::Fill)
                .wrap()
                .into(),
        );
    }
    if !d.connected {
        kids.push(
            row![
                buds("left", 4., true),
                buds("case", 4., true),
                buds("right", 4., true),
            ]
            .spacing(12)
            .align_y(Alignment::End)
            .into(),
        );
        let wanted = v.ctx.config.apple.airpods.enable;
        let words = if !d.installed {
            "librepods is not installed · cakeos.hardware airpods"
        } else if d.external {
            "librepods is running on its own, so the battery can't be read"
        } else if !wanted {
            "airpods are off in settings"
        } else {
            "not connected · open the case near this computer"
        };
        kids.push(
            ln(free, Role::Code, words)
                .ink(Ink::Muted)
                .width(Length::Fill)
                .wrap()
                .into(),
        );
    }
    if d.external || d.running {
        let mut bs: Vec<El<'a>> = Vec::new();
        if d.external {
            bs.push(
                InkButton::new("show battery")
                    .gold()
                    .on_press(m(Msg::TakeOver))
                    .into(),
            );
        }
        bs.push(
            InkButton::new("librepods")
                .love()
                .on_press(m(Msg::OpenPods))
                .into(),
        );
        kids.push(row(bs).spacing(8).into());
    }
    let label = if d.connected {
        format!("airpods: {}", model(&d.name))
    } else {
        "airpods".to_owned()
    };
    shell(
        free,
        clearing,
        (label.clone(), label),
        if free { 420. } else { 360. },
        None,
        kids,
    )
}

// ── icloud drive ────────────────────────────────────────────────────────────────────────────

const ROWS: usize = 5;

fn gb(bytes: u64) -> u64 {
    (bytes as f64 / 1e9).round() as u64
}

fn tilde(path: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    match path.strip_prefix(&home) {
        Some(rest) if !home.is_empty() => format!("~{rest}"),
        _ => path.to_owned(),
    }
}

fn drive_view<'a>(v: &V<'a>, free: bool, clearing: bool) -> El<'a> {
    let d = v.w.apple.drive.clone().unwrap_or_default();
    let apple_id = v.ctx.config.apple.apple_id.clone();
    let shown = tilde(&d.mount_point);
    let mut kids: Vec<El<'a>> = Vec::new();
    if d.mounted {
        kids.push(ln(free, Role::Code, shown.clone()).ink(Ink::Foam).into());
        let last = d.entries.len();
        for (i, e) in d.entries.iter().take(ROWS).enumerate() {
            let branch = if i + 1 == last.min(ROWS) && last <= ROWS {
                "└─"
            } else {
                "├─"
            };
            let mut r = row![
                ln(free, Role::Code, branch).ink(Ink::Subtle),
                ln(free, Role::Code, e.name.clone())
                    .ink(if e.dir { Ink::Text } else { Ink::Love })
                    .truncate(),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if e.syncing > 0 {
                r = r
                    .push(ln(free, Role::Code, format!("{} syncing", e.syncing)).ink(Ink::Muted))
                    .push(pixel::cells(3, 0).lit(v.w.apple.step).ink(Ink::Foam));
            }
            kids.push(r.into());
        }
        if d.entries.len() > ROWS {
            kids.push(
                ln(free, Role::Code, format!("└─ + {} more", d.entries.len() - ROWS))
                    .ink(Ink::Subtle)
                    .into(),
            );
        }
        if let Some((used, total)) = d.quota {
            kids.push(Space::new().height(4).into());
            kids.push(
                pixel::cells(20, ((used as f64 / total as f64) * 20.).round() as usize)
                    .ink(Ink::Foam)
                    .into(),
            );
            kids.push(
                ln(free, Role::Caption, format!("{} of {} GB", gb(used), gb(total)))
                    .ink(Ink::Muted)
                    .into(),
            );
        }
    } else {
        let words = match d.status.as_str() {
            "missing" => "rclone is not installed".to_owned(),
            "mounting" => "mounting…".into(),
            "signIn" => "sign in to iCloud again".into(),
            "error" => {
                if d.message.is_empty() {
                    "the mount stopped".into()
                } else {
                    d.message.clone()
                }
            }
            _ if !d.configured => {
                if apple_id.is_empty() {
                    "not set up".into()
                } else {
                    format!("not set up for {apple_id}")
                }
            }
            _ => "not mounted".into(),
        };
        let mut r = row![
            ln(free, Role::Code, words)
                .ink(if d.status == "error" {
                    Ink::Love
                } else {
                    Ink::Muted
                })
                .width(Length::Fill)
                .wrap()
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if d.installed && (!d.configured || d.status == "signIn") {
            r = r.push(InkButton::new("sign in").gold().on_press(m(Msg::DriveSignIn)));
        }
        if d.installed && d.configured && d.status != "signIn" && d.status != "mounting" {
            r = r.push(InkButton::new("mount").love().on_press(m(Msg::DriveMount)));
        }
        kids.push(r.into());
    }
    kids.push(
        ln(
            free,
            Role::Caption,
            format!(
                "rclone {} · not available with Advanced Data Protection",
                if d.mounted { "mounted at login" } else { "mount" }
            ),
        )
        .ink(Ink::Muted)
        .width(Length::Fill)
        .wrap()
        .into(),
    );
    let body: El<'a> = iced::widget::column(kids).spacing(6).into();
    let body: El<'a> = if d.mounted {
        mouse_area(body)
            .on_press(m(Msg::DriveOpen))
            .interaction(iced::mouse::Interaction::Pointer)
            .into()
    } else {
        body
    };
    let art: El<'a> = pixel::glyph_in::<Message>(Glyph::Cloud, 4., Ink::Text.color());
    if free {
        FreeWidget::new(format!("ls {shown}"))
            .clearing(clearing)
            .width(360)
            .art(art)
            .push(body)
            .into()
    } else {
        frame(format!("ls: {shown}"))
            .widget()
            .width(360)
            .push(body)
            .into()
    }
}

// ── lyrics ──────────────────────────────────────────────────────────────────────────────────

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.) as i64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// How much of the line has been sung, 0 to 1.
fn sung(c: &cider::State, idx: i32, now: f64) -> f64 {
    let Some(line) = usize::try_from(idx).ok().and_then(|i| c.lines.get(i)) else {
        return 0.;
    };
    let end = c.lines.get(idx as usize + 1).map_or(f64::INFINITY, |n| n.time);
    let span = end - line.time;
    if span > 0. && span.is_finite() {
        ((now - line.time) / span).clamp(0., 1.)
    } else {
        0.
    }
}

fn lyric<'a>(text: &str, sung: f64, role: Role) -> El<'a> {
    let words: Vec<&str> = text.split(' ').collect();
    let n = (sung * words.len() as f64).round() as usize;
    let (a, b) = (
        words[..n.min(words.len())].join(" "),
        words[n.min(words.len())..].join(" "),
    );
    let mut segs = Vec::new();
    if !a.is_empty() {
        segs.push(seg(
            if b.is_empty() { a.clone() } else { format!("{a} ") },
            Ink::Text,
        ));
    }
    if !b.is_empty() {
        segs.push(seg(b, Ink::Subtle));
    }
    rich_role(role, segs)
}

fn lyrics_view<'a>(v: &V<'a>, free: bool, clearing: bool) -> El<'a> {
    let c = v.w.apple.cider.clone().unwrap_or_default();
    if v.w.apple.gone {
        return Space::new().into();
    }
    let player_cider = v.player().is_some_and(|p| {
        format!("{} {} {}", p.identity, p.desktop_entry, p.bus_name)
            .to_lowercase()
            .contains("cider")
    });
    let problem = !c.open || c.status == "off" || c.status == "token";
    let active = !problem && player_cider;
    let has = !c.lines.is_empty();
    let synced = active && c.lyrics_status == "ok" && has;
    let plain = active && c.lyrics_status == "unsynced" && has;
    let loading = active && (c.lyrics_status == "loading" || c.lyrics_status.is_empty());
    let none = !synced && !plain && !loading;
    let now = c.current_position(time::now_ms());
    let idx = c.line_index(now);
    let upcoming = c.lines.get((idx + 1).max(0) as usize);
    let line = usize::try_from(idx).ok().and_then(|i| c.lines.get(i));
    // a long gap between two lines (or before the first) is an instrumental
    let gap = 6.;
    let instrumental = synced
        && if idx < 0 {
            c.lines.first().is_some_and(|l| l.time > gap)
        } else {
            line.zip(upcoming)
                .is_some_and(|(l, u)| u.time - l.time > gap + 4. && now > l.time + 4.)
        };
    let until_voice = if synced {
        upcoming.map_or(0., |u| u.time) - now
    } else {
        0.
    };
    let mut kids: Vec<El<'a>> = Vec::new();
    if (synced || plain)
        && let Some(t) = &c.track
    {
        kids.push(
            ln(free, Role::Code, format!("{} · {}", t.artist, t.name))
                .ink(Ink::Subtle)
                .into(),
        );
    }
    if synced && !instrumental {
        kids.push(Space::new().height(8).into());
        kids.push(
            ln(
                free,
                Role::Code,
                if idx > 0 {
                    c.line_at(idx - 1).to_owned()
                } else {
                    String::new()
                },
            )
            .width(Length::Fill)
            .truncate()
            .into(),
        );
        let mut r = row![].spacing(12);
        if let Some(l) = line {
            r = r.push(ln(free, Role::Nav, "»").ink(Ink::Rose)).push(lyric(
                &l.text,
                sung(&c, idx, now),
                Role::Nav,
            ));
        }
        kids.push(r.into());
        kids.push(
            ln(free, Role::Code, c.line_at(idx.max(0) + 1).to_owned())
                .width(Length::Fill)
                .truncate()
                .into(),
        );
        kids.push(
            ln(free, Role::Code, c.line_at(idx.max(0) + 2).to_owned())
                .ink(Ink::Muted)
                .width(Length::Fill)
                .truncate()
                .into(),
        );
    }
    if instrumental {
        kids.push(Space::new().height(8).into());
        if let Some(l) = line {
            kids.push(
                ln(free, Role::Code, l.text.clone())
                    .width(Length::Fill)
                    .truncate()
                    .into(),
            );
        }
        kids.push(
            pixel::cells(3, 0)
                .lit(v.w.apple.step)
                .ink(Ink::Rose)
                .large()
                .into(),
        );
        kids.push(
            ln(
                free,
                Role::Caption,
                format!("instrumental · {}", clock(until_voice)),
            )
            .ink(Ink::Subtle)
            .into(),
        );
        kids.push(
            row![
                ln(free, Role::Code, "next:").ink(Ink::Subtle),
                ln(
                    free,
                    Role::Code,
                    if idx < 0 {
                        c.line_at(0).to_owned()
                    } else {
                        upcoming.map(|u| u.text.clone()).unwrap_or_default()
                    }
                )
                .width(Length::Fill)
                .truncate(),
            ]
            .spacing(8)
            .into(),
        );
    }
    if plain {
        let total = c.lines.len();
        let share = c
            .track
            .as_ref()
            .filter(|t| t.duration_ms > 0)
            .map_or(0., |t| (now * 1000. / t.duration_ms as f64).min(1.));
        let first = (share * total.saturating_sub(3) as f64).floor() as usize;
        kids.push(haiiro_iced::shell::ruled(
            c.lines.iter().skip(first).take(4).map(|l| l.text.clone()),
        ));
    }
    if synced && !instrumental {
        let progress = c
            .track
            .as_ref()
            .filter(|t| t.duration_ms > 0)
            .map_or(0., |t| (now * 1000. / t.duration_ms as f64).min(1.));
        kids.push(pixel::playline(progress as f32));
    }
    if (synced || plain) && !instrumental && c.reachable && c.track.is_some() {
        let mut r = row![].spacing(8).align_y(Alignment::Center);
        if synced {
            let inlib = c.track.as_ref().is_some_and(|t| t.in_library);
            let b = InkButton::new(if inlib {
                "♥ in library"
            } else {
                "♥ add to library"
            })
            .disabled(inlib);
            r = r.push(if inlib {
                b.love()
            } else {
                b.gold().on_press(m(Msg::AddToLibrary))
            });
        }
        let dur = c.track.as_ref().map_or(0., |t| t.duration_ms as f64 / 1000.);
        r = r.push(
            ln(
                free,
                Role::Caption,
                if synced {
                    format!("synced · via cider · {} / {}", clock(now), clock(dur))
                } else {
                    "not synced · scrolls with the song".into()
                },
            )
            .ink(Ink::Subtle),
        );
        kids.push(r.into());
    }
    if problem || loading || none {
        let words = if !c.open {
            "open cider for lyrics"
        } else if c.status == "off" {
            "turn on cider's rpc server: settings › connectivity"
        } else if c.status == "token" {
            "cider wants a token: apple.cider.token, or the keyring"
        } else if !player_cider {
            "no lyrics here · they come from cider"
        } else if loading {
            "…"
        } else {
            "no lyrics for this one"
        };
        kids.push(
            ln(free, Role::Code, words)
                .ink(Ink::Muted)
                .width(Length::Fill)
                .wrap()
                .into(),
        );
    }
    if none && !problem {
        kids.push(
            ln(
                free,
                Role::Caption,
                "the widget hides itself after a song without them",
            )
            .ink(Ink::Subtle)
            .into(),
        );
    }
    let name = v
        .player()
        .map_or("media".to_owned(), |p| p.identity.to_lowercase());
    shell(
        free,
        clearing,
        (format!("{name}: lyrics"), "media: lyrics".into()),
        if free { 560. } else { 360. },
        Some("♪"),
        kids,
    )
}

// ── up next ─────────────────────────────────────────────────────────────────────────────────

const QUEUE_ROWS: usize = 3;

fn duration(ms: i64) -> String {
    let minutes = (ms as f64 / 60_000.).round() as i64;
    if minutes / 60 > 0 {
        format!("{}h {}m", minutes / 60, minutes % 60)
    } else {
        format!("{minutes}m")
    }
}

fn queue_view<'a>(v: &V<'a>, free: bool, clearing: bool) -> El<'a> {
    let c = v.w.apple.cider.clone().unwrap_or_default();
    let rows = &c.up_next;
    let current = if c.open { c.track.clone() } else { None };
    let player_cider = v.player().is_some_and(|p| {
        format!("{} {} {}", p.identity, p.desktop_entry, p.bus_name)
            .to_lowercase()
            .contains("cider")
    });
    let cover: El<'a> = if player_cider {
        super::views::cover(v, 48.)
    } else {
        haiiro_iced::checker(Ink::Muted, Ink::Base)
            .size(48., 48.)
            .big()
            .into()
    };
    let mut kids: Vec<El<'a>> = Vec::new();
    if let Some(t) = &current {
        kids.push(
            row![
                ln(free, Role::Code, "»").ink(Ink::Rose),
                cover,
                iced::widget::column![
                    ln(free, Role::Nav, t.name.clone()).width(Length::Fill).truncate(),
                    ln(free, Role::Code, t.artist.clone())
                        .ink(Ink::Foam)
                        .width(Length::Fill)
                        .truncate(),
                ]
                .spacing(2),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into(),
        );
    }
    for (i, item) in rows.iter().take(QUEUE_ROWS).enumerate() {
        let mut segs = vec![seg(item.name.clone(), Ink::Text)];
        if !item.artist.is_empty() {
            segs.push(seg(format!(" {}", item.artist), Ink::Foam));
        }
        kids.push(
            row![
                ln(free, Role::Code, (i + 1).to_string())
                    .ink(Ink::Subtle)
                    .width(14),
                image_free::<Message>(24.),
                rich_role(Role::Code, segs),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into(),
        );
    }
    let hidden = rows.len().saturating_sub(QUEUE_ROWS);
    if hidden > 0 {
        let ms: i64 = rows.iter().skip(QUEUE_ROWS).map(|r| r.duration_ms).sum();
        kids.push(
            ln(
                free,
                Role::Caption,
                format!(
                    "+ {hidden} more{}",
                    if ms > 0 {
                        format!(" · {}", duration(ms))
                    } else {
                        String::new()
                    }
                ),
            )
            .ink(Ink::Subtle)
            .into(),
        );
    }
    if rows.is_empty() && current.is_none() {
        kids.push(
            ln(
                free,
                Role::Code,
                if !c.open {
                    "open cider to see its queue"
                } else {
                    "nothing up next"
                },
            )
            .ink(Ink::Muted)
            .width(Length::Fill)
            .wrap()
            .into(),
        );
    }
    if !rows.is_empty() || current.is_some() {
        kids.push(
            row![
                InkButton::new("shuffle")
                    .disabled(!c.open)
                    .on_press(m(Msg::ToggleShuffle))
                    .on(c.shuffle)
            ]
            .spacing(8)
            .into(),
        );
    }
    shell(
        free,
        clearing,
        ("cider: up next".into(), "cider: up next".into()),
        360.,
        Some("♪"),
        kids,
    )
}

/// A queue row's picture: the checker (Cider's art is not fetched for rows).
fn image_free<'a, M: 'a>(side: f32) -> Element<'a, M> {
    haiiro_iced::checker(Ink::Muted, Ink::Base)
        .size(side, side)
        .into()
}

#[allow(dead_code)]
fn _keep(_: image::Handle) {}
