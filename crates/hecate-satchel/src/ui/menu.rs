//! The context menu (right click, SatchelMenu board) and the drop menu (a drop that asks,
//! SatchelDrop board). Both float where the pointer was; every entry shows its key, and the
//! keys work while the menu is open.

use std::ops::Range;

use haiiro_iced::iced::mouse::{Interaction, ScrollDelta};
use haiiro_iced::iced::widget::{Column, column, container, mouse_area, pin, stack};
use haiiro_iced::iced::{Background, Border, Element, Length, Padding, Point, Size};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{rich, seg};

use hecate_satchel::core::keys::Command;

use super::Message;
use super::fmt;

/// What an entry does.
#[derive(Clone, Debug)]
pub enum Act {
    /// The same as a key's command.
    Cmd(Command),
    NewTab,
    /// A terminal in this folder.
    TerminalIn(std::path::PathBuf),
    /// The drop menu's answers.
    Drop(DropAct),
    /// Go to this file's folder, the cursor on it (the recent files).
    Reveal(std::path::PathBuf),
    /// Press these keys (`g h`): the pad's places menu.
    Keys(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropAct {
    Copy,
    Move,
    Link,
    Cancel,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub label: String,
    /// The key shown on the right (and pressed while the menu is open).
    pub key: String,
    pub act: Act,
    pub danger: bool,
    /// A rule above this entry.
    pub rule: bool,
    pub enabled: bool,
}

impl Item {
    pub fn new(label: impl Into<String>, key: impl Into<String>, act: Act) -> Item {
        Item {
            label: label.into(),
            key: key.into(),
            act,
            danger: false,
            rule: false,
            enabled: true,
        }
    }

    pub fn danger(mut self) -> Item {
        self.danger = true;
        self
    }

    pub fn rule(mut self) -> Item {
        self.rule = true;
        self
    }

    pub fn enabled(mut self, on: bool) -> Item {
        self.enabled = on;
        self
    }
}

#[derive(Clone, Debug)]
pub struct Menu {
    pub title: String,
    pub items: Vec<Item>,
    pub cursor: usize,
    pub at: Point,
}

const ROW_H: f32 = 24.;

impl Menu {
    pub fn new(title: impl Into<String>, items: Vec<Item>, at: Point) -> Menu {
        let cursor = items.iter().position(|i| i.enabled).unwrap_or(0);
        Menu {
            title: title.into(),
            items,
            cursor,
            at,
        }
    }

    pub fn step(&mut self, by: i32) {
        let n = self.items.len();
        if n == 0 {
            return;
        }
        let mut i = self.cursor;
        for _ in 0..n {
            i = (i as i64 + by.signum() as i64).rem_euclid(n as i64) as usize;
            if self.items[i].enabled {
                self.cursor = i;
                return;
            }
        }
    }

    /// The entry a key picks.
    pub fn by_key(&self, key: &str) -> Option<usize> {
        self.items
            .iter()
            .position(|i| i.enabled && !i.key.is_empty() && i.key == key)
    }

    fn size(&self) -> Size {
        let label = self.items.iter().map(|i| fmt::cells(&i.label)).max().unwrap_or(8);
        let key = self.items.iter().map(|i| fmt::cells(&i.key)).max().unwrap_or(0);
        let w = (label.max(fmt::cells(&self.title)) + key + 7) as f32 * 8. + 16.;
        let rules = self.items.iter().filter(|i| i.rule).count() as f32;
        Size::new(w, (self.items.len() as f32 + 1.) * ROW_H + rules * 5. + 10.)
    }

    /// The entries that fit a window this high, the cursor's among them.
    fn shown(&self, height: f32) -> Range<usize> {
        let n = self.items.len();
        if self.size().height <= height {
            return 0..n;
        }
        // every entry with its rule, so the rows shown always fit
        let fit = (((height - ROW_H - 10.) / (ROW_H + 5.)) as usize).clamp(1, n);
        let start = (self.cursor + 1).saturating_sub(fit).min(n - fit);
        start..start + fit
    }

    /// The menu over `under`, kept inside a window of `window` size. A press outside closes it.
    pub fn view<'a>(&'a self, under: Element<'a, Message>, window: Size) -> Element<'a, Message> {
        let size = self.size();
        let x = self.at.x.min(window.width - size.width).max(0.);
        let y = if self.at.y + size.height > window.height {
            (self.at.y - size.height).max(0.)
        } else {
            self.at.y
        };
        let shown = self.shown(window.height);
        let label_w = self.items.iter().map(|i| fmt::cells(&i.label)).max().unwrap_or(8);
        let mut col: Column<'a, Message> = column![
            container(rich::<Message>([seg(self.title.clone(), Ink::Muted)]))
                .height(ROW_H)
                .padding(Padding::from([4., 8.]))
        ];
        for (i, it) in self.items.iter().enumerate().skip(shown.start).take(shown.len()) {
            if it.rule && i > shown.start {
                col = col.push(
                    container(
                        container("")
                            .width(Length::Fill)
                            .height(1.)
                            .style(|_| container::Style {
                                background: Some(Background::Color(Ink::InkHairline.color())),
                                ..container::Style::default()
                            }),
                    )
                    .padding(Padding::from([2., 0.])),
                );
            }
            let on = i == self.cursor && it.enabled;
            let ink = match (it.enabled, it.danger) {
                (false, _) => Ink::Muted,
                (true, true) => Ink::Love,
                (true, false) => Ink::Text,
            };
            let line = rich::<Message>([
                seg(if on { "» " } else { "  " }, Ink::Rose),
                seg(format!("{:<w$}  ", it.label, w = label_w), ink),
                seg(it.key.clone(), Ink::Gold),
            ]);
            let cell = container(line)
                .width(Length::Fill)
                .height(ROW_H)
                .padding(Padding::from([4., 4.]))
                .style(move |_| container::Style {
                    background: on.then(|| Background::Color(Ink::Overlay.color())),
                    ..container::Style::default()
                });
            let mut area = mouse_area(cell).on_enter(Message::MenuHover(i));
            if it.enabled {
                area = area
                    .on_release(Message::MenuPick(i))
                    .interaction(Interaction::Pointer);
            }
            col = col.push(area);
        }
        let panel = container(col)
            .width(size.width)
            .padding(4.)
            .style(|_| container::Style {
                background: Some(Background::Color(Ink::Surface.color())),
                border: Border {
                    color: Ink::Pine.color(),
                    width: 1.,
                    radius: 0.into(),
                },
                ..container::Style::default()
            });
        // The panel must report an interaction everywhere it is drawn: iced's `stack` only keeps
        // a press away from the layers below (the catcher, which closes the menu) when the layer
        // on top says the cursor is over something.
        let mut panel = mouse_area(panel).interaction(Interaction::Idle);
        if shown.len() < self.items.len() {
            panel = panel.on_scroll(|d| {
                let (ScrollDelta::Lines { y, .. } | ScrollDelta::Pixels { y, .. }) = d;
                Message::MenuStep(if y > 0. { -1 } else { 1 })
            });
        }
        let catcher = mouse_area(container("").width(Length::Fill).height(Length::Fill))
            .on_press(Message::MenuClose)
            .on_right_press(Message::MenuClose);
        stack![under, catcher, pin(panel).x(x).y(y)].into()
    }
}

/// The drop menu: copy, move, link or cancel, with the modifiers that skip it.
pub fn drop_menu(at: Point, count: usize, target: &str, same_fs: bool) -> Menu {
    let what = if count == 1 {
        "1 item".to_string()
    } else {
        format!("{count} items")
    };
    let mut items = vec![
        Item::new("copy here", "c", Act::Drop(DropAct::Copy)),
        Item::new("move here", "m", Act::Drop(DropAct::Move)),
        Item::new("link here", "l", Act::Drop(DropAct::Link)),
        Item::new("cancel", "Esc", Act::Drop(DropAct::Cancel)).rule(),
    ];
    // The likely answer first under the cursor: Dolphin's rule, move on the same disk.
    if same_fs {
        items.swap(0, 1);
    }
    Menu::new(format!("drop {what} into {target}"), items, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stepping_skips_disabled_entries_and_wraps() {
        let items = vec![
            Item::new("a", "a", Act::NewTab),
            Item::new("b", "b", Act::NewTab).enabled(false),
            Item::new("c", "c", Act::NewTab),
        ];
        let mut m = Menu::new("t", items, Point::ORIGIN);
        assert_eq!(m.cursor, 0);
        m.step(1);
        assert_eq!(m.cursor, 2);
        m.step(1);
        assert_eq!(m.cursor, 0);
        m.step(-1);
        assert_eq!(m.cursor, 2);
        assert_eq!(m.by_key("b"), None);
        assert_eq!(m.by_key("c"), Some(2));
    }

    #[test]
    fn a_menu_higher_than_the_window_follows_the_cursor() {
        let items = (0..30)
            .map(|i| Item::new(i.to_string(), "", Act::NewTab))
            .collect();
        let mut m = Menu::new("t", items, Point::ORIGIN);
        assert_eq!(m.shown(2000.), 0..30);
        let first = m.shown(400.);
        assert_eq!(first.start, 0);
        assert!((10..16).contains(&first.len()), "{first:?}");
        for _ in 0..29 {
            m.step(1);
            assert!(m.shown(400.).contains(&m.cursor));
        }
        assert_eq!(m.shown(400.).end, 30);
        assert_eq!(m.shown(1.).len(), 1);
    }

    #[test]
    fn the_drop_menu_puts_move_first_on_the_same_disk() {
        let m = drop_menu(Point::ORIGIN, 2, "Documents", true);
        assert!(matches!(m.items[0].act, Act::Drop(DropAct::Move)));
        let m = drop_menu(Point::ORIGIN, 1, "Documents", false);
        assert!(matches!(m.items[0].act, Act::Drop(DropAct::Copy)));
    }
}
