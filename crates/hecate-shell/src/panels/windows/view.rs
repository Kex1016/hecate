//! How the window list looks: the entries in the bar, the hover windows and an app's menu
//! (boards WindowList and WindowListStates).

use haiiro_iced::deco::deco;
use haiiro_iced::dither::Dith;
use haiiro_iced::{Ink, ListRow, Role, draw, text};
use iced::widget::{Column, Row, column, container, image, mouse_area, responsive};
use iced::{Alignment, Element, Length, Padding, Rectangle, mouse};

use super::model::{self, Entry, Win};
use super::{List, Message as Msg};
use crate::panels::bar::{Message, Seg};

/// A row of the hover windows, and their widths.
const ROW: f32 = 28.;
pub const WIDTH: f32 = 320.;
/// The menu's width, and what its border and shadow add below it.
pub const MENU: f32 = 280.;
const SHADOW: f32 = 8.;
/// The least room the list is worth: the app in use and `+N`.
pub const LEAST: f32 = 72.;
/// More rows than this scroll.
const ROWS: usize = 14;

/// A window's line under its app.
const LINE: iced::Size = iced::Size::new(8., 2.);

/// What the bar lends the list: a segment with its clicks and hover.
type Segment<'a> = Box<dyn Fn(Seg, Element<'a, Message>) -> Element<'a, Message> + 'a>;

impl List {
    /// The list in the bar of `output`. `hot` is the entry under the pointer, or the one whose
    /// menu is open.
    pub fn bar<'a>(
        &'a self,
        entries: Vec<Entry>,
        unread: Vec<usize>,
        title: bool,
        output: Option<String>,
        hot: Option<Seg>,
        segment: Segment<'a>,
    ) -> Element<'a, Message> {
        responsive(move |room| {
            let fit = model::fit(&entries, &unread, title, room.width);
            let keys = fit.hidden.iter().map(|i| entries[*i].key.clone()).collect();
            self.hidden.borrow_mut().insert(output.clone(), keys);
            let mut line = Row::new().spacing(model::GAP).align_y(Alignment::Center);
            for i in &fit.shown {
                let e = &entries[*i];
                let seg = Seg::App(e.key.clone());
                let hot = match &hot {
                    Some(Seg::App(k) | Seg::AppMenu(k)) => *k == e.key,
                    _ => false,
                };
                line = line.push(segment(seg, self.entry_view(e, unread[*i], fit.title, hot)));
            }
            if !fit.hidden.is_empty() {
                let more = text(Role::Body, format!("+{}", fit.hidden.len())).ink(Ink::Subtle);
                line = line.push(segment(Seg::MoreApps, container(more).padding([0., 6.]).into()));
            }
            line.into()
        })
        .into()
    }

    fn entry_view<'a>(&self, e: &Entry, unread: usize, title: usize, hot: bool) -> Element<'a, Message> {
        let used = e.in_use();
        let mut line = Row::new()
            .spacing(model::PAD)
            .align_y(Alignment::Center)
            .push(self.icon(e));
        if let Some(w) = used.filter(|_| title > 0) {
            line = line.push(text(Role::Body, model::cut(&w.title, title)));
        }
        if unread > 0 {
            let count = text(Role::Body, model::count(unread)).ink(Ink::Love.on());
            line = line.push(
                deco(count)
                    .padding([0., 4.])
                    .under(|r, b| draw::rect(r, b, Ink::Love)),
            );
        }
        let band = match (used.is_some(), hot) {
            (_, true) => Some(Ink::HighlightMed),
            (true, false) => Some(Ink::Overlay),
            _ => None,
        };
        let lines = e.lines().to_vec();
        let urgent = e.urgent();
        deco(container(line).height(Length::Fill).align_y(Alignment::Center))
            .height(Length::Fill)
            .padding([0., model::PAD])
            .under(move |r, b| {
                if let Some(band) = band {
                    draw::rect(r, b, band);
                }
                window_lines(r, b, &lines, urgent);
            })
            .into()
    }

    /// An entry's icon at 16 px; dimmed while the app is not open.
    fn icon<'a>(&self, e: &Entry) -> Element<'a, Message> {
        self.pin_icon(&e.key, e.here)
    }

    /// The icon of the entry `key`.
    pub fn pin_icon<'a, M: 'a>(&self, key: &str, bright: bool) -> Element<'a, M> {
        let opacity = if bright { 1. } else { 0.38 };
        let filter = if self.own_colours {
            image::FilterMethod::Linear
        } else {
            image::FilterMethod::Nearest
        };
        match self.icons.get(key).cloned().flatten() {
            Some(handle) => image(handle)
                .width(16)
                .height(16)
                .filter_method(filter)
                .opacity(opacity)
                .into(),
            None => haiiro_iced::dither::dith(Dith::Muted)
                .size(16., 16.)
                .opacity(opacity)
                .into(),
        }
    }

    /// The hover window's height for `rows` rows.
    pub fn window_height(&self) -> f32 {
        self.rows.get().min(ROWS) as f32 * ROW + 12. + 18.
    }

    /// The hover window of an app: its windows, each with its workspace.
    pub fn windows<'a>(&self, e: &Entry) -> Element<'a, Message> {
        let rows = e.windows.iter().map(|w| window_row(w, w.title.clone())).collect();
        let words = if e.windows.is_empty() {
            "not open: a click starts it"
        } else {
            "middle click closes a window"
        };
        listed(rows, words)
    }

    /// The hover window of `+N`.
    pub fn more<'a>(&self, entries: &[Entry]) -> Element<'a, Message> {
        let mut rows = Vec::new();
        for e in entries {
            for w in &e.windows {
                let same = w.title.eq_ignore_ascii_case(&e.name);
                let label = if same {
                    e.name.clone()
                } else {
                    format!("{}: {}", e.name, w.title)
                };
                rows.push(window_row(w, label));
            }
            if e.windows.is_empty() {
                rows.push(
                    ListRow::new(e.name.clone())
                        .push(text(Role::Body, "–").ink(Ink::Muted))
                        .on_press(Message::List(Msg::Start(e.key.clone(), None)))
                        .tab_stop(false)
                        .into(),
                );
            }
        }
        let closed = entries.iter().any(|e| e.windows.is_empty());
        listed(
            rows,
            if closed {
                "–: pinned and not open"
            } else {
                "middle click closes a window"
            },
        )
    }

    /// An app's menu, at most `room` high: its own actions, its pin, closing what is open.
    pub fn menu<'a>(&self, e: &Entry, room: f32) -> Element<'a, Message> {
        let action = |(label, start)| menu_row(label, Ink::Text, None, Msg::Start(e.key.clone(), start));
        let actions = menu_actions(e).into_iter().map(action).collect();
        let mut rows = Column::new().push(scrolled(actions, menu_rows(e, room)));
        if e.app.is_some() {
            rows = rows.push(haiiro_iced::list::hr());
            let (words, mark) = if e.pinned {
                ("pinned to the bar", Some("✓"))
            } else {
                ("pin to the bar", None)
            };
            rows = rows.push(menu_row(words.into(), Ink::Text, mark, Msg::Pin(e.key.clone())));
        }
        if !e.windows.is_empty() {
            let ids = e.windows.iter().map(|w| w.id).collect();
            rows = rows.push(menu_row(
                close_words(e.windows.len()),
                Ink::Love,
                None,
                Msg::CloseAll(ids),
            ));
        }
        deco(rows)
            .width(MENU)
            .padding(MENU_PAD)
            .under(|r, b| {
                let shadow = Rectangle {
                    x: b.x + SHADOW,
                    y: b.y + SHADOW,
                    ..b
                };
                draw::rect(r, shadow, Ink::Base);
                draw::rect(r, b, Ink::Overlay);
                draw::outline(r, b, 1., Ink::Muted);
            })
            .into()
    }
}

const MENU_PAD: f32 = 4.;
/// [`haiiro_iced::list::hr`]'s height.
const RULE: f32 = 13.;

/// The menu's height on a screen with `room` for it, without its shadow.
pub fn menu_height(e: &Entry, room: f32) -> f32 {
    menu_rows(e, room) as f32 * ROW + menu_rest(e)
}

/// How many of the menu's actions show at once in a menu at most `room` high. The others are a
/// scroll away; the pin and "close" always show.
fn menu_rows(e: &Entry, room: f32) -> usize {
    let fit = ((room - menu_rest(e)) / ROW).floor().max(1.) as usize;
    menu_actions(e).len().min(fit)
}

/// What the menu has besides the actions.
fn menu_rest(e: &Entry) -> f32 {
    let app = if e.app.is_some() { RULE + ROW } else { 0. };
    let close = if e.windows.is_empty() { 0. } else { ROW };
    app + close + 2. * MENU_PAD
}

/// The menu's first rows and the action each runs (none: the app itself). An app that has no
/// action for a new window gets one from here: starting it again.
pub fn menu_actions(e: &Entry) -> Vec<(String, Option<String>)> {
    let Some(app) = &e.app else {
        return Vec::new();
    };
    let own = app.actions.iter().map(|a| (a.name.clone(), Some(a.id.clone())));
    let new = |id: &str| {
        matches!(
            id.to_ascii_lowercase().replace(['-', '_'], "").as_str(),
            "newwindow" | "new" | "newemptywindow"
        )
    };
    let first = if e.windows.is_empty() {
        Some("open")
    } else {
        (!app.actions.iter().any(|a| new(&a.id))).then_some("new window")
    };
    first
        .map(|words| (words.to_owned(), None))
        .into_iter()
        .chain(own)
        .collect()
}

fn close_words(n: usize) -> String {
    if n == 1 {
        "close the window".into()
    } else {
        format!("close {n} windows")
    }
}

fn menu_row<'a>(label: String, ink: Ink, mark: Option<&str>, message: Msg) -> Element<'a, Message> {
    let mut row = ListRow::new(label)
        .label_ink(ink)
        .tab_stop(false)
        .on_press(Message::ListMenu(message));
    if let Some(mark) = mark {
        row = row.push(text(Role::Body, mark.to_owned()).ink(Ink::Foam));
    }
    row.into()
}

fn window_row<'a>(w: &Win, label: String) -> Element<'a, Message> {
    let mut row = ListRow::new(label)
        .selected(w.focused)
        .tab_stop(false)
        .on_press(Message::List(Msg::Focus(w.id)));
    if w.urgent {
        row = row.label_ink(Ink::Love);
    } else if w.minimized {
        row = row.label_ink(Ink::Subtle).meta("minimised");
    }
    let place = w.workspace.map_or_else(|| "–".to_owned(), |n| n.to_string());
    row = row.push(text(Role::Body, place).ink(Ink::Foam));
    mouse_area(row)
        .on_middle_press(Message::List(Msg::Close(w.id)))
        .interaction(mouse::Interaction::Pointer)
        .into()
}

/// `rows`, scrolled when there are more than `most`.
fn scrolled<'a>(rows: Vec<Element<'a, Message>>, most: usize) -> Element<'a, Message> {
    let many = rows.len() > most;
    let list = Column::with_children(rows);
    if many {
        haiiro_iced::list::scroll(list.padding(Padding::default().right(12.)))
            .height(most as f32 * ROW)
            .into()
    } else {
        list.into()
    }
}

fn listed<'a>(rows: Vec<Element<'a, Message>>, words: &'static str) -> Element<'a, Message> {
    column![
        scrolled(rows, ROWS),
        text(Role::Caption, words).ink(Ink::InkMuted)
    ]
    .spacing(12)
    .into()
}

/// A line for every window at the bottom of the entry: text for the one in use, hollow while
/// minimised, love when the app wants attention.
fn window_lines(r: &mut draw::Renderer, b: Rectangle, windows: &[Win], urgent: bool) {
    const GAP: f32 = 4.;
    if windows.is_empty() {
        return;
    }
    let n = windows.len() as f32;
    let width = n * LINE.width + (n - 1.) * GAP;
    let mut x = (b.x + (b.width - width) / 2.).round();
    for w in windows {
        let ink = match (urgent, w.focused) {
            (true, _) => Ink::Love,
            (_, true) => Ink::Text,
            _ => Ink::Muted,
        };
        let bottom = b.y + b.height - 3.;
        if w.minimized {
            let hollow = Rectangle {
                x,
                y: bottom - 3.,
                width: LINE.width,
                height: 3.,
            };
            draw::outline(r, hollow, 1., ink);
        } else {
            let line = Rectangle {
                x,
                y: bottom - LINE.height,
                width: LINE.width,
                height: LINE.height,
            };
            draw::rect(r, line, ink);
        }
        x += LINE.width + GAP;
    }
}
