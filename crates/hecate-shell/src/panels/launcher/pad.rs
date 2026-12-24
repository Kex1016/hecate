//! The launcher's pad layout (the "launcher" board). There is no on-screen keyboard (David,
//! 2026-12-07): the launcher opens with the caret in its search field and you type on the real
//! keyboard, which keeps gamepad mode on because the keys go to the shell's own field (part 9).
//! Enter opens the first result, D-pad down moves into the results (64px rows), B or Escape
//! leaves the field, A or Y puts the caret back. A key pressed outside the field, or the mouse,
//! leaves gamepad mode.

use haiiro_iced::iced;
use haiiro_iced::pad::{self, Actions, Icon, Look};
use haiiro_iced::text::{Seg, seg};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{Pixelate, TextInput, scroll};
use iced::widget::{Column, Space, column, container, row, stack};
use iced::{Alignment, Element, Length, Padding};

use super::sources::{self, Act};
use super::{FIELD, Launcher, Message};
use crate::core::panel::Ctx;
use crate::panels::common;
use crate::panels::pad as pp;

/// The pad layout's width (the board's frame).
pub const WIDTH: f32 = 1160.;
/// Where it sits under the pad bar.
const TOP: f32 = 70.;
/// Results shown before the list scrolls.
const SHOWN: usize = 6;
/// The search field's pad id.
pub const FIELD_ID: &str = "launcher-field";

pub fn row_id(index: usize) -> pad::Id {
    pad::Id::new(format!("launcher-row-{index}"))
}

/// The flat result index a pad id stands for.
pub fn row_index(id: &pad::Id) -> Option<usize> {
    id.as_str().strip_prefix("launcher-row-")?.parse().ok()
}

/// Whether the field has the keyboard: the pad focus is on it (or nowhere yet, as it opens).
pub fn typing(l: &Launcher) -> bool {
    l.open && l.pad.focused().is_none_or(|id| id.as_str() == FIELD_ID)
}

/// Whether a result can take the pad focus (B in the field closes when none can).
fn has_results(l: &Launcher) -> bool {
    sources::flatten(&l.groups()).iter().any(|(_, r)| !r.placeholder)
}

fn icon(r: &sources::Row, l: &Launcher) -> Icon {
    match &r.act {
        Act::App(i) => match l.inputs.apps.get(*i) {
            Some(app) if app.categories.iter().any(|c| c == "Game") => Icon::Games,
            _ => Icon::Apps,
        },
        Act::Url(_) => Icon::Search,
        Act::Run(_) | Act::Sh(_) | Act::Terminal(_) => Icon::Settings,
        Act::Copy(_) | Act::Clip(_) | Act::Emoji { .. } => Icon::Check,
        Act::File(_) | Act::Action(..) => Icon::Apps,
        Act::Claude(_) => Icon::Quick,
        Act::Nothing => Icon::Search,
    }
}

pub fn actions(l: &Launcher) -> Actions {
    if typing(l) && !has_results(l) {
        Actions::new().b("close")
    } else if typing(l) {
        Actions::new().moves("results").b("leave the field")
    } else {
        Actions::new().a("open").y("search").b("close")
    }
}

fn field<'a>(l: &'a Launcher) -> Element<'a, Message> {
    let mut segs: Vec<Seg> = vec![seg("@ ", Ink::Love), seg("~ ", Ink::Foam), seg("» ", Ink::Rose)];
    if l.text().is_empty() && !typing(l) {
        segs.push(seg("A to search", Ink::Muted));
    }
    let input = TextInput::new(l.text())
        .id(FIELD)
        .show_focus(false)
        .share_arrows(l.inputs.unfolded.is_some())
        .on_input(Message::Input);
    let tag = container(haiiro_iced::body("keyboard").ink(Ink::Subtle))
        .padding(Padding::from([4., 10.]))
        .style(|_| container::Style {
            border: iced::Border {
                color: Ink::Subtle.color(),
                width: 2.,
                radius: 0.into(),
            },
            ..Default::default()
        });
    let content = row![
        haiiro_iced::rich_role(haiiro_iced::Role::Body, segs),
        container(input).width(Length::Fill),
        tag,
    ]
    .spacing(8.)
    .align_y(Alignment::Center);
    l.pad
        .item(
            FIELD_ID,
            container(content)
                .height(pp::ROW)
                .padding(Padding::from([0., 20.]))
                .align_y(Alignment::Center),
        )
        .look(Look::Cell)
        .on_a(Message::PadField)
        .into()
}

fn results<'a>(l: &'a Launcher) -> Element<'a, Message> {
    let groups = l.groups();
    let flat = sources::flatten(&groups);
    let mut col = Column::new().spacing(6.).width(Length::Fill);
    let mut any = false;
    for (i, (_, r)) in flat.iter().enumerate().take(24) {
        if r.placeholder {
            continue;
        }
        any = true;
        let label = if r.verb.is_empty() {
            r.text.clone()
        } else {
            format!("{} {}", r.verb, r.text)
        };
        let ink = if r.ink == Ink::Text { Ink::Text } else { r.ink };
        let it = l
            .pad
            .item(
                row_id(i),
                pp::row_content(
                    Some(icon(r, l)),
                    label,
                    ink,
                    (!r.meta.is_empty()).then(|| (r.meta.clone(), Ink::Subtle)),
                    None,
                ),
            )
            .look(Look::Row)
            .on_a(Message::Activate(i, false));
        col = col.push(it);
    }
    if !any {
        col = col.push(
            container(
                haiiro_iced::body("Nothing yet. Type to search.")
                    .size(pp::MD)
                    .ink(Ink::Muted),
            )
            .padding(Padding::from([16., 20.])),
        );
    }
    scroll(col).height(Length::Shrink).into()
}

/// The launcher in pad layout, centred under the pad bar.
pub fn view<'a>(l: &'a Launcher, ctx: &'a Ctx) -> Element<'a, Message> {
    let body = column![
        field(l),
        container(results(l)).max_height((pp::ROW + 6.) * SHOWN as f32),
    ]
    .spacing(14.);
    let keys: &[(&str, &str)] = if typing(l) {
        &[("type", "search"), ("enter", "open the first")]
    } else {
        &[]
    };
    let window = pp::frame("hecate: ~/launch", WIDTH, body, keys, &actions(l), pp::kind(ctx));
    let shown = Pixelate::new(window, l.open)
        .reduced_motion(common::reduced_motion(ctx))
        .on_closed(Message::Closed);
    stack![
        column![
            Space::new().height(pp::BAR),
            common::veil(false, l.open.then_some(Message::Close)),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_ids_round_trip() {
        assert_eq!(row_index(&row_id(7)), Some(7));
        assert_eq!(row_index(&FIELD_ID.into()), None);
    }

    #[test]
    fn the_field_has_the_keyboard_until_the_pad_leaves_it() {
        let mut l = Launcher {
            open: true,
            ..Default::default()
        };
        assert!(typing(&l));
        l.pad.set_focus(Some(FIELD_ID.into()));
        assert!(typing(&l));
        l.pad.set_focus(Some(row_id(0)));
        assert!(!typing(&l));
        l.open = false;
        l.pad.set_focus(None);
        assert!(!typing(&l));
    }
}
