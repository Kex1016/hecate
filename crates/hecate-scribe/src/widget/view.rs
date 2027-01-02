//! The iced widget: draws an [`Editor`] on the haiiro cell grid (Cantrip, 20px rows) and
//! turns keys, clicks, drags and the wheel into [`Input`]s for the host to hand back.
//!
//! What it draws follows the approved Scribe boards: line numbers in 5 cells and a 2-cell gap
//! (muted, the current one in text), the current line on overlay, the selection on
//! highlight-med, matches on highlight-high and the one at the cursor in gold, whitespace marks
//! in highlight-high, a failed check's line tinted love, the normal-mode cursor as a 1px foam
//! box and the insert-mode caret as a 2px bar.

use std::time::{Duration, Instant};

use haiiro_iced::draw::{self, Renderer};
use haiiro_iced::fonts;
use haiiro_iced::iced::advanced::input_method::{self, InputMethod};
use haiiro_iced::iced::advanced::layout;
use haiiro_iced::iced::advanced::mouse::{Click, click};
use haiiro_iced::iced::advanced::renderer::{self, Renderer as _};
use haiiro_iced::iced::advanced::widget::{Tree, Widget, tree};
use haiiro_iced::iced::advanced::{Clipboard, Layout, Shell};
use haiiro_iced::iced::{
    Color, Element, Event, Font, Length, Point, Rectangle, Size, keyboard, mouse, window,
};
use haiiro_iced::swipe::{Swipe, Swiped};
use haiiro_iced::tokens::{self, Ink, hex, palette};

use super::editor::{Editor, Input, MarkKind, Mode, Row};
use super::highlight::Span;
use super::keys::{self, Whitespace};
use super::layout::Kind;

/// The face a stretch of text asks for.
fn cut(span: &Span) -> Font {
    match (span.bold, span.italic) {
        (false, false) => fonts::MONO,
        (true, false) => fonts::MONO_BOLD,
        (false, true) => fonts::MONO_ITALIC,
        (true, true) => fonts::MONO_BOLD_ITALIC,
    }
}

/// Width of a cell: Cantrip is 8px wide at 16px.
pub const CELL: f32 = tokens::CH;
/// Height of a row (the boards' `.code` line height).
pub const ROW: f32 = 20.;
/// The text size.
pub const SIZE: f32 = 16.;
/// How often the widget looks for the highlighter's worker while it runs.
const POLL: Duration = Duration::from_millis(50);

/// The editor widget. Build it with [`view`].
pub struct Scribe<'a, M> {
    editor: &'a Editor,
    on_input: Box<dyn Fn(Input) -> M + 'a>,
    focused: bool,
    cursor_unfocused: bool,
    line_numbers: Option<bool>,
    width: Length,
    height: Length,
}

/// The widget over `editor`; `on_input` wraps what it publishes into the host's message.
pub fn view<'a, M>(editor: &'a Editor, on_input: impl Fn(Input) -> M + 'a) -> Scribe<'a, M> {
    Scribe {
        editor,
        on_input: Box::new(on_input),
        focused: true,
        cursor_unfocused: false,
        line_numbers: None,
        width: Length::Fill,
        height: Length::Fill,
    }
}

impl<'a, M> Scribe<'a, M> {
    /// Whether keys go to the editor (a preview pane usually isn't: Satchel keeps the keys).
    /// Mouse selection and the wheel work either way.
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// Draw the cursor and the current line even when not focused.
    pub fn cursor_unfocused(mut self, show: bool) -> Self {
        self.cursor_unfocused = show;
        self
    }

    /// Overrides the `line_numbers` setting.
    pub fn line_numbers(mut self, show: bool) -> Self {
        self.line_numbers = Some(show);
        self
    }

    pub fn width(mut self, w: impl Into<Length>) -> Self {
        self.width = w.into();
        self
    }

    pub fn height(mut self, h: impl Into<Length>) -> Self {
        self.height = h.into();
        self
    }

    fn numbers(&self) -> bool {
        self.line_numbers.unwrap_or(self.editor.settings().line_numbers)
    }

    /// Cells the gutter takes: the number (at least 5 cells) and a 2-cell gap.
    fn gutter(&self) -> usize {
        if !self.numbers() {
            return 1;
        }
        let digits = self.editor.document().lines().to_string().len();
        digits.max(5) + 2
    }

    fn text_x(&self, b: Rectangle) -> f32 {
        b.x + self.gutter() as f32 * CELL
    }

    fn show_cursor(&self) -> bool {
        self.focused || self.cursor_unfocused
    }

    /// The line and char offset under a point.
    fn hit(&self, b: Rectangle, p: Point) -> Option<(usize, usize)> {
        let rows = self.editor.visible_rows();
        let last = rows.last()?;
        let i = ((p.y - b.y) / ROW).floor().max(0.) as usize;
        let row = rows.get(i).unwrap_or(last);
        let col = ((p.x - self.text_x(b)) / CELL).floor().max(0.) as usize;
        let start = self.first_col(row);
        let want = start + col;
        let ch = if self.editor.settings().wrap {
            let cells = &row.layout.cells[row.cells.clone()];
            cells
                .iter()
                .find(|c| want < c.col + c.width)
                .map(|c| c.ch)
                .unwrap_or_else(|| cells.last().map_or(row.layout.chars, |c| c.ch + c.chars))
        } else {
            row.layout.ch_at_col(want)
        };
        Some((row.line, ch))
    }

    /// The display column at the left edge for a row.
    fn first_col(&self, row: &Row) -> usize {
        if self.editor.settings().wrap {
            row.layout.cells.get(row.cells.start).map_or(0, |c| c.col)
        } else {
            self.editor.scroll().left
        }
    }

    fn measure(&self, b: Size) -> (usize, usize) {
        let rows = (b.height / ROW).floor().max(1.) as usize;
        let cols = ((b.width / CELL).floor() as usize)
            .saturating_sub(self.gutter())
            .max(1);
        (rows, cols)
    }
}

#[derive(Default)]
struct State {
    dragging: bool,
    last_click: Option<Click>,
    modifiers: keyboard::Modifiers,
    last_drag: Option<(usize, usize)>,
    swipe: Swipe,
}

impl<'a, M> Widget<M, haiiro_iced::iced::Theme, Renderer> for Scribe<'a, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let size = limits.resolve(self.width, self.height, Size::new(CELL * 80., ROW * 24.));
        let (rows, cols) = self.measure(size);
        self.editor.set_view(rows, cols);
        layout::Node::new(size)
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
        let state = tree.state.downcast_mut::<State>();
        let b = layout.bounds();
        if let Some(finger) = state.swipe.on(event, cursor.is_over(b), Size::new(CELL, ROW)) {
            match finger {
                Swiped::Tap { at, count } => {
                    if let Some((line, ch)) = self.hit(b, at) {
                        shell.publish((self.on_input)(Input::Click {
                            line,
                            ch,
                            count,
                            extend: state.modifiers.shift(),
                        }));
                    }
                }
                Swiped::By { rows, cols } => shell.publish((self.on_input)(Input::Scroll { rows, cols })),
                Swiped::Held => {}
            }
            shell.capture_event();
            return;
        }
        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => state.modifiers = *m,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let Some(p) = cursor.position_over(b) else {
                    return;
                };
                let Some((line, ch)) = self.hit(b, p) else {
                    return;
                };
                let click = Click::new(p, mouse::Button::Left, state.last_click);
                state.last_click = Some(click);
                state.dragging = true;
                state.last_drag = Some((line, ch));
                let count = match click.kind() {
                    click::Kind::Single => 1,
                    click::Kind::Double => 2,
                    click::Kind::Triple => 3,
                };
                shell.publish((self.on_input)(Input::Click {
                    line,
                    ch,
                    count,
                    extend: state.modifiers.shift(),
                }));
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) if state.dragging => {
                if let Some(pos) = self.hit(b, *position)
                    && state.last_drag != Some(pos)
                {
                    state.last_drag = Some(pos);
                    shell.publish((self.on_input)(Input::Drag {
                        line: pos.0,
                        ch: pos.1,
                    }));
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.dragging = false;
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if cursor.is_over(b) => {
                let (dx, dy) = match delta {
                    mouse::ScrollDelta::Lines { x, y } => (-x * 3., -y * 3.),
                    mouse::ScrollDelta::Pixels { x, y } => (-x / CELL, -y / ROW),
                };
                let (rows, cols) = (dy.round() as i32, dx.round() as i32);
                if rows != 0 || cols != 0 {
                    shell.publish((self.on_input)(Input::Scroll { rows, cols }));
                }
                shell.capture_event();
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                modifiers,
                text,
                ..
            }) if self.focused => {
                if let Some(k) = keys::from_iced(key, modified_key, *modifiers) {
                    shell.publish((self.on_input)(Input::Key {
                        key: k,
                        text: text.as_ref().map(|t| t.to_string()),
                    }));
                    shell.capture_event();
                }
            }
            Event::InputMethod(input_method::Event::Commit(t)) if self.focused => {
                shell.publish((self.on_input)(Input::Text(t.clone())));
                shell.capture_event();
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                if let Some(deadline) = self.editor.pending_deadline() {
                    if *now >= deadline {
                        shell.publish((self.on_input)(Input::Tick));
                    } else {
                        shell.request_redraw_at(deadline);
                    }
                }
                if self.editor.highlight_busy() {
                    shell.request_redraw_at(Instant::now() + POLL);
                }
                if self.focused
                    && self.editor.mode() == Mode::Insert
                    && let Some(r) = self.cursor_rect(b)
                {
                    shell.request_input_method(&InputMethod::<&str>::Enabled {
                        cursor: haiiro_iced::access::in_window(r),
                        purpose: input_method::Purpose::Normal,
                        preedit: None,
                    });
                }
            }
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
        let b = layout.bounds();
        match cursor.position_over(b) {
            Some(p) if p.x >= self.text_x(b) => mouse::Interaction::Text,
            _ => mouse::Interaction::default(),
        }
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut Renderer,
        _: &haiiro_iced::iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let b = layout.bounds();
        renderer.with_layer(b, |r| self.paint(r, b));
    }
}

/// `ink` at `a` over surface, mixed in sRGB as the boards' CSS does (iced blends in linear
/// light, which makes a translucent tint come out much stronger).
fn mix(ink: u32, a: f32) -> Color {
    let ch = |v: u32, shift: u32| ((v >> shift) & 0xff) as f32;
    let m = |shift| (ch(ink, shift) * a + ch(palette::SURFACE, shift) * (1. - a)).round() as u32;
    hex(m(16) << 16 | m(8) << 8 | m(0))
}

/// A row's colours for one cell.
struct Paint {
    fg: Color,
    bg: Option<Color>,
}

impl<'a, M> Scribe<'a, M> {
    fn cursor_rect(&self, b: Rectangle) -> Option<Rectangle> {
        let e = self.editor;
        let cursor = e.cursor();
        let rows = e.visible_rows();
        let doc = e.document();
        for (i, row) in rows.iter().enumerate() {
            let s = doc.line_start(row.line);
            if cursor < s || cursor > doc.line_end(row.line) {
                continue;
            }
            let ch = cursor - s;
            let idx = row.layout.index_of(ch);
            let last_row = row.cells.end == row.layout.cells.len();
            if !(row.cells.contains(&idx) || (idx == row.cells.end && last_row)) {
                continue;
            }
            let (col, w) = row.layout.cells.get(idx).map_or((row.layout.width, 1), |c| {
                (c.col, if c.kind == Kind::Tab { 1 } else { c.width })
            });
            let first = self.first_col(row);
            if col < first {
                return None;
            }
            let x = self.text_x(b) + (col - first) as f32 * CELL;
            let y = b.y + i as f32 * ROW;
            return Some(Rectangle::new(Point::new(x, y), Size::new(w as f32 * CELL, ROW)));
        }
        None
    }

    fn paint(&self, r: &mut Renderer, b: Rectangle) {
        let e = self.editor;
        let doc = e.document();
        let rows = e.visible_rows();
        let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
            return;
        };
        e.prepare_highlight(first.line..last.line + 1);
        let show_cursor = self.show_cursor();
        let (cursor_line, _) = e.position();
        let selection = e.selection();
        let visible = doc.line_start(first.line)..doc.line_end(last.line) + 1;
        let matches = e
            .find()
            .map(|f| f.within(visible.clone()).to_vec())
            .unwrap_or_default();
        let current = e
            .current_match()
            .and_then(|i| e.find().map(|f| f.matches()[i].clone()));
        let bracket = if show_cursor && e.mode() != Mode::Insert {
            e.bracket_pair()
        } else {
            None
        };
        let ws = e.settings().whitespace;
        let tx = self.text_x(b);
        let text_w = b.x + b.width - tx;
        let cols = (text_w / CELL).floor().max(1.) as usize;
        let numbers = self.numbers();
        let y_text = ((ROW - tokens::line_box(SIZE)) / 2.).floor();
        let ws_ink = hex(palette::HIGHLIGHT_HIGH);

        for (i, row) in rows.iter().enumerate() {
            let y = b.y + i as f32 * ROW;
            let line_rect = Rectangle::new(Point::new(b.x, y), Size::new(b.width, ROW));
            let s = doc.line_start(row.line);
            let mark = e.marks().iter().find(|m| m.line == row.line).map(|m| m.kind);
            let is_cur = show_cursor && row.line == cursor_line;
            match mark {
                Some(MarkKind::Error) => draw::rect(r, line_rect, mix(palette::LOVE, 0.16)),
                Some(MarkKind::Added) => draw::rect(r, line_rect, mix(palette::FOAM, 0.12)),
                None if is_cur => draw::rect(r, line_rect, hex(palette::OVERLAY)),
                None => {}
            }
            if numbers && row.sub == 0 {
                let n = (row.line + 1).to_string();
                let x = b.x + (self.gutter() - 2 - n.len()) as f32 * CELL;
                let ink = match mark {
                    Some(MarkKind::Error) => Ink::Love.color(),
                    _ if is_cur => Ink::Text.color(),
                    _ => Ink::Muted.color(),
                };
                draw::line(r, &n, Point::new(x, y + y_text), fonts::MONO, SIZE, ink, b);
            }

            let text = doc.line_text(row.line);
            let spans = e.spans(row.line);
            let style_at = |byte: usize| -> (Color, bool, Font) {
                if let Some(sp) = &spans {
                    let k = sp.partition_point(|s| s.end <= byte);
                    if let Some(s) = sp.get(k)
                        && s.start <= byte
                    {
                        return (hex(s.color), s.underline, cut(s));
                    }
                }
                (Ink::Text.color(), false, fonts::MONO)
            };
            let first_col = self.first_col(row);
            let trailing = row.layout.trailing_from();

            // Line-wise selection covers the whole row.
            if let Some((sel, true)) = &selection
                && sel.contains(&s)
            {
                draw::rect(
                    r,
                    Rectangle::new(Point::new(tx, y), Size::new(text_w, ROW)),
                    hex(palette::HIGHLIGHT_MED),
                );
            }

            let mut run = String::new();
            let mut run_x = 0.;
            let mut run_fg = Color::TRANSPARENT;
            let mut run_font = fonts::MONO;
            let flush = |r: &mut Renderer, run: &mut String, x: f32, fg: Color, font: Font| {
                if !run.trim().is_empty() {
                    draw::line(r, run, Point::new(x, y + y_text), font, SIZE, fg, b);
                }
                run.clear();
            };
            for idx in row.cells.clone() {
                let c = &row.layout.cells[idx];
                if c.col + c.width <= first_col {
                    continue;
                }
                if c.col >= first_col + cols {
                    break;
                }
                let x = tx + (c.col.saturating_sub(first_col)) as f32 * CELL;
                let w = c.width.min(cols) as f32 * CELL;
                let abs = s + c.ch;
                let (syn, underline, font) = style_at(c.byte);
                let mut p = Paint { fg: syn, bg: None };
                if let Some((sel, false)) = &selection
                    && sel.contains(&abs)
                {
                    p.bg = Some(hex(palette::HIGHLIGHT_MED));
                }
                if let Some(m) = matches.iter().find(|m| m.contains(&abs)) {
                    if current.as_ref() == Some(m) {
                        p.bg = Some(Ink::Gold.color());
                        p.fg = hex(palette::SURFACE);
                    } else {
                        p.bg = Some(hex(palette::HIGHLIGHT_HIGH));
                    }
                }
                if let Some((_, o)) = bracket
                    && abs == o
                {
                    p.bg = Some(hex(palette::HIGHLIGHT_HIGH));
                }
                if let Some(bg) = p.bg {
                    draw::rect(r, Rectangle::new(Point::new(x, y), Size::new(w, ROW)), bg);
                }
                if underline {
                    draw::rect(
                        r,
                        Rectangle::new(Point::new(x, y + ROW - 3.), Size::new(w, 1.)),
                        p.fg,
                    );
                }
                let mark_ws = match ws {
                    Whitespace::All => true,
                    Whitespace::Trailing => idx >= trailing,
                    Whitespace::None => false,
                };
                let glyph: Option<(String, Color)> = match c.kind {
                    Kind::Text => Some((text[c.byte..c.byte + c.bytes].to_string(), p.fg)),
                    Kind::Space if mark_ws => Some(("·".into(), ws_ink)),
                    Kind::Space => Some((" ".into(), p.fg)),
                    Kind::Tab if mark_ws => Some(("→".into(), ws_ink)),
                    Kind::Tab => None,
                    Kind::Control => Some(("·".into(), Ink::Love.color())),
                };
                match glyph {
                    Some((g, fg))
                        if fg == run_fg && font == run_font && !run.is_empty() && c.kind != Kind::Tab =>
                    {
                        run.push_str(&g)
                    }
                    Some((g, fg)) => {
                        flush(r, &mut run, run_x, run_fg, run_font);
                        run = g;
                        run_x = x;
                        run_fg = fg;
                        run_font = font;
                        if c.kind == Kind::Tab {
                            flush(r, &mut run, run_x, run_fg, run_font);
                        }
                    }
                    None => flush(r, &mut run, run_x, run_fg, run_font),
                }
            }
            flush(r, &mut run, run_x, run_fg, run_font);

            // A charwise selection that takes the line break shows one cell for it.
            if let Some((sel, false)) = &selection {
                let brk = doc.line_end(row.line);
                if sel.contains(&brk)
                    && row.cells.end == row.layout.cells.len()
                    && row.layout.width >= first_col
                    && row.layout.width < first_col + cols
                {
                    let x = tx + (row.layout.width - first_col) as f32 * CELL;
                    draw::rect(
                        r,
                        Rectangle::new(Point::new(x, y), Size::new(CELL, ROW)),
                        hex(palette::HIGHLIGHT_MED),
                    );
                }
            }
        }

        if show_cursor && let Some(c) = self.cursor_rect(b) {
            if e.mode() == Mode::Insert {
                draw::rect(
                    r,
                    Rectangle::new(Point::new(c.x, c.y + 2.), Size::new(2., ROW - 4.)),
                    Ink::Text.color(),
                );
            } else {
                draw::outline(r, c, 1., Ink::Foam.color());
            }
        }

        // Where the view is in the file: a thumb on the right edge.
        let total = doc.lines();
        let (vis, _) = e.view();
        if total > vis {
            let h = (b.height * vis as f32 / total as f32).max(ROW);
            let top = b.y + (b.height - h) * (e.scroll().top as f32 / (total - 1) as f32).min(1.);
            draw::rect(
                r,
                Rectangle::new(Point::new(b.x + b.width - 3., top), Size::new(3., h)),
                hex(palette::HIGHLIGHT_MED),
            );
        }
    }
}

impl<'a, M: 'a> From<Scribe<'a, M>> for Element<'a, M, haiiro_iced::iced::Theme, Renderer> {
    fn from(s: Scribe<'a, M>) -> Self {
        Element::new(s)
    }
}

#[cfg(test)]
mod tests {
    use haiiro_iced::testing::{glyphs, with_wider_fonts};

    use super::super::layout::LineLayout;
    use super::*;

    /// A run is drawn in one go, so each of its letters has to come out in the column it was
    /// given: in comments, which are italic, as in the rest.
    #[test]
    fn letters_cantrip_lacks_stay_in_their_columns() {
        if !with_wider_fonts() {
            return;
        }
        let text = "// Коммент λ 日本語: x ≤ y ≥ z ≈ ẞ ⠿ őŻ end";
        let cells = LineLayout::new(text, 4).cells;
        for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
            let font = cut(&Span {
                start: 0,
                end: text.len(),
                color: 0,
                underline: false,
                bold,
                italic,
            });
            let drawn = glyphs(text, font, SIZE);
            assert_eq!(drawn.len(), cells.len());
            for (cell, glyph) in cells.iter().zip(drawn) {
                let letter = &text[cell.byte..cell.byte + cell.bytes];
                assert!(
                    [fonts::MONO_FAMILY, fonts::FALLBACK[0]].contains(&glyph.family.as_str()),
                    "{letter} in {font:?}: {glyph:?}"
                );
                assert_eq!(glyph.x, cell.col as f32 * CELL, "{letter} in {font:?}");
            }
        }
    }
}
