//! A PDF in the preview column: a page at a time with Lectern's widget, and the facts under it.
//! The file is read in Lectern's walled-off process. A locked one shows a lock and never asks.

use std::path::PathBuf;

use haiiro_iced::iced::widget::{Column, Row, column, container, space};
use haiiro_iced::iced::{Alignment, Background, Element, Length, Padding, Size, Task, padding};
use haiiro_iced::{Ink, Role, keycap, rich, seg, text};
use hecate_lectern::art::{LOCK, TORN, picture};
use hecate_lectern::engine::one_line;
use hecate_lectern::{Fit, Look, Options, Viewer};

use crate::ui::Message;

pub const PDF: &str = "application/pdf";

/// The room of the lines under the page.
const FACTS: f32 = 128.;
/// The widget leaves this much around a page.
const AROUND: f32 = 32.;

pub struct Pages {
    viewer: Viewer,
    name: String,
    /// The app that opens it.
    opens: Option<String>,
}

impl Pages {
    pub fn open(path: PathBuf, name: String, opens: Option<String>, density: f32) -> (Pages, Task<Message>) {
        let options = Options {
            look: Look {
                continuous: false,
                fit: Fit::Page,
                ..Look::default()
            },
            preview: true,
            density: Some(density),
            ..Options::default()
        };
        let (viewer, task) = Viewer::open(path, options);
        (Pages { viewer, name, opens }, task.map(Message::Pages))
    }

    pub fn update(&mut self, message: hecate_lectern::Message) -> Task<Message> {
        self.viewer.update(message).map(Message::Pages)
    }

    pub fn turn(&mut self, by: i32) -> Task<Message> {
        self.viewer.turn(by).map(Message::Pages)
    }

    /// The window moved to a screen with other pixels, or the text size changed. What the widget
    /// says about links and the like is nothing a preview acts on.
    pub fn settle(&mut self, density: f32) -> Task<Message> {
        self.viewer.events();
        self.viewer.set_density(density).map(Message::Pages)
    }

    pub fn is_locked(&self) -> bool {
        self.viewer.locked().is_some()
    }

    #[cfg(test)]
    pub fn viewer(&self) -> &Viewer {
        &self.viewer
    }

    /// In a column of this size.
    pub fn view<'a>(&'a self, room: Size, turn: Option<String>) -> Element<'a, Message> {
        let viewer = &self.viewer;
        if self.is_locked() {
            return said(
                picture(&LOCK, Ink::Gold),
                "locked with a password",
                "Enter opens it, and asks for it there.",
            );
        }
        if let Some(e) = viewer.error() {
            return said(picture(&TORN, Ink::Muted), "no preview", e.to_string());
        }
        if viewer.is_opening() {
            return ground(container(rich::<Message>([seg("reading...", Ink::Muted)])).padding(12));
        }
        let page = viewer.page();
        let count = viewer.page_count();
        let (w, h) = viewer.millimetres(page);
        // the facts come right under the page, not at the end of the column
        let facts = if room.height > 3. * FACTS { FACTS } else { 0. };
        let page_height = (room.width - AROUND).max(1.) * h / w.max(1.) + AROUND;
        let stage = container(viewer.view().map(Message::Pages))
            .width(Length::Fill)
            .height(page_height.min(room.height - facts).max(1.));
        if facts == 0. {
            return ground(stage);
        }
        let cells = ((room.width - 24.) / Role::Body.ch()) as usize;
        let mut line = Row::new().spacing(6).align_y(Alignment::Center).push(
            text(
                Role::Caption,
                format!("{} · page {} of {count}", one_line(&self.name, 60), page + 1),
            )
            .ink(Ink::Subtle)
            .truncate(),
        );
        if let Some(keys) = turn.filter(|_| count > 1) {
            line = line
                .push(keycap(keys))
                .push(text(Role::Caption, "turn pages here").ink(Ink::Subtle));
        }
        let mut under = Column::new()
            .spacing(3)
            .push(container(line).clip(true).height(22));
        let info = viewer.info();
        let facts_in_it = [
            ("title", info.and_then(|i| i.title.clone())),
            ("author", info.and_then(|i| i.author.clone())),
            ("pages", Some(format!("{count} · {w:.0} × {h:.0} mm"))),
            ("opens with", self.opens.clone()),
        ];
        for (name, value) in facts_in_it {
            if let Some(value) = value.filter(|v| !v.is_empty()) {
                under = under.push(rich::<Message>([
                    seg(format!("{name:<12}"), Ink::Muted),
                    seg(one_line(&value, cells.saturating_sub(12).max(8)), Ink::Text),
                ]));
            }
        }
        ground(column![
            stage,
            container(under)
                .padding(Padding::from([4., 12.]))
                .height(FACTS)
                .clip(true),
        ])
    }
}

fn ground<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .clip(true)
        .style(|_| container::Style {
            background: Some(Background::Color(Ink::Base.color())),
            ..container::Style::default()
        })
        .into()
}

fn said<'a>(
    picture: Element<'a, Message>,
    head: impl Into<String>,
    words: impl Into<String>,
) -> Element<'a, Message> {
    let all = column![
        container(picture).padding(padding::bottom(8)),
        text(Role::Body, head.into()).center().wrap(),
        text(Role::Body, words.into()).ink(Ink::Subtle).center().wrap(),
        space().height(8),
    ]
    .spacing(4)
    .align_x(Alignment::Center);
    ground(
        container(all)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .padding(12),
    )
}

#[cfg(test)]
#[path = "../../../hecate-lectern/tests/rig/mod.rs"]
mod desk;

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use haiiro_iced::iced::keyboard::{Key, Modifiers};

    use super::desk::{Program, Rig, helper, pdf::Pdf};
    use super::*;
    use crate::preview::Shown;
    use crate::ui::rig::Rig as Satchel;

    impl Program for Satchel {
        type Message = Message;
        fn view(&self) -> Element<'_, Message> {
            self.app.view()
        }
        fn update(&mut self, message: Message) -> Task<Message> {
            self.app.update(message)
        }
    }

    type Desk = Rig<Satchel>;

    fn window(make: impl FnOnce(&Path)) -> Desk {
        helper();
        let size = Size::new(1280., 800.);
        let mut satchel = Satchel::new(make);
        // what it began to open while nothing ran its tasks
        satchel.app.preview.clear();
        let mut desk = Rig::new(satchel, Task::none(), size, 1.);
        desk.say(Message::Resized(size));
        desk
    }

    #[track_caller]
    fn until(desk: &mut Desk, what: &str, done: impl Fn(&Desk) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(desk) {
            for event in desk.program.sent() {
                desk.say(Message::Bus(event));
            }
            desk.turn();
            assert!(Instant::now() < end, "still waiting: {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn key(desk: &mut Desk, key: &str) {
        desk.say(Message::Key {
            key: Key::Character(key.to_lowercase().into()),
            modified: Key::Character(key.into()),
            mods: if key.to_lowercase() == key {
                Modifiers::empty()
            } else {
                Modifiers::SHIFT
            },
            text: Some(key.into()),
            repeat: false,
        });
    }

    fn pages(desk: &Desk) -> Option<&Pages> {
        match &desk.program.app.preview.shown {
            Shown::Pdf(pages) => Some(&**pages),
            _ => None,
        }
    }

    fn drawn(desk: &Desk) -> bool {
        pages(desk).is_some_and(|p| p.viewer().document().is_some() && p.viewer().drawing().is_none())
    }

    fn book(title: &str, count: u32) -> Vec<u8> {
        let mut pdf = Pdf::new();
        for n in 1..=count {
            pdf.text_page("", &[&format!("{title}, page {n}")]);
        }
        pdf.bytes()
    }

    #[test]
    fn a_pdf_shows_its_pages_and_a_locked_one_a_lock() {
        let mut desk = window(|at| {
            std::fs::write(at.join("a.pdf"), book("walks", 3)).unwrap();
            let locked = include_bytes!("../../../hecate-lectern/helper/tests/locked.pdf");
            std::fs::write(at.join("b.pdf"), locked).unwrap();
            std::fs::write(at.join("c.pdf"), b"not one at all").unwrap();
        });
        until(&mut desk, "the page", drawn);
        desk.shot("satchel-pdf");
        key(&mut desk, "J");
        until(&mut desk, "the next page", drawn);
        assert_eq!(pages(&desk).unwrap().viewer().page(), 1);
        key(&mut desk, "K");
        assert_eq!(pages(&desk).unwrap().viewer().page(), 0);

        key(&mut desk, "j");
        until(&mut desk, "the lock", |d| pages(d).is_some_and(Pages::is_locked));
        assert!(desk.program.app.prompt.is_none());
        desk.shot("satchel-locked");
        key(&mut desk, "j");
        until(&mut desk, "the error", |d| {
            pages(d).is_some_and(|p| p.viewer().error().is_some())
        });
        desk.shot("satchel-broken");
    }

    #[test]
    fn running_over_a_folder_opens_only_the_one_it_ends_on() {
        let mut desk = window(|at| {
            for n in 10..40 {
                std::fs::write(at.join(format!("{n}.pdf")), book(&n.to_string(), 2)).unwrap();
            }
        });
        until(&mut desk, "the page", drawn);
        for _ in 0..29 {
            key(&mut desk, "j");
        }
        // none of those that were passed over was opened
        assert!(pages(&desk).is_none());
        assert!(matches!(desk.program.app.preview.shown, Shown::Loading));
        until(&mut desk, "the last one", drawn);
        assert_eq!(
            pages(&desk).unwrap().viewer().path().file_name().unwrap(),
            "39.pdf"
        );
    }
}
