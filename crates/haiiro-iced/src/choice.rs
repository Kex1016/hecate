//! Choices: Segmented (two to four words), Spin (a value that steps), TabBar (page words that
//! wrap) and Select (a list that opens under a box).

use iced::advanced::layout;
use iced::advanced::overlay;
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::widget::{self, Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Layout, Shell};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{Row, row};
use iced::{Color, Element, Event, Length, Point, Rectangle, Size, Vector, mouse, window};

use crate::draw::{self, Renderer};
use crate::fonts;
use crate::pointer::{self, Act, By};
use crate::press::Message;
use crate::press::{Status, press};
use crate::text::{body, cells};
use crate::tokens::{CH, DISABLED, Ink, LINE, alpha};

fn word_fg(on: bool) -> impl Fn(Status) -> Color {
    move |s: Status| {
        if on || s.hovered {
            Ink::Text.color()
        } else {
            Ink::Subtle.color()
        }
    }
}

fn band(on: bool) -> impl Fn(&mut Renderer, Rectangle, Status) {
    move |r: &mut Renderer, b: Rectangle, s: Status| {
        if on {
            draw::rect(r, b, draw::dim(Ink::Pine.color(), s.disabled));
        }
    }
}

/// Segmented: two to four words, the current one on a pine band. Each word is a tab stop; Left
/// and Right move the choice from any of them.
///
/// ```ignore
/// segmented(["stable", "testing"], self.channel, Message::Channel)
/// ```
pub fn segmented<'a, M: Message + 'a>(
    options: impl IntoIterator<Item = impl Into<String>>,
    selected: usize,
    on_change: impl Fn(usize) -> M + Clone + 'a,
) -> Element<'a, M> {
    let options: Vec<String> = options.into_iter().map(Into::into).collect();
    let count = options.len();
    Row::with_children(options.into_iter().enumerate().map(|(index, option)| {
        let on = index == selected;
        let f = on_change.clone();
        let k = on_change.clone();
        press(body(option))
            .padding([0., CH])
            .on_press(f(index))
            .focusable(on)
            .fg(word_fg(on))
            .paint(band(on))
            .keys(move |key, _| match key {
                Key::Named(Named::ArrowLeft) if selected > 0 => Some(k(selected - 1)),
                Key::Named(Named::ArrowRight) if selected + 1 < count => Some(k(selected + 1)),
                _ => None,
            })
            .into()
    }))
    .into()
}

/// Spin: a value between `‹ ›` that steps. Left/Down and Right/Up step it, as do clicks on the
/// arrows. The app owns the number and its limits; `cells` keeps the arrows still while the
/// value's width changes.
pub fn spin<'a, M: Message + 'a>(
    value: impl Into<String>,
    cells_wide: usize,
    on_step: impl Fn(i32) -> M + Clone + 'a,
) -> Element<'a, M> {
    let value: String = value.into();
    let width = CH * cells_wide.max(cells(&value)) as f32;
    let arrow = |glyph: &'static str, by: i32| {
        press(body(glyph))
            .on_press(on_step(by))
            .focusable(false)
            .fg(word_fg(false))
    };
    let keys = on_step.clone();
    press(row![arrow("‹", -1), body(value).width(width).center(), arrow("›", 1),].spacing(CH))
        .keys(move |key, _| match key {
            Key::Named(Named::ArrowLeft | Named::ArrowDown) => Some(keys(-1)),
            Key::Named(Named::ArrowRight | Named::ArrowUp) => Some(keys(1)),
            _ => None,
        })
        .into()
}

/// TabBar: a row of page words that wraps instead of scrolling. The current word sits on a pine
/// band; a hairline runs under the row. Each word is a tab stop; Enter picks it.
pub fn tab_bar<'a, M: Message + 'a>(
    pages: impl IntoIterator<Item = impl Into<String>>,
    current: usize,
    on_change: impl Fn(usize) -> M + 'a,
) -> Element<'a, M> {
    let words = Row::with_children(pages.into_iter().enumerate().map(|(index, page)| {
        let on = index == current;
        press(body(page))
            .padding([0., CH])
            .on_press(on_change(index))
            .fg(word_fg(on))
            .paint(band(on))
            .into()
    }))
    .wrap()
    .vertical_spacing(4.);
    crate::deco::deco(words)
        .width(Length::Fill)
        .padding(iced::Padding {
            bottom: 7.,
            ..iced::Padding::ZERO
        })
        .under(|r, b| draw::hline(r, b.x, b.y + b.height - 1., b.width, Ink::InkHairline))
        .into()
}

/// One choice of a [`Select`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// What the row and the closed box read.
    pub label: String,
    /// The row's muted right column: a count, a note, `default`.
    pub meta: Option<String>,
    /// Shown at 55% and skipped.
    pub disabled: bool,
}

impl Choice {
    /// A choice that reads `label`.
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            meta: None,
            disabled: false,
        }
    }

    /// The muted right column.
    pub fn meta(mut self, meta: impl Into<String>) -> Self {
        self.meta = Some(meta.into());
        self
    }

    /// Shown at 55% and skipped.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl<T: Into<String>> From<T> for Choice {
    fn from(label: T) -> Self {
        Choice::new(label)
    }
}

/// Select: a choice from a list of five or more, or a list that is not fixed. Closed it is a
/// `‹ value ›` box; open it is a window of rows under it, the current one on the overlay band
/// with the rose `»`.
///
/// Closed: Left and Right step through the choices; Enter, Space or Down open the list. Open: Up,
/// Down, Home and End move, Enter picks, Esc closes, a letter jumps to the next row starting
/// with it, a click outside closes it.
///
/// ```ignore
/// Select::new(REGIONS.iter().map(Choice::new), self.region, Message::Region)
/// ```
pub struct Select<'a, M> {
    choices: Vec<Choice>,
    selected: Option<usize>,
    on_change: Box<dyn Fn(usize) -> M + 'a>,
    placeholder: String,
    disabled: bool,
    bad: bool,
    forced_focus: bool,
    forced_open: bool,
}

impl<'a, M: Message + 'a> Select<'a, M> {
    /// A select over `choices` showing `selected`.
    pub fn new(
        choices: impl IntoIterator<Item = impl Into<Choice>>,
        selected: Option<usize>,
        on_change: impl Fn(usize) -> M + 'a,
    ) -> Self {
        Self {
            choices: choices.into_iter().map(Into::into).collect(),
            selected,
            on_change: Box::new(on_change),
            placeholder: "pick one".into(),
            disabled: false,
            bad: false,
            forced_focus: false,
            forced_open: false,
        }
    }

    /// What the box reads, in subtle, while nothing is chosen.
    pub fn placeholder(mut self, words: impl Into<String>) -> Self {
        self.placeholder = words.into();
        self
    }

    /// Takes no input and draws at 55%.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// The choice is wrong: a love border.
    pub fn bad(mut self, bad: bool) -> Self {
        self.bad = bad;
        self
    }

    /// Draws the focus outline (galleries).
    pub fn show_focus(mut self, show: bool) -> Self {
        self.forced_focus = show;
        self
    }

    /// Draws the list open (galleries and screenshots).
    pub fn show_open(mut self, open: bool) -> Self {
        self.forced_open = open;
        self
    }

    fn value_cells(&self) -> usize {
        self.choices
            .iter()
            .map(|c| cells(&c.label))
            .max()
            .unwrap_or(0)
            .max(cells(&self.placeholder))
    }

    fn step(&self, from: Option<usize>, by: i32) -> Option<usize> {
        let n = self.choices.len() as i32;
        if n == 0 {
            return None;
        }
        let mut at = match from {
            Some(i) => i as i32,
            None if by > 0 => -1,
            None => n,
        };
        loop {
            at += by;
            if at < 0 || at >= n {
                return None;
            }
            if !self.choices[at as usize].disabled {
                return Some(at as usize);
            }
        }
    }
}

/// What a [`Select`] keeps between frames.
#[derive(Debug, Default, Clone, Copy)]
pub struct SelectState {
    focused: bool,
    open: bool,
    active: usize,
    scroll: usize,
    /// The finger that is down on the box.
    finger: Option<By>,
    /// The finger that is down on the open list.
    drag: Option<ListDrag>,
}

#[derive(Debug, Clone, Copy)]
struct ListDrag {
    by: By,
    /// Where it was when it last scrolled the list.
    y: f32,
    /// It scrolled, so it picks nothing.
    moved: bool,
}

impl widget::operation::Focusable for SelectState {
    fn is_focused(&self) -> bool {
        self.focused
    }

    fn focus(&mut self) {
        self.focused = true;
    }

    fn unfocus(&mut self) {
        self.focused = false;
        self.open = false;
    }
}

#[cfg(test)]
impl SelectState {
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }
}

/// Rows the open list shows before it scrolls (320px of 28px rows).
const VISIBLE_ROWS: usize = 11;
const ROW_H: f32 = 28.;

impl<'a, M: Message + 'a> Widget<M, iced::Theme, Renderer> for Select<'a, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<SelectState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(SelectState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let w = CH * (self.value_cells() + 4) as f32 + CH * 2. + 2.;
        layout::Node::new(limits.resolve(Length::Shrink, Length::Shrink, Size::new(w, LINE + 2.)))
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, _: &Renderer, operation: &mut dyn Operation) {
        if !self.disabled {
            let state = tree.state.downcast_mut::<SelectState>();
            operation.focusable(None, layout.bounds(), state);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        _: &Rectangle,
    ) {
        crate::held::watch(event);
        let state = tree.state.downcast_mut::<SelectState>();
        let act = pointer::act(event);
        if let Some(Act::Down(by)) = act {
            // it may never have come up
            state.finger.take_if(|b| *b == by);
        }
        if self.disabled {
            return;
        }
        let bounds = layout.bounds();
        match act {
            Some(Act::Down(by)) => {
                if state.focused {
                    state.focused = false;
                    shell.request_redraw();
                }
                if cursor.is_over(bounds) && !state.open {
                    if by == By::Mouse {
                        open(state, self);
                    } else {
                        // it may be a swipe through the list the box is in
                        state.finger = Some(by);
                    }
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Some(Act::Up(by)) if state.finger == Some(by) => {
                state.finger = None;
                if cursor.is_over(bounds) {
                    open(state, self);
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Some(Act::Lost(by)) if state.finger == Some(by) => state.finger = None,
            _ => {}
        }
        match event {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                physical_key,
                repeat,
                ..
            }) if state.focused && !state.open => {
                let next = match key {
                    Key::Named(Named::ArrowLeft) => Some(self.step(self.selected, -1)),
                    Key::Named(Named::ArrowRight) => Some(self.step(self.selected, 1)),
                    Key::Named(Named::Enter | Named::Space | Named::ArrowDown) => {
                        if crate::held::fresh(physical_key, *repeat) {
                            open(state, self);
                        }
                        shell.capture_event();
                        shell.request_redraw();
                        None
                    }
                    _ => None,
                };
                if let Some(next) = next {
                    if let Some(i) = next {
                        shell.publish((self.on_change)(i));
                    }
                    shell.capture_event();
                }
            }
            Event::Window(window::Event::RedrawRequested(_)) => {}
            Event::Mouse(mouse::Event::CursorMoved { .. }) => shell.request_redraw(),
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        if !self.disabled && cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<SelectState>();
        let b = layout.bounds();
        let open = state.open || self.forced_open;
        let fade = |c: Color| if self.disabled { alpha(c, DISABLED) } else { c };
        let border = if self.bad {
            Ink::Love
        } else if open || (!self.disabled && pointer::hovers(cursor, b, state.finger.is_some())) {
            Ink::Text
        } else {
            Ink::InkMuted
        };
        draw::outline(renderer, b, 1., fade(border.color()));
        let y = b.y + 1.;
        let x = b.x + 1. + CH;
        draw::line(
            renderer,
            "‹",
            Point::new(x, y),
            fonts::MONO,
            16.,
            fade(Ink::Subtle.color()),
            b,
        );
        let (word, ink) = match self.selected.and_then(|i| self.choices.get(i)) {
            Some(c) => (c.label.as_str(), Ink::Text),
            None => (self.placeholder.as_str(), Ink::Subtle),
        };
        draw::line(
            renderer,
            word,
            Point::new(x + CH * 2., y),
            fonts::MONO,
            16.,
            fade(ink.color()),
            b,
        );
        draw::line(
            renderer,
            "›",
            Point::new(x + CH * (self.value_cells() + 3) as f32, y),
            fonts::MONO,
            16.,
            fade(Ink::Subtle.color()),
            b,
        );
        if !self.disabled && (state.focused || self.forced_focus) {
            draw::focus_ring(renderer, b);
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        _: &Renderer,
        _: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, Renderer>> {
        let state = tree.state.downcast_mut::<SelectState>();
        if !(state.open || self.forced_open) {
            return None;
        }
        let anchor = layout.bounds() + translation;
        Some(overlay::Element::new(Box::new(SelectList {
            select: self,
            state,
            anchor,
        })))
    }
}

fn open<M: Message>(state: &mut SelectState, select: &Select<'_, M>) {
    state.open = true;
    state.focused = true;
    state.drag = None;
    state.active = select.selected.or_else(|| select.step(None, 1)).unwrap_or(0);
    state.scroll = state.active.saturating_sub(VISIBLE_ROWS - 1);
}

struct SelectList<'a, 'b, M> {
    select: &'b Select<'a, M>,
    state: &'b mut SelectState,
    anchor: Rectangle,
}

impl<M: Message> SelectList<'_, '_, M> {
    fn list_width(&self) -> f32 {
        let meta = self
            .select
            .choices
            .iter()
            .filter_map(|c| c.meta.as_deref().map(cells))
            .max()
            .map(|n| n as f32 * 6. + 12.)
            .unwrap_or(0.);
        (CH * (self.select.value_cells() + 6) as f32 + 2. + meta + 20.).max(self.anchor.width)
    }

    fn rows_bounds(&self, layout: Layout<'_>) -> Rectangle {
        let b = layout.bounds();
        Rectangle {
            x: b.x + 5.,
            y: b.y + 9.,
            width: b.width - 10.,
            height: b.height - 18.,
        }
    }

    fn keep_visible(&mut self) {
        let a = self.state.active;
        if a < self.state.scroll {
            self.state.scroll = a;
        } else if a >= self.state.scroll + VISIBLE_ROWS {
            self.state.scroll = a + 1 - VISIBLE_ROWS;
        }
    }
}

impl<M: Message> overlay::Overlay<M, iced::Theme, Renderer> for SelectList<'_, '_, M> {
    fn layout(&mut self, _: &Renderer, bounds: Size) -> layout::Node {
        let n = self.select.choices.len().min(VISIBLE_ROWS);
        let size = Size::new(self.list_width(), n as f32 * ROW_H + 8. + 10.);
        // 4px under the box (8px with the outline), snapped inside the window with 8px to spare
        let mut x = self.anchor.x - 2.;
        let mut y = self.anchor.y + self.anchor.height + 6.;
        if x + size.width > bounds.width - 8. {
            x = (bounds.width - 8. - size.width).max(8.);
        }
        if y + size.height > bounds.height - 8. {
            y = (self.anchor.y - size.height - 6.).max(8.);
        }
        layout::Node::new(size).move_to(Point::new(x, y))
    }

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
    ) {
        crate::held::watch(event);
        let rows = self.rows_bounds(layout);
        let row_at = |p: Point, scroll: usize| -> Option<usize> {
            if !rows.contains(p) {
                return None;
            }
            Some(((p.y - rows.y) / ROW_H) as usize + scroll)
        };
        let choices = &self.select.choices;
        let last = choices.len().saturating_sub(VISIBLE_ROWS);
        let act = pointer::act(event);
        match act {
            // a finger may scroll the list first: it picks when it is let go
            Some(Act::Down(by)) if by != By::Mouse && cursor.is_over(layout.bounds()) => {
                self.state.drag = cursor.position().map(|p| ListDrag {
                    by,
                    y: p.y,
                    moved: false,
                });
                shell.capture_event();
            }
            Some(Act::Moved(by, p)) if by != By::Mouse => {
                if let Some(d) = self.state.drag.as_mut().filter(|d| d.by == by) {
                    let rows = ((d.y - p.y) / ROW_H) as i32;
                    if rows != 0 {
                        d.y -= rows as f32 * ROW_H;
                        d.moved = true;
                        self.state.scroll = (self.state.scroll as i32 + rows).clamp(0, last as i32) as usize;
                        shell.request_redraw();
                    }
                    shell.capture_event();
                }
            }
            Some(Act::Lost(by)) => {
                self.state.drag.take_if(|d| d.by == by);
            }
            Some(Act::Down(by) | Act::Up(by)) => {
                let lifted = matches!(act, Some(Act::Up(_)));
                // the button picks when it goes down, a finger when it comes up where it went down
                if lifted && !self.state.drag.take_if(|d| d.by == by).is_some_and(|d| !d.moved) {
                    return;
                }
                if let Some(p) = cursor.position() {
                    match row_at(p, self.state.scroll) {
                        Some(i) if i < choices.len() && !choices[i].disabled => {
                            self.state.open = false;
                            self.state.focused = true;
                            shell.publish((self.select.on_change)(i));
                        }
                        Some(_) => {}
                        None if !layout.bounds().contains(p) => {
                            self.state.open = false;
                        }
                        None => {}
                    }
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Some(Act::Moved(_, position)) => {
                if let Some(i) = row_at(position, self.state.scroll)
                    && i < choices.len()
                    && !choices[i].disabled
                    && i != self.state.active
                {
                    self.state.active = i;
                    shell.request_redraw();
                }
            }
            None => {}
        }
        match event {
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let dy = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => *y / ROW_H,
                };
                let next = (self.state.scroll as f32 - dy.signum()).clamp(0., last as f32) as usize;
                if next != self.state.scroll {
                    self.state.scroll = next;
                    shell.request_redraw();
                }
                shell.capture_event();
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                text,
                physical_key,
                repeat,
                ..
            }) => {
                let target = match key {
                    Key::Named(Named::ArrowUp) => self.select.step(Some(self.state.active), -1),
                    Key::Named(Named::ArrowDown) => self.select.step(Some(self.state.active), 1),
                    Key::Named(Named::Home | Named::PageUp) => self.select.step(None, 1),
                    Key::Named(Named::End | Named::PageDown) => self.select.step(None, -1),
                    Key::Named(Named::Escape | Named::Tab) => {
                        self.state.open = false;
                        shell.capture_event();
                        shell.request_redraw();
                        return;
                    }
                    Key::Named(Named::Enter | Named::Space) => {
                        if !crate::held::fresh(physical_key, *repeat) {
                            shell.capture_event();
                            return;
                        }
                        self.state.open = false;
                        let a = self.state.active;
                        if choices.get(a).is_some_and(|c| !c.disabled) {
                            shell.publish((self.select.on_change)(a));
                        }
                        shell.capture_event();
                        shell.request_redraw();
                        return;
                    }
                    _ => text.as_ref().filter(|t| !t.trim().is_empty()).and_then(|t| {
                        let t = t.to_lowercase();
                        let n = choices.len();
                        (1..=n).map(|o| (self.state.active + o) % n).find(|&i| {
                            !choices[i].disabled && choices[i].label.to_lowercase().starts_with(&t)
                        })
                    }),
                };
                if let Some(t) = target {
                    self.state.active = t;
                    self.keep_visible();
                    shell.request_redraw();
                }
                shell.capture_event();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
    ) {
        let b = layout.bounds();
        renderer.with_layer(draw::expand(b, 1.), |renderer| {
            draw::double_frame(renderer, b, Ink::Pine.color(), Ink::Surface.color());
            let rows = self.rows_bounds(layout);
            for (k, i) in (self.state.scroll..self.select.choices.len())
                .take(VISIBLE_ROWS)
                .enumerate()
            {
                let c = &self.select.choices[i];
                let r = Rectangle::new(
                    Point::new(rows.x, rows.y + k as f32 * ROW_H),
                    Size::new(rows.width, ROW_H),
                );
                let selected = Some(i) == self.select.selected;
                let active = i == self.state.active;
                if selected {
                    draw::rect(renderer, r, Ink::Overlay);
                } else if active {
                    draw::rect(renderer, r, Ink::HighlightMed);
                }
                let fade = |ink: Ink| {
                    if c.disabled {
                        alpha(ink.color(), DISABLED)
                    } else {
                        ink.color()
                    }
                };
                let ty = r.y + 5.;
                if selected {
                    draw::line(
                        renderer,
                        "»",
                        Point::new(r.x + 8., ty),
                        fonts::MONO,
                        16.,
                        Ink::Rose.color(),
                        r,
                    );
                }
                draw::line(
                    renderer,
                    &c.label,
                    Point::new(r.x + 8. + CH + 12., ty),
                    fonts::MONO,
                    16.,
                    fade(Ink::Text),
                    r,
                );
                if let Some(meta) = &c.meta {
                    let w = cells(meta) as f32 * 6.;
                    draw::line(
                        renderer,
                        meta,
                        Point::new(r.x + r.width - 8. - w, ty + 2.),
                        fonts::MONO,
                        12.,
                        fade(Ink::InkMuted),
                        r,
                    );
                }
                if active {
                    draw::outline(renderer, r, 2., Ink::Foam);
                }
            }
            let n = self.select.choices.len();
            if n > VISIBLE_ROWS {
                // the thin foam-on-muted scrollbar
                let track =
                    Rectangle::new(Point::new(b.x + b.width - 9., rows.y), Size::new(3., rows.height));
                draw::rect(renderer, track, Ink::Muted);
                let h = track.height * VISIBLE_ROWS as f32 / n as f32;
                let y = track.y + track.height * self.state.scroll as f32 / n as f32;
                draw::rect(
                    renderer,
                    Rectangle::new(Point::new(track.x, y), Size::new(3., h)),
                    Ink::Foam,
                );
            }
        });
    }
}

impl<'a, M: Message + 'a> From<Select<'a, M>> for Element<'a, M> {
    fn from(s: Select<'a, M>) -> Self {
        Element::new(s)
    }
}
