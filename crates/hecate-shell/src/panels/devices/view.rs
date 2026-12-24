//! The drives UI's look: the toast (`notify: drives`), the list (`drives`) and the passphrase
//! dialog (`drives: unlock <label>`), after the "Drives" board.

use haiiro_iced::iced;
use haiiro_iced::text::seg;
use haiiro_iced::tokens::{BAR_HEIGHT, CH, TOAST_WIDTH};
use haiiro_iced::{
    Frame, Ink, InkButton, Pixelate, TextInput, Toast as Card, Toggle, Urgency, hint, hr, toast_stack,
};
use iced::widget::{Column, Row, Space, column, container, mouse_area, row, stack};
use iced::{Alignment, Element, Length, Padding};

use super::model::{self, Action, Actions, Tone};
use super::{Devices, FIELD, Message, PAD};
use crate::core::panel::Ctx;
use crate::core::surfaces::SurfaceKey;
use crate::panels::common;
use crate::services::udisks::Device;

/// The list window's width.
const WIDTH: f32 = 760.;
const TOP: f32 = 120.;

/// The toast surface's height: the toast, its margin, and a line more for a long body.
pub fn toast_height(t: Option<&model::Toast>) -> u32 {
    let body = t.map_or(0, |t| t.body.chars().count());
    (2. * PAD + 4. + 120. + (body / 46) as f32 * 18.).ceil() as u32
}

fn card<'a>(t: &'a model::Toast) -> Element<'a, Message> {
    let mut c = Card::new("drives")
        .urgency(match t.tone {
            Tone::Done => Urgency::Normal,
            Tone::Failed => Urgency::Critical,
        })
        .title(t.title.clone())
        .body(t.body.clone());
    match t.actions {
        Actions::OpenEject => {
            c = c
                .action(InkButton::new("open").gold().on_press(Message::ToastOpen))
                .action(InkButton::new("eject").flat().on_press(Message::ToastEject));
        }
        Actions::ShowThem => {
            c = c
                .action(InkButton::new("show them").gold().on_press(Message::ToastShow))
                .action(InkButton::new("dismiss").flat().on_press(Message::ToastDismiss));
        }
        Actions::None => {
            c = c.action(InkButton::new("dismiss").flat().on_press(Message::ToastDismiss));
        }
    }
    c.into()
}

pub fn toast<'a>(d: &'a Devices, ctx: &'a Ctx) -> Element<'a, Message> {
    let Some(t) = &d.shown else {
        return container(Space::new()).into();
    };
    let pixelated = Pixelate::new(card(t), d.toast.is_some())
        .reduced_motion(common::reduced_motion(ctx))
        .on_closed(Message::ToastClosed);
    container(
        Column::new()
            .push(toast_stack([(0, pixelated.into())]))
            .width(TOAST_WIDTH),
    )
    .padding(PAD)
    .into()
}

/// The main surface: the list, or the passphrase dialog over a heavy veil.
pub fn main<'a>(d: &'a Devices, _: &SurfaceKey, ctx: &'a Ctx) -> Element<'a, Message> {
    let reduced = common::reduced_motion(ctx);
    if let Some(u) = &d.unlock {
        return stack([
            common::veil(true, None),
            container(Pixelate::new(unlock_dialog(u), true).reduced_motion(reduced))
                .center(Length::Fill)
                .into(),
        ])
        .into();
    }
    let window = Pixelate::new(list_window(d, ctx), d.list_open)
        .reduced_motion(reduced)
        .on_closed(Message::Closed);
    let veil = column![
        Space::new().height(BAR_HEIGHT),
        common::veil(false, d.list_open.then_some(Message::Close)),
    ];
    let windows = container(window)
        .padding(Padding {
            top: TOP,
            ..Padding::ZERO
        })
        .width(Length::Fill)
        .align_x(Alignment::Center);
    stack![veil, windows].into()
}

pub(super) fn list_window<'a>(d: &'a Devices, ctx: &'a Ctx) -> Element<'a, Message> {
    let rows = d.rows();
    let mut frame = Frame::new()
        .label("drives: removable")
        .width(WIDTH)
        .gap(10.)
        .push(prompt())
        .push(hr());
    if rows.is_empty() {
        frame = frame.push(haiiro_iced::caption(empty_words(d)).ink(Ink::InkMuted));
    } else {
        let mut col = Column::new().spacing(6.).width(Length::Fill);
        for (i, dev) in rows.iter().enumerate() {
            col = col.push(device_row(d, ctx, dev, i, d.selected == i));
        }
        frame = frame.push(col);
    }
    frame = frame.push(hr()).push(
        haiiro_iced::caption(
            "New drives mount by themselves and say so. Nothing opens by itself. \
                 \u{201c}never auto-mount\u{201d} marks a drive that must wait for you.",
        )
        .ink(Ink::InkMuted)
        .wrap()
        .width(Length::Fill),
    );
    for (k, w) in [
        ("enter", "open"),
        ("e", "eject"),
        ("u", "unlock"),
        ("m", "never auto-mount"),
        ("esc", "close"),
    ] {
        frame = frame.foot(hint(k, w));
    }
    frame.into()
}

fn prompt<'a>() -> Element<'a, Message> {
    haiiro_iced::rich(vec![
        seg("@ ", Ink::Love),
        seg("~/drives ", Ink::Foam),
        seg("» ", Ink::Rose),
        seg("ls", Ink::Gold),
    ])
}

fn empty_words(d: &Devices) -> String {
    match &d.state.status {
        crate::services::Status::Unavailable(why) => format!("udisks isn't answering: {why}"),
        _ => "no removable drives are plugged in".to_owned(),
    }
}

fn device_row<'a>(
    d: &'a Devices,
    ctx: &Ctx,
    dev: &Device,
    index: usize,
    selected: bool,
) -> Element<'a, Message> {
    let name_ink = if dev.locked {
        Ink::Gold
    } else if dev.is_mounted() {
        Ink::Foam
    } else {
        Ink::Text
    };
    let never = !dev.uuid.is_empty()
        && ctx
            .config
            .mounts
            .never
            .iter()
            .any(|u| u.eq_ignore_ascii_case(&dev.uuid));
    let mut detail = model::detail_line(dev, d.free.get(&dev.path).copied());
    if never {
        detail.push_str(" · never auto-mounts");
    }
    let info = column![
        haiiro_iced::body(if dev.label.is_empty() {
            dev.node.clone()
        } else {
            dev.label.clone()
        })
        .ink(name_ink),
        haiiro_iced::caption(detail).ink(Ink::InkMuted),
    ]
    .spacing(2.)
    .width(Length::Fill);
    let mut buttons = Row::new().spacing(8.).align_y(Alignment::Center);
    let path = dev.path.clone();
    match model::primary(dev) {
        Some(Action::Open) => {
            buttons = buttons.push(
                InkButton::new("open")
                    .pine()
                    .on_press(Message::Act(path.clone(), Action::Open)),
            );
        }
        Some(Action::Mount) => {
            buttons = buttons.push(
                InkButton::new("mount")
                    .pine()
                    .on_press(Message::Act(path.clone(), Action::Mount)),
            );
        }
        Some(Action::Unlock) => {
            buttons = buttons.push(
                InkButton::new("unlock")
                    .gold()
                    .on_press(Message::Act(path.clone(), Action::Unlock)),
            );
        }
        _ => {}
    }
    if model::can_eject(dev) {
        buttons = buttons.push(
            InkButton::new("eject")
                .flat()
                .on_press(Message::Act(path.clone(), Action::Eject)),
        );
    }
    let mut body = Column::new().spacing(6.).push(
        Row::new()
            .push(
                haiiro_iced::body(if selected { "»" } else { "" })
                    .ink(Ink::Rose)
                    .width(CH),
            )
            .push(info)
            .push(buttons)
            .spacing(12.)
            .align_y(Alignment::Center),
    );
    if let Some(holders) = d.holders.get(&dev.path) {
        let mut busy = Column::new()
            .spacing(2.)
            .push(haiiro_iced::body("can't unmount yet").ink(Ink::Love));
        for h in holders {
            busy = busy.push(haiiro_iced::caption(model::holder_line(h)).ink(Ink::Text));
        }
        body = body.push(
            row![
                container(busy)
                    .padding(Padding::from([4., 12.]))
                    .style(|_| container::Style {
                        border: iced::Border {
                            color: Ink::Love.color(),
                            width: 2.,
                            radius: 0.into(),
                        },
                        ..Default::default()
                    }),
                InkButton::new("retry")
                    .flat()
                    .on_press(Message::Act(dev.path.clone(), Action::Eject)),
            ]
            .spacing(12.)
            .align_y(Alignment::Center),
        );
    }
    let bg = selected;
    mouse_area(
        container(body)
            .padding(Padding::from([6., 8.]))
            .style(move |_| container::Style {
                background: bg.then(|| iced::Background::Color(Ink::Overlay.color())),
                ..Default::default()
            }),
    )
    .on_enter(Message::Hover(index))
    .into()
}

fn unlock_dialog<'a>(u: &'a super::Unlock) -> Element<'a, Message> {
    let mut body = column![
        haiiro_iced::body("An encrypted drive was plugged in.")
            .ink(Ink::Rose)
            .wrap()
            .width(Length::Fill),
        column![
            haiiro_iced::body(u.label.clone()).ink(Ink::Foam),
            haiiro_iced::caption(format!("{} · luks", model::size_text(u.size))).ink(Ink::InkMuted),
        ]
        .spacing(2.),
    ]
    .spacing(12.);
    let field = TextInput::new(&u.typed)
        .id(FIELD)
        .prompt(u.label.clone(), "passphrase")
        .secret()
        .disabled(u.waiting)
        .bad(u.failed.is_some())
        .on_input(Message::Passphrase)
        .on_submit(Message::Submit);
    body = body.push(field);
    if let Some(why) = &u.failed {
        body = body
            .push(haiiro_iced::body("That passphrase didn't open it.").ink(Ink::Love))
            .push(
                haiiro_iced::caption(why.clone())
                    .ink(Ink::InkMuted)
                    .wrap()
                    .width(Length::Fill),
            );
    }
    body = body.push(
        row![
            Toggle::new(u.remember)
                .words("remember in the keyring", "remember in the keyring")
                .on_toggle(Message::Remember),
            haiiro_iced::caption("never written to a file").ink(Ink::InkMuted),
        ]
        .spacing(12.)
        .align_y(Alignment::Center),
    );
    body = body.push(
        row![
            InkButton::new(if u.waiting {
                "unlocking…"
            } else {
                "unlock and mount"
            })
            .gold()
            .disabled(u.waiting || u.typed.is_empty())
            .on_press(Message::Submit),
            InkButton::new("not now").flat().on_press(Message::NotNow),
        ]
        .spacing(8.),
    );
    Frame::new()
        .label(format!("drives: unlock {}", u.label))
        .gold()
        .width(520.)
        .push(body)
        .foot(hint("enter", "unlock and mount"))
        .foot(hint("esc", "not now"))
        .into()
}
