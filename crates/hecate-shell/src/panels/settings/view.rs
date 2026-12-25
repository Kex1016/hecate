//! Drawing the dashboard's settings page: the title and grep prompt, the `ls` rail, the page as
//! `cat <page>.toml`, the nav.

use haiiro_iced::iced;
use haiiro_iced::tokens::{CH, Role};
use haiiro_iced::{
    Frame, Ink, InkButton, ListRow, Pixelate, PromptLine, TextInput, Toggle, body, caption, deco, draw, hint,
    hr, scroll, segmented, spin, text,
};
use iced::widget::{Column, Row, Space, column, container, mouse_area, row, stack};
use iced::{Alignment, Element, Length, Padding};

use super::items::{Btn, Control, Entry, Setting};
use super::model::{self, Body, Line, Page};
use super::{EDIT_ID, GREP_ID, Message, PAGE_SCROLL, RAIL_SCROLL, Settings, Zone, home, search, source};
use crate::core::panel::Ctx;
use crate::panels::{common, distro_logo, pad};

pub fn view<'a>(s: &'a Settings, ctx: &'a Ctx) -> Element<'a, Message> {
    let reduced = common::reduced_motion(ctx);
    let wallpaper_mode = s.get("background.mode").as_str() == Some("wallpaper");
    let small = small(ctx);
    let body_ = if s.home {
        home::view(s, ctx)
    } else {
        settings_page(s, ctx)
    };
    let nav = nav(s, wallpaper_mode, small);
    let content = column![body_, nav]
        .spacing(if small { 8. } else { 18. })
        .width(Length::Fill)
        .height(Length::Fill);
    let content = container(content).padding(if small {
        Padding {
            top: 10.,
            right: SMALL_SIDE,
            bottom: 8.,
            left: SMALL_SIDE,
        }
    } else {
        Padding {
            top: 32.,
            right: 50.,
            bottom: 24.,
            left: 50.,
        }
    });
    stack(vec![
        common::veil(true, None),
        Pixelate::new(content, s.open)
            .reduced_motion(reduced)
            .on_closed(Message::Closed)
            .into(),
    ])
    .into()
}

/// Whether the dashboard is laid out compact: the screen is small in the panel's units, which
/// larger text makes it. No display title, smaller margins and rail, one column.
pub(crate) fn compact(width: f32, height: f32, scale: f32) -> bool {
    scale > 1. && (height < 800. || width < 1400.)
}

pub(crate) fn small(ctx: &Ctx) -> bool {
    let (width, height) = crate::panels::session::screen(ctx);
    compact(width, height, haiiro_iced::access::scale())
}

/// Whether the home page's four columns don't fit, at any text size: its blocks would lie over each
/// other or be cut off at the bottom. It takes two columns then, and scrolls. `logo` is how wide a
/// distribution's logo is drawn, where there is one.
pub(crate) fn two_column_home(width: f32, height: f32, logo: Option<f32>) -> bool {
    // The system block has 12 of the columns' 41 parts, beside the screen's margins and the gaps.
    // With a logo it holds that, a gap, hecate's moon beside the wordmark, and its own padding.
    let system = logo.map_or(0., |logo| logo + 32. + 240. + 56.);
    width < (system * 41. / 12. + 196.).max(1680.) || height < 1000.
}

/// The margin at the sides, the rail's width and the gap to the page, compact.
const SMALL_SIDE: f32 = 16.;
const SMALL_RAIL: f32 = 232.;
const SMALL_GAP: f32 = 16.;

/// The width a page's columns get.
pub(crate) fn page_width(ctx: &Ctx) -> f32 {
    let (width, _) = crate::panels::session::screen(ctx);
    let around = if small(ctx) {
        2. * SMALL_SIDE + SMALL_RAIL + SMALL_GAP
    } else {
        2. * 50. + 280. + 24.
    };
    // the page's frame and its padding
    width - around - 40.
}

fn nav<'a>(s: &'a Settings, wallpaper_mode: bool, small: bool) -> Element<'a, Message> {
    let items: &[&str] = if wallpaper_mode {
        &["home", "settings", "wallpapers", "media"]
    } else {
        &["home", "settings", "media"]
    };
    let current = if s.home { "home" } else { "settings" };
    let mut words = Row::new().spacing(32.).align_y(Alignment::Center);
    for w in items {
        let on = *w == current;
        let msg = match *w {
            "home" => Message::Go(true),
            "settings" => Message::Go(false),
            other => Message::OpenPanel(if other == "media" { "media" } else { "wallpapers" }),
        };
        let size = if small { Role::Body } else { Role::Nav };
        let word = deco(text(size, *w).ink(if on { Ink::Text } else { Ink::Pine }))
            .padding([0., if on { CH * 2.0 * 4.0 / 4.0 * 2.0 } else { 0. }])
            .under(move |r, b| {
                if on {
                    draw::rect(r, b, Ink::Pine)
                }
            });
        words = words.push(mouse_area(word).on_press(msg));
    }
    let right: Element<'a, Message> = if small {
        hint("esc", "close")
    } else if s.home {
        row![
            hint("tab", "next page ·"),
            caption("type to search settings ·").ink(Ink::InkMuted),
            hint("esc", "close"),
        ]
        .spacing(CH)
        .align_y(Alignment::Center)
        .into()
    } else {
        caption("no theme page: haiiro is the theme")
            .ink(Ink::InkMuted)
            .into()
    };
    row![words, Space::new().width(Length::Fill), right]
        .align_y(Alignment::Center)
        .into()
}

fn settings_page<'a>(s: &'a Settings, ctx: &'a Ctx) -> Element<'a, Message> {
    let prompt: Element<'a, Message> = row![
        PromptLine::shell("~/settings", "grep"),
        TextInput::new(&s.query)
            .id(GREP_ID)
            .on_input(Message::Query)
            .on_submit(Message::Hit(s.hit))
            .width(Length::Fixed(CH * 24.)),
    ]
    .spacing(CH)
    .align_y(Alignment::Center)
    .into();
    let small = small(ctx);
    let title: Element<'a, Message> = if small {
        row![Space::new().width(Length::Fill), prompt].into()
    } else {
        row![
            container(haiiro_iced::shell::display_title("settings", 120.)).width(Length::Fill),
            container(prompt)
                .padding(Padding {
                    bottom: 12.,
                    ..Padding::ZERO
                })
                .width(Length::Fixed(420.)),
        ]
        .align_y(Alignment::End)
        .into()
    };
    let panes = row![rail(s, small), page_window(s, ctx)]
        .spacing(if small { SMALL_GAP } else { 24. })
        .height(Length::Fill);
    column![title, panes]
        .spacing(if small { 8. } else { 18. })
        .height(Length::Fill)
        .into()
}

/// A rail row `depth` steps in. Its marker goes in with the text, so the band of the selected
/// row keeps the rail's width.
fn indented<'a>(r: ListRow<'a, Message>, depth: u8, selected: bool) -> ListRow<'a, Message> {
    if depth == 0 {
        return r;
    }
    let glyph = if selected { "»" } else { "" };
    r.marker("", Ink::Rose).leading(row![
        Space::new().width(CH * 2.5 * f32::from(depth - 1)),
        body(glyph).ink(Ink::Rose).width(CH)
    ])
}

fn rail<'a>(s: &'a Settings, small: bool) -> Element<'a, Message> {
    let mut col = Column::new().width(Length::Fill);
    let current = s.current_page();
    for line in model::rail(s.is_hecate, current.id) {
        let row: Element<'a, Message> = match line {
            Line::Rule => hr(),
            Line::Group {
                name,
                open,
                pages,
                first,
            } => {
                let row = ListRow::new(name).tab_stop(false);
                if open {
                    row.label_ink(Ink::Foam).marker("▾", Ink::Foam).into()
                } else {
                    row.label_ink(Ink::Subtle)
                        .marker("▸", Ink::InkMuted)
                        .meta(pages.to_string())
                        .on_press(Message::Select(first.to_owned()))
                        .into()
                }
            }
            Line::Fold { name, open, first } => {
                let mut row = indented(ListRow::new(name), 1, false)
                    .tab_stop(false)
                    .on_press(Message::Select(first.to_owned()));
                if open {
                    row = row.label_ink(Ink::Foam);
                } else {
                    let meta = match name {
                        "network" => s.ley.meta("network"),
                        _ => model::page_by_id(first).map(|p| s.meta(p)).unwrap_or_default(),
                    };
                    if !meta.is_empty() {
                        row = row.meta(meta);
                    }
                }
                row.into()
            }
            Line::Page { id, depth } => {
                let Some(page) = model::page_by_id(id) else {
                    continue;
                };
                let selected = id == current.id;
                let mut row = indented(ListRow::new(model::label(id)), depth, selected)
                    .selected(selected)
                    .tab_stop(false)
                    .on_press(Message::Select(id.to_owned()));
                let meta = s.meta(page);
                if !meta.is_empty() {
                    row = row.meta(meta);
                }
                row.into()
            }
        };
        col = col.push(row);
    }
    Frame::new()
        .label("ls")
        .width(if small { SMALL_RAIL } else { 280. })
        .height(Length::Fill)
        .push(scroll(col).id(RAIL_SCROLL).height(Length::Fill))
        .into()
}

fn page_window<'a>(s: &'a Settings, ctx: &'a Ctx) -> Element<'a, Message> {
    let searching = !s.query.is_empty();
    let page = s.current_page();
    if !searching && let Some(p) = s.ley_page() {
        let pad_on = s.ley.pad_mode;
        let mut f = Frame::new()
            .label(s.ley.label(p))
            .width(Length::Fill)
            .height(Length::Fill);
        if !pad_on {
            let hints = s.ley.hints(p);
            for (k, d) in fitting(&hints, hint_room(ctx)) {
                f = f.foot(hint(k, d));
            }
        }
        // no room beside the hints for the page's note
        if !small(ctx) {
            f = f.foot_right(caption(page.note).ink(Ink::InkMuted).truncate());
        }
        return f
            .push(s.ley.view(p, pad_on, pad::kind(ctx)).map(Message::Ley))
            .into();
    }
    let label = if searching {
        format!("grep -ri \"{}\"", s.query)
    } else {
        format!("cat {}.toml", page.id.replace(' ', "-"))
    };
    let mut f = Frame::new().label(label).width(Length::Fill).height(Length::Fill);
    if searching {
        let results = s.results();
        f = f
            .foot(hint("↑↓", "move"))
            .foot(hint("enter", "open"))
            .foot(hint("esc", "back"))
            .foot_right(caption(format!("{} found", results.len())).ink(Ink::InkMuted));
        f = f.push(results_list(s, &results));
    } else {
        let hints: &[(&str, &str)] = if page.id == "displays" {
            super::orrery::view::hints(&s.orrery)
        } else if page.id == "calendars" {
            &[
                ("enter", "edit account"),
                ("space", "show/hide"),
                ("r", "sync now"),
            ]
        } else {
            &[
                ("↑↓", "move"),
                ("space", "toggle"),
                ("←→", "choose"),
                ("/", "search"),
            ]
        };
        let hints = match page.body {
            Body::Slot(id) if s.slots.draws(id) => s.slots.hints(id),
            _ => hints,
        };
        for (k, d) in fitting(hints, hint_room(ctx)) {
            f = f.foot(hint(k, d));
        }
        if s.zone == Zone::Page
            && let Some(row) = s.setting(&s.cursor)
        {
            if row.reset.is_some() {
                f = f.foot(hint("x", "back to nix"));
            }
            if row.option.is_some() {
                f = f
                    .foot(hint("y", "copy the option"))
                    .foot(hint("enter", "open its file"));
            }
        }
        // no room beside the hints for the page's note
        if !small(ctx) {
            f = f.foot_right(caption(page.note).ink(Ink::InkMuted).truncate());
        }
        f = match page.body {
            Body::Slot(id) if s.slots.draws(id) => f.push(s.slots.view(id, s, ctx).map(Message::Slot)),
            _ => f.push(page_body(s, page)),
        };
    }
    f.into()
}

fn results_list<'a>(s: &'a Settings, results: &[search::Hit]) -> Element<'a, Message> {
    if results.is_empty() {
        return haiiro_iced::shell::narration(
            "Nothing by that name. haiiro has no theme to search for, if that is what you wanted.",
            false,
        );
    }
    let mut col = Column::new().width(Length::Fill);
    for (i, h) in results.iter().enumerate() {
        let label = if h.is_page {
            h.page.to_owned()
        } else {
            h.label.clone()
        };
        let r = ListRow::new(label)
            .meta(search::meta(h))
            .selected(i == s.hit)
            .tab_stop(false)
            .on_press(Message::Hit(i));
        col = col.push(mouse_area(Element::from(r)).on_enter(Message::HoverHit(i)));
    }
    scroll(col).height(Length::Fill).into()
}

/// The row with the keys.
pub(crate) const PAGE_CURSOR: &str = "settings-page-cursor";

/// How wide a page's row of hints may be.
fn hint_room(ctx: &Ctx) -> f32 {
    if small(ctx) {
        page_width(ctx) + 24.
    } else {
        f32::INFINITY
    }
}

/// The first hints that fit in `room`, whole: a foot doesn't wrap.
fn fitting<'h, K: AsRef<str>>(
    hints: &'h [(K, &'h str)],
    room: f32,
) -> impl Iterator<Item = (&'h str, &'h str)> {
    let mut used = 0.;
    hints
        .iter()
        .map(|(k, d)| (k.as_ref(), *d))
        .take_while(move |(k, d)| {
            // about what the key's box, the word and the gap take
            used += (k.chars().count() + d.chars().count()) as f32 * 7. + 30.;
            used <= room
        })
}

/// Between the columns of a page.
pub(crate) const COLUMN_GAP: f32 = 40.;

fn page_body<'a>(s: &'a Settings, page: &'static Page) -> Element<'a, Message> {
    if page.id == "displays" && s.is_hecate {
        return super::orrery::view::body(s);
    }
    let columns = s.columns();
    let mut cols: Vec<(Element<'a, Message>, u16)> = Vec::new();
    for col in columns {
        let mut c = Column::new().width(Length::FillPortion(1));
        let mut first = true;
        let mut after_heading = false;
        for entry in col {
            match entry {
                Entry::Section(t) => {
                    c = c.push(haiiro_iced::shell::heading(t, first));
                    after_heading = true;
                }
                Entry::Note { text: t, ink, code } => {
                    let line = text(if code { Role::Code } else { Role::Body }, t)
                        .ink(ink)
                        .wrap()
                        .width(Length::Fill);
                    c = c.push(container(line).padding([4., 8.]));
                    after_heading = false;
                }
                Entry::Setting(set) => {
                    c = c.push(setting(s, *set, after_heading));
                    after_heading = false;
                }
                Entry::Actions(buttons) => {
                    c = c.push(actions(buttons));
                    after_heading = false;
                }
            }
            first = false;
        }
        cols.push((c.into(), 1));
    }
    let cols = common::sides(cols, COLUMN_GAP);
    let body: Element<'a, Message> = if page.id == "about" {
        column![about_mark(s), cols].width(Length::Fill).into()
    } else {
        cols
    };
    scroll(body)
        .id(PAGE_SCROLL)
        .on_scroll(|v| Message::Scrolled(v.absolute_offset().y, v.bounds().height))
        .height(Length::Fill)
        .into()
}

/// The about page's head: the system's mark and name. A distribution's logo when it gives one
/// ([`distro_logo`]) with the distribution's name, else hecate's moon; scaled by whole multiples
/// to about 96px.
fn about_mark<'a>(s: &'a Settings) -> Element<'a, Message> {
    let (logo, name, line) = match distro_logo::distro() {
        Some(l) if !s.info.distro.is_empty() => (l, s.info.distro.clone(), "running hecate, drawn in haiiro"),
        Some(l) => (l, "hecate".to_owned(), "running hecate, drawn in haiiro"),
        None => (
            distro_logo::moon(),
            "hecate".to_owned(),
            "a Wayland compositor and shell, drawn in haiiro",
        ),
    };
    let scale = distro_logo::scale_for(logo, 96., 4);
    let words = column![
        text(Role::Nav, name).ink(Ink::Text),
        caption(line).ink(Ink::InkMuted).wrap()
    ]
    .spacing(4.);
    container(
        row![distro_logo::view(logo, scale), words]
            .spacing(24.)
            .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 8.,
        right: 8.,
        bottom: 16.,
        left: 8.,
    })
    .into()
}

fn actions<'a>(buttons: Vec<(Btn, super::items::Op)>) -> Element<'a, Message> {
    let mut r = Row::new().spacing(8.);
    for (b, op) in buttons {
        r = r.push(
            InkButton::new(b.label)
                .ink(b.ink)
                .disabled(!b.enabled)
                .on_press(Message::Action(op)),
        );
    }
    container(r).padding([10., 8.]).into()
}

/// One row: the name and description left, the control right, a hairline above, the band and
/// the rose `»` while the cursor is on it.
pub(crate) fn setting<'a>(s: &'a Settings, set: Setting, first: bool) -> Element<'a, Message> {
    let selected = s.zone == Zone::Page && s.cursor == set.id;
    let dim = if set.enabled { 1.0 } else { 0.55 };
    let name: Element<'a, Message> = if set.name_segs.is_empty() {
        text(Role::Body, set.name.clone())
            .ink(dimmed(Ink::Text, set.enabled))
            .wrap()
            .into()
    } else {
        haiiro_iced::rich(set.name_segs.iter().map(|(t, i)| haiiro_iced::seg(t.clone(), *i)))
    };
    let _ = dim;
    let mut left = Column::new().spacing(2.).width(Length::Fill).push(name);
    if !set.desc.is_empty() {
        left = left.push(
            caption(set.desc.clone())
                .ink(dimmed(set.desc_ink, set.enabled))
                .wrap()
                .width(Length::Fill),
        );
    }
    if let Some(o) = &set.option {
        left = left.push(
            caption(s.options.words(o, selected))
                .ink(Ink::Iris)
                .wrap()
                .width(Length::Fill),
        );
    }
    let control = match set.option {
        Some(_) => body(set.says()).into(),
        None => control(s, &set, selected),
    };
    let control = if set.keys.is_empty() {
        control
    } else {
        let mut keys = Row::new().spacing(12.).align_y(Alignment::Center);
        for key in &set.keys {
            keys = keys.push(haiiro_iced::keycap(key.clone()));
        }
        keys.push(control).into()
    };
    // the mark sits at the row's right end, after the control
    let control = match set.mark {
        Some(mark) => Row::new()
            .spacing(12.)
            .align_y(Alignment::Center)
            .push(control)
            .push(source::badge(mark))
            .into(),
        None => control,
    };
    let r = common::label_row(left, control, 24.);
    let body_ = deco(r).width(Length::Fill).padding(8.).under(move |rd, b| {
        if selected {
            draw::rect(rd, b, Ink::Overlay);
        }
        if !first {
            draw::hline(rd, b.x, b.y, b.width, Ink::InkHairline);
        }
    });
    let marker = text(Role::Body, if selected { "»" } else { "" })
        .ink(Ink::Rose)
        .width(CH);
    let line = row![
        container(marker).padding(Padding {
            top: 8.,
            ..Padding::ZERO
        }),
        body_
    ]
    .width(Length::Fill);
    // what [`common::reveal`] looks for
    if selected {
        container(line).id(PAGE_CURSOR).into()
    } else {
        line.into()
    }
}

fn dimmed(ink: Ink, enabled: bool) -> Ink {
    // the kit has no 55% ink for a plain line: muted stands in for a disabled name
    if enabled {
        ink
    } else if ink == Ink::Text {
        Ink::Subtle
    } else {
        Ink::Muted
    }
}

fn control<'a>(s: &'a Settings, set: &Setting, selected: bool) -> Element<'a, Message> {
    let id = set.id.clone();
    match &set.ctl {
        Control::Toggle {
            on,
            on_text,
            off_text,
        } => {
            let id2 = id.clone();
            Toggle::new(*on)
                .words(on_text.clone(), off_text.clone())
                .on_toggle(move |_| Message::Toggle(id2.clone()))
                .disabled(!set.enabled)
                .into()
        }
        Control::Chip { on, text: t } => {
            let id2 = id.clone();
            Toggle::new(*on)
                .words(t.clone(), t.clone())
                .on_toggle(move |_| Message::Toggle(id2.clone()))
                .disabled(!set.enabled)
                .into()
        }
        Control::Segments {
            labels,
            selected: sel,
        } => {
            let id2 = id.clone();
            let el: Element<'a, Message> =
                segmented(labels.clone(), *sel, move |i| Message::Pick(id2.clone(), i));
            if set.enabled { el } else { mouse_area(el).into() }
        }
        // Off with the row it belongs to: the same shape, and nothing to press.
        Control::Spin { text: t } if !set.enabled => {
            let word = |t: String, ink| body(t).ink(ink);
            let width = CH * t.chars().count().max(6) as f32;
            row![
                word("‹".into(), Ink::Muted),
                word(t.clone(), Ink::Subtle).width(width).center(),
                word("›".into(), Ink::Muted)
            ]
            .spacing(CH)
            .into()
        }
        Control::Spin { text: t } => {
            let id2 = id.clone();
            spin(t.clone(), 6, move |d| Message::Step(id2.clone(), 0, d))
        }
        Control::Sound { name } => {
            let id2 = id.clone();
            let heard = name.clone();
            row![
                spin(name.clone(), 6, move |d| Message::Step(id2.clone(), 0, d)),
                haiiro_iced::InkButton::new("hear it")
                    .muted()
                    .on_press(Message::Hear(heard)),
            ]
            .spacing(16.)
            .align_y(iced::Alignment::Center)
            .into()
        }
        Control::Pair { a, b } => {
            let (i1, i2) = (id.clone(), id);
            row![
                spin(a.clone(), 8, move |d| Message::Step(i1.clone(), 0, d)),
                spin(b.clone(), 8, move |d| Message::Step(i2.clone(), 1, d)),
            ]
            .spacing(8.)
            .into()
        }
        Control::Text {
            value,
            placeholder,
            columns,
            secret,
            ..
        } => {
            let current = match &s.edit {
                Some((e, t)) if *e == set.id => t.as_str(),
                _ => value.as_str(),
            };
            let (i1, i2) = (id.clone(), id);
            let mut input = TextInput::new(current)
                .placeholder(placeholder.clone())
                .disabled(!set.enabled)
                .on_input(move |t| Message::Input(i1.clone(), t))
                .on_submit(Message::Commit(i2))
                .width(Length::Fixed(CH * *columns as f32 + 20.));
            if selected {
                input = input.id(EDIT_ID);
            }
            if *secret {
                input = input.secret();
            }
            input.into()
        }
        Control::Buttons { lead, buttons } => {
            let mut r = Row::new().spacing(12.).align_y(Alignment::Center);
            if let Some((t, ink)) = lead
                && !t.is_empty()
            {
                r = r.push(caption(t.clone()).ink(*ink));
            }
            let flat = lead.is_some();
            for (i, b) in buttons.iter().enumerate() {
                let mut btn = InkButton::new(b.label.clone())
                    .ink(b.ink)
                    .disabled(!set.enabled)
                    .show_focus(selected && s.sub == i)
                    .on_press(Message::Press(id.clone(), i));
                if flat {
                    btn = btn.flat();
                }
                r = r.push(btn);
            }
            r.into()
        }
        Control::Apps(ids) if ids.is_empty() => body("none").ink(Ink::Subtle).into(),
        Control::Apps(ids) => {
            let icon = |(i, app): (usize, &String)| {
                let on = selected && s.sub == i;
                let icon = deco(s.pins.pin_icon(app, set.enabled))
                    .padding(4.)
                    .over(move |r, b| {
                        if on {
                            draw::outline(r, b, 2., Ink::Foam);
                        }
                    });
                mouse_area(icon).on_press(Message::Press(id.clone(), i)).into()
            };
            Row::with_children(ids.iter().enumerate().map(icon))
                .spacing(4.)
                .wrap()
                .into()
        }
        Control::Info { text: t } => body(if t.is_empty() { "…".to_owned() } else { t.clone() })
            .ink(Ink::Subtle)
            .truncate()
            .into(),
    }
}

// ── where a row is, for keeping it in view ───────────────────────────────────────────────

/// An estimate of the height of one entry in a column `width` wide.
fn height_of(e: &Entry, width: f32, first: bool, after_heading: bool) -> f32 {
    let lines = |t: &str, ch: f32, w: f32| -> f32 {
        let per = (w / ch).floor().max(8.0) as usize;
        t.chars().count().div_ceil(per).max(1) as f32
    };
    match e {
        Entry::Section(_) => (if first { 4.0 } else { 14.0 }) + 18.0 + 6.0,
        Entry::Note { text: t, code, .. } => {
            let (ch, line) = if *code { (7.0, 16.0) } else { (8.0, 18.0) };
            8.0 + lines(t, ch, width - 16.0) * line
        }
        Entry::Setting(set) => {
            let left = (width - 16.0) * 0.6;
            let desc = if set.desc.is_empty() {
                0.0
            } else {
                2.0 + lines(&set.desc, 6.0, left) * 14.0
            };
            let h = (18.0 + desc).max(match set.ctl {
                Control::Buttons { .. } | Control::Text { .. } => 30.0,
                _ => 18.0,
            });
            16.0 + h + if after_heading { 0.0 } else { 1.0 }
        }
        Entry::Actions(_) => 20.0 + 30.0,
    }
}

/// The top and bottom of the row `id` in its column.
pub fn row_span(columns: &[Vec<Entry>], id: &str, width: f32) -> Option<(f32, f32)> {
    for col in columns {
        let mut y = 0.0;
        let mut after_heading = false;
        for (i, e) in col.iter().enumerate() {
            let h = height_of(e, width, i == 0, after_heading);
            if let Entry::Setting(set) = e
                && set.id == id
            {
                return Some((y, y + h));
            }
            after_heading = matches!(e, Entry::Section(_));
            y += h;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_home_page_has_four_columns_only_where_they_fit() {
        for (w, h) in [(1366., 768.), (1280., 1024.), (1600., 900.), (1536., 864.)] {
            assert!(two_column_home(w, h, None), "{w}x{h}");
        }
        for (w, h) in [(1920., 1080.), (1680., 1050.), (2560., 1440.)] {
            assert!(!two_column_home(w, h, None), "{w}x{h}");
        }
        // CakeOS's card is as wide as the moon it pushes beside the wordmark
        assert!(two_column_home(1680., 1050., Some(176.)));
        assert!(!two_column_home(1920., 1080., Some(176.)));
    }

    #[test]
    fn compact_only_for_larger_text_on_a_small_screen() {
        // 1366x768 and 1920x1080, in panel units at each text size
        assert!(!compact(1366., 768., 1.));
        assert!(compact(1366. / 1.5, 768. / 1.5, 1.5));
        assert!(compact(683., 384., 2.));
        assert!(compact(960., 540., 2.));
        assert!(!compact(2560., 1440., 1.5));
    }

    #[test]
    fn hints_are_dropped_whole() {
        let hints = [("j k", "row"), ("enter", "up / down"), ("x", "exit node")];
        assert_eq!(fitting(&hints, f32::INFINITY).count(), 3);
        assert_eq!(fitting(&hints, 250.).count(), 2);
        assert_eq!(fitting(&hints, 10.).count(), 0);
    }
}
