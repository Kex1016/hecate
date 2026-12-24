//! Lists: ListRow (the selected row is an overlay band with the rose `»`), the hairline rule,
//! StageList, and the window's thin scrollbar.

use iced::widget::{Column, Row, Space, container, row, scrollable};
use iced::{Color, Element, Length, Padding};

use crate::chip::Status as BadgeStatus;
use crate::draw;
use crate::press::Message;
use crate::press::{Ring, Status, press};
use crate::scroll::Scroll;
use crate::text::{body, caption, text};
use crate::tokens::{CH, Ink, Role};

/// A column of rows with no gaps (`.list`).
pub fn list<'a, M: 'a>(rows: impl IntoIterator<Item = Element<'a, M>>) -> Element<'a, M> {
    Column::with_children(rows).width(Length::Fill).into()
}

/// The `.hr` rule: a hairline with 6px above and below.
pub fn hr<'a, M: 'a>() -> Element<'a, M> {
    container(
        crate::deco::deco(Space::new().width(Length::Fill).height(1.))
            .width(Length::Fill)
            .under(|r, b| draw::rect(r, b, Ink::InkHairline)),
    )
    .padding([6., 0.])
    .width(Length::Fill)
    .into()
}

/// A list row: a marker cell (the rose `»` when selected), the label that truncates, a muted
/// meta column, and anything after it.
///
/// ```ignore
/// ListRow::new("kitty").meta("terminal").selected(i == self.at).on_press(Message::Open(i))
/// ```
pub struct ListRow<'a, M> {
    label: String,
    label_ink: Option<Ink>,
    meta: Option<String>,
    marker: Option<(String, Ink)>,
    selected: bool,
    active: bool,
    disabled: bool,
    tab_stop: bool,
    trailing: Vec<Element<'a, M>>,
    leading: Option<Element<'a, M>>,
    on_press: Option<M>,
}

impl<'a, M: Message + 'a> ListRow<'a, M> {
    /// A row reading `label`.
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            label_ink: None,
            meta: None,
            marker: None,
            selected: false,
            active: false,
            disabled: false,
            tab_stop: true,
            trailing: Vec::new(),
            leading: None,
            on_press: None,
        }
    }

    /// The label's ink (text by default).
    pub fn label_ink(mut self, ink: Ink) -> Self {
        self.label_ink = Some(ink);
        self
    }

    /// The muted right column.
    pub fn meta(mut self, meta: impl Into<String>) -> Self {
        self.meta = Some(meta.into());
        self
    }

    /// A glyph in the marker cell instead of `»` (a check, a status).
    pub fn marker(mut self, glyph: impl Into<String>, ink: Ink) -> Self {
        self.marker = Some((glyph.into(), ink));
        self
    }

    /// The selected row: overlay band, rose `»`.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// The row the keyboard is on in a list it drives itself (a launcher): the foam outline,
    /// inside the row.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// 55% and skipped.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Whether Tab stops here (a list driven with arrows has one stop for the whole list).
    pub fn tab_stop(mut self, stop: bool) -> Self {
        self.tab_stop = stop;
        self
    }

    /// Something before the label (an icon, art).
    pub fn leading(mut self, e: impl Into<Element<'a, M>>) -> Self {
        self.leading = Some(e.into());
        self
    }

    /// Something after the meta column (a chip, a button).
    pub fn push(mut self, e: impl Into<Element<'a, M>>) -> Self {
        self.trailing.push(e.into());
        self
    }

    /// The message a click or Enter sends.
    pub fn on_press(mut self, m: M) -> Self {
        self.on_press = Some(m);
        self
    }
}

impl<'a, M: Message + 'a> From<ListRow<'a, M>> for Element<'a, M> {
    fn from(r: ListRow<'a, M>) -> Self {
        let (glyph, glyph_ink) = match r.marker {
            Some(m) => m,
            None => (if r.selected { "»".into() } else { String::new() }, Ink::Rose),
        };
        let mut items: Vec<Element<'a, M>> = vec![body(glyph).ink(glyph_ink).width(CH).into()];
        if let Some(l) = r.leading {
            items.push(l);
        }
        items.push(
            text(Role::Body, r.label)
                .ink_maybe(r.label_ink)
                .truncate()
                .width(Length::Fill)
                .into(),
        );
        if let Some(meta) = r.meta {
            items.push(caption(meta).ink(Ink::InkMuted).into());
        }
        items.extend(r.trailing);
        let selected = r.selected;
        let active = r.active;
        let interactive = r.on_press.is_some();
        press(
            Row::with_children(items)
                .spacing(12.)
                .align_y(iced::Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Shrink)
        .padding(Padding::from([5., 8.]))
        .on_press_maybe(r.on_press)
        .disabled(r.disabled)
        .focusable(r.tab_stop && interactive)
        .ring(Ring::Inside)
        .show_focus(active)
        .paint(move |rd, b, s: Status| {
            let b = iced::Rectangle {
                height: b.height.max(28.),
                ..b
            };
            if selected {
                draw::rect(rd, b, Ink::Overlay);
            } else if s.hovered && interactive {
                draw::rect(rd, b, Ink::HighlightMed);
            }
        })
        .into()
    }
}

/// Where a stage of a job is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StageState {
    /// Not started: `·` in muted.
    Waiting,
    /// Running: the fixed `>` in rose (the reduced-motion form, always).
    Running,
    /// Done: `✓` in foam.
    Done,
    /// Failed: `×` in love, the label in love.
    Failed,
}

/// StageList: a job's stages with their state, one 28px row each (`.stg`).
pub fn stage_list<'a, M: 'a>(
    stages: impl IntoIterator<Item = (impl Into<String>, StageState)>,
) -> Element<'a, M> {
    Column::with_children(stages.into_iter().map(|(label, state)| {
        let (glyph, gi, li) = match state {
            StageState::Waiting => ("·", Ink::Muted, Ink::Muted),
            StageState::Running => (">", Ink::Rose, Ink::Text),
            StageState::Done => ("✓", Ink::Foam, Ink::Text),
            StageState::Failed => ("×", Ink::Love, Ink::Love),
        };
        container(
            row![body(glyph).ink(gi).width(CH * 2.), body(label).ink(li)]
                .spacing(12.)
                .align_y(iced::Alignment::Center),
        )
        .height(28.)
        .padding([0., 8.])
        .align_y(iced::alignment::Vertical::Center)
        .into()
    }))
    .into()
}

/// The badge status for a stage (for summaries next to a StageList).
pub fn stage_status(state: StageState) -> BadgeStatus {
    match state {
        StageState::Waiting => BadgeStatus::Off,
        StageState::Running => BadgeStatus::Busy,
        StageState::Done => BadgeStatus::Ok,
        StageState::Failed => BadgeStatus::Bad,
    }
}

/// A scrolling column with the window's thin scrollbar: foam thumb on a muted track, 3px,
/// square. A finger scrolls it from anywhere, its buttons included.
pub fn scroll<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Scroll<'a, M> {
    scrollable(content)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new().width(3).scroller_width(3).spacing(6),
        ))
        .style(|_, _| {
            let rail = scrollable::Rail {
                background: Some(Ink::Muted.color().into()),
                border: iced::Border::default(),
                scroller: scrollable::Scroller {
                    background: Ink::Foam.color().into(),
                    border: iced::Border::default(),
                },
            };
            scrollable::Style {
                container: container::Style::default(),
                vertical_rail: rail,
                horizontal_rail: rail,
                gap: None,
                auto_scroll: scrollable::AutoScroll {
                    background: Color::TRANSPARENT.into(),
                    border: iced::Border::default(),
                    shadow: iced::Shadow::default(),
                    icon: Ink::Text.color(),
                },
            }
        })
        .into()
}
