//! The notification list in pad mode (the "session and notifications" board): newest first, one
//! card per notification, A opens it (runs its default action), X dismisses it, Y clears them all,
//! B closes. In pad mode the toasts give way to the pad bar, which shows a new notification for 4 s
//! instead of the clock; this list is where they wait. It opens from the square menu's bell cell
//! (`shortcut trigger notificationsToggle`).
//!
//! A tap never answers a permission request. On a session's request it looks (the terminal, else
//! the sessions panel), and A held for a second allows it, once the card shows the whole command.
//! On another app's, A held gives its first answer.

use haiiro_iced::iced;
use haiiro_iced::pad::{self, Actions, Look, RingInk};
use haiiro_iced::shell::code_block;
use haiiro_iced::tokens::Ink;
use haiiro_iced::{Pixelate, scroll};
use iced::widget::{Column, Space, column, container, row};
use iced::{Alignment, Element, Length, Padding};

use super::{Message, Notify, age, clip_body, is_critical, is_permission, plain};
use crate::core::panel::Ctx;
use crate::panels::claude::{format, sessions::code_lines};
use crate::panels::common;
use crate::panels::pad as pp;
use crate::services::claude::bridge::Request;
use crate::services::notifications::{Action, Notification};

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

/// The action of a session's request that only shows it.
pub const LOOK: &str = "look";
/// Cells of a request's command across its card.
const COMMAND_CELLS: usize = 80;
/// About how many characters of it are shown, as in the sessions panel.
const COMMAND_CHARS: usize = 600;

/// What A does on a card.
#[derive(Debug, PartialEq)]
pub enum Press<'a> {
    /// The default action; without one the card just goes, as a click on a toast does.
    Open,
    /// A session's request: a tap looks. Held, it allows this one, if all of it is on the card.
    Look(Option<&'a Request>),
    /// Another app's question: held, its first answer.
    Answer(&'a Action),
}

/// The pending request a card is about. The card shows this and none of the notification's own
/// words, which any program could have written.
fn request<'a>(n: &'a Notify, note: &Notification) -> Option<&'a Request> {
    n.bridge
        .requests
        .iter()
        .find(|r| !note.request_id.is_empty() && r.id == note.request_id)
}

/// The lines of a request's command and how many are left out, as the sessions panel has them.
fn command(r: &Request) -> (Vec<String>, usize) {
    let source = [&r.detail, &r.subject, &r.tool]
        .into_iter()
        .find(|x| !x.is_empty())
        .map_or("", String::as_str);
    format::shown(source, COMMAND_CHARS, COMMAND_CELLS)
}

pub fn press<'a>(n: &'a Notify, note: &'a Notification) -> Press<'a> {
    if !is_permission(note) {
        return Press::Open;
    }
    if !note.request_id.is_empty() {
        return if note.actions.iter().any(|a| a.identifier == LOOK) {
            Press::Look(request(n, note).filter(|r| command(r).1 == 0))
        } else {
            Press::Open
        };
    }
    note.actions
        .iter()
        .find(|a| a.identifier != "default")
        .map_or(Press::Open, Press::Answer)
}

/// What the strip and the card say A does.
fn words(press: &Press<'_>) -> String {
    match press {
        Press::Open => "open".into(),
        Press::Look(None) => "look".into(),
        Press::Look(Some(_)) => "look, hold to allow".into(),
        Press::Answer(a) => format!("hold to {}", a.text.to_lowercase()),
    }
}

fn focused(n: &Notify) -> Option<&Notification> {
    n.notes.list.iter().find(|x| n.pad.is_focused(&card_id(x.id)))
}

/// What holding A says yes to, with everything the card shows of it.
#[derive(Debug, Clone, PartialEq)]
pub enum Asked {
    /// A session's request.
    Request(String),
    /// Another app's question, which it can change at any time.
    Answer { words: [String; 3], action: Action },
}

/// The focused card and its question, if holding A answers it.
pub fn asked(n: &Notify) -> Option<(u32, Asked)> {
    let note = focused(n)?;
    let asked = match press(n, note) {
        Press::Look(Some(r)) => Asked::Request(r.id.clone()),
        Press::Answer(a) => Asked::Answer {
            words: [&note.app_name, &note.summary, &note.body].map(Clone::clone),
            action: a.clone(),
        },
        _ => return None,
    };
    Some((note.id, asked))
}

pub fn actions(n: &Notify) -> Actions {
    if n.notes.list.is_empty() {
        return Actions::new().b("back");
    }
    let a = focused(n).map_or_else(|| "open".into(), |note| words(&press(n, note)));
    Actions::new().a(a).x("dismiss").y("clear all").b("back")
}

/// A session's request, in the service's words.
fn request_lines<'a>(r: &Request) -> Column<'a, Message> {
    let verb = if r.verb.is_empty() { "use" } else { &r.verb };
    let intro = format!("{} wants to {verb}:", format::repo(&r.dir, &r.cwd));
    let (lines, more) = command(r);
    let mut col = Column::new()
        .spacing(10.)
        .push(haiiro_iced::body(intro).size(pp::MD).wrap().width(Length::Fill))
        .push(code_block(code_lines(lines)));
    if more > 0 {
        let more = format!(
            "{}: answer in the terminal to see all of it",
            format::more_lines(more)
        );
        col = col.push(haiiro_iced::body(more).ink(Ink::Gold).wrap().width(Length::Fill));
    }
    col
}

fn card<'a>(n: &'a Notify, note: &'a Notification) -> Element<'a, Message> {
    let press = press(n, note);
    let hold = matches!(press, Press::Look(Some(_)) | Press::Answer(_));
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
    if let Some(r) = request(n, note) {
        col = col.push(request_lines(r));
    } else if !line.is_empty() {
        col = col.push(haiiro_iced::body(line).size(pp::MD).wrap().width(Length::Fill));
    }
    if n.pad.is_focused(&card_id(note.id)) {
        let says = haiiro_iced::body(format!("A {} · X dismiss", words(&press))).ink(Ink::Muted);
        let id = card_id(note.id);
        let ring = hold.then(|| {
            pad::hold_ring(
                n.pad.hold_progress(&id).unwrap_or(0.),
                RingInk::Reboot,
                n.pad.hold_done(&id),
            )
        });
        col = col.push(
            row![says, Space::new().width(Length::Fill)]
                .push(ring)
                .align_y(Alignment::Center),
        );
    }
    let on_a = match press {
        Press::Open => Message::PadOpen(note.id),
        Press::Look(None) => Message::PadLook(note.id),
        Press::Look(Some(r)) => Message::PadAllow(note.id, r.id.clone()),
        Press::Answer(a) => Message::PadAnswer(note.id, a.identifier.clone()),
    };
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
        .hold(hold)
        .on_a(on_a)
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
}
