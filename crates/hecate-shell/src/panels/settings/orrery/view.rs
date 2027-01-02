//! Drawing Orrery: the canvas of tiles to scale, the selected screen's line and rows, and the
//! bar at the foot ("this desk", or "keep these settings?"). The identify labels too.

use haiiro_iced::iced;
use haiiro_iced::tokens::Role;
use haiiro_iced::{Ink, InkButton, caption, deco, draw, rich, seg, text};
use iced::widget::{Column, Row, Space, Stack, column, container, mouse_area, pin, responsive, row};
use iced::{Alignment, Color, Element, Length, Padding, Point, Rectangle, Size};

use super::layout::{self, Rect, SnapLine};
use super::{Fit, Msg, Orrery};
use crate::panels::common;
use crate::panels::settings::items::Entry;
use crate::panels::settings::{Message, Settings};

/// The canvas's height.
pub const CANVAS_H: f32 = 270.0;
/// Room at the canvas's foot for its hint line.
const HINT_H: f64 = 26.0;

fn m(msg: Msg) -> Message {
    Message::Orrery(msg)
}

/// The page: canvas, the screen's line, its rows, the bar.
pub fn body<'a>(s: &'a Settings) -> Element<'a, Message> {
    let o = &s.orrery;
    let canvas = container(responsive(move |size| canvas(o, size)))
        .width(Length::Fill)
        .height(Length::Fixed(CANVAS_H));
    let mut col = Column::new().spacing(10.).width(Length::Fill).push(canvas);
    if let Some(sel) = o.selected() {
        let (title, rest) = super::header(sel);
        col = col.push(
            container(
                row![
                    text(Role::Nav, title).ink(Ink::Foam).size(20.),
                    caption(rest).ink(Ink::Subtle)
                ]
                .spacing(18.)
                .align_y(Alignment::Center),
            )
            .padding([2., 8.]),
        );
    }
    let mut rows = Column::new().width(Length::Fill);
    for (k, e) in super::rows(o).into_iter().enumerate() {
        match e {
            Entry::Setting(set) => rows = rows.push(crate::panels::settings::view::setting(s, *set, k == 0)),
            Entry::Note { text: t, ink, .. } => {
                rows = rows.push(container(text(Role::Code, t).ink(ink)).padding([4., 8.]));
            }
            _ => {}
        }
    }
    col = col.push(
        haiiro_iced::scroll(rows)
            .id(crate::panels::settings::PAGE_SCROLL)
            .on_scroll(|v| Message::Scrolled(v.absolute_offset().y, v.bounds().height))
            .height(Length::Fill),
    );
    if let Some((note, ink)) = &o.note {
        col = col.push(container(caption(note.clone()).ink(*ink).wrap()).padding([0., 8.]));
    }
    col = col.push(if o.pending.is_some() {
        keep_bar(o)
    } else {
        desk_bar(o)
    });
    col.height(Length::Fill).into()
}

/// The gold accent bar the board puts left of both bars.
fn accent_bar<'a>(content: Element<'a, Message>) -> Element<'a, Message> {
    deco(container(content).padding(Padding {
        top: 8.,
        right: 12.,
        bottom: 8.,
        left: 18.,
    }))
    .width(Length::Fill)
    .under(|r, b| {
        draw::rect(r, b, Ink::Overlay);
        draw::rect(
            r,
            Rectangle::new(b.position(), Size::new(3., b.height)),
            Ink::Gold,
        );
    })
    .into()
}

fn desk_bar<'a>(o: &'a Orrery) -> Element<'a, Message> {
    let n = o.screens.len();
    let screens = if n == 1 {
        "1 screen".to_owned()
    } else {
        format!("{n} screens")
    };
    let what = if !o.desk.file {
        format!(" · {screens}; the output state file is off, so changes last until hecate restarts")
    } else if o.desk.remembered {
        format!(" · {screens}, remembered by make and serial, applied whenever these are plugged in")
    } else {
        format!(" · {screens}, not remembered yet: what you apply and keep is kept for these")
    };
    let mut r = Row::new()
        .spacing(12.)
        .align_y(Alignment::Center)
        .push(rich([seg("this desk", Ink::Text), seg(what, Ink::Subtle)]))
        .push(Space::new().width(Length::Fill));
    if o.edited() {
        r = r.push(InkButton::new("apply enter").gold().on_press(m(Msg::Apply)));
    }
    r = r.push(
        InkButton::new("reset to the Nix defaults")
            .muted()
            .disabled(o.busy || !o.desk.file)
            .on_press(m(Msg::Reset)),
    );
    let mut col = Column::new().push(accent_bar(r.into()));
    if let Some(e) = &o.desk.error {
        col = col.push(container(caption(format!("outputs.toml: {e}")).ink(Ink::Love)).padding([2., 8.]));
    }
    col.into()
}

fn keep_bar<'a>(o: &'a Orrery) -> Element<'a, Message> {
    let (left, gone) = o.countdown().unwrap_or((15, 0.0));
    let track =
        deco(Space::new().width(Length::Fixed(220.)).height(Length::Fixed(12.))).under(move |r, b| {
            draw::outline(r, b, 1., Ink::Subtle);
            let w = (b.width - 4.) * gone.clamp(0., 1.);
            draw::rect(
                r,
                Rectangle::new(
                    Point::new(b.x + 2., b.y + 2.),
                    Size::new(w.max(0.), b.height - 4.),
                ),
                Ink::Gold,
            );
        });
    let busy = o.busy || o.pending.as_ref().is_some_and(|p| p.answered);
    let words: Element<'a, Message> = if o.busy {
        rich([
            seg("applying… ", Ink::Gold),
            seg("the timer starts once the screens changed", Ink::Subtle),
        ])
    } else {
        rich([
            seg("keep these settings?", Ink::Gold),
            seg("  going back in ", Ink::Text),
            seg(left.to_string(), Ink::Gold),
            seg(" s", Ink::Text),
        ])
    };
    let r = row![
        words,
        track,
        Space::new().width(Length::Fill),
        InkButton::new("keep enter")
            .gold()
            .disabled(busy || !o.may_keep())
            .on_press(m(Msg::Keep)),
        InkButton::new("go back esc")
            .muted()
            .disabled(busy)
            .on_press(m(Msg::Back)),
    ]
    .spacing(18.)
    .align_y(Alignment::Center);
    column![
        common::drawn(accent_bar(r.into()), o.generation, m(Msg::Drawn(o.generation))),
        container(
            caption(
                "Nothing else can be changed until this is answered. No answer means it goes back, \
                 so a mode the screen can't show never strands you."
            )
            .ink(Ink::Subtle)
            .wrap()
        )
        .padding([4., 8.])
    ]
    .into()
}

/// The bounds the canvas fits: every tile.
fn bounds(rects: &[Rect]) -> Rect {
    rects
        .iter()
        .copied()
        .reduce(|a, b| a.union(&b))
        .unwrap_or(Rect::new(0.0, 0.0, 1920.0, 1080.0))
}

fn canvas<'a>(o: &'a Orrery, size: Size) -> Element<'a, Message> {
    let (w, h) = (f64::from(size.width), f64::from(size.height));
    // with larger text the canvas is narrow, and the hint under the screens takes two lines
    let hint_h = if haiiro_iced::access::scale() > 1. {
        2. * HINT_H
    } else {
        HINT_H
    };
    let rects = layout::arrange(&o.draft);
    let fit = match &o.drag {
        Some(d) => d.fit,
        None => Fit::new(bounds(&rects), w, h - hint_h, 28.0),
    };
    let mut stack = Stack::new().width(Length::Fill).height(Length::Fill);
    // the grid
    stack = stack.push(
        deco(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .under(|r, b| {
                draw::rect(r, b, Ink::Base);
                let step = 24.0;
                let mut x = b.x + step;
                while x < b.x + b.width {
                    draw::rect(
                        r,
                        Rectangle::new(Point::new(x, b.y), Size::new(1., b.height)),
                        Ink::InkTrack,
                    );
                    x += step;
                }
                let mut y = b.y + step;
                while y < b.y + b.height {
                    draw::hline(r, b.x, y, b.width, Ink::InkTrack);
                    y += step;
                }
                draw::outline(r, b, 1., Ink::InkHairline);
            }),
    );
    let dragging = o.drag.as_ref().map(|d| d.idx);
    let order: Vec<usize> = (0..o.draft.len())
        .filter(|i| Some(*i) != dragging)
        .chain(dragging)
        .collect();
    for i in order {
        let s = &o.draft[i];
        let r = match &o.drag {
            Some(d) if d.idx == i => d.rect,
            _ => rects[i],
        };
        let cr = fit.rect(&r);
        let target = o.drag.as_ref().and_then(|d| d.onto) == Some(i);
        stack = stack.push(
            pin(tile(o, i, s, cr, target, dragging == Some(i)))
                .x(cr.x.round() as f32)
                .y(cr.y.round() as f32),
        );
    }
    // the snap line
    if let Some(line) = o.drag.as_ref().and_then(|d| d.line) {
        stack = stack.push(
            deco(Space::new().width(Length::Fill).height(Length::Fill))
                .width(Length::Fill)
                .height(Length::Fill)
                .under(move |r, b| {
                    let rect = match line {
                        SnapLine::Vertical { x, y0, y1 } => {
                            let (cx, cy0) = fit.to_canvas(x, y0);
                            let (_, cy1) = fit.to_canvas(x, y1);
                            Rectangle::new(
                                Point::new(b.x + cx as f32 - 1., b.y + cy0 as f32 - 12.),
                                Size::new(2., (cy1 - cy0) as f32 + 24.),
                            )
                        }
                        SnapLine::Horizontal { y, x0, x1 } => {
                            let (cx0, cy) = fit.to_canvas(x0, y);
                            let (cx1, _) = fit.to_canvas(x1, y);
                            Rectangle::new(
                                Point::new(b.x + cx0 as f32 - 12., b.y + cy as f32 - 1.),
                                Size::new((cx1 - cx0) as f32 + 24., 2.),
                            )
                        }
                    };
                    draw::rect(r, rect, Ink::Gold);
                }),
        );
    }
    let hint = match &o.drag {
        Some(d) if d.moved => match d.onto {
            Some(t) => format!(
                "let go to mirror {} · {} will show its picture",
                o.draft[t].name, o.draft[d.idx].name
            ),
            None if d.line.is_some() => format!(
                "{} is being placed · the gold line is the snap",
                o.draft[d.idx].name
            ),
            None => format!(
                "{} is being placed · it settles against the nearest edge",
                o.draft[d.idx].name
            ),
        },
        _ => "drag a screen to place it · it snaps to edges · drop one on another to mirror".to_owned(),
    };
    stack = stack.push(
        pin(caption(hint)
            .ink(Ink::Subtle)
            .wrap()
            .width((w - 28.).max(0.) as f32))
        .x(14.)
        .y((h - hint_h + 4.0) as f32),
    );
    stack = stack.push(
        pin(InkButton::new("identify i").muted().on_press(m(Msg::Identify)))
            .x((w - 120.).max(0.) as f32)
            .y(10.),
    );
    mouse_area(stack)
        .on_move(move |p| {
            let (x, y) = fit.to_logical(f64::from(p.x), f64::from(p.y));
            m(Msg::Move(x, y, fit))
        })
        .on_press(m(Msg::Press))
        .on_release(m(Msg::Release))
        .on_exit(m(Msg::Exit))
        .interaction(if o.drag.is_some() {
            iced::mouse::Interaction::Grabbing
        } else {
            iced::mouse::Interaction::Grab
        })
        .into()
}

/// One screen's tile.
fn tile<'a>(
    o: &'a Orrery,
    i: usize,
    s: &'a layout::Screen,
    cr: Rect,
    target: bool,
    dragged: bool,
) -> Element<'a, Message> {
    let selected = i == o.selected;
    let number = (i + 1).to_string();
    let name = match &s.mirror {
        Some(src) => format!("{} → {src}", s.name),
        None => s.name.clone(),
    };
    let mut top = Row::new().spacing(6.).align_y(Alignment::Center);
    top = top.push(
        text(Role::Body, name)
            .ink(if s.enabled { Ink::Text } else { Ink::Subtle })
            .truncate(),
    );
    if s.focus_at_startup {
        top = top.push(text(Role::Body, "★").ink(Ink::Gold));
    }
    top = top
        .push(Space::new().width(Length::Fill))
        .push(text(Role::Body, number).ink(Ink::Muted));
    let small = cr.h < 70.0 || cr.w < 110.0;
    let mut inner = Column::new().width(Length::Fill).height(Length::Fill).push(top);
    if !small {
        inner = inner
            .push(Space::new().height(Length::Fill))
            .push(caption(super::tile_foot(s)).ink(Ink::Subtle).truncate());
    }
    let mirror = s.mirror.is_some();
    let enabled = s.enabled;
    deco(container(inner).padding(if small { 4. } else { 10. }).clip(true))
        .width(Length::Fixed(cr.w.round().max(8.0) as f32))
        .height(Length::Fixed(cr.h.round().max(8.0) as f32))
        .layered()
        .under(move |r, b| {
            let fill: Color = if target {
                haiiro_iced::tokens::alpha(Ink::Iris.into(), 0.25)
            } else if selected || dragged {
                Ink::Overlay.into()
            } else {
                Ink::Surface.into()
            };
            if enabled {
                draw::rect(r, b, fill);
            }
            if mirror {
                haiiro_iced::dither::paint(
                    r,
                    draw::inset(b, 2.),
                    haiiro_iced::tokens::alpha(Ink::Iris.into(), 0.18),
                    Color::TRANSPARENT,
                    2.,
                );
            }
            let edge: Color = if selected || dragged {
                Ink::Rose.into()
            } else if mirror || target {
                Ink::Iris.into()
            } else {
                Ink::Subtle.into()
            };
            if enabled {
                draw::outline(r, b, 2., edge);
            } else {
                draw::dashed(r, b, 2., 6., edge);
            }
        })
        .into()
}

/// The label on each screen while "identify" is up: its number, connector and name.
pub fn identify<'a>(o: &'a Orrery, output: Option<&str>) -> Element<'a, Message> {
    let name = output.unwrap_or("");
    let n = o.number_of(name).map_or_else(String::new, |n| n.to_string());
    let product = o
        .draft
        .iter()
        .find(|s| s.name == name)
        .map(layout::Screen::product)
        .unwrap_or_default();
    let words = column![
        text(Role::Nav, name.to_owned()).ink(Ink::Foam),
        caption(product).ink(Ink::Subtle),
    ]
    .spacing(4.);
    let body = row![haiiro_iced::shell::display_title(n, 96.), words]
        .spacing(24.)
        .align_y(Alignment::Center);
    deco(container(body).padding([16., 28.]))
        .width(Length::Fill)
        .height(Length::Fill)
        .under(|r, b| draw::double_frame(r, b, Ink::Rose.into(), Ink::Surface.into()))
        .into()
}

/// The keys the foot of the page names.
pub fn hints(o: &Orrery) -> &'static [(&'static str, &'static str)] {
    if o.pending.is_some() {
        &[("enter", "keep"), ("esc", "go back now")]
    } else {
        &[
            ("h j k l", "pick a screen"),
            ("shift + h j k l", "move it"),
            ("m", "mirror"),
            ("i", "identify"),
            ("enter", "apply"),
        ]
    }
}
