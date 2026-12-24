//! The Region board (the frozen screen, the veil outside the selection, the offered targets,
//! the dashed selection with its handles and size tag, the aim lines, the cursor tag and the
//! mode bar), the toast and the rec window.

use haiiro_iced::iced;
use haiiro_iced::tokens::Role;
use haiiro_iced::{Frame, Ink, InkButton, Pixelate, chip, hint, press, segmented, text};
use iced::mouse;
use iced::widget::canvas::{self, Path, Stroke, stroke};
use iced::widget::{Space, column, container, image, mouse_area, pin, row, stack};
use iced::{Alignment, Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

use super::{Action, Kind, MODES, Message, PortalShot, Region, Shot, Target, Toast, description};
use crate::core::panel::Ctx;
use crate::panels::common;

/// The mode bar's width (the QML bar's implicit width at the haiiro fonts).
const BAR_WIDTH: f32 = 860.;

fn alpha(ink: Ink, a: f32) -> Color {
    let c: Color = ink.into();
    Color { a, ..c }
}

struct Overlay<'a> {
    region: &'a Region,
    shot: &'a Shot,
    ctx: &'a Ctx,
}

impl canvas::Program<Message> for Overlay<'_> {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let r = self.region;
        let out = &self.shot.output;
        let cfg = &self.ctx.config.region_selector;
        let mut f = canvas::Frame::new(renderer, bounds.size());
        let (w, h) = (bounds.width, bounds.height);
        let free = r.target == Target::Free && r.action != Action::Pick;
        let sel = r.selection(out).filter(|s| s.w >= 1. && s.h >= 1.);
        // the targets, hidden once a drag moved away
        let screen = r.target == Target::Screen;
        let show_targets = !r.dragged_away() && r.action != Action::Pick && !screen;
        let pointer = r.pointer.as_ref().filter(|(o, _)| o == out).map(|(_, p)| *p);
        let targeted = pointer.and_then(|p| r.targeted(out, p)).map(|o| o.rect);
        if show_targets {
            for o in &self.shot.offers {
                if free && o.kind != Kind::Content {
                    continue;
                }
                let on = targeted == Some(o.rect);
                let ink = if o.kind == Kind::Content {
                    Ink::Iris
                } else {
                    Ink::Foam
                };
                let opacity = if on {
                    1.
                } else if o.kind == Kind::Content {
                    cfg.target_regions.content_region_opacity as f32
                } else {
                    cfg.target_regions.opacity as f32
                };
                let rect = o.rect;
                if on {
                    f.fill_rectangle(
                        Point::new(rect.x, rect.y),
                        Size::new(rect.w, rect.h),
                        alpha(ink, 0.15),
                    );
                }
                let width = if on { 2. } else { 1. };
                f.stroke_rectangle(
                    Point::new(rect.x + width / 2., rect.y + width / 2.),
                    Size::new(rect.w - width, rect.h - width),
                    Stroke::default()
                        .with_width(width)
                        .with_color(alpha(ink, opacity)),
                );
            }
        }
        let text: Color = Ink::Text.into();
        if free {
            if let Some(d) = r.drag.as_ref().filter(|d| &d.output == out && d.points.len() > 1) {
                let path = Path::new(|b| {
                    b.move_to(d.points[0]);
                    for p in &d.points[1..] {
                        b.line_to(*p);
                    }
                });
                f.stroke(
                    &path,
                    Stroke {
                        width: cfg.circle.stroke_width as f32,
                        line_cap: stroke::LineCap::Square,
                        line_join: stroke::LineJoin::Miter,
                        ..Stroke::default().with_color(text)
                    },
                );
            }
        } else if let Some(s) = sel {
            // a 1px dashed text outline and the 8px corner handles
            let (x, y) = (s.x.round() - 0.5, s.y.round() - 0.5);
            f.stroke(
                &Path::rectangle(Point::new(x, y), Size::new(s.w.round() + 1., s.h.round() + 1.)),
                Stroke {
                    line_dash: stroke::LineDash {
                        segments: &[4., 4.],
                        offset: 0,
                    },
                    ..Stroke::default().with_width(1.).with_color(text)
                },
            );
            for (cx, cy) in [(0., 0.), (1., 0.), (0., 1.), (1., 1.)] {
                f.fill_rectangle(
                    Point::new((s.x + cx * s.w).round() - 4., (s.y + cy * s.h).round() - 4.),
                    Size::new(8., 8.),
                    text,
                );
            }
        }
        // aim lines
        if let Some(p) = pointer
            && cfg.rect.show_aim_lines
            && !screen
            && !free
        {
            let hair: Color = Ink::InkHairline.into();
            f.fill_rectangle(Point::new(p.x.round(), 0.), Size::new(1., h), hair);
            f.fill_rectangle(Point::new(0., p.y.round()), Size::new(w, 1.), hair);
        }
        vec![f.into_geometry()]
    }
}

/// A caption on a surface plate (`TargetRegion`'s label, the size tag, the cursor tag).
fn tag<'a>(segs: Vec<(String, Ink)>) -> Element<'a, Message> {
    container(haiiro_iced::rich_role(
        Role::Caption,
        segs.into_iter().map(|(t, i)| haiiro_iced::seg(t, i)),
    ))
    .padding([2., 8.])
    .style(|_| container::Style {
        background: Some(Ink::Surface.into()),
        ..container::Style::default()
    })
    .into()
}

/// The bar while an app's screenshot request holds the board: what it gets, no modes.
fn portal_bar<'a>(r: &'a Region, shot: &'a PortalShot) -> Element<'a, Message> {
    let app = shot.app.as_str();
    let at = [Target::Region, Target::Screen, Target::Free]
        .iter()
        .position(|t| *t == r.target)
        .unwrap_or(0);
    let targets = segmented(["region", "screen", "free"], at, |i| {
        Message::Target([Target::Region, Target::Screen, Target::Free][i])
    });
    let mut frame = Frame::new()
        .label(format!("screenshot: {app} asks"))
        .gold()
        .width(BAR_WIDTH);
    if !shot.app_id.is_empty() {
        frame = frame.push(text(Role::Caption, format!("app id {}", shot.app_id)).ink(Ink::InkMuted));
    }
    frame
        .push(
            row![
                text(Role::Body, app).ink(Ink::Iris),
                text(Role::Body, " gets the part you take, nothing else.").ink(Ink::Text),
                Space::new().width(16.),
                targets,
            ]
            .align_y(Alignment::Center),
        )
        .foot(text(Role::Caption, description(Action::Copy, r.target)).ink(Ink::InkMuted))
        .foot(hint("enter", "give"))
        .foot(hint("esc", "refuse"))
        .into()
}

fn mode_bar<'a>(r: &'a Region, ctx: &'a Ctx) -> Element<'a, Message> {
    if let Some(p) = &r.portal {
        return portal_bar(r, p);
    }
    let mode = r.action.mode();
    let mut buttons = row![].spacing(8.).align_y(Alignment::Center);
    for (name, action) in MODES {
        let current = name == mode;
        let b = InkButton::new(name)
            .on_press(Message::Mode(action))
            .show_focus(false);
        buttons = buttons.push(if current { b.pine().on(true) } else { b.flat() });
    }
    buttons = buttons.push(Space::new().width(16.));
    if mode != "pick" {
        let (words, targets): (&[&str], &[Target]) = if r.action.recording() {
            (&["region", "screen"], &[Target::Region, Target::Screen])
        } else {
            (
                &["region", "screen", "free"],
                &[Target::Region, Target::Screen, Target::Free],
            )
        };
        let at = targets.iter().position(|t| *t == r.target).unwrap_or(0);
        let targets = targets.to_vec();
        buttons = buttons.push(segmented(words.iter().copied(), at, move |i| {
            Message::Target(targets[i])
        }));
    }
    let toggle = |word: &'static str, on: bool, m: Message| -> Element<'a, Message> {
        press(chip(word, on)).focusable(false).on_press(m).into()
    };
    if mode == "shot" {
        buttons = buttons
            .push(toggle("copy", r.copy, Message::Copy))
            .push(toggle("save", r.save, Message::Save))
            .push(toggle("edit", r.action == Action::Edit, Message::Edit));
    }
    if r.action.recording() {
        let rec = &ctx.config.screen_record;
        buttons = buttons
            .push(toggle("sound", rec.system_audio, Message::Sound))
            .push(toggle("mic", rec.microphone, Message::Mic));
    }
    let mut f = Frame::new()
        .label("hecate: ~/region")
        .width(BAR_WIDTH)
        .push(buttons)
        .foot(text(Role::Caption, description(r.action, r.target)).ink(Ink::InkMuted))
        .foot(hint("tab", "mode"))
        .foot(hint("enter", "take"))
        .foot(hint("esc", "cancel"));
    if !r.action.note().is_empty() {
        f = f.foot_right(text(Role::Caption, r.action.note()).ink(Ink::Muted));
    }
    f.into()
}

pub fn board<'a>(r: &'a Region, output: &str, ctx: &'a Ctx) -> Element<'a, Message> {
    let Some(shot) = r.shot(output) else {
        return Space::new().into();
    };
    let out = shot.output.clone();
    let mut layers: Vec<Element<'a, Message>> = vec![
        image(shot.handle.clone())
            .width(Length::Fill)
            .height(Length::Fill)
            .content_fit(iced::ContentFit::Fill)
            .into(),
        canvas::Canvas::new(Overlay { region: r, shot, ctx })
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
    ];
    let pointer = r.pointer.as_ref().filter(|(o, _)| *o == out).map(|(_, p)| *p);
    let screen = r.target == Target::Screen;
    let free = r.target == Target::Free;
    // the veil of the Region board, base at 72%, everywhere but the selection
    let sel = r
        .selection(&out)
        .filter(|s| s.w >= 1. && s.h >= 1. && !(free && r.action != Action::Pick));
    let (w, h) = (shot.width, shot.height);
    let veil_rects = match sel {
        Some(s) => vec![
            (0., 0., w, s.y),
            (0., s.y + s.h, w, h - s.y - s.h),
            (0., s.y, s.x, s.h),
            (s.x + s.w, s.y, w - s.x - s.w, s.h),
        ],
        None => vec![(0., 0., w, h)],
    };
    for (x, y, vw, vh) in veil_rects {
        if vw <= 0. || vh <= 0. {
            continue;
        }
        layers.insert(
            1,
            pin(container(Space::new())
                .width(vw)
                .height(vh)
                .style(|_| container::Style {
                    background: Some(alpha(Ink::Base, 0.72).into()),
                    ..container::Style::default()
                }))
            .x(x)
            .y(y)
            .into(),
        );
    }
    // the labels of the targets: all when showLabel, else the one under the pointer
    if !r.dragged_away() && r.action != Action::Pick && !screen {
        let targeted = pointer.and_then(|p| r.targeted(&out, p)).map(|o| o.rect);
        for o in &shot.offers {
            let on = targeted == Some(o.rect);
            if (free && o.kind != Kind::Content)
                || !(on || ctx.config.region_selector.target_regions.show_label)
            {
                continue;
            }
            layers.push(
                pin(tag(vec![(o.label.clone(), Ink::Text)]))
                    .x(o.rect.x + 8.)
                    .y(o.rect.y + 8.)
                    .into(),
            );
        }
    }
    // `520 × 300 at 240, 220`
    if let Some(s) = r.selection(&out).filter(|s| s.w >= 1. && s.h >= 1. && !free) {
        let tag_h = Role::Caption.line_box() + 4.;
        let above = s.y >= tag_h + 8.;
        let y = if above { s.y - tag_h - 4. } else { s.y + s.h + 8. };
        let x = s.x.min(shot.width - 200.).max(0.);
        // in the screen's own logical units, whatever the text size
        let real = |v: f32| (v * shot.unit).round();
        layers.push(
            pin(tag(vec![
                (format!("{} × {} ", real(s.w), real(s.h)), Ink::Text),
                (format!("at {}, {}", real(s.x), real(s.y)), Ink::Muted),
            ]))
            .x(x.round())
            .y(y.round())
            .into(),
        );
    }
    // the cursor tag: which mode a click uses
    if let Some(p) = pointer {
        let at = match r.selection(&out) {
            Some(s) => Point::new(s.x + s.w, s.y + s.h),
            None => p,
        };
        let suffix = match r.target {
            Target::Screen => " · screen",
            Target::Free => " · free",
            Target::Region => "",
        };
        layers.push(
            pin(tag(vec![(format!("{}{suffix}", r.action.mode()), Ink::Pine)]))
                .x(at.x + 8.)
                .y(at.y + 8.)
                .into(),
        );
    }
    layers.push(
        container(
            Pixelate::new(common::drawn(mode_bar(r, ctx), r.asked, Message::Drawn), r.open)
                .reduced_motion(common::reduced_motion(ctx)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::End)
        .padding(iced::Padding {
            bottom: 40.,
            ..iced::Padding::ZERO
        })
        .into(),
    );
    let o1 = out.clone();
    let o2 = out.clone();
    let o3 = out.clone();
    let o4 = out.clone();
    mouse_area(stack(layers))
        .on_move(move |p| Message::Move(out.clone(), p))
        .on_press(Message::Press(o1, false))
        .on_release(Message::Release(o2, false))
        .on_right_press(Message::Press(o3, true))
        .on_right_release(Message::Release(o4, true))
        .interaction(mouse::Interaction::Crosshair)
        .into()
}

/// The toast's surface height: the frame around its lines.
pub fn toast_height(t: &Toast) -> u32 {
    // 380 wide, 20px padding each side: about 42 cells a line
    let cells = ((super::CORNER_WIDTH as f32 - 40.) / haiiro_iced::tokens::CH) as usize;
    let mut lines = 0usize;
    for (text, _, _) in &t.lines {
        let n: usize = text
            .lines()
            .map(|l| l.chars().count().div_ceil(cells.max(1)).max(1))
            .sum();
        lines += n.clamp(1, 8);
    }
    let swatch = if t.swatch.is_some() { 48 + 12 } else { 0 };
    (64 + lines as u32 * haiiro_iced::tokens::LINE as u32
        + 12 * t.lines.len().saturating_sub(1) as u32
        + swatch)
        .min(400)
}

pub fn toast<'a>(r: &'a Region, ctx: &'a Ctx) -> Element<'a, Message> {
    let Some(t) = &r.toast else {
        return Space::new().into();
    };
    let mut body = column![].spacing(12.).width(Length::Fill);
    if let Some(c) = t.swatch {
        body = body.push(
            container(Space::new().width(Length::Fill).height(44.))
                .style(move |_| container::Style {
                    background: Some(c.into()),
                    border: iced::Border {
                        width: 2.,
                        color: Ink::Text.into(),
                        radius: 0.0.into(),
                    },
                    ..container::Style::default()
                })
                .width(Length::Fill),
        );
    }
    for (line, ink, caption) in &t.lines {
        let role = if *caption { Role::Caption } else { Role::Body };
        body = body.push(text(role, line.as_str()).ink(*ink).wrap().width(Length::Fill));
    }
    let window = Frame::new()
        .label(t.label.as_str())
        .tone(t.tone)
        .widget()
        .width(Length::Fill)
        .push(body);
    haiiro_iced::card(
        t.serial,
        Pixelate::new(window, t.shown)
            .reduced_motion(common::reduced_motion(ctx))
            .on_closed(Message::ToastClosed),
    )
    .on_press(Message::ToastHide(t.serial))
    .into()
}

/// `00:42`, or `1:00:42` past the hour.
pub fn clock(total: u64) -> String {
    let h = total / 3600;
    let ms = format!("{:02}:{:02}", (total / 60) % 60, total % 60);
    if h > 0 { format!("{h:02}:{ms}") } else { ms }
}

pub fn rec<'a>(r: &'a Region, ctx: &'a Ctx) -> Element<'a, Message> {
    let rec = &ctx.config.screen_record;
    let what = format!(
        "{}{} · {}",
        if r.rec_size.is_empty() {
            String::new()
        } else {
            format!("{} · ", r.rec_size)
        },
        if rec.system_audio { "sound on" } else { "sound off" },
        if rec.microphone { "mic on" } else { "mic off" },
    );
    let window = Frame::new().label("● rec").love().width(Length::Fill).push(
        row![
            haiiro_iced::body(clock(r.rec_seconds)).ink(Ink::Love),
            text(Role::Caption, what).ink(Ink::Muted),
            Space::new().width(Length::Fill),
            InkButton::new("stop").love().on_press(Message::Stop),
        ]
        .spacing(12.)
        .align_y(Alignment::Center),
    );
    Pixelate::new(window, r.recording)
        .reduced_motion(common::reduced_motion(ctx))
        .into()
}
