//! The staggered pixelate: how anything in haiiro comes and goes. Nothing slides or fades; a
//! part comes in as 16px cells, then 8, 4, 2, then sharp, a step every 125ms (500ms in all),
//! and leaves the same way backwards. Parts that come in together start 60ms apart by index.
//! Each cell is the average of the pixels under it.
//!
//! The content is drawn once into an offscreen tiny-skia renderer when a transition starts,
//! the four cell sizes are averaged from that, and each step draws one nearest-neighbour image.
//! Under reduced motion it cuts.
//!
//! A part that is coming in can be focused from its first frame, and a text field in it types
//! from then on: a password or a search is not lost because the panel was still cells. Nothing
//! else in it answers until it is sharp (no click, no Enter on a button nobody can read yet), and
//! a part on its way out takes nothing.
//!
//! ```ignore
//! Pixelate::new(toast, self.toast_open)
//!     .index(i)
//!     .on_closed(Message::ToastGone(id))
//! ```

use std::cell::RefCell;
use std::time::Duration;

use iced::advanced::image::{self, Renderer as _};
use iced::advanced::layout;
use iced::advanced::renderer::{self, Headless as _, Renderer as _};
use iced::advanced::widget::operation::{Focusable, TextInput};
use iced::advanced::widget::{self, Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Layout, Shell};
use iced::time::Instant;
use iced::{Color, Element, Event, Length, Pixels, Rectangle, Size, Vector, mouse, window};

use crate::draw::Renderer;
use crate::fonts;
use crate::tokens::{PIXELATE_CELL_START, PIXELATE_MS, PIXELATE_STAGGER_MS, PIXELATE_STEPS};

/// How far past its box a part is captured: the frame label hangs 4px over the top and the
/// free shadows reach 2 to 8px down and right.
pub const MARGIN: f32 = 9.;

/// Where a transition is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Not drawn.
    Hidden,
    /// Drawn in cells of this many pixels.
    Cells(u32),
    /// Drawn as it is.
    Sharp,
}

/// The cell size of step `k` (0 is the coarsest): 16, 8, 4, 2.
pub fn cell_at(k: u32) -> u32 {
    (PIXELATE_CELL_START as u32) >> k
}

/// The phase `elapsed` after a part was told to show (`shown`) or hide, counting the stagger
/// delay already taken off (negative before it starts).
pub fn phase(shown: bool, elapsed_ms: i64) -> Phase {
    let step = PIXELATE_MS as i64 / PIXELATE_STEPS as i64;
    if elapsed_ms < 0 {
        return if shown { Phase::Hidden } else { Phase::Sharp };
    }
    let k = (elapsed_ms / step) as u32;
    if k >= PIXELATE_STEPS {
        return if shown { Phase::Sharp } else { Phase::Hidden };
    }
    if shown {
        Phase::Cells(cell_at(k))
    } else {
        Phase::Cells(cell_at(PIXELATE_STEPS - 1 - k))
    }
}

/// A part that pixelates in when `shown` turns true and out when it turns false. See the
/// module docs.
pub struct Pixelate<'a, M> {
    content: Element<'a, M>,
    shown: bool,
    index: usize,
    reduced_motion: bool,
    initial: bool,
    on_closed: Option<M>,
    frozen: Option<Phase>,
}

impl<'a, M: Clone + 'a> Pixelate<'a, M> {
    /// `content`, shown or not.
    pub fn new(content: impl Into<Element<'a, M>>, shown: bool) -> Self {
        Self {
            content: content.into(),
            shown,
            index: 0,
            reduced_motion: false,
            initial: true,
            on_closed: None,
            frozen: None,
        }
    }

    /// Its place among parts that come in together: it starts `index` x 60ms late.
    pub fn index(mut self, index: usize) -> Self {
        self.index = index;
        self
    }

    /// Cut instead of pixelating.
    pub fn reduced_motion(mut self, reduced: bool) -> Self {
        self.reduced_motion = reduced;
        self
    }

    /// Whether it pixelates in when it first appears already shown (true by default; false
    /// for a part that was there when the window opened).
    pub fn initial(mut self, animate: bool) -> Self {
        self.initial = animate;
        self
    }

    /// Sent once it has pixelated out: drop it from the view then.
    pub fn on_closed(mut self, message: M) -> Self {
        self.on_closed = Some(message);
        self
    }

    /// Holds it at one phase (galleries, screenshots, tests).
    pub fn freeze(mut self, phase: Phase) -> Self {
        self.frozen = Some(phase);
        self
    }

    fn current(&self, state: &State) -> Phase {
        self.frozen.unwrap_or_else(|| state.phase(self.stagger()))
    }

    fn stagger(&self) -> Duration {
        Duration::from_millis(self.index as u64 * PIXELATE_STAGGER_MS)
    }
}

struct Capture {
    bounds: Rectangle,
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    steps: Vec<(u32, image::Handle)>,
}

impl Capture {
    fn step(&mut self, cell: u32) -> image::Handle {
        if let Some((_, h)) = self.steps.iter().find(|(c, _)| *c == cell) {
            return h.clone();
        }
        let (cw, ch, px) = average(&self.rgba, self.w, self.h, cell);
        let handle = image::Handle::from_rgba(cw, ch, px);
        self.steps.push((cell, handle.clone()));
        handle
    }
}

/// Averages premultiplied RGBA in `cell` x `cell` blocks into a small straight-alpha image.
fn average(rgba: &[u8], w: u32, h: u32, cell: u32) -> (u32, u32, Vec<u8>) {
    let (cw, ch) = (w.div_ceil(cell), h.div_ceil(cell));
    let mut out = Vec::with_capacity((cw * ch * 4) as usize);
    for cy in 0..ch {
        for cx in 0..cw {
            let mut sum = [0u32; 4];
            let mut n = 0u32;
            for y in cy * cell..((cy + 1) * cell).min(h) {
                for x in cx * cell..((cx + 1) * cell).min(w) {
                    let i = ((y * w + x) * 4) as usize;
                    for c in 0..4 {
                        sum[c] += rgba[i + c] as u32;
                    }
                    n += 1;
                }
            }
            let n = n.max(1);
            let a = sum[3] / n;
            let un = |v: u32| ((v / n) * 255).checked_div(a).unwrap_or(0).min(255) as u8;
            out.extend([un(sum[0]), un(sum[1]), un(sum[2]), a as u8]);
        }
    }
    (cw, ch, out)
}

struct State {
    shown: Option<bool>,
    since: Option<Instant>,
    now: Option<Instant>,
    closed_sent: bool,
    capture: RefCell<Option<Capture>>,
}

impl State {
    fn phase(&self, stagger: Duration) -> Phase {
        let shown = self.shown.unwrap_or(false);
        match (self.since, self.now) {
            (Some(since), Some(now)) => {
                let start = since + stagger;
                let ms = if now >= start {
                    now.duration_since(start).as_millis() as i64
                } else {
                    -(start.duration_since(now).as_millis() as i64) - 1
                };
                phase(shown, ms)
            }
            (Some(_), None) => phase(shown, -1),
            _ => {
                if shown {
                    Phase::Sharp
                } else {
                    Phase::Hidden
                }
            }
        }
    }
}

impl<'a, M: Clone + 'a> Widget<M, iced::Theme, Renderer> for Pixelate<'a, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            shown: None,
            since: None,
            now: None,
            closed_sent: false,
            capture: RefCell::new(None),
        })
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_ref::<State>();
        if self.shown || self.current(state) == Phase::Sharp {
            self.content
                .as_widget_mut()
                .operate(&mut tree.children[0], layout, renderer, operation);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        crate::held::watch(event);
        let stagger = self.stagger();
        if self.frozen.is_none() {
            let state = tree.state.downcast_mut::<State>();
            // a change of `shown` starts a transition on the next frame
            if state.shown != Some(self.shown) {
                let first = state.shown.is_none();
                state.shown = Some(self.shown);
                state.closed_sent = false;
                *state.capture.borrow_mut() = None;
                if self.reduced_motion || (first && !(self.initial && self.shown)) {
                    state.since = None;
                } else {
                    state.since = Some(Instant::now());
                    state.now = None;
                }
                shell.request_redraw();
            }
            if let Event::Window(window::Event::RedrawRequested(now)) = event {
                state.now = Some(*now);
                let phase = state.phase(stagger);
                match phase {
                    Phase::Cells(_) => {
                        let step = Duration::from_millis(PIXELATE_MS / PIXELATE_STEPS as u64);
                        let since = state.since.unwrap_or(*now) + stagger;
                        let done = now.saturating_duration_since(since);
                        let next = since + step * (done.as_millis() as u32 / step.as_millis() as u32 + 1);
                        shell.request_redraw_at(next);
                    }
                    Phase::Hidden if self.shown && state.since.is_some() => {
                        // waiting out the stagger
                        shell.request_redraw_at(state.since.unwrap() + stagger);
                    }
                    Phase::Hidden => {
                        *state.capture.borrow_mut() = None;
                        if !self.shown && !state.closed_sent {
                            state.closed_sent = true;
                            if let Some(m) = &self.on_closed {
                                shell.publish(m.clone());
                            }
                        }
                    }
                    Phase::Sharp => {
                        *state.capture.borrow_mut() = None;
                        if let Some(since) = state.since
                            && !self.shown
                        {
                            shell.request_redraw_at(since + stagger);
                        }
                    }
                }
            }
        }
        let state = tree.state.downcast_ref::<State>();
        let sharp = self.current(state) == Phase::Sharp;
        if !sharp {
            // the redraw is what asks the runtime for the input method
            let typing = matches!(
                event,
                Event::Keyboard(_) | Event::InputMethod(_) | Event::Window(window::Event::RedrawRequested(_))
            );
            if !(self.shown && typing) {
                return;
            }
            let mut field = FocusedField::default();
            self.content
                .as_widget_mut()
                .operate(&mut tree.children[0], layout, renderer, &mut field);
            if !field.focused {
                return;
            }
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            if sharp { cursor } else { mouse::Cursor::Unavailable },
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if !sharp && shell.is_event_captured() {
            // what was typed shows from the next step on
            *state.capture.borrow_mut() = None;
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State>();
        if self.current(state) != Phase::Sharp {
            return mouse::Interaction::default();
        }
        self.content
            .as_widget()
            .mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        match self.current(state) {
            Phase::Hidden => {}
            Phase::Sharp => self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            ),
            Phase::Cells(cell) => {
                let b = layout.bounds();
                let cap = Rectangle {
                    x: (b.x - MARGIN).floor(),
                    y: (b.y - MARGIN).floor(),
                    width: (b.width + 2. * MARGIN).ceil(),
                    height: (b.height + 2. * MARGIN).ceil(),
                };
                // a layer is not cut to the list around it
                let Some(clip) = cap.intersection(viewport) else {
                    return;
                };
                let mut slot = state.capture.borrow_mut();
                if slot.as_ref().is_none_or(|c| c.bounds != cap) {
                    *slot = Some(capture(
                        &self.content,
                        &tree.children[0],
                        theme,
                        style,
                        layout,
                        cap,
                    ));
                }
                let Some(c) = slot.as_mut() else { return };
                let handle = c.step(cell);
                let (cw, ch) = (c.w.div_ceil(cell), c.h.div_ceil(cell));
                let drawn = Rectangle {
                    width: (cw * cell) as f32,
                    height: (ch * cell) as f32,
                    ..cap
                };
                renderer.with_layer(clip, |r| {
                    r.draw_image(
                        image::Image {
                            filter_method: image::FilterMethod::Nearest,
                            snap: true,
                            ..image::Image::new(handle)
                        },
                        drawn,
                        drawn,
                    );
                });
            }
        }
    }
}

/// Whether the focus is on a text field: a field offers itself as a text input first, then as
/// focusable, with the same bounds.
#[derive(Default)]
struct FocusedField {
    field: Option<Rectangle>,
    focused: bool,
}

impl Operation for FocusedField {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn text_input(&mut self, _: Option<&widget::Id>, bounds: Rectangle, _: &mut dyn TextInput) {
        self.field = Some(bounds);
    }

    fn focusable(&mut self, _: Option<&widget::Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        self.focused |= state.is_focused() && self.field == Some(bounds);
    }
}

/// Draws `content` into an offscreen tiny-skia renderer and reads it back.
fn capture<M>(
    content: &Element<'_, M>,
    tree: &Tree,
    theme: &iced::Theme,
    style: &renderer::Style,
    layout: Layout<'_>,
    cap: Rectangle,
) -> Capture {
    let (w, h) = (cap.width.max(1.) as u32, cap.height.max(1.) as u32);
    let mut off: Renderer =
        iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(fonts::MONO, Pixels(16.)));
    off.with_translation(Vector::new(-cap.x, -cap.y), |r| {
        content
            .as_widget()
            .draw(tree, r, theme, style, layout, mouse::Cursor::Unavailable, &cap);
    });
    let rgba = off.screenshot(Size::new(w, h), 1., Color::TRANSPARENT);
    Capture {
        bounds: cap,
        w,
        h,
        rgba,
        steps: Vec::new(),
    }
}

impl<'a, M: Clone + 'a> From<Pixelate<'a, M>> for Element<'a, M> {
    fn from(p: Pixelate<'a, M>) -> Self {
        Element::new(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InkButton;
    use crate::input::TextInput;
    use crate::testing::{Ui, named, redraw, typed};
    use iced::keyboard::key::Named;

    #[derive(Debug, Clone, PartialEq)]
    enum Msg {
        Input(String),
        Pressed,
    }

    fn panel<'a>(shown: bool) -> Pixelate<'a, Msg> {
        let field = TextInput::new("").id("field").on_input(Msg::Input);
        let button = InkButton::new("allow").id("button").on_press(Msg::Pressed);
        Pixelate::new(iced::widget::column![field, button], shown)
    }

    /// A field took no focus and no keys for the 500ms its panel came in.
    #[test]
    fn a_field_types_while_its_panel_comes_in() {
        let mut ui = Ui::new(panel(true));
        ui.send(&[redraw()]);
        ui.send(&[redraw()]);
        assert!(matches!(
            ui.tree.state.downcast_ref::<State>().phase(Duration::ZERO),
            Phase::Cells(_)
        ));
        ui.focus("field");
        assert_eq!(ui.send(&[typed('a')]), [Msg::Input("a".into())]);
        // and the input method opens with it
        ui.send(&[redraw()]);
        assert!(ui.ime.is_some());
    }

    /// Enter on a button nobody can read yet does nothing; once it is sharp it presses.
    #[test]
    fn a_button_waits_until_it_is_sharp() {
        let mut ui = Ui::new(panel(true));
        ui.send(&[redraw()]);
        ui.send(&[redraw()]);
        ui.focus("button");
        assert_eq!(ui.send(&[named(Named::Enter)]), []);
        let mut ui = Ui::new(panel(true).reduced_motion(true));
        ui.send(&[redraw()]);
        ui.focus("button");
        assert_eq!(ui.send(&[named(Named::Enter)]), [Msg::Pressed]);
    }

    #[test]
    fn a_part_on_its_way_out_takes_nothing() {
        let mut ui = Ui::new(panel(true).reduced_motion(true));
        ui.send(&[redraw()]);
        ui.focus("field");
        ui.view(panel(false));
        ui.send(&[redraw()]);
        ui.send(&[redraw()]);
        assert_eq!(ui.send(&[typed('a')]), []);
        ui.operate(iced::advanced::widget::operation::focusable::unfocus());
        ui.focus("field");
        assert_eq!(ui.send(&[typed('a')]), []);
    }

    #[test]
    fn opening_steps_down_to_sharp() {
        assert_eq!(phase(true, -5), Phase::Hidden);
        assert_eq!(phase(true, 0), Phase::Cells(16));
        assert_eq!(phase(true, 130), Phase::Cells(8));
        assert_eq!(phase(true, 260), Phase::Cells(4));
        assert_eq!(phase(true, 380), Phase::Cells(2));
        assert_eq!(phase(true, 500), Phase::Sharp);
    }

    #[test]
    fn closing_steps_up_to_hidden() {
        assert_eq!(phase(false, -5), Phase::Sharp);
        assert_eq!(phase(false, 0), Phase::Cells(2));
        assert_eq!(phase(false, 400), Phase::Cells(16));
        assert_eq!(phase(false, 500), Phase::Hidden);
    }

    #[test]
    fn cells_average_their_pixels() {
        // 2x1, one opaque white pixel and one transparent: alpha halves, colour stays white
        let rgba = [255, 255, 255, 255, 0, 0, 0, 0];
        assert_eq!(average(&rgba, 2, 1, 2), (1, 1, vec![255, 255, 255, 127]));
        // a 3x1 strip in 2px cells keeps the odd pixel in its own cell
        let rgba = [0, 0, 0, 255, 0, 0, 0, 255, 200, 0, 0, 255];
        assert_eq!(average(&rgba, 3, 1, 2).2, vec![0, 0, 0, 255, 200, 0, 0, 255]);
    }
}
