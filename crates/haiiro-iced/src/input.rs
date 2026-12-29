//! Text fields: [`TextInput`] (one line: bare, as a PromptField, as a BoxField) and
//! [`TextArea`] (many lines). They are written for haiiro rather than restyled from iced's
//! `text_input`: the caret is a block that never blinks, as wide as the glyph it sits on, with
//! that glyph knocked out of it; the IME's preedit is drawn in place, underlined; and positions
//! are counted in cells of the fixed-width face.
//!
//! The value is the app's: pass it in, take the new one from `on_input`.
//!
//! ```ignore
//! TextInput::new(&self.bucket)
//!     .prompt("attic", "bucket")
//!     .placeholder("cakeos-cache")
//!     .filter(Filter::Name)
//!     .on_input(Message::Bucket)
//!     .on_submit(Message::Next)
//! ```

use std::ops::Range;

use iced::advanced::clipboard::Kind;
use iced::advanced::input_method::InputMethod;
use iced::advanced::layout;
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::widget::{self, Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Layout, Shell, input_method};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{column, container};
use iced::{Color, Element, Event, Length, Padding, Point, Rectangle, Size, mouse, window};
use unicode_segmentation::UnicodeSegmentation;
use zeroize::Zeroizing;

use crate::draw::{self, Renderer};
use crate::edit::{self, Edit, Filter};
use crate::fonts;
use crate::pointer::{self, Act, By};
use crate::press::Message;
use crate::text::{Seg, caption, cells, draw_segs};
use crate::tokens::{CH, DISABLED, Ink, Role, alpha};

const BULLET: &str = "•";
/// Extra space after each bullet of a secret (`letter-spacing: 2px`).
const SECRET_TRACK: f32 = 2.;

/// How a field is drawn around its text.
#[derive(Clone, Debug, PartialEq)]
enum Look {
    /// Just the text.
    Bare,
    /// PromptField: `@ user » label:` before the value, a highlight-low band and the outline
    /// when focused.
    Prompt { prefix: Vec<Seg>, min_cells: usize },
    /// BoxField: a hairline box on base.
    Boxed,
    /// TextArea: a hairline box on base, many rows.
    Area { rows: usize },
}

/// Which arrows a field leaves to a list beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shared {
    /// `→` at the end of the text, and `←` too with `back`.
    Ends {
        back: bool,
    },
    All,
}

type OnInput<'a, M> = Box<dyn Fn(String) -> M + 'a>;

/// A text field. See the module docs.
pub struct TextInput<'a, M> {
    /// Wiped when it is dropped, as is every copy made on the way to `on_input`: it may be a
    /// password. The string `on_input` gets is the app's to wipe.
    value: Zeroizing<String>,
    placeholder: String,
    on_input: Option<OnInput<'a, M>>,
    on_submit: Option<M>,
    id: Option<widget::Id>,
    secret: bool,
    filter: Filter,
    max_len: Option<usize>,
    right: bool,
    disabled: bool,
    read_only: bool,
    bad: bool,
    forced_focus: bool,
    /// The arrows are not all its own ([`Self::share_arrows`], [`Self::yield_arrows`]).
    shared: Option<Shared>,
    look: Look,
    role: Role,
    width: Length,
}

/// A many-line field: the same machinery as [`TextInput`], drawn as the design system's TextArea.
pub type TextArea<'a, M> = TextInput<'a, M>;

impl<'a, M: Message + 'a> TextInput<'a, M> {
    /// A bare one-line field showing `value`.
    pub fn new(value: &str) -> Self {
        Self {
            value: Zeroizing::new(value.to_string()),
            placeholder: String::new(),
            on_input: None,
            on_submit: None,
            id: None,
            secret: false,
            filter: Filter::Any,
            max_len: None,
            right: false,
            disabled: false,
            read_only: false,
            bad: false,
            forced_focus: false,
            shared: None,
            look: Look::Bare,
            role: Role::Body,
            width: Length::Fill,
        }
    }

    /// A TextArea showing `value`, `rows` rows tall (wrapping at the box's width).
    pub fn area(value: &str, rows: usize) -> Self {
        Self {
            look: Look::Area { rows: rows.max(1) },
            ..Self::new(value)
        }
    }

    /// The PromptField look: `@ user » label:` in front of the value.
    pub fn prompt(mut self, user: impl Into<String>, label: impl Into<String>) -> Self {
        let line = crate::PromptLine::new()
            .at()
            .path(user)
            .arrow()
            .cmd(format!("{}:", label.into()));
        self.look = Look::Prompt {
            prefix: line.segments(),
            min_cells: 0,
        };
        self
    }

    /// Lines the values of several prompt fields up: the prompt takes at least `cells` cells.
    pub fn prompt_cells(mut self, n: usize) -> Self {
        if let Look::Prompt { min_cells, .. } = &mut self.look {
            *min_cells = n;
        }
        self
    }

    /// The big prompt's field (the launcher's): 32px, bare, and no focus outline, since its big
    /// block caret already says where the keys go. Its prompt goes before it, as
    /// `rich_role(Role::Nav, ..)`.
    pub fn big(self) -> Self {
        self.bare(Role::Nav)
    }

    /// As [`Self::big`], in the size of `role` ([`Role::Nav`] or [`Role::Ask`]).
    pub fn bare(mut self, role: Role) -> Self {
        self.look = Look::Bare;
        self.role = role;
        self
    }

    /// The BoxField look: a hairline box on base, 24 cells wide unless [`TextInput::width`].
    pub fn boxed(mut self) -> Self {
        self.look = Look::Boxed;
        self.width = Length::Fixed(CH * 24. + 18.);
        self
    }

    /// A number box: 9 cells wide, right-aligned, digits only.
    pub fn num(mut self) -> Self {
        self.look = Look::Boxed;
        self.width = Length::Fixed(CH * 9.);
        self.right = true;
        self.filter = Filter::Digits;
        self
    }

    /// Shown in muted while the field is empty.
    pub fn placeholder(mut self, words: impl Into<String>) -> Self {
        self.placeholder = words.into();
        self
    }

    /// The message with the new value after every edit.
    pub fn on_input(mut self, f: impl Fn(String) -> M + 'a) -> Self {
        self.on_input = Some(Box::new(f));
        self
    }

    /// The message for Enter (one-line fields).
    pub fn on_submit(mut self, message: M) -> Self {
        self.on_submit = Some(message);
        self
    }

    /// An id, to focus it with `iced::widget::operation::focus`.
    pub fn id(mut self, id: impl Into<widget::Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Shows bullets in iris instead of the value, and of what an input method is composing.
    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }

    /// Which characters it takes.
    pub fn filter(mut self, filter: Filter) -> Self {
        self.filter = filter;
        self
    }

    /// The most characters it takes.
    pub fn max_len(mut self, max: usize) -> Self {
        self.max_len = Some(max);
        self
    }

    /// Keeps the text against the right edge (numbers).
    pub fn right(mut self) -> Self {
        self.right = true;
        self
    }

    /// Takes no input and draws at 55%.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Can be selected and copied, not changed. A box turns dashed and subtle.
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// Something is wrong with the value: it turns love (and a box's border).
    pub fn bad(mut self, bad: bool) -> Self {
        self.bad = bad;
        self
    }

    /// Leaves arrows to what the field searches: `→` once there is nothing right of the caret, and
    /// with `back` `←` as well.
    pub fn share_arrows(mut self, back: bool) -> Self {
        self.shared = Some(Shared::Ends { back });
        self
    }

    /// Leaves plain `←` and `→` to what the field searches, wherever the caret is. The caret still
    /// goes by words with Ctrl, and to the ends with Home and End.
    pub fn yield_arrows(mut self) -> Self {
        self.shared = Some(Shared::All);
        self
    }

    /// Draws the focused look whatever the focus (galleries).
    pub fn show_focus(mut self, show: bool) -> Self {
        self.forced_focus = show;
        self
    }

    /// The field's width (fills its row by default).
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    fn multiline(&self) -> bool {
        matches!(self.look, Look::Area { .. })
    }

    fn padding(&self) -> Padding {
        match &self.look {
            Look::Bare => Padding::ZERO,
            Look::Prompt { .. } => Padding::from([4., 8.]),
            Look::Boxed => Padding::from([5., 9.]),
            Look::Area { .. } => Padding::from([9., 11.]),
        }
    }

    fn prefix_width(&self) -> f32 {
        match &self.look {
            Look::Prompt { prefix, min_cells } => {
                let n: usize = prefix.iter().map(|s| cells(&s.text)).sum();
                n.max(*min_cells) as f32 * CH + CH
            }
            _ => 0.,
        }
    }

    /// 1ch of the field's text.
    fn ch(&self) -> f32 {
        self.role.ch()
    }

    /// The height of a row of the field's text.
    fn line(&self) -> f32 {
        self.role.line_box()
    }

    fn cell_width(&self) -> f32 {
        if self.secret {
            self.ch() + SECRET_TRACK
        } else {
            self.ch()
        }
    }

    /// Where the text area is inside the field's bounds.
    fn text_bounds(&self, bounds: Rectangle) -> Rectangle {
        let p = self.padding();
        let x = bounds.x + p.left + self.prefix_width();
        Rectangle {
            x,
            y: bounds.y + p.top,
            width: (bounds.x + bounds.width - p.right - x).max(0.),
            height: (bounds.height - p.top - p.bottom).max(0.),
        }
    }

    fn cols(&self, text: Rectangle) -> usize {
        if self.multiline() {
            ((text.width / self.ch()).floor() as usize).max(1)
        } else {
            0
        }
    }

    /// Cells from a row's start to `offset` (a secret counts one per character).
    fn x_cells(&self, row: &Range<usize>, offset: usize) -> usize {
        if self.secret {
            self.value[row.start..offset].chars().count()
        } else {
            edit::cells_between(&self.value, row.start, offset)
        }
    }

    fn offset_for(&self, state: &State, text: Rectangle, point: Point) -> usize {
        let rows = edit::rows(&self.value, self.cols(text));
        let line = ((point.y - text.y) / self.line()).floor().max(0.) as usize + state.scroll_rows;
        let row = rows[line.min(rows.len() - 1)].clone();
        let origin = self.origin_x(state, text, &row);
        let col = ((point.x - origin) / self.cell_width()).round().max(0.) as usize;
        if self.secret {
            let mut at = row.start;
            for (n, (i, c)) in self.value[row.clone()].char_indices().enumerate() {
                if n >= col {
                    return row.start + i;
                }
                at = row.start + i + c.len_utf8();
            }
            return at;
        }
        edit::offset_at_col(&self.value, &row, col)
    }

    fn origin_x(&self, state: &State, text: Rectangle, row: &Range<usize>) -> f32 {
        let width = self.x_cells(row, row.end) as f32 * self.cell_width();
        if self.right && width < text.width && !self.multiline() {
            text.x + text.width - width - self.ch()
        } else {
            text.x - state.scroll_x
        }
    }

    /// Keeps the caret in view after it moved.
    fn follow(&self, state: &mut State, text: Rectangle) {
        let rows = edit::rows(&self.value, self.cols(text));
        let r = edit::row_of(&rows, state.edit.cursor);
        if self.multiline() {
            let visible = ((text.height / self.line()).floor() as usize).max(1);
            if r < state.scroll_rows {
                state.scroll_rows = r;
            } else if r >= state.scroll_rows + visible {
                state.scroll_rows = r + 1 - visible;
            }
            state.scroll_x = 0.;
        } else {
            let cw = self.cell_width();
            let x = self.x_cells(&rows[r], state.edit.cursor) as f32 * cw;
            let total = self.x_cells(&rows[r], rows[r].end) as f32 * cw;
            if x < state.scroll_x {
                state.scroll_x = x;
            }
            if x + cw > state.scroll_x + text.width {
                state.scroll_x = x + cw - text.width;
            }
            state.scroll_x = state.scroll_x.min((total + cw - text.width).max(0.)).max(0.);
        }
    }

    fn editable(&self) -> bool {
        !self.disabled && !self.read_only && self.on_input.is_some()
    }
}

/// What a field keeps between frames.
#[derive(Debug, Default, Clone)]
pub struct State {
    focused: bool,
    edit: Edit,
    scroll_x: f32,
    scroll_rows: usize,
    dragging: Option<By>,
    preedit: Option<(Zeroizing<String>, Option<Range<usize>>)>,
    last_value_len: usize,
}

impl widget::operation::Focusable for State {
    fn is_focused(&self) -> bool {
        self.focused
    }

    fn focus(&mut self) {
        self.focused = true;
    }

    fn unfocus(&mut self) {
        self.focused = false;
        self.preedit = None;
    }
}

impl widget::operation::TextInput for State {
    fn text(&self) -> &str {
        ""
    }

    fn move_cursor_to_front(&mut self) {
        self.edit = Edit::at(0);
    }

    fn move_cursor_to_end(&mut self) {
        self.edit = Edit::at(self.last_value_len);
    }

    fn move_cursor_to(&mut self, position: usize) {
        self.edit = Edit::at(position);
    }

    fn select_all(&mut self) {
        self.edit = Edit {
            cursor: self.last_value_len,
            anchor: 0,
        };
    }

    fn select_range(&mut self, start: usize, end: usize) {
        self.edit = Edit {
            cursor: end,
            anchor: start,
        };
    }
}

impl<'a, M: Message + 'a> Widget<M, iced::Theme, Renderer> for TextInput<'a, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            edit: Edit::at(self.value.len()),
            last_value_len: self.value.len(),
            ..State::default()
        })
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Shrink)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let p = self.padding();
        let height = match &self.look {
            Look::Bare => self.line(),
            Look::Prompt { .. } => (self.line() + p.top + p.bottom).max(24.),
            Look::Boxed => self.line() + 10.,
            Look::Area { rows } => (*rows as f32 * self.line() + p.top + p.bottom).max(120.),
        };
        let natural = Size::new(self.prefix_width() + self.ch() * 24., height);
        let size = limits
            .height(Length::Fixed(height))
            .resolve(self.width, Length::Fixed(height), natural);
        layout::Node::new(size)
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, _: &Renderer, operation: &mut dyn Operation) {
        let state = tree.state.downcast_mut::<State>();
        state.last_value_len = self.value.len();
        operation.text_input(self.id.as_ref(), layout.bounds(), state);
        if !self.disabled {
            operation.focusable(self.id.as_ref(), layout.bounds(), state);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        _: &Rectangle,
    ) {
        crate::held::watch(event);
        let state = tree.state.downcast_mut::<State>();
        state.last_value_len = self.value.len();
        state.edit.clamp(&self.value);
        let act = pointer::act(event);
        if let Some(Act::Down(by)) = act {
            // it may never have come up
            state.dragging.take_if(|b| *b == by);
        }
        if self.disabled {
            state.focused = false;
            return;
        }
        let bounds = layout.bounds();
        let text = self.text_bounds(bounds);
        let mut value = self.value.clone();
        let mut changed = false;
        let mut moved = false;
        match act {
            Some(Act::Down(by)) => {
                if let Some(at) = cursor.position_over(bounds) {
                    let was = state.focused;
                    state.focused = true;
                    let offset = self.offset_for(state, text, at);
                    state.edit = Edit::at(offset);
                    state.dragging = Some(by);
                    if !was {
                        state.preedit = None;
                    }
                    shell.capture_event();
                    shell.request_redraw();
                } else if state.focused {
                    state.focused = false;
                    state.preedit = None;
                    shell.request_redraw();
                }
            }
            Some(Act::Moved(by, position)) if state.dragging == Some(by) => {
                let offset = self.offset_for(state, text, position);
                if offset != state.edit.cursor {
                    state.edit.move_to(offset, true);
                    moved = true;
                }
                if by != By::Mouse {
                    // the finger selects; the list around the field stays
                    shell.capture_event();
                }
            }
            Some(Act::Up(by) | Act::Lost(by)) if state.dragging == Some(by) => {
                state.dragging = None;
            }
            _ => {}
        }
        match event {
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if self.multiline() => {
                if cursor.is_over(bounds) {
                    let dy = match delta {
                        mouse::ScrollDelta::Lines { y, .. } => *y,
                        mouse::ScrollDelta::Pixels { y, .. } => *y / self.line(),
                    };
                    let rows = edit::rows(&self.value, self.cols(text)).len();
                    let visible = ((text.height / self.line()).floor() as usize).max(1);
                    let max = rows.saturating_sub(visible);
                    let next = (state.scroll_rows as f32 - dy.signum()).clamp(0., max as f32);
                    if next as usize != state.scroll_rows {
                        state.scroll_rows = next as usize;
                        shell.request_redraw();
                    }
                    shell.capture_event();
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modifiers,
                text: typed,
                physical_key,
                repeat,
                ..
            }) if state.focused => {
                let select = modifiers.shift();
                let word = modifiers.control() || modifiers.alt();
                let cols = self.cols(text);
                let e = &mut state.edit;
                let at_end = e.cursor == value.len() && !e.has_selection();
                let mut handled = true;
                match key.as_ref() {
                    Key::Named(Named::ArrowLeft | Named::ArrowRight)
                        if self.shared == Some(Shared::All) && modifiers.is_empty() =>
                    {
                        handled = false;
                    }
                    Key::Named(Named::ArrowRight)
                        if self.shared.is_some() && at_end && modifiers.is_empty() =>
                    {
                        handled = false;
                    }
                    Key::Named(Named::ArrowLeft)
                        if self.shared == Some(Shared::Ends { back: true }) && modifiers.is_empty() =>
                    {
                        handled = false;
                    }
                    Key::Named(Named::ArrowLeft) => {
                        let to = if e.has_selection() && !select {
                            e.selection().start
                        } else if word {
                            edit::prev_word(&value, e.cursor)
                        } else {
                            edit::prev_boundary(&value, e.cursor)
                        };
                        e.move_to(to, select);
                        moved = true;
                    }
                    Key::Named(Named::ArrowRight) => {
                        let to = if e.has_selection() && !select {
                            e.selection().end
                        } else if word {
                            edit::next_word(&value, e.cursor)
                        } else {
                            edit::next_boundary(&value, e.cursor)
                        };
                        e.move_to(to, select);
                        moved = true;
                    }
                    Key::Named(Named::ArrowUp | Named::ArrowDown) if self.multiline() => {
                        let rows = edit::rows(&value, cols);
                        let r = edit::row_of(&rows, e.cursor);
                        let col = edit::cells_between(&value, rows[r].start, e.cursor);
                        let up = matches!(key, Key::Named(Named::ArrowUp));
                        let to = if up && r == 0 {
                            0
                        } else if !up && r + 1 >= rows.len() {
                            value.len()
                        } else {
                            let target = if up { r - 1 } else { r + 1 };
                            edit::offset_at_col(&value, &rows[target], col)
                        };
                        e.move_to(to, select);
                        moved = true;
                    }
                    Key::Named(Named::Home) => {
                        let rows = edit::rows(&value, cols);
                        let to = if modifiers.control() {
                            0
                        } else {
                            rows[edit::row_of(&rows, e.cursor)].start
                        };
                        e.move_to(to, select);
                        moved = true;
                    }
                    Key::Named(Named::End) => {
                        let rows = edit::rows(&value, cols);
                        let to = if modifiers.control() {
                            value.len()
                        } else {
                            rows[edit::row_of(&rows, e.cursor)].end
                        };
                        e.move_to(to, select);
                        moved = true;
                    }
                    Key::Named(Named::Backspace) if self.editable() => {
                        if !e.has_selection() {
                            e.anchor = if word {
                                edit::prev_word(&value, e.cursor)
                            } else {
                                edit::prev_boundary(&value, e.cursor)
                            };
                        }
                        changed = edit::replace(&mut value, e, "", self.filter, None, true);
                    }
                    Key::Named(Named::Delete) if self.editable() => {
                        if !e.has_selection() {
                            e.anchor = if word {
                                edit::next_word(&value, e.cursor)
                            } else {
                                edit::next_boundary(&value, e.cursor)
                            };
                        }
                        changed = edit::replace(&mut value, e, "", self.filter, None, true);
                    }
                    Key::Named(Named::Enter) => {
                        if self.multiline() && self.editable() {
                            changed = edit::replace(&mut value, e, "\n", self.filter, self.max_len, true);
                        } else if let Some(m) = &self.on_submit {
                            if crate::held::fresh(physical_key, *repeat) {
                                shell.publish(m.clone());
                            }
                        } else {
                            handled = false;
                        }
                    }
                    Key::Character(c) if modifiers.command() => match c {
                        "a" => {
                            *e = Edit {
                                cursor: value.len(),
                                anchor: 0,
                            };
                            moved = true;
                        }
                        "c" | "x" if e.has_selection() && !self.secret => {
                            clipboard.write(Kind::Standard, value[e.selection()].to_string());
                            if c == "x" && self.editable() {
                                changed = edit::replace(&mut value, e, "", self.filter, None, true);
                            }
                        }
                        // held, it would paste a password twice, unseen
                        "v" if self.secret && !crate::held::fresh(physical_key, *repeat) => {}
                        "v" if self.editable() => {
                            if let Some(pasted) = clipboard.read(Kind::Standard).map(Zeroizing::new) {
                                changed = edit::replace(
                                    &mut value,
                                    e,
                                    &pasted,
                                    self.filter,
                                    self.max_len,
                                    self.multiline(),
                                );
                            }
                        }
                        _ => handled = false,
                    },
                    _ => {
                        handled = false;
                        if let Some(t) = typed
                            && self.editable()
                            && !modifiers.command()
                            && t.chars().any(|c| !c.is_control())
                        {
                            // nobody sees a password's letter double, so there only a new press types
                            if !self.secret || crate::held::fresh(physical_key, *repeat) {
                                changed = edit::replace(&mut value, e, t, self.filter, self.max_len, false);
                            }
                            handled = true;
                        }
                    }
                }
                if handled || changed || moved {
                    shell.capture_event();
                }
            }
            Event::InputMethod(ime) if state.focused => {
                match ime {
                    input_method::Event::Opened | input_method::Event::Closed => {
                        state.preedit = None;
                    }
                    input_method::Event::Preedit(content, selection) => {
                        state.preedit = if content.is_empty() {
                            None
                        } else {
                            Some((Zeroizing::new(content.clone()), selection.clone()))
                        };
                    }
                    input_method::Event::Commit(committed) => {
                        state.preedit = None;
                        if self.editable() {
                            changed = edit::replace(
                                &mut value,
                                &mut state.edit,
                                committed,
                                self.filter,
                                self.max_len,
                                self.multiline(),
                            );
                        }
                    }
                }
                shell.request_redraw();
                shell.capture_event();
            }
            Event::Window(window::Event::RedrawRequested(_)) if state.focused && !self.read_only => {
                {
                    let rows = edit::rows(&self.value, self.cols(text));
                    let r = edit::row_of(&rows, state.edit.cursor);
                    let x = self.origin_x(state, text, &rows[r])
                        + self.x_cells(&rows[r], state.edit.cursor) as f32 * self.cell_width();
                    let y = text.y + (r as f32 - state.scroll_rows as f32) * self.line();
                    shell.request_input_method(&InputMethod::<&str>::Enabled {
                        cursor: crate::access::in_window(Rectangle::new(
                            Point::new(x, y),
                            Size::new(self.ch(), self.line()),
                        )),
                        purpose: if self.secret {
                            input_method::Purpose::Secure
                        } else {
                            input_method::Purpose::Normal
                        },
                        // the preedit is drawn in the field, not by the runtime
                        preedit: None,
                    });
                }
            }
            _ => {}
        }
        if changed {
            // The next event of this batch builds on it: a busy app gets several keys before
            // its next `view`, and each one starting from the old value kept only the last.
            self.value.clone_from(&value);
            self.follow(state, text);
            if let Some(f) = &self.on_input {
                shell.publish(f(std::mem::take(&mut *value)));
            }
            shell.request_redraw();
        } else if moved {
            self.follow(state, text);
            shell.request_redraw();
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
            mouse::Interaction::Text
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
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        let focused = !self.disabled && (state.focused || self.forced_focus);
        let fade = |c: Color| if self.disabled { alpha(c, DISABLED) } else { c };
        let hovered = !self.disabled && cursor.is_over(bounds);

        // the box
        match &self.look {
            Look::Bare => {}
            Look::Prompt { prefix, .. } => {
                if focused {
                    draw::rect(renderer, bounds, Ink::HighlightLow);
                }
                let p = self.padding();
                draw_segs(
                    renderer,
                    &prefix
                        .iter()
                        .map(|s| fade_seg(s, self.disabled))
                        .collect::<Vec<_>>(),
                    Point::new(bounds.x + p.left, bounds.y + p.top),
                    Role::Body,
                    fade(Ink::Text.color()),
                    bounds,
                );
            }
            Look::Boxed | Look::Area { .. } => {
                draw::rect(renderer, bounds, fade(Ink::Base.color()));
                let border = if self.bad {
                    Ink::Love
                } else if focused || hovered {
                    Ink::Text
                } else {
                    Ink::InkMuted
                };
                if self.read_only {
                    draw::dashed(renderer, bounds, 1., 2., fade(border.color()));
                } else {
                    draw::outline(renderer, bounds, 1., fade(border.color()));
                }
            }
        }

        let text = self.text_bounds(bounds);
        let value_ink = if self.bad {
            Ink::Love
        } else if self.secret {
            Ink::Iris
        } else if self.read_only && self.look != Look::Bare {
            Ink::Subtle
        } else {
            Ink::Text
        };
        let color = fade(value_ink.color());
        let cw = self.cell_width();
        let size = self.role.size();
        let clip = Rectangle {
            x: text.x,
            y: text.y,
            width: text.width + 1.,
            height: text.height,
        };
        // The layer cuts the text. The software renderer leaves that out for a text whose own clip is
        // all inside the layer, so this one is larger.
        let room = draw::expand(clip, 1.);
        let value = |renderer: &mut Renderer| {
            if self.value.is_empty() && state.preedit.is_none() {
                draw::line(
                    renderer,
                    &self.placeholder,
                    Point::new(text.x, text.y),
                    fonts::MONO,
                    size,
                    fade(Ink::Muted.color()),
                    room,
                );
                if focused && !self.read_only {
                    caret(renderer, self.role, Point::new(text.x, text.y), self.ch(), None);
                }
                return;
            }
            let rows = edit::rows(&self.value, self.cols(text));
            let sel = state.edit.selection();
            let cursor_row = edit::row_of(&rows, state.edit.cursor);
            for (i, row) in rows.iter().enumerate().skip(state.scroll_rows) {
                let y = text.y + (i - state.scroll_rows) as f32 * self.line();
                if y > text.y + text.height {
                    break;
                }
                let ox = self.origin_x(state, text, row);
                let x_of = |o: usize| ox + self.x_cells(row, o) as f32 * cw;
                // selection band
                if focused && !sel.is_empty() && sel.start <= row.end && sel.end >= row.start {
                    let a = sel.start.max(row.start);
                    let b = sel.end.min(row.end);
                    let extra = if sel.end > row.end { self.ch() } else { 0. };
                    draw::rect(
                        renderer,
                        Rectangle::new(
                            Point::new(x_of(a), y),
                            Size::new(x_of(b) - x_of(a) + extra, self.line()),
                        ),
                        Ink::HighlightMed,
                    );
                }
                let preedit_here = focused && i == cursor_row && state.preedit.is_some();
                let shown_row = |from: usize, to: usize, x: f32, r: &mut Renderer| {
                    if self.secret {
                        let n = self.value[from..to].chars().count();
                        for k in 0..n {
                            draw::line(
                                r,
                                BULLET,
                                Point::new(x + k as f32 * cw, y),
                                fonts::MONO,
                                size,
                                color,
                                room,
                            );
                        }
                    } else {
                        draw::line(
                            r,
                            &self.value[from..to],
                            Point::new(x, y),
                            fonts::MONO,
                            size,
                            color,
                            room,
                        );
                    }
                };
                if preedit_here {
                    let (pre, pre_sel) = state.preedit.as_ref().unwrap();
                    let shown = |s: &str| {
                        if self.secret {
                            BULLET.repeat(s.chars().count())
                        } else {
                            s.to_string()
                        }
                    };
                    let caret_at = pre_sel
                        .as_ref()
                        .map(|r| shown(&pre[..edit::floor_boundary(pre, r.start)]));
                    let pre = &shown(pre);
                    let c = state.edit.cursor;
                    shown_row(row.start, c, ox, renderer);
                    let px = x_of(c);
                    let pw = crate::text::cells(pre) as f32 * self.ch();
                    draw::line(renderer, pre, Point::new(px, y), fonts::MONO, size, color, room);
                    draw::hline(renderer, px, y + self.line() - 2., pw, color);
                    shown_row(c, row.end, px + pw, renderer);
                    let caret_at = caret_at.map_or(pw, |s| crate::text::cells(&s) as f32 * self.ch());
                    caret(renderer, self.role, Point::new(px + caret_at, y), self.ch(), None);
                } else {
                    shown_row(row.start, row.end, ox, renderer);
                    if focused && !self.read_only && i == cursor_row && sel.is_empty() {
                        let c = state.edit.cursor;
                        let next = edit::next_boundary(&self.value, c);
                        let under = (next > c && next <= row.end).then(|| {
                            if self.secret {
                                BULLET.to_string()
                            } else {
                                self.value[c..next].to_string()
                            }
                        });
                        let w = under
                            .as_deref()
                            .filter(|_| !self.secret)
                            .map(|g| edit::grapheme_cells(g) as f32 * self.ch())
                            .unwrap_or(self.ch());
                        caret(renderer, self.role, Point::new(x_of(c), y), w, under.as_deref());
                    }
                }
            }
        };
        // a layer is not cut to the list around it
        if let Some(clip) = clip.intersection(viewport) {
            renderer.with_layer(clip, value);
        }

        if focused && !is_big(self.role) {
            draw::focus_ring(renderer, bounds);
        }
    }
}

/// A field whose block caret is all the focus it shows.
fn is_big(role: Role) -> bool {
    matches!(role, Role::Nav | Role::Ask)
}

fn fade_seg(s: &Seg, disabled: bool) -> Seg {
    let mut s = s.clone();
    if disabled {
        s.ink = s.ink.or(Some(Ink::Text));
    }
    s
}

/// The block caret, with the glyph under it knocked out in base: as tall as the line, or as the
/// glyph's own cell in a big field, whose line has room to spare.
fn caret(renderer: &mut Renderer, role: Role, at: Point, width: f32, under: Option<&str>) {
    let (line, size) = (role.line_box(), role.size());
    let (y, height) = if is_big(role) {
        (at.y + ((line - size) / 2.).floor(), size)
    } else {
        (at.y, line)
    };
    draw::rect(
        renderer,
        Rectangle::new(Point::new(at.x, y), Size::new(width, height)),
        Ink::Text,
    );
    if let Some(g) = under
        && g.graphemes(true).all(|g| g != "\n")
    {
        draw::line(
            renderer,
            g,
            at,
            fonts::MONO,
            role.size(),
            Ink::Base.color(),
            Rectangle::INFINITE,
        );
    }
}

impl<'a, M: Message + 'a> From<TextInput<'a, M>> for Element<'a, M> {
    fn from(t: TextInput<'a, M>) -> Self {
        Element::new(t)
    }
}

/// A field with a note under it: a subtle hint, or the error in love (which wins).
///
/// ```ignore
/// field_with_note(TextInput::new(&self.port).prompt("attic", "port").on_input(Message::Port),
///                 Some("1-65535"), self.port_error.as_deref())
/// ```
pub fn field_with_note<'a, M: Message + 'a>(
    field: TextInput<'a, M>,
    hint: Option<&str>,
    error: Option<&str>,
) -> Element<'a, M> {
    let prompt = matches!(field.look, Look::Prompt { .. });
    let field = field.bad(error.is_some());
    let note = match (error, hint) {
        (Some(e), _) => Some(caption(e).ink(Ink::Love).wrap()),
        (None, Some(h)) => Some(caption(h).wrap()),
        _ => None,
    };
    let Some(note) = note else {
        return field.into();
    };
    // 4px above and below: the focus outline reaches 4px out of the field
    let pad = if prompt {
        Padding {
            top: 4.,
            bottom: 4.,
            left: 8. + CH,
            right: 0.,
        }
    } else {
        Padding {
            top: 4.,
            bottom: 0.,
            left: 0.,
            right: 0.,
        }
    };
    column![field, container(note).padding(pad)].into()
}

/// A TextArea with its meta line under it: `N lines` on the left and, with a limit, `n / max`
/// on the right in 12px subtle (love once the limit is reached).
pub fn area_with_meta<'a, M: Message + 'a>(
    field: TextInput<'a, M>,
    value: &str,
    max: Option<usize>,
) -> Element<'a, M> {
    let lines = value.split('\n').count();
    let n = value.chars().count();
    let mut meta = iced::widget::Row::new()
        .push(caption(format!("{lines} {}", if lines == 1 { "line" } else { "lines" })).width(Length::Fill));
    if let Some(max) = max {
        let at_limit = n >= max;
        meta = meta.push(caption(format!("{n} / {max}")).ink(if at_limit { Ink::Love } else { Ink::Subtle }));
    }
    column![
        field,
        container(meta).padding(Padding {
            top: 4.,
            ..Padding::ZERO
        })
    ]
    .width(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Ui, freed_with, named, press, redraw, typed};

    #[derive(Debug, Clone, PartialEq)]
    enum Msg {
        Input(String),
        Submit,
    }

    /// `field`, focused.
    fn focused<'a>(field: TextInput<'a, Msg>) -> Ui<'a, Msg> {
        let mut ui = Ui::new(field.id("field"));
        ui.focus("field");
        ui
    }

    fn cursor(ui: &Ui<'_, Msg>) -> usize {
        ui.tree.state.downcast_ref::<State>().edit.cursor
    }

    /// What is longer than its field ends at the field's edge, in the software renderer too.
    #[test]
    fn a_long_value_stays_in_its_field() {
        for secret in [false, true] {
            let field = TextInput::new("a value that is much longer than its field")
                .boxed()
                .width(100.);
            let pixels = Ui::<Msg>::new(if secret { field.secret() } else { field }).draw();
            let row = |y: usize| &pixels[y * 1600..][..1600];
            let outside: Vec<_> = (0..200)
                .filter(|&y| {
                    row(y)[400..]
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|p| p[..3] != [0, 0, 0])
                })
                .collect();
            assert!(outside.is_empty(), "secret {secret}: rows {outside:?}");
        }
    }

    /// `→` in the middle of a word is the caret's, and at its end the list's below.
    #[test]
    fn arrows_are_shared_with_a_list() {
        let field = |back| TextInput::new("fire").on_input(Msg::Input).share_arrows(back);
        let mut ui = focused(field(false));
        let takes = |ui: &mut Ui<'_, Msg>, key| {
            ui.send(&[named(key)]);
            ui.captured
        };
        assert!(!takes(&mut ui, Named::ArrowRight), "the caret is at the end");
        assert!(takes(&mut ui, Named::ArrowLeft));
        assert_eq!(cursor(&ui), 3);
        assert!(takes(&mut ui, Named::ArrowRight));
        assert_eq!(cursor(&ui), 4);
        assert!(!takes(&mut ui, Named::ArrowRight));
        ui.view(field(true).id("field"));
        assert!(
            !takes(&mut ui, Named::ArrowLeft),
            "back out of what the list opened"
        );
        assert_eq!(cursor(&ui), 4);
        // cards beside it take both, wherever the caret is
        let mut ui = focused(TextInput::new("fire").on_input(Msg::Input).yield_arrows());
        ui.send(&[named(Named::Home)]);
        assert!(!takes(&mut ui, Named::ArrowRight) && !takes(&mut ui, Named::ArrowLeft));
        assert_eq!(cursor(&ui), 0);
        // on its own a field keeps them
        let mut ui = focused(TextInput::new("fire").on_input(Msg::Input));
        assert!(takes(&mut ui, Named::ArrowRight));
    }

    fn ime(event: input_method::Event) -> Event {
        Event::InputMethod(event)
    }

    /// A busy app gets several keys at once: each builds on the one before, as iced's own
    /// field does, rather than on the value of the last `view` (which kept only the last key,
    /// and the polkit dialog sent "g" for "wrong" under TCG).
    #[test]
    fn keys_in_one_batch_all_type() {
        let mut ui = focused(
            TextInput::new("")
                .on_input(Msg::Input)
                .on_submit(Msg::Submit)
                .secret(),
        );
        let mut events: Vec<Event> = "wrong".chars().map(typed).collect();
        events.extend([named(Named::Backspace), named(Named::Enter)]);
        let messages = ui.send(&events);
        let typed: Vec<&Msg> = messages.iter().filter(|m| matches!(m, Msg::Input(_))).collect();
        assert_eq!(typed.last(), Some(&&Msg::Input("wron".into())), "{messages:?}");
        assert_eq!(messages.last(), Some(&Msg::Submit));
    }

    /// fcitx5 commits 你好, clears its preedit and the window redraws, all before the app's next
    /// `view`. The caret was clamped to the old, empty value on the way and drawn before 你.
    #[test]
    fn the_caret_follows_an_ime_commit() {
        let mut ui = focused(TextInput::new("").on_input(Msg::Input));
        ui.send(&[
            ime(input_method::Event::Opened),
            ime(input_method::Event::Preedit("ni hao".into(), Some(6..6))),
        ]);
        let messages = ui.send(&[
            ime(input_method::Event::Commit("你好".into())),
            ime(input_method::Event::Preedit(String::new(), None)),
            redraw(),
        ]);
        assert_eq!(messages, [Msg::Input("你好".into())]);
        assert_eq!(cursor(&ui), "你好".len());
        ui.view(TextInput::new("你好").id("field").on_input(Msg::Input));
        ui.send(&[redraw()]);
        assert_eq!(cursor(&ui), "你好".len());
        assert_eq!(ui.send(&[typed('x')]), [Msg::Input("你好x".into())]);
    }

    /// The input method is told the caret's own cell, not the whole field: its candidates go
    /// beside that.
    #[test]
    fn the_input_method_gets_the_carets_cell() {
        let mut ui = focused(TextInput::new("你好x").on_input(Msg::Input).boxed());
        ui.send(&[named(Named::End), redraw()]);
        // 9px in, after two wide glyphs and a narrow one
        assert_eq!(
            ui.ime,
            Some(Rectangle::new(Point::new(9. + 5. * CH, 5.), Size::new(CH, 18.)))
        );
    }

    /// With larger text the runtime draws at that factor, but hands the caret on in its own
    /// units: the field gives it in the window's.
    #[test]
    fn the_input_method_gets_the_cell_where_larger_text_draws_it() {
        crate::access::set(crate::access::Access {
            text: crate::access::TextSize::Larger,
            strong: false,
        });
        let mut ui = focused(TextInput::new("ab").on_input(Msg::Input).boxed());
        ui.send(&[named(Named::End), redraw()]);
        assert_eq!(
            ui.ime,
            Some(Rectangle::new(
                Point::new((9. + 2. * CH) * 2., 10.),
                Size::new(2. * CH, 36.)
            ))
        );
    }

    /// What a password field is given, typed into and hands on, over several views: no buffer goes
    /// back to the allocator with the password still in it.
    #[test]
    fn a_secret_leaves_no_copies_in_freed_memory() {
        let field = |value: &str| {
            TextInput::new(value)
                .id("field")
                .on_input(Zeroizing::new)
                .secret()
        };
        let paste = Event::Keyboard(match press(Key::Character("v".into()), None) {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                physical_key,
                location,
                ..
            }) => keyboard::Event::KeyPressed {
                key,
                modified_key,
                physical_key,
                location,
                modifiers: keyboard::Modifiers::CTRL,
                text: None,
                repeat: false,
            },
            _ => unreachable!(),
        });
        let mut ui = Ui::new(field(""));
        ui.focus("field");
        ui.copied(" battery staple hunter2");
        let (copies, value) = freed_with("hunt", || {
            let mut value = Zeroizing::new(String::new());
            for batch in [
                "hunter".chars().map(typed).collect::<Vec<_>>(),
                vec![typed('2'), named(Named::Backspace), redraw()],
                vec![paste, named(Named::Home), typed('x'), redraw()],
                vec![named(Named::Backspace)],
            ] {
                if let Some(last) = ui.send(&batch).pop() {
                    value = last;
                }
                ui.view(field(&value));
            }
            ui.view(field(""));
            value
        });
        assert_eq!(*value, "hunter battery staple hunter2");
        assert_eq!(copies, 0);

        let (copies, ()) = freed_with("hunt", || drop(String::from("hunter2")));
        assert_eq!(copies, 1, "the count sees a plain copy");
    }

    #[test]
    fn the_big_field_counts_in_big_cells() {
        let mut ui = focused(TextInput::new("ab").on_input(Msg::Input).big());
        ui.send(&[named(Named::End), redraw()]);
        assert_eq!(
            ui.ime,
            Some(Rectangle::new(Point::new(32., 0.), Size::new(16., 37.)))
        );
    }
}
