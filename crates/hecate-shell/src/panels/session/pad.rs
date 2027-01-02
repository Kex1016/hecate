//! The session menu's pad layout (the "session" board): five 64px rows, reboot and shut down
//! need A held for a second (the ring fills round the A, then the pad rumbles), B cancels.

use haiiro_iced::iced;
use haiiro_iced::pad::{self, Actions, Icon, Look, RingInk};
use haiiro_iced::tokens::{Ink, Role};
use iced::widget::{Column, Space, column, sensor};
use iced::{Element, Length};

use super::{Choice, ITEMS, Message, Session};
use crate::core::panel::Ctx;
use crate::panels::pad as pp;

/// The rows the pad layout offers, in order (lock, hibernate and firmware settings are desktop
/// only, as on the board).
pub const ROWS: &[Choice] = &[
    Choice::Sleep,
    Choice::Reboot,
    Choice::Shutdown,
    Choice::Logout,
    Choice::Windows,
];

/// Whether A must be held on this choice.
pub fn held(choice: Choice) -> bool {
    matches!(choice, Choice::Reboot | Choice::Shutdown)
}

pub fn id(choice: Choice) -> pad::Id {
    pad::Id::new(format!("session-{choice:?}").to_lowercase())
}

fn index(choice: Choice) -> usize {
    ITEMS.iter().position(|i| i.choice == choice).unwrap_or(0)
}

fn look(choice: Choice) -> (Icon, Ink) {
    match choice {
        Choice::Sleep => (Icon::Sleep, Ink::Text),
        Choice::Reboot => (Icon::Reboot, Ink::Gold),
        Choice::Shutdown => (Icon::Power, Ink::Love),
        Choice::Logout => (Icon::Logout, Ink::Text),
        Choice::Windows => (Icon::Windows, Ink::Iris),
        _ => (Icon::Power, Ink::Text),
    }
}

/// What the strip says: A holds on reboot and shut down, selects elsewhere.
pub fn actions(s: &Session) -> Actions {
    if s.pending.is_some() {
        return Actions::new().a("select").b("no");
    }
    let focused_hold = ROWS.iter().any(|c| held(*c) && s.pad.is_focused(&id(*c)));
    Actions::new()
        .a(if focused_hold { "hold to confirm" } else { "select" })
        .b("cancel")
}

fn rows<'a>(s: &'a Session) -> Element<'a, Message> {
    let mut col = Column::new().width(Length::Fill).spacing(8.);
    for &c in ROWS {
        let (icon, ink) = look(c);
        let it = &ITEMS[index(c)];
        let rid = id(c);
        let right: Option<Element<'a, Message>> = if held(c) && s.pad.is_focused(&rid) {
            let ring = if c == Choice::Reboot {
                RingInk::Reboot
            } else {
                RingInk::Danger
            };
            Some(pad::hold_ring(
                s.pad.hold_progress(&rid).unwrap_or(0.),
                ring,
                s.pad.hold_done(&rid),
            ))
        } else {
            None
        };
        let meta = (c == Choice::Windows).then(|| ("asks for your password".to_owned(), Ink::Muted));
        col = col.push(
            s.pad
                .item(rid, pp::row_content(Some(icon), it.text, ink, meta, right))
                .look(Look::Row)
                .hold(held(c))
                .on_a(Message::Choose(index(c))),
        );
    }
    col.into()
}

fn warning<'a>(s: &'a Session) -> Element<'a, Message> {
    let what = s
        .pending
        .and_then(|c| ITEMS.iter().find(|i| i.choice == c))
        .map_or("", |i| i.text);
    // the words of the desktop's question
    let why = super::why(s).into_iter().map(|line| {
        haiiro_iced::body(line)
            .size(pp::MD)
            .ink(Ink::Gold)
            .wrap()
            .width(Length::Fill)
            .into()
    });
    column![
        iced::widget::Column::with_children(why),
        Space::new().height(8.),
        s.pad
            .item(
                "session-anyway",
                pp::row_content(None, format!("{what} anyway"), Ink::Gold, None, None),
            )
            .look(Look::Row)
            .on_a(Message::Confirm),
        s.pad
            .item(
                "session-no",
                pp::row_content(None, "no, go back", Ink::Text, None, None),
            )
            .look(Look::Row)
            .on_a(Message::Refuse),
        // nothing says yes until the end of the question has been on screen
        sensor(Space::new().width(Length::Fill).height(1.))
            .key(s.asked)
            .on_show(|_| Message::Seen(true))
            .on_hide(Message::Seen(false)),
    ]
    .spacing(8.)
    .into()
}

/// The session menu in pad layout (the boot-to-Windows dialog stays the desktop one: it takes
/// the password from the keyboard).
pub fn view<'a>(s: &'a Session, ctx: &'a Ctx) -> Element<'a, Message> {
    let body: Element<'a, Message> = if s.pending.is_some() {
        warning(s)
    } else {
        column![
            s.me.beside(
                ctx,
                Role::Nav,
                haiiro_iced::body(super::HUM)
                    .ink(Ink::Rose)
                    .size(pp::MD)
                    .wrap()
                    .width(Length::Fill),
            ),
            Space::new().height(12.),
            rows(s),
        ]
        .into()
    };
    let width = 760_f32.min(super::screen(ctx).0 - 48.);
    let frame = pp::frame("hecate: ~/session", width, body, &[], &actions(s), pp::kind(ctx));
    if haiiro_iced::access::scale() > 1. {
        // larger text on a small screen: the rows scroll
        haiiro_iced::scroll(frame)
            .id(iced::widget::Id::new(super::MIDDLE))
            .height(Length::Shrink)
            .into()
    } else {
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reboot_and_shutdown_hold() {
        let holds: Vec<_> = ROWS.iter().filter(|c| held(**c)).collect();
        assert_eq!(holds, [&Choice::Reboot, &Choice::Shutdown]);
        // every row is a real item of the desktop menu
        for c in ROWS {
            assert_eq!(ITEMS[index(*c)].choice, *c);
        }
    }

    #[test]
    fn hints_follow_the_focus() {
        let mut s = Session::default();
        s.pad.set_focus(Some(id(Choice::Sleep)));
        let acts = actions(&s);
        assert_eq!(acts.list(pad::Kind::One)[0].1, "select");
        s.pad.set_focus(Some(id(Choice::Reboot)));
        let acts = actions(&s);
        assert_eq!(acts.list(pad::Kind::One)[0].1, "hold to confirm");
    }
}
