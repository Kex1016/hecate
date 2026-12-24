//! The notification list in pad mode (the "session and notifications" board): newest first, one
//! card per notification, A opens it (runs its default action; a permission request's first
//! answer), X dismisses it, Y clears them all, B closes. In pad mode the toasts give way to the
//! pad bar, which shows a new notification for 4 s instead of the clock; this list is where they
//! wait. It opens from the square menu's bell cell (`shortcut trigger notificationsToggle`).

use haiiro_iced::iced;
use haiiro_iced::pad::{self, Actions, Look};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{Pixelate, scroll};
use iced::widget::{Column, Space, column, container, row};
use iced::{Alignment, Element, Length, Padding};

use super::{Message, Notify, age, clip_body, is_critical, is_permission, plain};
use crate::core::panel::Ctx;
use crate::panels::common;
use crate::panels::pad as pp;
use crate::services::notifications::Notification;

pub const WIDTH: f32 = 860.;
/// How many cells of a card's text fit a line: the window less its frame and padding, the 44px of
/// the » and the card's own padding, at the pad's 24px.
const BODY_COLS: usize = ((WIDTH - 20. - 48. - 44. - 36.) / (pp::MD / 2.)) as usize;

pub fn card_id(id: u32) -> pad::Id {
    pad::Id::new(format!("note-{id}"))
}

/// The list, newest first (urgent ones first, as the toasts do).
pub fn listed(n: &Notify) -> Vec<&Notification> {
    let mut v: Vec<&Notification> = n.notes.list.iter().collect();
    let urgent = |n: &Notification| is_critical(n) || is_permission(n);
    v.sort_by(|a, b| urgent(b).cmp(&urgent(a)).then(b.time.cmp(&a.time)));
    v
}

/// What A does on a card: a permission request's first answer, else the default action, else
/// nothing (the card just goes, as a click on a toast does).
pub fn on_a(n: &Notification) -> Message {
    if is_permission(n)
        && let Some(a) = n.actions.iter().find(|a| a.identifier != "default")
    {
        return Message::Invoke(n.id, a.identifier.clone());
    }
    Message::PadOpen(n.id)
}

pub fn actions(n: &Notify) -> Actions {
    if n.notes.list.is_empty() {
        return Actions::new().b("back");
    }
    Actions::new().a("open").x("dismiss").y("clear all").b("back")
}

fn card<'a>(n: &'a Notify, note: &'a Notification) -> Element<'a, Message> {
    let title_ink = if is_critical(note) {
        Ink::Love
    } else if is_permission(note) {
        Ink::Gold
    } else {
        Ink::Foam
    };
    let app = if note.app_name.is_empty() {
        "notification".to_owned()
    } else {
        note.app_name.to_lowercase()
    };
    let body = plain(&note.body);
    let mut col = Column::new().spacing(10.).push(
        row![
            haiiro_iced::body(app)
                .size(pp::MD)
                .ink(title_ink)
                .truncate()
                .width(Length::Fill),
            haiiro_iced::body(age(note.time, n.now_ms)).ink(Ink::Muted),
        ]
        .spacing(12.),
    );
    let line = match (note.summary.is_empty(), body.is_empty()) {
        (false, false) => {
            let sender = format!("{}: ", plain(&note.summary));
            let taken = haiiro_iced::text::cells(&sender);
            sender + &clip_body(&body, BODY_COLS, taken)
        }
        (false, true) => plain(&note.summary),
        (true, false) => clip_body(&body, BODY_COLS, 0),
        (true, true) => String::new(),
    };
    if !line.is_empty() {
        col = col.push(haiiro_iced::body(line).size(pp::MD).wrap().width(Length::Fill));
    }
    if n.pad.is_focused(&card_id(note.id)) {
        let verb = if is_permission(note) {
            note.actions
                .iter()
                .find(|a| a.identifier != "default")
                .map_or("open".to_owned(), |a| a.text.to_lowercase())
        } else {
            "open".to_owned()
        };
        col = col.push(haiiro_iced::body(format!("A {verb} · X dismiss")).ink(Ink::Muted));
    }
    n.pad
        .item(
            card_id(note.id),
            container(col)
                .width(Length::Fill)
                .padding(Padding::from([16., 18.]))
                .style(|_| container::Style {
                    background: Some(Ink::Surface.color().into()),
                    border: iced::Border {
                        color: Ink::HighlightMed.color(),
                        width: 2.,
                        radius: 0.into(),
                    },
                    ..Default::default()
                }),
        )
        .look(Look::Tile)
        .on_a(on_a(note))
        .on_x(Message::Discard(note.id))
        .into()
}

/// The list window, centred under the pad bar.
pub fn view<'a>(n: &'a Notify, ctx: &'a Ctx) -> Element<'a, Message> {
    let notes = listed(n);
    let count = notes.len();
    let body: Element<'a, Message> = if notes.is_empty() {
        container(
            haiiro_iced::body("Nothing new. The computer is quiet.")
                .size(pp::MD)
                .ink(Ink::Muted),
        )
        .padding(Padding::from([24., 8.]))
        .into()
    } else {
        // the » of a focused card sits 32px left of it, outside the card
        let cards = haiiro_iced::by_id(notes.into_iter().take(30).map(|note| (note.id, card(n, note))))
            .spacing(18.)
            .padding(Padding {
                left: 44.,
                ..Padding::ZERO
            });
        scroll(cards).height(Length::Fixed(640.)).into()
    };
    let label = if count > 0 {
        format!("notifications [{count}]")
    } else {
        "notifications".to_owned()
    };
    let window = pp::frame(label, WIDTH, body, &[], &actions(n), pp::kind(ctx));
    let shown = Pixelate::new(window, n.list_open)
        .reduced_motion(common::reduced_motion(ctx))
        .on_closed(Message::ListClosed);
    iced::widget::stack![
        column![
            Space::new().height(pp::BAR),
            common::veil(true, n.list_open.then_some(Message::CloseList)),
        ],
        container(shown)
            .padding(Padding {
                top: pp::BAR + 70.,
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
    use crate::services::notifications::Action;

    fn note(id: u32, time: i64, category: &str) -> Notification {
        Notification {
            id,
            app_name: "discord".into(),
            app_icon: String::new(),
            summary: String::new(),
            body: String::new(),
            image: String::new(),
            actions: vec![],
            has_default_action: false,
            urgency: crate::services::notifications::Urgency::Normal,
            category: category.into(),
            desktop_entry: String::new(),
            time,
            popup: true,
            transient: false,
            resident: false,
            claude_request: false,
            urgent: false,
            expires: None,
            live: true,
            progress: None,
            ..Default::default()
        }
    }

    #[test]
    fn newest_first_urgent_on_top() {
        let n = Notify {
            notes: std::sync::Arc::new(crate::services::notifications::State {
                list: vec![note(1, 10, ""), note(2, 30, ""), note(3, 5, "permission")],
                ..Default::default()
            }),
            ..Default::default()
        };
        let ids: Vec<u32> = listed(&n).iter().map(|x| x.id).collect();
        assert_eq!(ids, [3, 2, 1]);
    }

    #[test]
    fn a_answers_a_permission_with_its_first_choice() {
        let mut p = note(4, 0, "permission");
        p.actions = vec![
            Action {
                identifier: "default".into(),
                text: "".into(),
            },
            Action {
                identifier: "allow".into(),
                text: "Allow".into(),
            },
        ];
        assert!(matches!(on_a(&p), Message::Invoke(4, ref a) if a == "allow"));
        assert!(matches!(on_a(&note(5, 0, "")), Message::PadOpen(5)));
    }
}
