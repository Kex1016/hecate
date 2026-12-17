//! The drives list in pad layout: 64px rows, A opens (or mounts, or asks for the passphrase),
//! X ejects, Y unlocks, B closes. The passphrase dialog is the desktop one: the pad is blocked
//! behind it and the passphrase is typed on a keyboard, as for polkit.

use haiiro_iced::iced;
use haiiro_iced::pad::{self, Actions, Look};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{Pixelate, scroll};
use iced::widget::{Column, Space, column, container, stack};
use iced::{Alignment, Element, Length, Padding};

use super::model::{self, Action};
use super::{Devices, Message};
use crate::core::panel::Ctx;
use crate::panels::common;
use crate::panels::pad as pp;

pub const WIDTH: f32 = 1160.;
const TOP: f32 = 70.;

pub fn row_id(index: usize) -> pad::Id {
    pad::Id::new(format!("devices-row-{index}"))
}

pub fn row_index(id: &pad::Id) -> Option<usize> {
    id.as_str().strip_prefix("devices-row-")?.parse().ok()
}

pub fn actions(d: &Devices) -> Actions {
    match d.selected_device() {
        Some(dev) => {
            let mut a = Actions::new().moves("drives");
            a = match model::primary(&dev) {
                Some(Action::Open) => a.a("open"),
                Some(Action::Mount) => a.a("mount"),
                Some(Action::Unlock) => a.a("unlock"),
                _ => a,
            };
            if model::can_eject(&dev) {
                a = a.x("eject");
            }
            a.b("close")
        }
        None => Actions::new().b("close"),
    }
}

fn results<'a>(d: &'a Devices) -> Element<'a, Message> {
    let mut col = Column::new().spacing(6.).width(Length::Fill);
    for (i, dev) in d.rows().iter().enumerate() {
        let label = if dev.label.is_empty() {
            dev.node.clone()
        } else {
            dev.label.clone()
        };
        let ink = if dev.locked { Ink::Gold } else { Ink::Text };
        let detail = model::detail_line(dev, d.free.get(&dev.path).copied());
        let mut it = d
            .pad
            .item(
                row_id(i),
                pp::row_content(None, label, ink, Some((detail, Ink::Subtle)), None),
            )
            .look(Look::Row);
        if let Some(a) = model::primary(dev) {
            it = it.on_a(Message::Act(dev.path.clone(), a));
        }
        if model::can_eject(dev) {
            it = it.on_x(Message::Act(dev.path.clone(), Action::Eject));
        }
        col = col.push(it);
    }
    if d.rows().is_empty() {
        col = col.push(
            container(
                haiiro_iced::body("No removable drives are plugged in.")
                    .size(pp::MD)
                    .ink(Ink::Muted),
            )
            .padding(Padding::from([16., 20.])),
        );
    }
    scroll(col).height(Length::Shrink).into()
}

pub fn view<'a>(d: &'a Devices, ctx: &'a Ctx) -> Element<'a, Message> {
    let body = column![container(results(d)).max_height((pp::ROW + 6.) * 7.)].spacing(14.);
    let window = pp::frame("drives: removable", WIDTH, body, &[], &actions(d), pp::kind(ctx));
    let shown = Pixelate::new(window, d.list_open)
        .reduced_motion(common::reduced_motion(ctx))
        .on_closed(Message::Closed);
    stack![
        column![
            Space::new().height(pp::BAR),
            common::veil(false, d.list_open.then_some(Message::Close)),
        ],
        container(shown)
            .padding(Padding {
                top: pp::BAR + TOP,
                ..Padding::ZERO
            })
            .width(Length::Fill)
            .align_x(Alignment::Center),
    ]
    .into()
}
