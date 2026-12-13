//! What the chooser adds to the window (ChooserOpen, ChooserSave, ChooserFolder boards): the
//! places column on the left, and the rows at the bottom: the filters and the app's choices,
//! the save name, and a line that says what Enter will do beside the buttons.

use haiiro_iced::iced::widget::{Column, Row as IRow, Space, column, container, mouse_area, row};
use haiiro_iced::iced::{Alignment, Background, Element, Length, Padding};
use haiiro_iced::tokens::Ink;
use haiiro_iced::{InkButton, chip, deco, keycap, rich, seg, segmented};

use hecate_satchel::core::places::PlaceKind;

use super::update::Msg;
use super::{Chooser, Focus, Kind};
use crate::ui::icons::{self, Badge, Icon};
use crate::ui::{App, Message, fmt};

/// One bottom row's height.
pub const ROW: f32 = 30.;
/// Width of the places column.
pub const PLACES: f32 = 170.;

fn fill<'a>(content: impl Into<Element<'a, Message>>, ink: Ink) -> container::Container<'a, Message> {
    container(content).style(move |_| container::Style {
        background: Some(Background::Color(ink.color())),
        ..container::Style::default()
    })
}

fn msg(m: Msg) -> Message {
    Message::Portal(m)
}

fn icon_of(kind: PlaceKind) -> Icon {
    match kind {
        PlaceKind::Drive => Icon::DriveUsb,
        PlaceKind::Remote => Icon::DriveNetwork,
        PlaceKind::Root => Icon::DriveInternal,
        _ => Icon::Folder,
    }
}

/// A label with its key under it in a cap: `cancel [esc]`.
fn button<'a>(label: String, ink: Ink, key: &str, m: Msg) -> Element<'a, Message> {
    row![
        InkButton::new(label).ink(ink).on_press(msg(m)),
        keycap(key.to_owned())
    ]
    .spacing(4)
    .align_y(Alignment::Center)
    .into()
}

fn line<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .height(ROW)
        .padding(Padding::from([0., 10.]))
        .align_y(Alignment::Center)
        .into()
}

impl Chooser {
    fn has_options_row(&self) -> bool {
        match self.ask.kind {
            // Saving puts the filters beside the name; the choices get their own row.
            Kind::Save => !self.ask.choices.is_empty(),
            _ => !self.ask.filters.is_empty() || !self.ask.choices.is_empty(),
        }
    }

    /// How many rows the chooser takes at the bottom.
    pub fn rows(&self) -> usize {
        1 + usize::from(self.ask.kind == Kind::Save) + usize::from(self.has_options_row())
    }

    pub fn height(&self) -> f32 {
        self.rows() as f32 * ROW + 1.
    }

    fn filters_view(&self) -> Option<Element<'_, Message>> {
        if self.ask.filters.is_empty() {
            return None;
        }
        let at = self.filter.unwrap_or(0);
        let names: Vec<String> = self.ask.filters.iter().map(|f| f.name.to_lowercase()).collect();
        let pick: Element<'_, Message> = if names.len() <= 4 {
            segmented(names, at, |i| msg(Msg::Filter(i)))
        } else {
            // Many filters: one name between arrows, Alt+F steps it.
            let n = names.len();
            row![
                mouse_area(rich::<Message>([seg("‹ ", Ink::Subtle)]))
                    .on_press(msg(Msg::Filter((at + n - 1) % n))),
                rich::<Message>([seg(names[at].clone(), Ink::Text)]),
                mouse_area(rich::<Message>([seg(" ›", Ink::Subtle)]))
                    .on_press(msg(Msg::Filter((at + 1) % n))),
            ]
            .into()
        };
        let patterns: Vec<String> = self.ask.filters[at]
            .rules
            .iter()
            .map(|r| r.pattern.clone())
            .take(6)
            .collect();
        Some(
            row![
                pick,
                rich::<Message>([seg(format!("  {}", patterns.join(" ")), Ink::Muted)]),
                rich::<Message>([seg("  alt+f", Ink::InkMuted)]),
            ]
            .align_y(Alignment::Center)
            .into(),
        )
    }

    fn choices_view(&self) -> Option<Element<'_, Message>> {
        if self.ask.choices.is_empty() {
            return None;
        }
        let mut r = IRow::new().spacing(8).align_y(Alignment::Center);
        r = r.push(rich::<Message>([seg(
            format!("{} asks", self.ask.who()),
            Ink::Subtle,
        )]));
        for (i, (c, v)) in self.ask.choices.iter().zip(&self.values).enumerate() {
            let hint = if i < 9 {
                format!("alt+{}", i + 1)
            } else {
                String::new()
            };
            if c.is_switch() {
                r = r.push(mouse_area(chip(c.label.to_lowercase(), v == "true")).on_press(msg(Msg::Step(i))));
            } else {
                let at = c.options.iter().position(|o| o.id == *v).unwrap_or(0);
                let ids: Vec<String> = c.options.iter().map(|o| o.id.clone()).collect();
                let labels: Vec<String> = c.options.iter().map(|o| o.label.to_lowercase()).collect();
                r = r.push(rich::<Message>([seg(c.label.to_lowercase(), Ink::Subtle)]));
                r = r.push(segmented(labels, at, move |j| {
                    msg(Msg::Choice(i, ids[j].clone()))
                }));
            }
            r = r.push(rich::<Message>([seg(hint, Ink::InkMuted)]));
        }
        Some(r.into())
    }

    fn name_view(&self) -> Element<'_, Message> {
        let on = self.focus == Focus::Name;
        let l = &self.name;
        let before = l.text[..l.cursor].to_string();
        let mut rest = l.text[l.cursor..].chars();
        let at = rest.next().map(|c| c.to_string()).unwrap_or(" ".into());
        let after = rest.as_str().to_string();
        // A fresh name shows its stem selected: typing replaces it.
        let field: Element<'_, Message> = if self.name_fresh && on {
            row![
                fill(rich::<Message>([seg(before, Ink::Base)]), Ink::Iris),
                fill(rich::<Message>([seg(at, Ink::Base)]), Ink::Gold),
                rich::<Message>([seg(after, Ink::Text)]),
            ]
            .into()
        } else if on {
            row![
                rich::<Message>([seg(before, Ink::Text)]),
                fill(rich::<Message>([seg(at, Ink::Base)]), Ink::Gold),
                rich::<Message>([seg(after, Ink::Text)]),
            ]
            .into()
        } else {
            rich::<Message>([seg(l.text.clone(), Ink::Subtle)])
        };
        let boxed = fill(
            container(field).padding(Padding::from([3., 6.])),
            if on { Ink::Overlay } else { Ink::Surface },
        )
        .width(Length::Fill);
        let mut r = row![
            rich::<Message>([seg("save as  ", Ink::Gold)]),
            mouse_area(boxed).on_press(msg(Msg::FocusName)),
        ]
        .spacing(0)
        .align_y(Alignment::Center);
        if let Some(f) = self.filters_view() {
            r = r.push(Space::new().width(12.));
            r = r.push(f);
        }
        r.into()
    }
}

impl App {
    /// The places column (instead of the parent folder).
    pub fn places_view(&self) -> Element<'_, Message> {
        let Some(c) = &self.chooser else {
            return fill("", Ink::Base).into();
        };
        let here = self
            .tab()
            .cwd
            .as_local()
            .and_then(|p| super::places::containing(&c.places, p));
        let mut col = Column::new();
        for (i, p) in c.places.iter().enumerate() {
            let on = here == Some(i);
            let icon = icon_of(p.kind);
            let ink = if on { Ink::Text } else { Ink::Subtle };
            let label = deco(rich::<Message>([seg(fmt::fit(&p.label, 18), ink)]))
                .padding(Padding {
                    top: 4.,
                    right: 6.,
                    bottom: 4.,
                    left: 30.,
                })
                .width(Length::Fill)
                .under(move |r, b| {
                    if on {
                        haiiro_iced::draw::rect(r, b, Ink::HighlightMed.color());
                    }
                    let at = haiiro_iced::iced::Point::new(b.x + 8., b.y + ((b.height - 16.) / 2.).floor());
                    icons::paint(r, icon, Badge::None, at, 1., false);
                });
            col = col.push(mouse_area(label).on_press(msg(Msg::Place(i))));
        }
        fill(col, Ink::Base)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    /// What Enter will do and on what, for the last row.
    fn chooser_summary(&self, c: &Chooser) -> Vec<haiiro_iced::Seg> {
        if let Some(n) = &self.notice {
            return vec![seg(n.text.clone(), if n.error { Ink::Love } else { Ink::Foam })];
        }
        let cwd = self.tab().cwd.as_local().map(|p| p.to_path_buf());
        let free = |p: &std::path::Path| {
            self.free
                .get(p)
                .map(|f| format!(" · {} free", fmt::size(*f)))
                .unwrap_or_default()
        };
        match (c.ask.kind, c.ask.folders()) {
            (Kind::Save, _) => {
                let Some(cwd) = cwd else {
                    return vec![seg("saving needs a folder on disk", Ink::Love)];
                };
                let name = c.name.text.trim();
                let exists = !name.is_empty() && cwd.join(name).symlink_metadata().is_ok();
                let write = super::update::writable(&cwd);
                let mut v = vec![seg("into ", Ink::Subtle), seg(fmt::tilde(&cwd), Ink::Foam)];
                v.push(seg(free(&cwd), Ink::Muted));
                if !write {
                    v.push(seg(" · you can't write here", Ink::Love));
                } else if exists {
                    v.push(seg(
                        format!(" · {name} is in this folder: saving asks first"),
                        Ink::Gold,
                    ));
                }
                v
            }
            (_, true) => {
                let Some(cwd) = cwd else {
                    return vec![seg("pick a folder on disk", Ink::Love)];
                };
                let target = self.chooser_target_folder(&cwd);
                let write = super::update::writable(&target);
                let mut v = vec![
                    seg("this folder ", Ink::Gold),
                    seg(fmt::tilde(&target), Ink::Foam),
                    seg(free(&cwd), Ink::Muted),
                ];
                if c.ask.kind == Kind::SaveFiles {
                    let files = c.ask.files.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
                    let more = c.ask.files.len().saturating_sub(3);
                    let more = if more > 0 {
                        format!(" +{more}")
                    } else {
                        String::new()
                    };
                    v.push(seg(format!(" · saves {files}{more} here"), Ink::Subtle));
                }
                v.push(if write {
                    seg(" · you can write here", Ink::Muted)
                } else {
                    seg(
                        " · you can't write here",
                        if c.ask.kind == Kind::SaveFiles {
                            Ink::Love
                        } else {
                            Ink::Muted
                        },
                    )
                });
                v
            }
            (_, false) => {
                let picked: Vec<_> = self
                    .targets()
                    .into_iter()
                    .filter_map(|l| l.as_local().map(|p| p.to_path_buf()))
                    .filter(|p| !p.is_dir())
                    .collect();
                if picked.is_empty() {
                    let lead = if c.ask.title.is_empty() {
                        "pick a file".to_owned()
                    } else {
                        c.ask.title.to_lowercase()
                    };
                    return vec![seg(lead, Ink::Subtle)];
                }
                let bytes: u64 = picked
                    .iter()
                    .filter_map(|p| p.metadata().ok())
                    .map(|m| m.len())
                    .sum();
                let names: Vec<String> = picked
                    .iter()
                    .take(3)
                    .filter_map(|p| p.file_name().map(fmt::name))
                    .collect();
                let more = picked.len().saturating_sub(3);
                let more = if more > 0 {
                    format!(" +{more}")
                } else {
                    String::new()
                };
                let mut v = Vec::new();
                if picked.len() > 1 {
                    v.push(seg(format!("{} selected  ", picked.len()), Ink::Gold));
                }
                v.push(seg(
                    format!("{}{more} · {}", names.join(", "), fmt::size(bytes)),
                    Ink::Subtle,
                ));
                v
            }
        }
    }

    fn accept_words(&self, c: &Chooser) -> String {
        if !c.ask.accept_label.is_empty() {
            return c.ask.accept_label.to_lowercase();
        }
        match (c.ask.kind, c.ask.folders()) {
            (Kind::Save, _) => "save".into(),
            (Kind::SaveFiles, _) => "save here".into(),
            (_, true) => "choose this folder".into(),
            (_, false) => {
                let n = self
                    .targets()
                    .iter()
                    .filter(|l| l.as_local().is_some_and(|p| !p.is_dir()))
                    .count();
                if n > 1 { format!("open {n}") } else { "open".into() }
            }
        }
    }

    /// The rows at the bottom.
    pub fn chooser_view(&self) -> Option<Element<'_, Message>> {
        let c = self.chooser.as_ref()?;
        let mut col = column![fill("", Ink::InkHairline).width(Length::Fill).height(1.)];
        if c.ask.kind == Kind::Save {
            col = col.push(line(c.name_view()));
        }
        if c.has_options_row() {
            let mut r = IRow::new().spacing(16).align_y(Alignment::Center);
            if c.ask.kind != Kind::Save
                && let Some(f) = c.filters_view()
            {
                r = r.push(rich::<Message>([seg("show", Ink::Subtle)]));
                r = r.push(f);
            }
            if let Some(ch) = c.choices_view() {
                r = r.push(ch);
            }
            col = col.push(line(r));
        }
        let mut buttons = IRow::new().spacing(10).align_y(Alignment::Center);
        if c.ask.folders() {
            buttons = buttons.push(
                mouse_area(rich::<Message>([seg(
                    "ctrl+enter: the folder you are in",
                    Ink::InkMuted,
                )]))
                .on_press(msg(Msg::Here)),
            );
        }
        buttons = buttons.push(button("cancel".into(), Ink::Subtle, "esc", Msg::Cancel));
        buttons = buttons.push(button(self.accept_words(c), Ink::Gold, "enter", Msg::Accept));
        let last = row![
            container(rich::<Message>(self.chooser_summary(c)))
                .width(Length::Fill)
                .clip(true),
            buttons
        ]
        .align_y(Alignment::Center);
        col = col.push(line(last));
        Some(fill(col, Ink::Surface).width(Length::Fill).into())
    }
}

impl App {
    /// The chooser's columns: places at a fixed width, the folder, the preview at a third.
    pub fn chooser_columns(
        &self,
        b: haiiro_iced::iced::Rectangle,
    ) -> Vec<(crate::ui::list::Col, haiiro_iced::iced::Rectangle)> {
        use crate::ui::list::Col;
        use haiiro_iced::iced::{Point, Rectangle, Size};
        let places = PLACES.min((b.width * 0.22).floor());
        let preview = (b.width * 0.32).floor();
        let current = (b.width - places - preview - 2.).max(0.);
        let mut x = b.x;
        let mut out = Vec::new();
        for (c, w) in [
            (Col::Parent, places),
            (Col::Current, current),
            (Col::Preview, preview),
        ] {
            out.push((c, Rectangle::new(Point::new(x, b.y), Size::new(w, b.height))));
            x += w + 1.;
        }
        out
    }
}
