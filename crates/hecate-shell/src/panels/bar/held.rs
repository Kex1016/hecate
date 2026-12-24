//! The modifiers sticky keys hold down (board AccessibilityKeys), before the tray: outlined while
//! down for the next key, filled while locked.

use haiiro_iced::iced::widget::Row;
use haiiro_iced::iced::{Alignment, Element};
use haiiro_iced::tokens::Role;
use haiiro_iced::{Ink, deco, draw, text};
use hecate_ipc::StickyModifiers;

pub fn view<'a, M: 'a>(held: &StickyModifiers) -> Option<Element<'a, M>> {
    let caps = held
        .latched
        .iter()
        .map(|name| cap(name, false))
        .chain(held.locked.iter().map(|name| cap(name, true)));
    let caps: Vec<Element<'a, M>> = caps.collect();
    (!caps.is_empty()).then(|| {
        Row::with_children(caps)
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
    })
}

fn cap<'a, M: 'a>(name: &str, locked: bool) -> Element<'a, M> {
    let ink = if locked { Ink::Surface } else { Ink::Text };
    deco(text(Role::Body, name).ink(ink))
        .padding([1., 7.])
        .under(move |r, b| {
            if locked {
                draw::rect(r, b, Ink::Gold);
            } else {
                draw::outline(r, b, 1., Ink::Text);
            }
        })
        .into()
}
