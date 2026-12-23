//! The launcher's look: the Launcher board's window (`hecate: ~/launch`, the prompt, the
//! groups) and `man launch` under it.

use haiiro_iced::iced;
use haiiro_iced::text::{Seg, seg};
use haiiro_iced::tokens::{BAR_HEIGHT, CH, LINE};
use haiiro_iced::{Frame, Ink, Pixelate, Role, TextInput, draw, hint, hr, keycap, press};
use iced::widget::{Column, Row, Space, column, container, mouse_area, rich_text, row, span, stack};
use iced::{Alignment, Element, Length, Padding};

use super::matching::{self, Mode, PREFIXES};
use super::sources::{self, Group};
use super::{FIELD, GRID_COLUMNS, LIST, Launcher, Message};
use crate::core::panel::Ctx;
use crate::core::surfaces::SurfaceKey;
use crate::panels::common;

/// The windows' width.
const WIDTH: f32 = 720.;
/// Where the launcher sits, from the output's top.
const TOP: f32 = 160.;
/// The screen's edge to the windows, and the bar to them, where larger text leaves no more.
const EDGE: f32 = 12.;
/// A screen lower than this has no room for [`TOP`].
const LOW: f32 = 700.;
/// Space between the launcher and `man launch`.
const STACK_GAP: f32 = 40.;
/// What `man launch` takes: four lines of prefixes in a frame.
const HELP_HEIGHT: f32 = 130.;
const GROUP_GAP: f32 = 10.;
const ROW: f32 = 28.;
const IMAGE_ROW: f32 = 100.;
/// How far an app's own actions stand in from the app.
const NESTED: f32 = 16.;
const GRID_GAP: f32 = 4.;

/// `hecate: ~/launch` and the prompt's path and command, by mode.
fn look(mode: Mode) -> (&'static str, &'static str, &'static str) {
    match mode {
        Mode::Search => ("hecate: ~/launch", "~", ""),
        Mode::Run => ("hecate: ~/run", "~", "sh -c"),
        Mode::Calc => ("hecate: ~/calc", "~", "qalc"),
        Mode::Clipboard => ("hecate: ~/clipboard", "~/clipboard", "grep"),
        Mode::Emoji => ("hecate: ~/emoji", "~/emoji", "grep"),
        Mode::Translate => ("hecate: ~/translate", "~", "trans"),
        Mode::Files => ("hecate: ~/files", "~", "find"),
        Mode::Claude => ("claude: ~/ask", "~", "claude"),
    }
}

fn heading_shown(mode: Mode, group: &Group, groups: usize) -> bool {
    mode == Mode::Search || group.grid || groups > 1
}

/// A grid cell in a window `width` wide: inside the frame's padding, in [`GRID_COLUMNS`].
fn cell(width: f32) -> f32 {
    ((width - 40. - (GRID_COLUMNS - 1) as f32 * GRID_GAP) / GRID_COLUMNS as f32).floor()
}

fn cell_height(group: &Group) -> f32 {
    let size = if group.name == "symbols" { 16. } else { 24. };
    haiiro_iced::tokens::line_box(size) + 12.
}

fn row_height(r: &sources::Row) -> f32 {
    if r.image.is_some() { IMAGE_ROW } else { ROW }
}

/// Where row `index` is inside the list, and how tall it is; `None` past the end.
pub fn row_box(l: &Launcher, groups: &[Group], index: usize) -> Option<(f32, f32)> {
    let mode = matching::parse(&l.query).mode;
    let mut y = 0.;
    let mut flat = 0;
    for (gi, g) in groups.iter().enumerate() {
        if gi > 0 {
            y += GROUP_GAP;
        }
        if heading_shown(mode, g, groups.len()) {
            y += Role::Label.line_box() + GROUP_GAP;
        }
        if g.grid {
            let h = cell_height(g);
            for (i, _) in g.rows.iter().enumerate() {
                let line = (i / GRID_COLUMNS) as f32;
                if flat == index {
                    return Some((y + line * (h + GRID_GAP), h));
                }
                flat += 1;
            }
            let lines = g.rows.len().div_ceil(GRID_COLUMNS) as f32;
            y += lines * h + (lines - 1.).max(0.) * GRID_GAP;
        } else {
            for r in &g.rows {
                let h = row_height(r);
                if flat == index {
                    return Some((y, h));
                }
                y += h;
                flat += 1;
            }
        }
    }
    None
}

fn content_height(l: &Launcher, groups: &[Group]) -> f32 {
    let n: usize = groups.iter().map(|g| g.rows.len()).sum();
    if n == 0 {
        return 0.;
    }
    let (y, h) = row_box(l, groups, n - 1).unwrap_or((0., 0.));
    // the last group's grid ends with its last line
    y + h
}

pub fn view<'a>(l: &'a Launcher, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
    let mode = l.mode();
    let reduced = common::reduced_motion(ctx);
    let (screen_w, height) = surface
        .output
        .as_ref()
        .and_then(|o| ctx.compositor.outputs.get(o))
        .and_then(|o| o.logical.as_ref())
        .map_or((1920., 1080.), |g| {
            use haiiro_iced::access::px;
            (px(g.width as f32), px(g.height as f32))
        });
    let width = WIDTH.min(screen_w - 2. * EDGE);
    // larger text on a small screen: nearer the bar, so what is under it stays on screen
    let top = if haiiro_iced::access::scale() > 1. && height < LOW {
        BAR_HEIGHT + EDGE
    } else {
        TOP
    };
    let help_shown = l.open && mode == Mode::Search;
    let list_max =
        (height - top - 80. - if help_shown { HELP_HEIGHT + STACK_GAP } else { 0. } - 200.).max(160.);

    let launcher = Pixelate::new(window(l, list_max, width), l.open)
        .reduced_motion(reduced)
        .on_closed(Message::Closed);
    let help = Pixelate::new(help_window(l, width), help_shown)
        .index(1)
        .reduced_motion(reduced);

    let veil = column![
        Space::new().height(BAR_HEIGHT),
        common::veil(false, l.open.then_some(Message::Close)),
    ];
    let windows = container(column![launcher, help].spacing(STACK_GAP))
        .padding(Padding { top, ..Padding::ZERO })
        .width(Length::Fill)
        .align_x(Alignment::Center);
    stack![veil, windows].into()
}

fn prompt<'a>(l: &'a Launcher) -> Element<'a, Message> {
    let (_, path, command) = look(l.mode());
    let mut segs: Vec<Seg> = vec![seg("@ ", Ink::Love)];
    if !path.is_empty() {
        segs.push(seg(format!("{path} "), Ink::Foam));
    }
    segs.push(seg("» ", Ink::Rose));
    if !command.is_empty() {
        segs.push(seg(format!("{command} "), Ink::Gold));
    }
    row![
        haiiro_iced::rich_role(Role::Nav, segs),
        TextInput::new(l.text())
            .id(FIELD)
            .big()
            .share_arrows(l.inputs.unfolded.is_some())
            .on_input(Message::Input),
    ]
    .align_y(Alignment::Center)
    .into()
}

fn hints<'a>(l: &Launcher, current: Option<&sources::Row>) -> Vec<Element<'a, Message>> {
    let pairs: Vec<(String, String)> = match l.mode() {
        Mode::Clipboard => vec![
            ("enter".into(), "paste".into()),
            ("1-9".into(), "pick".into()),
            ("ctrl p".into(), "pin".into()),
            ("del".into(), "forget".into()),
            ("esc".into(), "close".into()),
        ],
        Mode::Emoji => vec![
            ("←↑↓→".into(), "move".into()),
            ("enter".into(), "type it".into()),
            ("shift enter".into(), "copy".into()),
        ],
        Mode::Search => {
            let mut v = vec![("↑↓".into(), "move".into())];
            match current {
                Some(r) if r.nested => {
                    v.push(("enter".into(), r.hint.into()));
                    v.push(("←".into(), "back to the app".into()));
                }
                _ => {
                    v.push(("enter".into(), "open".into()));
                    if current.is_some_and(|r| r.actions > 0) {
                        v.push(("→".into(), "its actions".into()));
                    }
                    v.push(("tab".into(), "next group".into()));
                }
            }
            v.push(("esc".into(), "close".into()));
            v
        }
        _ => {
            let mut v = vec![];
            if let Some(r) = current.filter(|r| !r.placeholder) {
                v.push(("enter".into(), r.hint.into()));
            }
            let prefix = matching::parse(&l.query).prefix.trim().to_owned();
            v.push(("backspace".into(), format!("leave {prefix}")));
            v.push(("esc".into(), "close".into()));
            v
        }
    };
    pairs.into_iter().map(|(k, d)| hint(k, d)).collect()
}

fn empty_words(l: &Launcher) -> &'static str {
    let typed = !l.text().trim().is_empty();
    match l.mode() {
        Mode::Clipboard if typed => "nothing copied matches",
        Mode::Clipboard => "nothing copied yet",
        Mode::Emoji if typed => "no emoji or symbol matches",
        Mode::Files if typed => {
            if l.inputs.files.as_ref().is_some_and(|(n, _)| n == l.text().trim()) {
                "no files under ~ match"
            } else {
                "searching ~…"
            }
        }
        Mode::Files => "type part of a file name",
        Mode::Run if !typed => "type a command",
        Mode::Calc if !typed => "type a sum: 2^10, 10 kg to lb, 30 eur in huf",
        Mode::Translate if !typed => "type text to translate",
        _ => "",
    }
}

fn window<'a>(l: &'a Launcher, list_max: f32, width: f32) -> Element<'a, Message> {
    let mode = l.mode();
    let groups = l.groups();
    let flat = sources::flatten(&groups);
    let current = flat.get(l.selected).map(|(_, r)| (*r).clone());
    let (label, _, _) = look(mode);

    let mut frame = Frame::new().label(label).width(width).gap(10.).push(prompt(l));
    if !flat.is_empty() || mode != Mode::Search || !l.text().is_empty() {
        frame = frame.push(hr());
    }
    if !flat.is_empty() {
        let total = content_height(l, &groups);
        let list = haiiro_iced::list::scroll(groups_view(l, &groups, width))
            .id(iced::widget::Id::new(LIST))
            .height(total.min(list_max))
            .on_scroll(|v| Message::Scrolled(v.absolute_offset().y, v.bounds().height));
        frame = frame.push(list);
    }
    if mode == Mode::Emoji
        && let Some(r) = &current
    {
        frame = frame.push(haiiro_iced::caption(r.meta.clone()).ink(Ink::Muted));
    }
    let empty = empty_words(l);
    if flat.is_empty() && !empty.is_empty() {
        frame = frame.push(haiiro_iced::caption(empty).ink(Ink::InkMuted));
    }
    if mode == Mode::Claude && !l.inputs.claude_ready {
        frame = frame.push(
            haiiro_iced::caption("the ask panel arrives with the Claude tools. nothing is sent anywhere.")
                .ink(Ink::InkMuted)
                .wrap()
                .width(Length::Fill),
        );
    }
    for h in hints(l, current.as_ref()) {
        frame = frame.foot(h);
    }
    frame.into()
}

fn groups_view<'a>(l: &'a Launcher, groups: &[Group], width: f32) -> Element<'a, Message> {
    let mode = l.mode();
    let flat = sources::flatten(groups);
    let mut start = 0;
    let mut col = Column::new().spacing(GROUP_GAP).width(Length::Fill);
    for g in groups {
        let mut group = Column::new().spacing(GROUP_GAP).width(Length::Fill);
        if heading_shown(mode, g, groups.len()) {
            group = group.push(haiiro_iced::label(g.name.clone()));
        }
        if g.grid {
            group = group.push(grid(l, g, start, width));
        } else {
            let rows = g.rows.iter().enumerate().map(|(i, r)| {
                let index = start + i;
                let number = if mode == Mode::Clipboard {
                    Some(Launcher::clip_number(&flat, index))
                } else {
                    None
                };
                launcher_row(r, index, l.selected == index, number)
            });
            group = group.push(Column::with_children(rows).width(Length::Fill));
        }
        start += g.rows.len();
        col = col.push(group);
    }
    col.into()
}

/// The row's text with the part that matched in foam.
fn match_segs(text: &str, matched: &str, ink: Ink) -> Vec<Seg> {
    if !matched.is_empty() {
        let lower = text.to_lowercase();
        let m = matched.to_lowercase();
        // byte offsets line up only when lower-casing kept every length
        if lower.len() == text.len()
            && let Some(at) = lower.find(&m)
        {
            return vec![
                seg(&text[..at], ink),
                seg(&text[at..at + m.len()], Ink::Foam),
                seg(&text[at + m.len()..], ink),
            ];
        }
    }
    vec![seg(text, ink)]
}

fn one_line<'a>(segs: Vec<Seg>) -> Element<'a, Message> {
    let spans: Vec<_> = segs
        .into_iter()
        .filter(|s| !s.text.is_empty())
        .map(|s| span::<(), iced::Font>(s.text).color_maybe(s.ink.map(Ink::color)))
        .collect();
    container(
        rich_text(spans)
            .font(haiiro_iced::fonts::MONO)
            .size(Role::Body.size())
            .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(LINE)))
            .wrapping(iced::widget::text::Wrapping::None),
    )
    .width(Length::Fill)
    .clip(true)
    .into()
}

/// One row: the kit's ListRow, with the match in foam, the clipboard number or pin star, the
/// image placeholder of a copied picture, the gold verb of an action, how many actions an app has,
/// and the Enter keycap on the selected row.
fn launcher_row<'a>(
    r: &sources::Row,
    index: usize,
    selected: bool,
    number: Option<usize>,
) -> Element<'a, Message> {
    let mut items: Vec<Element<'a, Message>> = Vec::new();
    if r.nested {
        items.push(Space::new().width(NESTED).into());
    }
    items.push(
        haiiro_iced::body(if selected { "»" } else { "" })
            .ink(Ink::Rose)
            .width(CH)
            .into(),
    );
    if let Some(n) = number {
        let (glyph, ink) = if r.pinned {
            ("★".to_owned(), Ink::Gold)
        } else if (1..=9).contains(&n) {
            (n.to_string(), Ink::Muted)
        } else {
            (String::new(), Ink::Muted)
        };
        items.push(haiiro_iced::body(glyph).ink(ink).width(CH).into());
    }
    if let Some(info) = &r.image {
        items.push(
            haiiro_iced::dith(haiiro_iced::Dith::Muted)
                .size(160., 90.)
                .big()
                .into(),
        );
        items.push(haiiro_iced::body("image").ink(Ink::Iris).into());
        if !info.is_empty() {
            items.push(haiiro_iced::body(info.clone()).ink(Ink::Muted).into());
        }
    }
    if !r.verb.is_empty() {
        items.push(haiiro_iced::body(r.verb.clone()).ink(Ink::Gold).into());
    }
    if r.image.is_none() {
        items.push(one_line(match_segs(&r.text, &r.matched, r.ink)));
    } else {
        items.push(Space::new().width(Length::Fill).into());
    }
    if r.actions > 0 {
        if !r.unfolded {
            let s = if r.actions == 1 { "" } else { "s" };
            items.push(
                haiiro_iced::caption(format!("{} action{s}", r.actions))
                    .ink(Ink::InkMuted)
                    .into(),
            );
        }
        items.push(
            press(keycap(if r.unfolded { "←" } else { "→" }))
                .on_press(Message::Unfold(index))
                .focusable(false)
                .into(),
        );
    } else {
        if !r.meta.is_empty() {
            items.push(haiiro_iced::caption(r.meta.clone()).ink(Ink::InkMuted).into());
        }
        if selected && !r.placeholder {
            items.push(keycap("enter"));
        }
    }
    let body = press(Row::with_children(items).spacing(12.).align_y(Alignment::Center))
        .width(Length::Fill)
        .padding(Padding::from([5., 8.]))
        .on_press(Message::Activate(index, false))
        .focusable(false)
        .paint(move |rd, b, s| {
            if selected {
                draw::rect(rd, b, Ink::Overlay);
            } else if s.hovered {
                draw::rect(rd, b, Ink::HighlightMed);
            }
        });
    mouse_area(body).on_enter(Message::Hover(index)).into()
}

fn grid<'a>(l: &'a Launcher, g: &Group, start: usize, width: f32) -> Element<'a, Message> {
    let size = if g.name == "symbols" { 16. } else { 24. };
    let cell_w = cell(width);
    let cell_h = cell_height(g);
    let mut lines = Column::new().spacing(GRID_GAP);
    for (li, chunk) in g.rows.chunks(GRID_COLUMNS).enumerate() {
        let mut line = Row::new().spacing(GRID_GAP);
        for (ci, r) in chunk.iter().enumerate() {
            let index = start + li * GRID_COLUMNS + ci;
            let on = l.selected == index;
            let glyph = iced::widget::text(r.text.clone())
                .size(size)
                .font(haiiro_iced::fonts::MONO)
                .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(
                    haiiro_iced::tokens::line_box(size),
                )))
                .color(Ink::Text.color());
            let cell = press(container(glyph).center(Length::Fill))
                .width(cell_w)
                .height(cell_h)
                .on_press(Message::Activate(index, false))
                .focusable(false)
                .paint(move |rd, b, _| {
                    if on {
                        draw::rect(rd, b, Ink::Overlay);
                        draw::outline(rd, b, 1., Ink::Rose);
                    }
                });
            line = line.push(mouse_area(cell).on_enter(Message::Hover(index)));
        }
        lines = lines.push(line);
    }
    lines.into()
}

/// `man launch`: the prefixes, two to a line. `?` stays out until Claude is on.
fn help_window<'a>(l: &'a Launcher, width: f32) -> Element<'a, Message> {
    let entries: Vec<_> = PREFIXES
        .iter()
        .filter(|p| p.mode != Mode::Claude || l.inputs.claude_ready)
        .collect();
    let mut col = Column::new().spacing(6.).width(Length::Fill);
    for pair in entries.chunks(2) {
        let mut line = Row::new().spacing(12.).width(Length::Fill);
        for p in pair {
            let mut desc: Vec<Seg> = vec![seg(p.text, Ink::Text)];
            if !p.note.is_empty() {
                desc.push(seg(format!(" {}", p.note), Ink::Muted));
            }
            line = line.push(
                row![
                    haiiro_iced::body(p.token.trim()).ink(Ink::Gold).width(6. * CH),
                    one_line(desc),
                ]
                .spacing(12.)
                .width(Length::FillPortion(1)),
            );
        }
        if pair.len() == 1 {
            line = line.push(Space::new().width(Length::FillPortion(1)));
        }
        col = col.push(line);
    }
    Frame::new().label("man launch").width(width).push(col).into()
}
