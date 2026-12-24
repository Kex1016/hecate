//! DataTable: uppercase muted heads over a text rule, hairline rows, numbers on the right, the
//! selected row in overlay, and the pager under it.

use iced::widget::{Column, Row, Space, container, row};
use iced::{Element, Length, Padding};

use crate::button::InkButton;
use crate::deco::deco;
use crate::draw;
use crate::press::Message;
use crate::press::{Ring, Status, press};
use crate::text::{Seg, cells, text};
use crate::tokens::{Ink, Role};

const CELL_PAD: Padding = Padding {
    top: 6.,
    right: 8.,
    bottom: 6.,
    left: 8.,
};

/// A column of a [`DataTable`].
#[derive(Clone, Debug)]
pub struct Col {
    name: String,
    right: bool,
    fill: bool,
}

/// A text column, its head reading `name`.
pub fn col(name: impl Into<String>) -> Col {
    Col {
        name: name.into(),
        right: false,
        fill: false,
    }
}

impl Col {
    /// Numbers: right-aligned, head and cells.
    pub fn right(mut self) -> Self {
        self.right = true;
        self
    }

    /// This column takes the room left over (the first column does when none says so).
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }
}

/// A dense table at 14px. Cells are [`Seg`]s, so a cell can carry its own ink.
///
/// ```ignore
/// DataTable::new([col("player"), col("server"), col("playtime").right()])
///     .rows(players.iter().map(|p| vec![p.name.as_str().into(), ...]))
///     .selected(Some(0))
///     .on_select(Message::Pick)
/// ```
pub struct DataTable<'a, M> {
    columns: Vec<Col>,
    rows: Vec<Vec<Seg>>,
    selected: Option<usize>,
    on_select: Option<Box<dyn Fn(usize) -> M + 'a>>,
}

impl<'a, M: Message + 'a> DataTable<'a, M> {
    /// A table with these columns and no rows.
    pub fn new(columns: impl IntoIterator<Item = Col>) -> Self {
        Self {
            columns: columns.into_iter().collect(),
            rows: Vec::new(),
            selected: None,
            on_select: None,
        }
    }

    /// The rows, one [`Seg`] per column.
    pub fn rows(mut self, rows: impl IntoIterator<Item = Vec<Seg>>) -> Self {
        self.rows = rows.into_iter().collect();
        self
    }

    /// The row drawn in overlay (`tr.sel`).
    pub fn selected(mut self, row: Option<usize>) -> Self {
        self.selected = row;
        self
    }

    /// Makes rows pressable: click or Enter sends the row's index.
    pub fn on_select(mut self, f: impl Fn(usize) -> M + 'a) -> Self {
        self.on_select = Some(Box::new(f));
        self
    }

    /// Each column's width in pixels, or `None` for the one that fills.
    fn widths(&self) -> Vec<Option<f32>> {
        let fill = self.columns.iter().position(|c| c.fill).unwrap_or(0);
        let body_ch = Role::Code.ch();
        let head_ch = Role::Label.ch() + Role::Label.tracking();
        self.columns
            .iter()
            .enumerate()
            .map(|(i, c)| {
                if i == fill {
                    return None;
                }
                let head = cells(&c.name) as f32 * head_ch;
                let body = self
                    .rows
                    .iter()
                    .filter_map(|r| r.get(i))
                    .map(|s| cells(&s.text) as f32 * body_ch)
                    .fold(0., f32::max);
                Some(head.max(body) + CELL_PAD.left + CELL_PAD.right)
            })
            .collect()
    }
}

fn cell<'a, M: 'a>(content: Element<'a, M>, width: Option<f32>) -> Element<'a, M> {
    container(content)
        .padding(CELL_PAD)
        .width(width.map(Length::Fixed).unwrap_or(Length::Fill))
        .into()
}

impl<'a, M: Message + 'a> From<DataTable<'a, M>> for Element<'a, M> {
    fn from(t: DataTable<'a, M>) -> Self {
        let widths = t.widths();
        let head = Row::with_children(t.columns.iter().zip(&widths).map(|(c, w)| {
            let mut l = text(Role::Label, c.name.clone())
                .ink(Ink::InkMuted)
                .width(Length::Fill);
            if c.right {
                l = l.right();
            }
            cell(l.into(), *w)
        }));
        let head = deco(head)
            .width(Length::Fill)
            .over(|r, b| draw::hline(r, b.x, b.y + b.height - 1., b.width, Ink::Text));
        let mut out: Vec<Element<'a, M>> = vec![head.into()];
        let on_select = t.on_select;
        for (i, r) in t.rows.into_iter().enumerate() {
            let sel = t.selected == Some(i);
            let cells_ = Row::with_children(t.columns.iter().zip(&widths).zip(r).map(|((c, w), s)| {
                let mut l = text(Role::Code, s.text)
                    .ink_maybe(s.ink)
                    .truncate()
                    .width(Length::Fill);
                if c.right {
                    l = l.right();
                }
                cell(l.into(), *w)
            }));
            let row_el: Element<'a, M> = match &on_select {
                Some(f) => press(cells_)
                    .width(Length::Fill)
                    .on_press(f(i))
                    .ring(Ring::Inside)
                    .fg(|_| Ink::Text.color())
                    .paint(move |r, b, s: Status| {
                        if sel {
                            draw::rect(r, b, Ink::Overlay);
                        } else if s.hovered {
                            draw::rect(r, b, Ink::HighlightLow);
                        }
                        draw::hline(r, b.x, b.y, b.width, Ink::InkHairline);
                    })
                    .into(),
                None => deco(cells_)
                    .width(Length::Fill)
                    .fg(Ink::Text)
                    .under(move |r, b| {
                        if sel {
                            draw::rect(r, b, Ink::Overlay);
                        }
                        draw::hline(r, b.x, b.y, b.width, Ink::InkHairline);
                    })
                    .into(),
            };
            out.push(row_el);
        }
        Column::with_children(out).width(Length::Fill).into()
    }
}

/// The pager under a table: where the page is on the left ("1–3 of 312") in subtle 14px, and the
/// newer / older buttons on the right. A side that has nowhere to go gets `None`.
pub fn pager<'a, M: Message + 'a>(
    position: impl Into<String>,
    newer: Option<M>,
    older: Option<M>,
) -> Element<'a, M> {
    let mut newer_b = InkButton::new("‹ newer").flat().disabled(newer.is_none());
    if let Some(m) = newer {
        newer_b = newer_b.on_press(m);
    }
    let mut older_b = InkButton::new("older ›").disabled(older.is_none());
    if let Some(m) = older {
        older_b = older_b.on_press(m);
    }
    container(
        row![
            text(Role::Code, position).ink(Ink::Subtle),
            Space::new().width(Length::Fill),
            row![newer_b, older_b].spacing(8),
        ]
        .align_y(iced::Alignment::Center),
    )
    .padding(Padding {
        top: 12.,
        ..Padding::ZERO
    })
    .width(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_fit_their_widest_cell() {
        let t: DataTable<'_, ()> = DataTable::new([col("player"), col("playtime").right()])
            .rows([vec!["Pebblewick".into(), "212 h".into()]]);
        let w = t.widths();
        assert_eq!(w[0], None);
        // "playtime" head: 8 cells of 6px + 1px tracking, wider than "212 h" at 7px
        assert_eq!(w[1], Some(8. * 7. + 16.));
    }
}
