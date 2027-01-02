//! The launcher's look: tarot cards on the veil. The prompt stands over them, what is chosen is
//! the big card in the middle, and the prefixes are a row of small cards along the foot. Every
//! mode deals its answers as cards: apps, an app's own actions, copies, files, people, a sum, a
//! translation, a question. Emoji are small cards beside the chosen one.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use haiiro_iced::iced;
use haiiro_iced::text::{Seg, cells, display, free, rich_role, seg, wrapped};
use haiiro_iced::tokens::{BAR_HEIGHT, CH, LINE, line_box};
use haiiro_iced::{Ink, Pixelate, Role, TextInput, by_id, card, deco, dither, draw, keycap, press};
use iced::widget::image::{FilterMethod, Handle};
use iced::widget::{Column, Row, Space, column, container, mouse_area, row, stack};
use iced::{Alignment, ContentFit, Element, Length, Padding, Rectangle, Vector, mouse};

use super::deck::{self, Fit, Table};
use super::matching::{self, Mode, PREFIXES};
use super::sources::{self, Act, Group};
use super::{FIELD, LIST, Launcher, Message, art};
use crate::core::panel::Ctx;
use crate::core::surfaces::SurfaceKey;
use crate::panels::common;
use crate::panels::windows::icons::{self, Art};

/// Cells kept free on both sides of the field, for what an input method composes.
const SPARE: usize = 12;
/// An emoji's card, the gap to the next, and the picture on it, for the largest screens.
const TILE: (f32, f32) = (108., 156.);
const TILE_GAP: f32 = 24.;

/// A mode's name on its small card, and the ink of its cards.
fn suit(mode: Mode) -> (&'static str, Ink) {
    match mode {
        Mode::Search => ("", Ink::Pine),
        Mode::Run => ("run", Ink::Love),
        Mode::Calc => ("calculate", Ink::Gold),
        Mode::Clipboard => ("clipboard", Ink::Foam),
        Mode::Emoji => ("emoji", Ink::Rose),
        Mode::Translate => ("translate", Ink::Iris),
        Mode::Files => ("files", Ink::Pine),
        Mode::Claude => ("ask", Ink::Text),
    }
}

/// The panel's own units a surface has.
pub fn screen(output: Option<&String>, ctx: &Ctx) -> (f32, f32) {
    output
        .and_then(|o| ctx.compositor.outputs.get(o))
        .and_then(|o| o.logical.as_ref())
        .map_or((1920., 1080.), |g| {
            use haiiro_iced::access::px;
            (px(g.width as f32), px(g.height as f32))
        })
}

pub fn view<'a>(l: &'a Launcher, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
    let reduced = common::reduced_motion(ctx);
    let (width, height) = screen(surface.output.as_ref(), ctx);
    let fit = deck::fit(width, height);
    let on_table = Pixelate::new(table(l, &fit, width, ctx), l.open)
        .reduced_motion(reduced)
        .on_closed(Message::Closed);
    let veil = column![
        Space::new().height(BAR_HEIGHT),
        common::veil(true, l.open.then_some(Message::Close)),
    ];
    let top = container(on_table)
        .padding(Padding {
            top: fit.gaps.0,
            ..Padding::ZERO
        })
        .width(Length::Fill)
        .align_x(Alignment::Center);
    let mut layers = stack![veil, top];
    if let Some((size, edge)) = fit.suits {
        let foot = Pixelate::new(suits(l, size), l.open)
            .index(1)
            .reduced_motion(reduced);
        layers = layers.push(
            container(foot)
                .padding(Padding {
                    bottom: edge - SHADOW,
                    ..Padding::ZERO
                })
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .align_y(Alignment::End),
        );
    }
    layers.into()
}

/// Everything above the prefixes: the prompt, the cards, what they say and the keys.
pub(super) fn table<'a>(l: &'a Launcher, fit: &Fit, width: f32, ctx: &'a Ctx) -> Element<'a, Message> {
    let groups = l.groups();
    let flat = sources::flatten(&groups);
    let table = deck::table(l.mode(), &groups);
    let chosen = l.selected_in(&groups, &table);
    let cards = if flat.is_empty() {
        nothing(l, fit)
    } else if l.mode() == Mode::Emoji {
        emoji(&groups, chosen, fit, width)
    } else if let Some(wide) = wide(l, &flat, fit, ctx) {
        wide
    } else {
        cards(l, &flat, &table, chosen, fit)
    };
    let current = flat.get(chosen).map(|(_, r)| *r);
    let mut under = Column::new().spacing(14.).align_x(Alignment::Center);
    let words = caption(l, current);
    if words.is_empty() && fit.caption && matches!(l.mode(), Mode::Search | Mode::Files | Mode::Clipboard) {
        // the lines under it stay where they are from card to card
        under = under.push(Space::new().height(line_box(Role::Nav.size())));
    } else if !words.is_empty() && fit.caption {
        let most = (((width - 4. * fit.gap) / Role::Nav.ch()) as usize).max(8);
        under = under.push(clear(shaded(Role::Nav, shorten(words, most))));
    }
    under = under.push(clear(keys(l, current, &table, fit)));
    if !table.line.is_empty() {
        under = under.push(clear(line(&flat, &table, chosen, fit, width)));
    }
    column![
        prompt(l, fit, width),
        Space::new().height(fit.gaps.1),
        cards,
        Space::new().height(fit.gaps.2 - SHADOW),
        under,
    ]
    .align_x(Alignment::Center)
    .into()
}

/// The room cards and words leave for the shadow they cast.
const SHADOW: f32 = 8.;

/// The night behind words on the veil: what is on the desktop would show between the letters.
fn clear(words: Element<'_, Message>) -> Element<'_, Message> {
    deco(container(words).padding(Padding::from([0., CH])))
        .under(|rd, b| draw::rect(rd, b, Ink::Base))
        .into()
}

/// Segments with the free text's hard shadow.
fn shaded<'a>(role: Role, segs: Vec<Seg>) -> Element<'a, Message> {
    let shade = segs
        .iter()
        .map(|s| seg(s.text.clone(), Ink::Base))
        .collect::<Vec<_>>();
    let by = haiiro_iced::tokens::SHADOW_FREE;
    stack![
        container(rich_role(role, shade)).padding(Padding {
            top: by,
            left: by,
            ..Padding::ZERO
        }),
        rich_role(role, segs),
    ]
    .into()
}

/// The start of the segments, `most` cells long.
fn shorten(segs: Vec<Seg>, most: usize) -> Vec<Seg> {
    let mut left = most;
    let mut out = Vec::new();
    for mut s in segs {
        let n = cells(&s.text);
        if n <= left {
            left -= n;
            out.push(s);
            continue;
        }
        let kept = wrapped(&s.text, left.saturating_sub(1).max(1), 0, 1);
        s.text = format!("{}…", kept.first().map_or("", |k| k.trim_end()));
        out.push(s);
        break;
    }
    out
}

fn prompt<'a>(l: &'a Launcher, fit: &Fit, width: f32) -> Element<'a, Message> {
    let role = if fit.big.1 > 500. { Role::Ask } else { Role::Nav };
    let mode = l.mode();
    let prefix = matching::parse(&l.query).prefix.trim();
    let mut segs = vec![seg("@ ", Ink::Love), seg("~ ", Ink::Foam), seg("» ", Ink::Rose)];
    if !prefix.is_empty() {
        segs.push(seg(format!("{prefix} "), suit(mode).1));
    }
    let before: usize = segs.iter().map(|s| cells(&s.text)).sum();
    // the field is as long as its text, so the whole line stays in the middle; the free cells go
    // where a long one needs them
    let most = ((width - 2. * fit.gap) / role.ch()) as usize;
    let long = before + cells(l.text()) + 1;
    let spare = (most.saturating_sub(long) / 2).min(SPARE);
    let field = (long - before + spare).min(most.saturating_sub(before)).max(4);
    let field = row![
        shaded(role, segs),
        TextInput::new(l.text())
            .id(FIELD)
            .bare(role)
            .yield_arrows()
            .width(field as f32 * role.ch())
            .on_input(Message::Input),
    ];
    let spare = Space::new().width(spare as f32 * role.ch());
    if l.query.is_empty() && fit.caption {
        // in the field's free cells, and the free cells before it don't count
        let words = free(Role::Body, "type a name, or what it does").ink(Ink::Subtle);
        let words = container(words).padding(Padding {
            top: (line_box(role.size()) - LINE) / 2.,
            left: (before as f32 + 2.) * role.ch(),
            ..Padding::ZERO
        });
        stack![field, words].into()
    } else {
        row![spare, field].into()
    }
}

/// How a card's frame is drawn: twice the unit outside, twice between, once inside.
fn frame(rd: &mut draw::Renderer, b: Rectangle, unit: f32, ink: Ink, hovered: bool) {
    let shadow = b + Vector::new(4. * unit, 4. * unit);
    draw::rect(rd, shadow, Ink::Base);
    draw::rect(rd, b, Ink::Surface);
    let ink = if hovered && ink == Ink::HighlightMed {
        Ink::Muted
    } else {
        ink
    };
    band(rd, b, 2. * unit, ink);
    band(rd, draw::inset(b, 2. * unit), 2. * unit, Ink::Base);
    band(rd, draw::inset(b, 4. * unit), unit, ink);
}

/// An outline in the panel's units, which grows with the text (as `draw::outline` doesn't).
fn band(rd: &mut draw::Renderer, b: Rectangle, w: f32, ink: Ink) {
    for part in [
        Rectangle { height: w, ..b },
        Rectangle {
            y: b.y + b.height - w,
            height: w,
            ..b
        },
        Rectangle { width: w, ..b },
        Rectangle {
            x: b.x + b.width - w,
            width: w,
            ..b
        },
    ] {
        draw::rect(rd, part, ink);
    }
}

/// What is on a card, from top to bottom.
struct Face<'a> {
    top: Vec<Seg>,
    body: Element<'a, Message>,
    title: Element<'a, Message>,
    /// The frame of the chosen one.
    ink: Ink,
}

/// The room inside a card's frame.
fn inside(size: (f32, f32), unit: f32) -> f32 {
    size.0 - 2. * (5. * unit + 8.)
}

fn draw_card<'a>(
    face: Face<'a>,
    size: (f32, f32),
    unit: f32,
    chosen: bool,
    press: Option<(String, Message)>,
) -> Element<'a, Message> {
    let ink = if chosen { face.ink } else { Ink::HighlightMed };
    let top = face.top;
    let words = column![
        container(rich_role(Role::Body, top)).height(LINE).clip(true),
        container(face.body)
            .center(Length::Fill)
            .clip(true)
            .padding(Padding::from([4., 0.])),
        face.title,
    ]
    .align_x(Alignment::Center);
    let content = container(words).width(size.0).height(size.1).padding(Padding {
        top: 6. * unit + 4.,
        bottom: 6. * unit + 4.,
        left: 5. * unit + 8.,
        right: 5. * unit + 8.,
    });
    match press {
        Some((id, message)) => card(id, content)
            .on_press(message)
            .paint(move |rd, b, s| frame(rd, b, unit, ink, s.hovered))
            .into(),
        None => deco(content)
            .under(move |rd, b| frame(rd, b, unit, ink, false))
            .into(),
    }
}

/// How far a small card's top is under the big one's: they lie a little low.
fn lowered(fit: &Fit) -> f32 {
    ((fit.big.1 - fit.small.1) * 2. / 3.).round()
}

fn lower<'a>(part: Element<'a, Message>, fit: &Fit) -> Element<'a, Message> {
    container(part)
        .padding(Padding {
            top: lowered(fit),
            ..Padding::ZERO
        })
        .into()
}

/// A row of parts on the table, as tall as the big card, with room for its shadow.
fn lay<'a>(parts: Row<'a, Message>, fit: &Fit) -> Element<'a, Message> {
    container(parts.spacing(fit.gap))
        .height(fit.big.1 + 4. * fit.unit)
        .padding(Padding {
            bottom: 4. * fit.unit,
            right: 4. * fit.unit,
            // so the middle stays the middle
            left: 4. * fit.unit,
            ..Padding::ZERO
        })
        .into()
}

fn cards<'a>(
    l: &'a Launcher,
    flat: &[(usize, &sources::Row)],
    table: &Table,
    chosen: usize,
    fit: &Fit,
) -> Element<'a, Message> {
    let first = table.first.and_then(|f| table.seat(f)).unwrap_or(0);
    // while the line has the choice, the first card stays large, without its colour
    let seat = table.seat(chosen);
    let big = seat.unwrap_or(first);
    let view = deck::in_view(table.cards.len(), big, fit.room);
    let mut parts = Row::new();
    let size = (fit.small.0 * deck::BACK, fit.small.1);
    let older = l.mode() == Mode::Clipboard;
    if view.start > 0 {
        let to = flat[table.cards[view.start - 1]].1.key.clone();
        parts = parts.push(back(size, fit, view.start, "more", to));
    }
    for at in view.clone() {
        let index = table.cards[at];
        let r = flat[index].1;
        let is_big = at == big;
        let number = older.then(|| Launcher::clip_number(flat, index));
        let face = face(l, r, number, is_big, fit);
        let size = if is_big { fit.big } else { fit.small };
        let press = (!r.placeholder && r.act != Act::Nothing).then(|| (r.key.clone(), r.activate()));
        let drawn = draw_card(face, size, fit.unit, seat == Some(at), press);
        if r.nested && at > 0 && !flat[table.cards[at - 1]].1.nested {
            // from the app to what it offers
            let arrow = free(Role::Nav, "»").ink(Ink::Rose);
            let arrow = container(arrow).width(Role::Nav.ch()).center_y(fit.small.1);
            parts = parts.push(lower(arrow.into(), fit));
        }
        parts = parts.push(if is_big { drawn } else { lower(drawn, fit) });
    }
    if view.end < table.cards.len() {
        let to = flat[table.cards[view.end]].1.key.clone();
        let n = table.cards.len() - view.end;
        let word = if older { "older" } else { "more" };
        parts = parts.push(back(size, fit, n, word, to));
    }
    mouse_area(lay(parts, fit))
        .on_scroll(|d| {
            Message::Wheel(match d {
                mouse::ScrollDelta::Lines { x, y } => -(x + y),
                mouse::ScrollDelta::Pixels { x, y } => -(x + y) / 60.,
            })
        })
        .into()
}

/// The backs of the cards that don't fit; pressing them brings the next one into the middle.
fn back<'a>(size: (f32, f32), fit: &Fit, n: usize, word: &str, to: String) -> Element<'a, Message> {
    let unit = fit.unit;
    let deep = n.min(3) as u32;
    let count = free(Role::Body, format!("{n} {word}")).ink(Ink::Subtle);
    // under the deck, or on it where there is no room under it
    let on_it: Element<'_, Message> = if fit.caption {
        Space::new().into()
    } else {
        clear(haiiro_iced::body(format!("{n} {word}")).ink(Ink::Text).into())
    };
    let blank = container(on_it).center_x(size.0).center_y(size.1);
    let deck = card(format!("back:{word}"), blank)
        .on_press(Message::Choose(to))
        .paint(move |rd, b, s| {
            for i in (0..deep).rev() {
                let by = i as f32 * 2. * unit;
                let b = b + Vector::new(by, by);
                draw::rect(rd, b, Ink::Surface);
                let ink = if s.hovered { Ink::Muted } else { Ink::HighlightMed };
                let inner = draw::inset(b, 2. * unit);
                dither::paint(rd, inner, ink.color(), Ink::Surface.color(), 2. * unit);
                band(rd, b, 2. * unit, ink);
            }
        });
    // past the cards under it
    let under = Space::new().height(2. * unit * deep as f32);
    let mut all = column![deck, under].align_x(Alignment::Center);
    if fit.caption {
        all = all.push(clear(count.into()));
    }
    lower(all.into(), fit)
}

fn picture<'a>(handle: Handle, side: f32) -> Element<'a, Message> {
    iced::widget::image(handle)
        .filter_method(FilterMethod::Nearest)
        .width(side)
        .height(side)
        .into()
}

/// The picture of a drawing. Made once: a new one each frame would be sent to the GPU again.
fn drawing(art: &'static Art) -> Handle {
    static MADE: LazyLock<Mutex<HashMap<(usize, bool), Handle>>> = LazyLock::new(Mutex::default);
    let key = (std::ptr::from_ref(art) as usize, haiiro_iced::access::strong());
    let mut made = MADE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    made.entry(key)
        .or_insert_with(|| {
            let p = icons::draw(art);
            Handle::from_rgba(p.side, p.side, p.rgba)
        })
        .clone()
}

/// A letter of the display face, of its size: most are narrower, `W` and `m` wider.
const TITLE_CELL: f32 = 0.42;

/// How wide a title comes out, about.
fn title_width(words: &str, size: f32) -> f32 {
    cells(words) as f32 * size * TITLE_CELL
}

/// A name in the display face, on two lines or smaller where it is long.
fn name<'a>(words: &str, size: f32, width: f32) -> Element<'a, Message> {
    let split = |size: f32| {
        let mut lines: Vec<String> = Vec::new();
        for word in words.split_whitespace() {
            match lines.last_mut() {
                Some(last) if title_width(&format!("{last} {word}"), size) <= width => {
                    last.push(' ');
                    last.push_str(word);
                }
                _ => lines.push(word.to_owned()),
            }
        }
        lines
    };
    let fits = |size: f32| {
        let lines = split(size);
        (lines.len() <= 2 && lines.iter().all(|w| title_width(w, size) <= width)).then_some((size, lines))
    };
    let sizes = [size, 40., 32., 28.];
    let (size, lines) = sizes
        .into_iter()
        .filter(|s| *s <= size)
        .find_map(fits)
        .unwrap_or_else(|| {
            // cut: three lines of what fits
            let most = ((width / (28. * TITLE_CELL)) as usize).max(4);
            let mut lines = wrapped(words, most - 1, 0, 4);
            if lines.len() > 3 {
                lines.truncate(3);
                lines[2].push('…');
            }
            (28., lines)
        });
    let lines = lines.into_iter().map(|w| {
        display(w, size)
            .ink(Ink::Text)
            .center()
            .width(Length::Fill)
            .into()
    });
    Column::with_children(lines).width(width).into()
}

/// Words set as large as they fit, of `sizes`, on at most the lines there is room for.
fn set<'a>(words: &str, room: (f32, f32), sizes: &[f32], ink: Ink, centre: bool) -> Element<'a, Message> {
    let cols = |size: f32| ((room.0 / (size / 2.)).floor() as usize).max(1);
    let rows = |size: f32| ((room.1 / line_box(size)).floor() as usize).max(1);
    let smallest = sizes.last().copied().unwrap_or(16.);
    // a word is only broken in the smallest size
    let longest = words.split_whitespace().map(cells).max().unwrap_or(0);
    let size = sizes
        .iter()
        .copied()
        .find(|s| longest <= cols(*s) && wrapped(words, cols(*s), 0, rows(*s) + 1).len() <= rows(*s))
        .unwrap_or(smallest);
    let mut lines = wrapped(words, cols(size), 0, rows(size) + 1);
    if lines.len() > rows(size) {
        lines.truncate(rows(size));
        if let Some(last) = lines.last_mut() {
            if cells(last) >= cols(size) {
                last.pop();
            }
            last.push('…');
        }
    }
    let lines = lines.into_iter().map(|w| {
        let line = haiiro_iced::body(w).size(size).ink(ink);
        if centre {
            line.center().width(Length::Fill).into()
        } else {
            line.into()
        }
    });
    let width = if centre {
        Length::Fixed(room.0)
    } else {
        Length::Shrink
    };
    Column::with_children(lines).width(width).into()
}

/// I to however many apps there are.
fn roman(n: usize) -> String {
    const PARTS: [(usize, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut left = n;
    let mut out = String::new();
    for (value, letters) in PARTS {
        while left >= value {
            out.push_str(letters);
            left -= value;
        }
    }
    out
}

fn face<'a>(l: &'a Launcher, r: &sources::Row, number: Option<usize>, big: bool, fit: &Fit) -> Face<'a> {
    let (size, side, title) = if big {
        (fit.big, fit.icons.0, fit.titles.0)
    } else {
        (fit.small, fit.icons.1, fit.titles.1)
    };
    let room = inside(size, fit.unit);
    let quiet = |words: &str| {
        let most = (room / CH) as usize;
        shorten(vec![seg(words, Ink::Subtle)], most)
    };
    let text_room = (
        room,
        size.1 - 2. * (6. * fit.unit + 4.) - LINE - title * 1.2 - 16.,
    );
    let art = |a: &'static Art| picture(drawing(a), side);
    // an icon still being read leaves its place empty
    let icon = |i: usize| match l
        .inputs
        .apps
        .get(i)
        .and_then(|a| l.icons.get(&super::icon_key(a)))
    {
        Some(Some(handle)) => picture(handle.clone(), side),
        _ => Space::new().width(side).height(side).into(),
    };
    let app = |i: usize| l.inputs.apps.get(i);
    let ink = suit(l.mode()).1;
    let face = |top: Vec<Seg>, body, title| Face {
        top,
        body,
        title,
        ink,
    };
    match &r.act {
        Act::App(i) => face(
            quiet(&roman(i + 1)),
            icon(*i),
            name(app(*i).map_or("", |a| &a.name), title, room),
        ),
        Act::Action(i, k) => {
            let words = app(*i).and_then(|a| a.actions.get(*k)).map_or("", |a| &a.name);
            let of = app(*i).map_or("", |a| &a.name).to_lowercase();
            face(quiet(&of), icon(*i), name(words, title, room))
        }
        Act::Run(_) => face(quiet("sh"), art(&art::GEAR), name("Run", title, room)),
        Act::Terminal(_) => {
            let words = name("In a terminal", title, room);
            face(quiet("sh"), art(art::SEANCE), words)
        }
        Act::Sh(_) => {
            let alias = r.matched.trim_start_matches("· ");
            face(quiet("command"), art(&art::GEAR), name(alias, title, room))
        }
        Act::Clip(entry) => {
            let top = if r.pinned {
                vec![seg("★ ", Ink::Gold), seg("pinned", Ink::Subtle)]
            } else {
                quiet(
                    &number
                        .filter(|n| *n < 10)
                        .map(|n| n.to_string())
                        .unwrap_or_default(),
                )
            };
            let info = sources::clip_number_id(entry).and_then(|id| l.clip(id));
            let files = info.is_some_and(|i| i.kind == crate::services::clipboard::store::Kind::Uris);
            if let Some(size) = &r.image {
                let shown = info.and_then(|i| l.thumbs.get(&i.id)).and_then(Option::as_ref);
                let body: Element<'a, Message> = match shown {
                    Some(handle) => iced::widget::image(handle.clone())
                        .content_fit(ContentFit::Contain)
                        .width(room)
                        .height(text_room.1)
                        .into(),
                    None => set(size, text_room, &[16.], Ink::Subtle, true),
                };
                return face(top, body, name("Picture", title, room));
            }
            let body = if files {
                let words = set(&r.text, (room, 3. * LINE), &[16.], Ink::Subtle, true);
                column![art(&art::FOLDER), words]
                    .spacing(12.)
                    .align_x(Alignment::Center)
                    .into()
            } else {
                set(&r.text, text_room, &[16.], Ink::Text, false)
            };
            face(top, body, name(if files { "Files" } else { "Text" }, title, room))
        }
        Act::File(path) => {
            let file = path.rsplit('/').next().unwrap_or(path);
            let role = if big && cells(file) as f32 * Role::Nav.ch() <= room {
                Role::Nav
            } else {
                Role::Body
            };
            let cols = (room / role.ch()) as usize;
            let lines = wrapped(file, cols, 0, 2)
                .into_iter()
                .map(|w| rich_role(role, match_segs(&w, &r.matched, Ink::Text)));
            let title = Column::with_children(lines).align_x(Alignment::Center);
            face(quiet(&r.meta), art(art::file(path)), title.into())
        }
        Act::Url(_) => face(quiet(&r.meta), art(art::WEB), name("Search the web", title, room)),
        // a sum in a plain search, or a person's number
        Act::Copy(_) if r.key == "act:math" => {
            let (sum, result) = l.inputs.math.as_ref().map_or(("", ""), |(s, r)| (s, r));
            let mut face = face(
                quiet(sum),
                set(result, text_room, &[64., 48., 32., 16.], Ink::Text, true),
                name("The Sum", title, room),
            );
            face.ink = suit(Mode::Calc).1;
            face
        }
        _ if r.key.starts_with("contact:") => {
            let account = r.meta.trim_end_matches(" contacts");
            face(quiet(account), art(&art::PERSON), name(&r.text, title, room))
        }
        _ => face(
            quiet(&r.meta),
            set(&r.text, text_room, &[32., 16.], r.ink, true),
            Space::new().into(),
        ),
    }
}

/// The words for a language code, where it is a common one.
fn language(code: &str) -> &str {
    match code {
        "" | "auto" | "en" => "English",
        "cs" => "Czech",
        "de" => "German",
        "es" => "Spanish",
        "fr" => "French",
        "hu" => "Hungarian",
        "it" => "Italian",
        "ja" => "Japanese",
        "ko" => "Korean",
        "nl" => "Dutch",
        "pl" => "Polish",
        "pt" => "Portuguese",
        "ro" => "Romanian",
        "ru" => "Russian",
        "sk" => "Slovak",
        "sv" => "Swedish",
        "tr" => "Turkish",
        "uk" => "Ukrainian",
        "zh" | "zh-CN" | "zh-TW" => "Chinese",
        other => other,
    }
}

/// The modes with words for an answer: a sum, a translation, a question.
fn wide<'a>(
    l: &'a Launcher,
    flat: &[(usize, &sources::Row)],
    fit: &Fit,
    ctx: &'a Ctx,
) -> Option<Element<'a, Message>> {
    let r = flat.first()?.1;
    let typed = l.text().trim();
    let (_, ink) = suit(l.mode());
    let size = (fit.wide, fit.big.1);
    let room = inside(size, fit.unit);
    let title = fit.titles.0;
    let text_room = (room, size.1 - 2. * (6. * fit.unit + 4.) - LINE - title - 20.);
    let quiet = |words: &str| shorten(vec![seg(words, Ink::Subtle)], (room / CH) as usize);
    let press = (r.act != Act::Nothing).then(|| (r.key.clone(), r.activate()));
    let one = |face, size, press| Some(lay(row![draw_card(face, size, fit.unit, true, press)], fit));
    match l.mode() {
        Mode::Calc => {
            let result = l
                .inputs
                .math
                .as_ref()
                .filter(|(sum, r)| sum == typed && !r.is_empty());
            let body = match result {
                Some((_, r)) => set(r, text_room, &[96., 64., 48., 32., 16.], Ink::Text, true),
                None => set("…", text_room, &[32.], Ink::Subtle, true),
            };
            let face = Face {
                top: quiet(typed),
                body,
                title: name("The Sum", title, room),
                ink,
            };
            one(face, size, press)
        }
        Mode::Translate => {
            let tr = &ctx.config.language.translator;
            let from = tr.extra.get("sourceLanguage").and_then(|v| v.as_str());
            let from = from.filter(|v| *v != "auto").map_or("Yours", language);
            let sizes = [48., 32., 16.];
            let yours = Face {
                top: quiet("from"),
                body: set(typed, text_room, &sizes[1..], Ink::Subtle, true),
                title: name(from, title, room),
                ink,
            };
            let answer = Face {
                top: quiet("to"),
                body: if r.act == Act::Nothing {
                    let words = if l.inputs.translating {
                        "translating…"
                    } else {
                        "…"
                    };
                    set(words, text_room, &sizes[1..], Ink::Muted, true)
                } else {
                    set(&r.text, text_room, &sizes, Ink::Text, true)
                },
                title: name(language(&tr.target_language), title, room),
                ink,
            };
            let pair = row![
                draw_card(yours, size, fit.unit, false, None),
                draw_card(answer, size, fit.unit, true, press),
            ];
            Some(lay(pair, fit))
        }
        Mode::Claude => {
            let size = (fit.wide * 4. / 3., size.1);
            let room = inside(size, fit.unit);
            let words = if !l.inputs.claude_ready {
                "not set up yet. nothing is sent anywhere."
            } else if typed.is_empty() {
                "type a question"
            } else {
                typed
            };
            let quiet_words = !l.inputs.claude_ready || typed.is_empty();
            let ink_words = if quiet_words { Ink::Subtle } else { Ink::Text };
            let face = Face {
                top: vec![seg("?", Ink::Subtle)],
                body: set(words, (room, text_room.1), &[32., 16.], ink_words, true),
                title: name("Ask", title, room),
                ink,
            };
            one(face, size, press)
        }
        _ => None,
    }
}

/// No card to show: the back of one, and why.
fn nothing<'a>(l: &'a Launcher, fit: &Fit) -> Element<'a, Message> {
    let words = empty_words(l);
    if words.is_empty() {
        return Space::new().height(fit.big.1 + 4. * fit.unit).into();
    }
    let face = Face {
        top: vec![],
        body: set(
            words,
            (inside(fit.big, fit.unit), fit.big.1 / 2.),
            &[16.],
            Ink::Subtle,
            true,
        ),
        title: Space::new().into(),
        ink: Ink::HighlightMed,
    };
    lay(row![draw_card(face, fit.big, fit.unit, false, None)], fit)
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

/// An emoji card's size and the gap after it, on this table.
fn tile(fit: &Fit) -> ((f32, f32), f32, f32) {
    let by = fit.small.1 / 400.;
    let size = ((TILE.0 * by).round(), (TILE.1 * by).round());
    (
        (size.0.max(56.), size.1.max(72.)),
        (TILE_GAP * by).round().max(8.),
        if by < 0.6 { 24. } else { 48. },
    )
}

/// Where the emoji of row `index` is in the scrolled table, and how tall its card.
pub fn tile_box(groups: &[Group], index: usize, fit: &Fit) -> Option<(f32, f32)> {
    let (size, gap, _) = tile(fit);
    let line = deck::lines(groups).iter().position(|l| l.contains(&index))?;
    Some((line as f32 * (size.1 + gap), size.1 + gap))
}

/// An emoji or a symbol. Many emoji are in the text fonts as well, without their colours.
fn glyph<'a>(r: &sources::Row, size: f32) -> Element<'a, Message> {
    let font = if r.key.starts_with("symbols:") {
        haiiro_iced::fonts::MONO
    } else {
        iced::Font::with_name("Noto Color Emoji")
    };
    iced::widget::text(r.text.clone())
        .size(size)
        .font(font)
        .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(line_box(
            size,
        ))))
        .color(Ink::Text.color())
        .into()
}

fn emoji<'a>(groups: &[Group], chosen: usize, fit: &Fit, width: f32) -> Element<'a, Message> {
    let flat = sources::flatten(groups);
    let ((w, h), gap, size) = tile(fit);
    let ink = suit(Mode::Emoji).1;
    let unit = (fit.unit).min(4.);
    let mut table = Column::new().spacing(gap);
    for line in deck::lines(groups) {
        let mut row = Row::new().spacing(gap);
        for index in line {
            let r = flat[index].1;
            let on = index == chosen;
            let cell = press(container(glyph(r, size)).center(Length::Fill))
                .width(w)
                .height(h)
                .on_press(r.activate())
                .focusable(false)
                .paint(move |rd, b, _| {
                    draw::rect(rd, b + Vector::new(2. * unit, 2. * unit), Ink::Base);
                    draw::rect(rd, b, Ink::Surface);
                    band(rd, b, unit, if on { ink } else { Ink::HighlightMed });
                });
            row = row.push(mouse_area(cell).on_enter(Message::Hover(r.key.clone())));
        }
        table = table.push(row);
    }
    let inner = deck::COLUMNS as f32 * (w + gap) + 8.;
    let list = haiiro_iced::list::scroll(container(table).padding(Padding {
        right: gap,
        bottom: gap,
        ..Padding::ZERO
    }))
    .id(iced::widget::Id::new(LIST))
    .width(inner)
    .height(fit.big.1)
    .on_scroll(|v| Message::Scrolled(v.absolute_offset().y, v.bounds().height));
    let mut parts = Row::new();
    // the large card goes first where both don't fit
    if let Some((_, r)) = flat.get(chosen)
        && fit.big.0 + inner + 4. * fit.gap <= width
    {
        let room = inside(fit.big, fit.unit);
        let face = Face {
            top: vec![],
            body: glyph(r, fit.big.0 / 2.),
            title: name(&capital(&r.meta), fit.titles.0, room),
            ink,
        };
        parts = parts.push(draw_card(
            face,
            fit.big,
            fit.unit,
            true,
            Some((r.key.clone(), r.activate())),
        ));
    }
    lay(parts.push(list), fit)
}

fn capital(words: &str) -> String {
    let mut chars = words.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// What the chosen card is, in one line under the cards.
fn caption(l: &Launcher, r: Option<&sources::Row>) -> Vec<Seg> {
    let Some(r) = r.filter(|r| !r.placeholder) else {
        return vec![];
    };
    let plain = |words: &str| vec![seg(words, Ink::Text)];
    let words = match &r.act {
        // an alias says why the app is here
        Act::App(_) if r.matched.starts_with("· ") => {
            vec![
                seg(&*r.meta, Ink::Text),
                seg(format!(" {}", r.matched), Ink::Foam),
            ]
        }
        Act::App(_) => plain(&r.meta),
        Act::Action(i, _) => plain(l.inputs.apps.get(*i).map_or("", |a| &a.name)),
        Act::Run(t) | Act::Terminal(t) | Act::Sh(t) => plain(t),
        Act::Clip(entry) => {
            let info = sources::clip_number_id(entry).and_then(|id| l.clip(id));
            let Some(info) = info else { return vec![] };
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0., |d| d.as_secs_f64());
            plain(&copied(now - info.time as f64 / 1000.))
        }
        Act::File(path) => match path.rsplit_once('/') {
            Some((dir, file)) => vec![seg(format!("~/{dir}/"), Ink::Subtle), seg(file, Ink::Text)],
            None => vec![seg("~/", Ink::Subtle), seg(&**path, Ink::Text)],
        },
        Act::Url(_) => plain(&r.text),
        Act::Claude(t) if !t.is_empty() => plain("the answer opens in the ask panel"),
        Act::Copy(t) if r.key.starts_with("contact:") => plain(t),
        _ => vec![],
    };
    if words.iter().all(|s| s.text.is_empty()) {
        return vec![];
    }
    words
}

fn copied(seconds: f64) -> String {
    match matching::age(seconds) {
        a if a == "now" => "copied just now".into(),
        a if a.ends_with(['m', 'h']) => format!("copied {a} ago"),
        a => format!("copied {a}"),
    }
}

/// A key and what it does, on the veil.
fn key<'a>(k: &str, does: &str) -> Element<'a, Message> {
    row![keycap(k.to_owned()), free(Role::Body, does).ink(Ink::Subtle)]
        .spacing(CH)
        .align_y(Alignment::Center)
        .into()
}

fn keys<'a>(l: &Launcher, current: Option<&sources::Row>, table: &Table, fit: &Fit) -> Element<'a, Message> {
    let mut parts: Vec<Element<'a, Message>> = vec![];
    let r = current.filter(|r| !r.placeholder && r.act != Act::Nothing);
    match l.mode() {
        Mode::Clipboard if r.is_some() => {
            for (k, d) in [
                ("enter", "paste"),
                ("1-9", "pick"),
                ("ctrl p", "pin"),
                ("del", "forget"),
            ] {
                parts.push(key(k, d));
            }
        }
        Mode::Emoji if r.is_some() => {
            for (k, d) in [("←↑↓→", "move"), ("enter", "type it"), ("shift enter", "copy")] {
                parts.push(key(k, d));
            }
        }
        _ => {
            if let Some(r) = r {
                if !r.hint.is_empty() {
                    parts.push(key("enter", r.hint));
                }
                if r.nested {
                    parts.push(key("↑", "back to the app"));
                } else if r.actions > 0
                    && let Act::App(i) = r.act
                    && let Some(app) = l.inputs.apps.get(i)
                {
                    let shown = if fit.caption { 3 } else { 1 };
                    let mut names: Vec<String> = app
                        .actions
                        .iter()
                        .take(shown)
                        .map(|a| a.name.to_lowercase())
                        .collect();
                    if app.actions.len() > shown {
                        names.push(format!("{} more", app.actions.len() - shown));
                    }
                    let most = (fit.big.0 * 2. / CH) as usize;
                    let words = shorten(vec![seg(names.join(" · "), Ink::Subtle)], most);
                    let words = row![keycap("↓"), shaded(Role::Body, words)]
                        .spacing(CH)
                        .align_y(Alignment::Center);
                    parts.push(
                        press(words)
                            .on_press(Message::Unfold(r.key.clone()))
                            .focusable(false)
                            .into(),
                    );
                } else if !table.line.is_empty() && table.cards.iter().any(|c| Some(*c) == table.first) {
                    parts.push(key("tab", "files and the web"));
                }
            }
        }
    }
    Row::with_children(parts)
        .spacing(24.)
        .height(LINE + 2.)
        .align_y(Alignment::Center)
        .into()
}

/// Files and the web, next to a plain search's cards.
fn line<'a>(
    flat: &[(usize, &sources::Row)],
    table: &Table,
    chosen: usize,
    fit: &Fit,
    width: f32,
) -> Element<'a, Message> {
    let roomy = fit.caption;
    let gap = if roomy { 40. } else { 24. };
    let room = ((width - 2. * fit.gap + gap) / CH) as usize;
    // a cell on both sides of each, and the gap
    let around = 2 + (gap / CH) as usize;
    let each = (room / table.line.len()).saturating_sub(around).max(8);
    let words = |i: usize, most: usize| -> Vec<Seg> {
        let r = flat[i].1;
        match &r.act {
            Act::File(path) => {
                let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
                let age = format!("  {}", r.meta);
                // the folder goes first where there is little room, then the end of the name
                let dir = if dir.is_empty() {
                    "~/".into()
                } else {
                    format!("~/{dir}/")
                };
                let mut segs = vec![];
                if roomy && cells(&dir) + cells(file) + cells(&age) <= most {
                    segs.push(seg(dir, Ink::Subtle));
                }
                segs.extend(match_segs(file, &r.matched, Ink::Text));
                if roomy {
                    segs.push(seg(age, Ink::Subtle));
                }
                segs
            }
            _ => vec![
                seg(format!("{} ", r.verb), Ink::Gold),
                seg(r.text.clone(), Ink::Text),
            ],
        }
    };
    let long = |segs: &[Seg]| segs.iter().map(|s| cells(&s.text)).sum::<usize>();
    let mut texts: Vec<Vec<Seg>> = table.line.iter().map(|i| words(*i, each)).collect();
    // cut to equal parts only if they don't fit as they are
    if texts.iter().map(|t| long(t) + around).sum::<usize>() > room {
        texts = texts.into_iter().map(|t| shorten(t, each)).collect();
    }
    let parts = table.line.iter().zip(texts).map(|(&i, segs)| {
        let r = flat[i].1;
        let on = i == chosen;
        let words = if on {
            rich_role(Role::Body, segs.into_iter().map(|s| seg(s.text, Ink::Base)))
        } else {
            shaded(Role::Body, segs)
        };
        let part = press(words)
            .padding(Padding::from([1., CH]))
            .on_press(r.activate())
            .focusable(false)
            .paint(move |rd, b, s| {
                if on {
                    draw::rect(rd, b + Vector::new(4., 4.), Ink::Base);
                    draw::rect(rd, b, Ink::Foam);
                } else if s.hovered {
                    draw::rect(rd, b, Ink::Overlay);
                }
            });
        (r.key.clone(), part.into())
    });
    Row::with_children(parts.map(|(id, part): (String, Element<'a, Message>)| by_id([(id, part)]).into()))
        .spacing(gap)
        .into()
}

/// The text with the part that matched in foam.
fn match_segs(text: &str, matched: &str, ink: Ink) -> Vec<Seg> {
    match found(text, matched) {
        Some(at) => vec![
            seg(&text[..at.start], ink),
            seg(&text[at.clone()], Ink::Foam),
            seg(&text[at.end..], ink),
        ],
        None => vec![seg(text, ink)],
    }
}

/// Where `matched` is in `text`, in any case. Lower-casing can change how long a character is, so
/// the place is counted in the characters of `text` itself.
fn found(text: &str, matched: &str) -> Option<std::ops::Range<usize>> {
    let want = matched.to_lowercase();
    if want.is_empty() {
        return None;
    }
    text.char_indices().find_map(|(start, _)| {
        let mut left = want.as_str();
        for (i, c) in text[start..].char_indices() {
            for low in c.to_lowercase() {
                // a character that is more than what is left counts whole
                if left.is_empty() {
                    break;
                }
                left = left.strip_prefix(low)?;
            }
            if left.is_empty() {
                return Some(start..start + i + c.len_utf8());
            }
        }
        None
    })
}

/// The prefixes, a small card each. The one in use stands up in its colour; pressing it again
/// leaves the mode. `?` stays out until the ask panel is on.
fn suits<'a>(l: &'a Launcher, size: (f32, f32)) -> Element<'a, Message> {
    const UP: f32 = 12.;
    let mode = l.mode();
    let mut line = Row::new().spacing(20.);
    for p in PREFIXES
        .iter()
        .filter(|p| p.mode != Mode::Claude || l.inputs.claude_ready)
    {
        let on = p.mode == mode;
        let (words, ink) = suit(p.mode);
        let content = column![
            haiiro_iced::text(Role::Nav, p.token.trim()).ink(ink),
            Space::new().height(Length::Fill),
            haiiro_iced::body(words).ink(if on { Ink::Text } else { Ink::Subtle }),
        ]
        .align_x(Alignment::Center)
        .width(Length::Fill);
        let inner = if size.1 > 100. { 14. } else { 8. };
        let card = press(content)
            .width(size.0)
            .height(size.1)
            .padding(Padding::from([inner, 0.]))
            .on_press(Message::Mode(p.mode))
            .focusable(false)
            .paint(move |rd, b, s| {
                draw::rect(rd, b + Vector::new(SHADOW, SHADOW), Ink::Base);
                draw::rect(rd, b, Ink::Surface);
                let tone = match (on, s.hovered) {
                    (true, _) => ink,
                    (_, true) => Ink::Muted,
                    _ => Ink::HighlightMed,
                };
                band(rd, b, 4., tone);
            });
        line = line.push(container(card).padding(Padding {
            top: if on { 0. } else { UP },
            bottom: if on { UP } else { 0. },
            ..Padding::ZERO
        }));
    }
    container(line)
        .padding(Padding {
            right: SHADOW,
            left: SHADOW,
            bottom: SHADOW,
            ..Padding::ZERO
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_the_cards() {
        for (n, r) in [(1, "I"), (4, "IV"), (14, "XIV"), (49, "XLIX"), (199, "CXCIX")] {
            assert_eq!(roman(n), r);
        }
    }

    #[test]
    fn a_long_line_ends_in_a_dot() {
        let of = |most| {
            let segs = shorten(
                vec![seg("~/notes/", Ink::Subtle), seg("scroll.md", Ink::Text)],
                most,
            );
            segs.into_iter().map(|s| s.text).collect::<String>()
        };
        assert_eq!(of(17), "~/notes/scroll.md");
        assert_eq!(of(12), "~/notes/scr…");
        assert_eq!(cells(&of(4)), 4);
    }

    #[test]
    fn when_it_was_copied() {
        assert_eq!(copied(3.), "copied just now");
        assert_eq!(copied(125.), "copied 2m ago");
        assert_eq!(copied(90_000.), "copied yesterday");
        assert_eq!(copied(200_000.), "copied 2 days ago");
    }

    #[test]
    fn a_match_is_cut_at_the_texts_own_characters() {
        // as long in bytes lower-cased, with every place in between moved
        let name = "\u{130}é\u{1e9e}.txt";
        assert_eq!(name.len(), name.to_lowercase().len());
        assert_eq!(found(name, "é").map(|at| &name[at]), Some("é"));
        assert_eq!(found(name, "ß").map(|at| &name[at]), Some("\u{1e9e}"));
        assert_eq!(found("My Report", "REP").map(|at| &"My Report"[at]), Some("Rep"));
        assert_eq!(found("aab", "ab"), Some(1..3));
        assert_eq!(found("x", "xy"), None);
        assert_eq!(found("x", ""), None);
    }
}
