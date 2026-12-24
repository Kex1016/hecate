//! Lens's look: the board `Lens` (`lens: record`, `lens: who is looking`, `lens: library`), the
//! record and who windows stacked on the left, the library on the right, under the bar on the
//! checker veil. The window that has the keys has the pine frame; the others sit in subtle.

use haiiro_iced::iced;
use haiiro_iced::text::{Seg, seg};
use haiiro_iced::tokens::BAR_HEIGHT;
use haiiro_iced::{
    Dith, Frame, Ink, InkButton, Pixelate, PromptLine, TextInput, badge, dith, hint, hr, keycap, press,
    segmented,
};
use iced::widget::{Column, Row, Space, column, container, image, mouse_area, row, stack};
use iced::{Alignment, Border, Element, Length, Padding};

use super::model::{self, Dot, Looker, Source};
use super::{COLUMNS, FILTER, LIBRARY_LIST, Lens, Message, Section, WHO_LIST};
use crate::core::panel::Ctx;
use crate::core::surfaces::SurfaceKey;
use crate::panels::common;

/// A row of "who is looking": two lines and the padding.
pub const WHO_ROW: f32 = 58.;
/// A library tile's picture.
const TILE_W: f32 = 190.;
const TILE_H: f32 = 107.;
/// The frame's padding and the tiles' borders, out of a window's width.
const INSET: f32 = 48. + 4. * COLUMNS as f32 + 10. * (COLUMNS as f32 - 1.);
/// A library row: the picture, its caption and the gap.
pub const TILE_ROW: f32 = TILE_H + 24. + 8.;
/// Library rows shown before it scrolls.
const LIBRARY_ROWS: usize = 3;
/// From the bar's bottom edge.
const TOP: f32 = 50.;
const LEFT_W: f32 = 620.;
const RIGHT_W: f32 = 650.;
const GAP: f32 = 30.;

pub fn view<'a>(l: &'a Lens, surface: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
    let logical = surface
        .output
        .as_ref()
        .and_then(|o| ctx.compositor.outputs.get(o))
        .and_then(|o| o.logical.as_ref());
    let (screen_w, screen_h) = logical.map_or((1920., 1080.), |g| {
        use haiiro_iced::access::px;
        (px(g.width as f32), px(g.height as f32))
    });
    // the board's widths where they fit, else the same shares of the screen
    let room = (screen_w - 2. * GAP).max(640.);
    let (left_w, right_w) = if room >= LEFT_W + RIGHT_W + GAP {
        (LEFT_W, RIGHT_W)
    } else {
        let left = ((room - GAP) * LEFT_W / (LEFT_W + RIGHT_W)).floor();
        (left, room - GAP - left)
    };
    // what the left column leaves for the list of who is looking
    let who_max = (screen_h - BAR_HEIGHT - TOP - 420.).clamp(WHO_ROW * 2., WHO_ROW * 5.);

    let layout = row![
        column![record(l, ctx, left_w), who(l, ctx, left_w, who_max)].spacing(GAP),
        library(l, right_w),
    ]
    .spacing(GAP)
    .align_y(Alignment::Start);
    let layout = common::drawn(layout, l.generation, Message::Drawn);
    let shown = Pixelate::new(layout, l.open)
        .reduced_motion(common::reduced_motion(ctx))
        .on_closed(Message::Closed);
    let veil = column![
        Space::new().height(BAR_HEIGHT),
        common::veil(false, l.open.then_some(Message::Close)),
    ];
    // scrolls when larger text makes the windows taller than the screen
    let body = container(haiiro_iced::scroll(shown).height(Length::Shrink))
        .padding(Padding {
            top: BAR_HEIGHT + TOP,
            ..Padding::ZERO
        })
        .width(Length::Fill)
        .align_x(Alignment::Center);
    stack![veil, body].into()
}

/// The frame of a window: pine while it has the keys.
fn tone(l: &Lens, section: Section) -> Ink {
    if l.section == section {
        Ink::Pine
    } else {
        Ink::Subtle
    }
}

fn cap<'a>(text: impl Into<String>) -> Element<'a, Message> {
    haiiro_iced::caption(text).ink(Ink::InkMuted).into()
}

/// A caption that fills the width it is given and wraps in it.
fn wrapped<'a>(text: impl Into<String>) -> Element<'a, Message> {
    haiiro_iced::caption(text)
        .ink(Ink::InkMuted)
        .wrap()
        .width(Length::Fill)
        .into()
}

// ---- record ------------------------------------------------------------------------------------

fn border(width: f32, color: iced::Color) -> container::Style {
    container::Style {
        border: Border {
            color,
            width,
            radius: 0.into(),
        },
        ..container::Style::default()
    }
}

/// One source tile: its live picture (a screen) or a dither, and what it is.
fn source_tile<'a>(
    l: &'a Lens,
    index: usize,
    s: &Source,
    size: Option<String>,
    width: f32,
) -> Element<'a, Message> {
    let on = l.source == index && l.section == Section::Record;
    let chosen = l.source == index;
    let height = (width * 9. / 16.).round();
    let mut picture: Vec<Element<'a, Message>> = vec![
        dith(if chosen { Dith::Pine } else { Dith::Low })
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
    ];
    if let Source::Screen(name) = s
        && let Some(h) = l.previews.get(name)
    {
        picture.push(
            image(h.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(iced::ContentFit::Cover)
                .into(),
        );
        picture.push(
            container(badge("live", Ink::Love))
                .padding(6.)
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
        );
    }
    let rose: iced::Color = Ink::Rose.into();
    let framed = container(stack(picture).width(Length::Fill).height(Length::Fill))
        .style(move |_| border(2., if chosen { rose } else { iced::Color::TRANSPARENT }))
        .padding(2.)
        .width(Length::Fill)
        .height(height);
    // `DP-1 2560×1440`, as on the board: the name, then the size in a quieter ink
    let mut word = Row::new().spacing(8.).width(Length::Fill).push(
        haiiro_iced::body(s.label())
            .ink(if chosen { Ink::Text } else { Ink::Muted })
            .truncate(),
    );
    // no room for the size beside the name in a narrow tile
    if let Some(size) = size.filter(|_| width >= 170.) {
        word = word.push(haiiro_iced::caption(size).ink(Ink::InkMuted));
    }
    let body = container(column![framed, word].spacing(4.))
        .padding(2.)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: on.then(|| Ink::Overlay.into()),
            ..container::Style::default()
        });
    mouse_area(body)
        .on_press(Message::Source(index))
        .on_double_click(Message::Record)
        .interaction(iced::mouse::Interaction::Pointer)
        .into()
}

fn setrow<'a>(label: &str, control: Element<'a, Message>, note: Option<String>) -> Element<'a, Message> {
    // the name on the left and the switch at the right edge, the note under the name
    let head = Row::new()
        .spacing(16.)
        .align_y(Alignment::Center)
        .push(haiiro_iced::body(label.to_owned()).width(Length::Fill))
        .push(control);
    match note {
        Some(n) => column![head, wrapped(n)].spacing(2.).into(),
        None => head.into(),
    }
}

fn on_off<'a>(on: bool, message: fn(bool) -> Message) -> Element<'a, Message> {
    segmented(["off", "on"], usize::from(on), move |i| message(i == 1))
}

/// The line the record window ends in: what the encoder will be.
fn settings_line(ctx: &Ctx) -> String {
    use hecate_memento_model::{Codec, Container};
    let rec = &ctx.config.screen_record;
    format!(
        "{} {} · {}",
        Codec::from_id(&rec.codec)
            .map(Codec::label)
            .unwrap_or(rec.codec.as_str()),
        Container::from_id(&rec.container)
            .map(Container::id)
            .unwrap_or(rec.container.as_str()),
        rec.quality
    )
}

/// `2560×1440`, for a screen's tile.
fn screen_size(ctx: &Ctx, s: &Source) -> Option<String> {
    let Source::Screen(name) = s else { return None };
    let g = ctx.compositor.outputs.get(name)?.logical.as_ref()?;
    Some(format!("{}×{}", g.width, g.height))
}

fn record<'a>(l: &'a Lens, ctx: &'a Ctx, width: f32) -> Element<'a, Message> {
    let rec = &ctx.config.screen_record;
    let sources = l.sources(ctx);
    let target = sources.get(l.source).map(Source::label).unwrap_or_default();
    let mut frame = Frame::new()
        .label("lens: record")
        .tone(tone(l, Section::Record))
        .width(width)
        .gap(8.);
    frame = frame.push(haiiro_iced::rich(
        PromptLine::new()
            .at()
            .path("~/lens")
            .arrow()
            .cmd("record")
            .arg(target)
            .segments(),
    ));

    if let Some((list, sel)) = &l.picking {
        // which window
        frame = frame.push(cap(
            "which window? it is recorded where it is, even on another workspace",
        ));
        let mut rows = Column::new().spacing(2.).width(Length::Fill);
        for (i, (_, label)) in list.iter().enumerate().take(8) {
            let on = i == *sel;
            rows = rows.push(
                press(
                    row![
                        haiiro_iced::body(if on { "»" } else { "" })
                            .ink(Ink::Rose)
                            .width(16.),
                        haiiro_iced::body(label.clone()).truncate().width(Length::Fill),
                    ]
                    .spacing(8.),
                )
                .width(Length::Fill)
                .padding(Padding::from([3., 8.]))
                .on_press(Message::Window(i))
                .focusable(false)
                .paint(move |r, b, s| {
                    if on {
                        haiiro_iced::draw::rect(r, b, Ink::Overlay);
                    } else if s.hovered {
                        haiiro_iced::draw::rect(r, b, Ink::HighlightMed);
                    }
                }),
            );
        }
        frame = frame.push(rows);
        return frame
            .foot(hint("j k", "window"))
            .foot(hint("enter", "pick"))
            .foot(hint("esc", "back"))
            .into();
    }

    // the tiles
    let tile_w = ((width - 20. - 2. * 10.) / COLUMNS as f32).floor();
    let mut grid = Column::new().spacing(10.).width(Length::Fill);
    for (chunk_at, chunk) in sources.chunks(COLUMNS).enumerate() {
        let mut r = Row::new().spacing(10.).width(Length::Fill);
        for (i, s) in chunk.iter().enumerate() {
            r = r.push(
                container(source_tile(
                    l,
                    chunk_at * COLUMNS + i,
                    s,
                    screen_size(ctx, s),
                    tile_w,
                ))
                .width(Length::FillPortion(1)),
            );
        }
        for _ in chunk.len()..COLUMNS {
            r = r.push(Space::new().width(Length::FillPortion(1)));
        }
        grid = grid.push(r);
    }
    frame = frame.push(grid);

    frame = frame
        .push(setrow(
            "what you hear",
            on_off(rec.system_audio, Message::Hear),
            None,
        ))
        .push(setrow("microphone", on_off(rec.microphone, Message::Mic), None));
    let replay_note = if rec.replay.enable {
        let (w, h) = sources
            .get(l.source)
            .and_then(|s| match s {
                Source::Screen(n) => ctx.compositor.outputs.get(n),
                _ => None,
            })
            .and_then(|o| o.logical.as_ref())
            .map_or((1920, 1080), |g| (g.width, g.height));
        let bytes = crate::services::recorder::options::replay_estimate(rec, w, h);
        format!(
            "{} · save with c here, or the record key",
            model::replay_note(crate::services::recorder::options::replay_seconds(rec), bytes)
        )
    } else {
        "keeps the last moments in memory, saves nothing until you ask".to_owned()
    };
    frame = frame.push(setrow(
        "replay buffer",
        on_off(rec.replay.enable, Message::ReplaySwitch),
        Some(replay_note),
    ));

    // what runs, and the buttons
    if let Some(r) = &l.recorder.recording {
        let clock = hecate_memento_model::clock(r.elapsed(std::time::Instant::now()).as_secs());
        let mut line = format!(
            "recording {} · {clock}{}",
            r.request.label,
            if r.paused() { " · paused" } else { "" }
        );
        if let Some(f) = &r.fallback {
            line.push_str(&format!(" · {f}"));
        }
        frame = frame.push(
            haiiro_iced::body(line)
                .ink(Ink::Love)
                .truncate()
                .width(Length::Fill),
        );
    }
    // what failed while the panel was up, not what failed before it opened
    if let Some((_, e)) = l
        .recorder
        .error
        .as_ref()
        .filter(|(n, _)| Some(*n) != l.error_baseline)
    {
        frame = frame.push(haiiro_iced::caption(e.clone()).ink(Ink::Love));
    }
    let buttons: Element<'a, Message> = if let Some(r) = &l.recorder.recording {
        row![
            InkButton::new("■ stop")
                .love()
                .show_focus(false)
                .on_press(Message::Record),
            keycap("enter"),
            InkButton::new(if r.paused() { "resume" } else { "pause" })
                .show_focus(false)
                .on_press(Message::Pause),
            keycap("p"),
        ]
        .spacing(8.)
        .align_y(Alignment::Center)
        .into()
    } else {
        let armed = l.recorder.replay.armed();
        let clip = format!(
            "save the last {}",
            model::seconds_word(crate::services::recorder::options::replay_seconds(rec))
        );
        let record = row![
            InkButton::new("● record")
                .love()
                .show_focus(false)
                .on_press(Message::Record),
            keycap("enter"),
        ]
        .spacing(8.)
        .align_y(Alignment::Center);
        let save = row![
            InkButton::new(clip)
                .foam()
                .show_focus(false)
                .disabled(!armed)
                .on_press(Message::SaveClip),
            keycap("c"),
        ]
        .spacing(8.)
        .align_y(Alignment::Center);
        // the second button goes under the first where the two do not fit
        row![record, save].spacing(8.).wrap().into()
    };
    let settings = row![
        cap(settings_line(ctx)),
        InkButton::new("settings")
            .flat()
            .show_focus(false)
            .on_press(Message::Settings),
        keycap("s"),
    ]
    .spacing(8.)
    .align_y(Alignment::Center);
    // in a narrower window what the encoder will be goes under the buttons
    frame = if width < LEFT_W {
        frame.push(buttons).push(settings)
    } else {
        frame.push(
            row![buttons, Space::new().width(Length::Fill), settings]
                .spacing(8.)
                .align_y(Alignment::Center),
        )
    };
    frame
        .foot(hint("h l", "source"))
        .foot(hint("a m r", "sound, mic, replay"))
        .foot(hint("p", "pause"))
        .into()
}

// ---- who is looking ------------------------------------------------------------------------------

fn looker_row<'a>(l: &'a Lens, index: usize, who: &Looker) -> Element<'a, Message> {
    let on = l.section == Section::Who && l.who == index;
    let (dot, ink) = match who.dot {
        Dot::Love => ("■", Ink::Love),
        Dot::Gold => ("■", Ink::Gold),
        Dot::Hollow => ("□", Ink::Love),
    };
    let head = row![
        haiiro_iced::body(who.name.clone()).ink(Ink::Text),
        haiiro_iced::body(who.what.clone())
            .ink(Ink::Muted)
            .truncate()
            .width(Length::Fill),
    ]
    .spacing(8.);
    let words = column![head, cap(who.how.clone())]
        .spacing(2.)
        .width(Length::Fill);
    let content = row![
        haiiro_iced::body(if on { "»" } else { "" })
            .ink(Ink::Rose)
            .width(16.),
        haiiro_iced::body(dot).ink(ink),
        words,
        cap(who.since.clone()),
        InkButton::new("stop")
            .love()
            .show_focus(false)
            .on_press(Message::Stop(index)),
    ]
    .spacing(10.)
    .align_y(Alignment::Center);
    let body = container(content)
        .padding(Padding::from([6., 8.]))
        .height(WHO_ROW)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: on.then(|| Ink::Overlay.into()),
            ..container::Style::default()
        });
    mouse_area(body).on_press(Message::Looker(index)).into()
}

fn who<'a>(l: &'a Lens, ctx: &'a Ctx, width: f32, max_height: f32) -> Element<'a, Message> {
    let all = l.lookers(ctx);
    let mut frame = Frame::new()
        .label("lens: who is looking")
        .tone(tone(l, Section::Who))
        .width(width)
        .gap(6.);
    if all.is_empty() {
        frame = frame.push(haiiro_iced::body("nothing is capturing the screen").ink(Ink::Muted));
    } else {
        let rows = Column::with_children(all.iter().enumerate().map(|(i, w)| looker_row(l, i, w)))
            .width(Length::Fill);
        let height = (all.len() as f32 * WHO_ROW).min(max_height);
        frame = frame.push(
            haiiro_iced::list::scroll(rows)
                .id(iced::widget::Id::new(WHO_LIST))
                .height(height)
                .on_scroll(|v| Message::Scrolled(Section::Who, v.absolute_offset().y, v.bounds().height)),
        );
    }
    frame = frame.push(hr()).push(wrapped(model::WHO_NOTE));
    frame
        .foot(hint("j k", "row"))
        .foot(hint("x", "stop"))
        .foot(hint("X", "stop all"))
        .into()
}

// ---- library -------------------------------------------------------------------------------------

/// A library tile's width in a window `width` wide.
fn tile_width(width: f32) -> f32 {
    ((width - INSET) / COLUMNS as f32).floor().min(TILE_W)
}

fn tile<'a>(l: &'a Lens, index: usize, item: &'a model::Item, now: u64, width: f32) -> Element<'a, Message> {
    let on = l.section == Section::Library && l.tile == index;
    let mut picture: Vec<Element<'a, Message>> =
        vec![dith(Dith::Low).width(Length::Fill).height(Length::Fill).into()];
    if let Some(Some(h)) = l.thumbs.get(&item.path) {
        picture.push(
            image(h.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(iced::ContentFit::Cover)
                .into(),
        );
    }
    if let Some(d) = model::badge(item) {
        picture.push(
            container(
                container(haiiro_iced::caption(d))
                    .padding(Padding::from([0., 4.]))
                    .style(|_| container::Style {
                        background: Some(Ink::Base.into()),
                        ..container::Style::default()
                    }),
            )
            .padding(4.)
            .align_right(Length::Fill)
            .align_bottom(Length::Fill)
            .into(),
        );
    }
    let rose: iced::Color = Ink::Rose.into();
    let framed = container(stack(picture).width(width).height(TILE_H))
        .style(move |_| border(2., if on { rose } else { iced::Color::TRANSPARENT }))
        .padding(2.);
    let word = haiiro_iced::caption(model::caption(item, now))
        .ink(if on { Ink::Text } else { Ink::Muted })
        .truncate()
        .width(width);
    let body = container(column![framed, word].spacing(4.)).style(move |_| container::Style {
        background: on.then(|| Ink::Overlay.into()),
        ..container::Style::default()
    });
    mouse_area(body)
        .on_press(Message::Tile(index))
        .on_double_click(Message::OpenTile(index))
        .interaction(iced::mouse::Interaction::Pointer)
        .into()
}

fn library<'a>(l: &'a Lens, width: f32) -> Element<'a, Message> {
    let items = l.items();
    let now = super::now_unix();
    let mut frame = Frame::new()
        .label("lens: library")
        .tone(tone(l, Section::Library))
        .width(width)
        .gap(8.);
    let mut prompt: Vec<Seg> = PromptLine::new()
        .at()
        .path("~/lens")
        .arrow()
        .cmd("ls")
        .arg("-t")
        .segments();
    if l.filtering || !l.filter.is_empty() {
        prompt.push(seg(" | grep ", Ink::Gold));
        frame = frame.push(
            row![
                haiiro_iced::rich(prompt),
                TextInput::new(&l.filter)
                    .id(FILTER)
                    .show_focus(false)
                    .on_input(Message::Filter),
            ]
            .align_y(Alignment::Center),
        );
    } else {
        frame = frame.push(haiiro_iced::rich(prompt));
    }

    if items.is_empty() {
        let words = if !l.scanned {
            "reading the folders…"
        } else if l.filter.trim().is_empty() {
            "nothing recorded or captured yet"
        } else {
            "nothing matches"
        };
        frame = frame.push(haiiro_iced::body(words).ink(Ink::Muted));
    } else {
        let per_row = COLUMNS;
        let mut grid = Column::new().spacing(8.).width(Length::Fill);
        for (row_at, chunk) in items.chunks(per_row).enumerate() {
            let mut r = Row::new().spacing(10.);
            for (i, item) in chunk.iter().enumerate() {
                r = r.push(tile(l, row_at * per_row + i, item, now, tile_width(width)));
            }
            grid = grid.push(r);
        }
        let rows = items.len().div_ceil(per_row).min(LIBRARY_ROWS) as f32;
        frame = frame.push(
            haiiro_iced::list::scroll(grid)
                .id(iced::widget::Id::new(LIBRARY_LIST))
                .height(rows * TILE_ROW)
                .on_scroll(|v| Message::Scrolled(Section::Library, v.absolute_offset().y, v.bounds().height)),
        );
        frame = frame.push(hr());
        if let Some(item) = items.get(l.tile) {
            frame = frame.push(
                row![
                    haiiro_iced::body(item.name()).truncate().width(Length::Fill),
                    cap(model::details(item)),
                ]
                .spacing(16.),
            );
        }
    }
    if let Some((words, error)) = &l.status {
        frame =
            frame.push(haiiro_iced::caption(words.clone()).ink(if *error { Ink::Love } else { Ink::Foam }));
    }
    let hints = [
        ("enter", "open in scry"),
        ("s", "show in files"),
        ("y", "copy"),
        ("d", "trash"),
        ("/", "filter"),
    ];
    if width < RIGHT_W {
        // the foot does not wrap: in a narrower window the hints go in the body
        let mut row = Row::new().spacing(16.);
        for (key, does) in hints {
            row = row.push(hint(key, does));
        }
        frame = frame.push(hr()).push(row.wrap());
    } else {
        for (key, does) in hints {
            frame = frame.foot(hint(key, does));
        }
    }
    frame.into()
}
