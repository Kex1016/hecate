//! What N7's panels (launcher, session, polkit, share picker, region selector) share: the
//! full-screen layer they sit on, the veil under them, focusing a field once its surface is up,
//! writing a config key, and the clipboard.

use std::cell::Cell;
use std::sync::Mutex;
use std::time::Duration;

use haiiro_iced::deco::deco;
use haiiro_iced::draw::{self, Renderer};
use haiiro_iced::{Ink, iced};
use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::operation::{Operation, Outcome, Scrollable};
use iced::advanced::widget::{Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell};
use iced::widget::operation::{self, AbsoluteOffset};
use iced::widget::{Id, Row, Space, column, container, mouse_area, sensor};
use iced::{Alignment, Element, Event, Length, Padding, Point, Rectangle, Size, Task, Vector, mouse};
use serde_json::Value;

use crate::core::surfaces::{Anchor, KeyboardInteractivity, Layer, LayerSize, LayerSpec, Margin};

/// A layer over the whole output (`exclusionMode: Ignore`), `top` pixels below its top edge.
pub fn fullscreen(layer: Layer, keyboard: KeyboardInteractivity, top: i32) -> LayerSpec {
    LayerSpec {
        layer,
        anchor: Anchor::Top | Anchor::Bottom | Anchor::Left | Anchor::Right,
        size: LayerSize::FILL,
        exclusive_zone: Some(-1),
        margin: (top != 0).then_some(Margin {
            top,
            ..Margin::default()
        }),
        keyboard,
        events_transparent: false,
    }
}

/// The checker veil over what is behind (`H.Veil`), sending `on_click` when clicked.
pub fn veil<'a, M: haiiro_iced::Message + 'a>(heavy: bool, on_click: Option<M>) -> Element<'a, M> {
    let checker = container(haiiro_iced::veil(heavy))
        .width(Length::Fill)
        .height(Length::Fill);
    match on_click {
        Some(m) => mouse_area(checker).on_press(m).into(),
        None => mouse_area(checker).into(),
    }
}

/// The middle of a dialog that asks for something and what stays under it: the answers and
/// the key hints are always whole, and `body` scrolls where the screen is too low for it
/// (larger text). `on_seen` says whether the end of the body is on screen, so no key and no
/// button says yes to what was not shown; `key` is new for each question. Put it in a frame
/// without padding.
#[allow(clippy::too_many_arguments)]
pub fn asking<'a, M: haiiro_iced::Message + 'a>(
    body: impl Into<Element<'a, M>>,
    answers: impl Into<Element<'a, M>>,
    hints: Vec<(String, String)>,
    id: &'static str,
    key: u64,
    seen: bool,
    on_seen: fn(bool) -> M,
) -> Element<'a, M> {
    let side = Padding {
        left: 10.,
        right: 10.,
        ..Padding::ZERO
    };
    let end = sensor(Space::new().width(Length::Fill).height(1.))
        .key(key)
        .on_show(move |_| on_seen(true))
        .on_hide(on_seen(false));
    let body = column![container(body).padding(Padding { top: 10., ..side }), end];
    let body = haiiro_iced::scroll(body).id(Id::new(id)).height(Length::Shrink);
    let hints_none = hints.is_empty();
    let mut foot = Row::new().spacing(16.).align_y(Alignment::Center);
    // until the end was shown, the keys that say yes scroll: their hint says so instead
    let says = |k: &str| k == "enter" || k == "y";
    let mut scrolls = "enter".to_owned();
    for (k, does) in hints {
        if !seen && says(&k) {
            scrolls = k;
            continue;
        }
        foot = foot.push(haiiro_iced::hint(k, does));
    }
    if !seen {
        foot = foot.push(haiiro_iced::hint(scrolls, "more below"));
    }
    // a dialog without hints of its own has no line under its answers
    let bare = seen && hints_none;
    let foot = deco(container(foot.wrap()).width(Length::Fill))
        .width(Length::Fill)
        .padding(Padding {
            top: 6.,
            bottom: 2.,
            ..side
        })
        .fg(Ink::InkMuted)
        .under(|r, b| draw::hline(r, b.x, b.y, b.width, Ink::InkHairline));
    let mut tail = column![container(answers).padding(side)].spacing(10.);
    tail = if bare {
        tail.padding(Padding {
            bottom: 8.,
            ..Padding::ZERO
        })
    } else {
        tail.push(foot)
    };
    Element::new(Pinned {
        parts: [body.into(), tail.into()],
        gap: 12.,
        key,
    })
}

/// Sends `message` when `content` is first drawn, and again for a new `key`: a question's
/// [`Arm`](crate::core::arm::Arm) counts from then.
pub fn drawn<'a, M: haiiro_iced::Message + 'a>(
    content: impl Into<Element<'a, M>>,
    key: u64,
    message: M,
) -> Element<'a, M> {
    sensor(content).key(key).on_show(move |_| message.clone()).into()
}

/// Scrolls the dialog's body `id` further: what a yes does while some of it is unseen.
pub fn more<M: 'static>(id: &'static str) -> Task<M> {
    operation::scroll_by(Id::new(id), AbsoluteOffset { x: 0., y: 96. })
}

/// The narrowest a column of a page is beside another one.
pub const SIDE: f32 = 360.;

/// Whether `n` columns `spacing` apart stack in `width`.
pub fn stacks(width: f32, n: usize, spacing: f32) -> bool {
    width < n as f32 * SIDE + n.saturating_sub(1) as f32 * spacing
}

/// A page's columns, each with its share of the width: side by side where each gets [`SIDE`],
/// else one under the other (larger text, a narrow screen).
pub fn sides<'a, M: 'a>(columns: Vec<(Element<'a, M>, u16)>, spacing: f32) -> Element<'a, M> {
    let (parts, portions) = columns.into_iter().unzip();
    Element::new(Sides {
        parts,
        portions,
        spacing,
    })
}

struct Sides<'a, M> {
    parts: Vec<Element<'a, M>>,
    portions: Vec<u16>,
    spacing: f32,
}

impl<M> Widget<M, iced::Theme, Renderer> for Sides<'_, M> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn children(&self) -> Vec<Tree> {
        self.parts.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.parts);
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let width = limits.max().width;
        let n = self.parts.len();
        let stacked = stacks(width, n, self.spacing);
        let total: f32 = self.portions.iter().map(|p| f32::from(*p)).sum();
        let free = width - n.saturating_sub(1) as f32 * self.spacing;
        let (mut x, mut y, mut height) = (0., 0., 0_f32);
        let mut nodes = Vec::with_capacity(n);
        for ((part, tree), portion) in self.parts.iter_mut().zip(&mut tree.children).zip(&self.portions) {
            let w = if stacked {
                width
            } else {
                free * f32::from(*portion) / total
            };
            let within = layout::Limits::new(Size::ZERO, Size::new(w, limits.max().height));
            let node = part.as_widget_mut().layout(tree, renderer, &within);
            let h = node.size().height;
            nodes.push(node.move_to(Point::new(x, y)));
            if stacked {
                y += h + self.spacing / 2.;
                height = y - self.spacing / 2.;
            } else {
                x += w + self.spacing;
                height = height.max(h);
            }
        }
        layout::Node::with_children(Size::new(width, height), nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operate_all(&mut self.parts, tree, layout, renderer, operation);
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
        for ((part, tree), layout) in self
            .parts
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            part.as_widget_mut()
                .update(tree, event, layout, cursor, renderer, clipboard, shell, viewport);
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
        interaction_of(&self.parts, tree, layout, cursor, viewport, renderer)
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
        for ((part, tree), layout) in self.parts.iter().zip(&tree.children).zip(layout.children()) {
            part.as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, Renderer>> {
        overlay::from_children(&mut self.parts, tree, layout, renderer, viewport, translation)
    }
}

/// With larger text, the narrowest the words of a row go on being laid beside its control when
/// that makes them taller, and the narrowest they are beside it at all.
const WORDS: f32 = 200.;
const WORD: f32 = 80.;

/// A row's words and its control, `gap` apart and centred on each other. A control that would
/// squeeze the words (see [`WORDS`]) goes under them, at the right: larger text, or a wide choice
/// in a narrow column.
pub fn label_row<'a, M: 'a>(
    words: impl Into<Element<'a, M>>,
    control: impl Into<Element<'a, M>>,
    gap: f32,
) -> Element<'a, M> {
    Element::new(Beside {
        parts: [words.into(), control.into()],
        gap,
    })
}

struct Beside<'a, M> {
    parts: [Element<'a, M>; 2],
    gap: f32,
}

impl<M> Widget<M, iced::Theme, Renderer> for Beside<'_, M> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn children(&self) -> Vec<Tree> {
        self.parts.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.parts);
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let width = limits.max().width;
        let height = limits.max().height;
        let [words, control] = &mut self.parts;
        let (first, second) = tree.children.split_at_mut(1);
        let within = |w: f32| layout::Limits::new(Size::ZERO, Size::new(w, height));
        let control = control
            .as_widget_mut()
            .layout(&mut second[0], renderer, &within(width));
        let c = control.size();
        let beside = width - c.width - self.gap;
        let mut lay = |w: f32| words.as_widget_mut().layout(&mut first[0], renderer, &within(w));
        let under = beside < WORDS && {
            beside < WORD || {
                let full = lay(width).size().height;
                lay(beside).size().height > full
            }
        };
        // the last layout is the one the words keep
        let words = lay(if under { width } else { beside });
        let h = words.size().height;
        let (all, wy, cy) = if under {
            (h + 6. + c.height, 0., h + 6.)
        } else {
            let all = h.max(c.height);
            (all, (all - h) / 2., (all - c.height) / 2.)
        };
        layout::Node::with_children(
            Size::new(width, all),
            vec![
                words.move_to(Point::new(0., wy)),
                control.move_to(Point::new((width - c.width).max(0.), cy)),
            ],
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operate_all(&mut self.parts, tree, layout, renderer, operation);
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
        for ((part, tree), layout) in self
            .parts
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            part.as_widget_mut()
                .update(tree, event, layout, cursor, renderer, clipboard, shell, viewport);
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
        interaction_of(&self.parts, tree, layout, cursor, viewport, renderer)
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
        for ((part, tree), layout) in self.parts.iter().zip(&tree.children).zip(layout.children()) {
            part.as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, Renderer>> {
        overlay::from_children(&mut self.parts, tree, layout, renderer, viewport, translation)
    }
}

/// Scrolls `scroll` until the row in the container `cursor` is in view. It measures the rows
/// as they are laid out, so it holds where they wrap or stack.
pub fn reveal<M: Send + 'static>(scroll: &'static str, cursor: &'static str) -> Task<M> {
    iced::advanced::widget::operate(Reveal {
        scroll,
        cursor,
        ..Reveal::default()
    })
    .discard()
}

/// [`reveal`] with the row at the top, so that what opens under it shows too.
pub fn reveal_top<M: Send + 'static>(scroll: &'static str, cursor: &'static str) -> Task<M> {
    let find = Reveal {
        top: true,
        scroll,
        cursor,
        ..Reveal::default()
    };
    iced::advanced::widget::operate(find).discard()
}

#[derive(Default)]
struct Reveal {
    /// The row goes to the top of the page, shown already or not.
    top: bool,
    /// The ids of the scrolling page and of the row to show.
    scroll: &'static str,
    cursor: &'static str,
    /// The page's window and how far it is scrolled.
    window: Option<(Rectangle, Vector)>,
    row: Option<Rectangle>,
    /// Second pass: where to scroll to.
    to: Option<f32>,
}

/// The offset that shows `row` in `window`, scrolled by `now`; `None` when it shows already.
/// `row` is where it would be unscrolled.
fn offset(window: Rectangle, row: Rectangle, now: f32) -> Option<f32> {
    let top = row.y - window.y;
    let bottom = top + row.height;
    if top < now || row.height > window.height {
        Some(top.max(0.)).filter(|t| (t - now).abs() > 0.5)
    } else if bottom > now + window.height {
        Some(bottom - window.height)
    } else {
        None
    }
}

impl Operation for Reveal {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&Id::new(self.cursor)) {
            self.row = Some(bounds);
        }
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        by: Vector,
        state: &mut dyn Scrollable,
    ) {
        if id != Some(&Id::new(self.scroll)) {
            return;
        }
        self.window = Some((bounds, by));
        if let Some(y) = self.to {
            state.scroll_to(AbsoluteOffset { x: None, y: Some(y) });
        }
    }

    fn finish(&self) -> Outcome<()> {
        match (self.to, self.window, self.row) {
            (None, Some((window, by)), Some(row)) => match if self.top {
                Some((row.y - window.y).max(0.)).filter(|t| (t - by.y).abs() > 0.5)
            } else {
                offset(window, row, by.y)
            } {
                Some(y) => Outcome::Chain(Box::new(Reveal {
                    to: Some(y),
                    scroll: self.scroll,
                    cursor: self.cursor,
                    ..Reveal::default()
                })),
                None => Outcome::None,
            },
            _ => Outcome::None,
        }
    }
}

fn operate_all<M>(
    parts: &mut [Element<'_, M>],
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
    operation: &mut dyn Operation,
) {
    operation.container(None, layout.bounds());
    operation.traverse(&mut |operation| {
        for ((part, tree), layout) in parts.iter_mut().zip(&mut tree.children).zip(layout.children()) {
            part.as_widget_mut().operate(tree, layout, renderer, operation);
        }
    });
}

fn interaction_of<M>(
    parts: &[Element<'_, M>],
    tree: &Tree,
    layout: Layout<'_>,
    cursor: mouse::Cursor,
    viewport: &Rectangle,
    renderer: &Renderer,
) -> mouse::Interaction {
    parts
        .iter()
        .zip(&tree.children)
        .zip(layout.children())
        .map(|((part, tree), layout)| {
            part.as_widget()
                .mouse_interaction(tree, layout, cursor, viewport, renderer)
        })
        .max()
        .unwrap_or_default()
}

/// A tail under a body in the height there is: the tail is laid out first and kept whole, the
/// body gets what is left. (A column does it the other way round and squeezes what is last.)
struct Pinned<'a, M> {
    parts: [Element<'a, M>; 2],
    gap: f32,
    key: u64,
}

impl<M> Widget<M, iced::Theme, Renderer> for Pinned<'_, M> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<u64>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(self.key)
    }

    fn children(&self) -> Vec<Tree> {
        self.parts.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.parts);
        // another question: its body starts at the top, wherever the last was left. The tail
        // stays, and with it the focus of a field in it.
        let shown = tree.state.downcast_mut::<u64>();
        if *shown != self.key {
            *shown = self.key;
            tree.children[0] = Tree::new(&self.parts[0]);
        }
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let max = limits.max();
        let [body, tail] = &mut self.parts;
        let loose = layout::Limits::new(Size::ZERO, max);
        let tail = tail
            .as_widget_mut()
            .layout(&mut tree.children[1], renderer, &loose);
        let under = tail.size().height;
        let left = Size::new(max.width, (max.height - under - self.gap).max(0.));
        let body = body.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &layout::Limits::new(Size::ZERO, left),
        );
        let y = body.size().height + self.gap;
        layout::Node::with_children(
            Size::new(max.width, y + under),
            vec![body, tail.move_to(Point::new(0., y))],
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operate_all(&mut self.parts, tree, layout, renderer, operation);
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
        for ((part, tree), layout) in self
            .parts
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            part.as_widget_mut()
                .update(tree, event, layout, cursor, renderer, clipboard, shell, viewport);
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
        interaction_of(&self.parts, tree, layout, cursor, viewport, renderer)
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
        for ((part, tree), layout) in self.parts.iter().zip(&tree.children).zip(layout.children()) {
            part.as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, Renderer>> {
        overlay::from_children(&mut self.parts, tree, layout, renderer, viewport, translation)
    }
}

/// Focus the field `id` now, and again until it is focused: a new layer surface has no widget
/// tree until its first configure, which comes later on a slow renderer or a loaded machine, so one
/// focus right away misses, and so did a fixed set of tries (N16 bug 2: under TCG the Claude ask
/// and polkit fields never got focus). It asks iced whether the field is
/// focused after each try and stops at the first yes, so a field the user leaves afterwards is
/// not taken back. It also stops when another `focus` starts (any panel's), when the panel that
/// asked has no surface left ([`focus_settle`]), and after [`FOCUS_FOR`]. Each try unfocuses
/// every other field in every shell window, so tries for a closed panel would keep taking the
/// focus from the panel opened next (R5 #6).
pub fn focus<M: Send + 'static>(id: &'static str) -> Task<M> {
    let generation = focus_state().begin(PANEL.with(Cell::get));
    focus_try(id, generation, Duration::ZERO).discard()
}

/// How long [`focus`] keeps trying.
pub const FOCUS_FOR: Duration = Duration::from_secs(15);

/// The wait before the try after one at `elapsed`: quick while a surface usually comes up,
/// slower after.
pub fn focus_step(elapsed: Duration) -> Duration {
    if elapsed < Duration::from_secs(2) {
        Duration::from_millis(60)
    } else {
        Duration::from_millis(250)
    }
}

/// The [`focus`] that may still try: the latest one, and the panel it was asked from.
#[derive(Debug, Default)]
pub struct Focusing {
    generation: u64,
    panel: Option<&'static str>,
}

impl Focusing {
    /// A new [`focus`] from `panel`: every earlier one stops.
    pub fn begin(&mut self, panel: Option<&'static str>) -> u64 {
        self.generation += 1;
        self.panel = panel;
        self.generation
    }

    /// Whether the [`focus`] numbered `generation` may still try.
    pub fn live(&self, generation: u64) -> bool {
        self.generation == generation
    }

    /// Stop the current [`focus`] if `closed` says its panel has no surface left.
    pub fn settle(&mut self, closed: impl Fn(&str) -> bool) {
        if self.panel.is_some_and(closed) {
            self.generation += 1;
            self.panel = None;
        }
    }
}

fn focus_state() -> std::sync::MutexGuard<'static, Focusing> {
    static STATE: Mutex<Focusing> = Mutex::new(Focusing {
        generation: 0,
        panel: None,
    });
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

thread_local! {
    /// The panel the core is calling now ([`as_panel`]).
    static PANEL: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// Run `f` as panel `name`: a [`focus`] it asks for belongs to that panel. The core calls every
/// panel through this.
pub fn as_panel<R>(name: &'static str, f: impl FnOnce() -> R) -> R {
    let before = PANEL.with(|p| p.replace(Some(name)));
    let r = f();
    PANEL.with(|p| p.set(before));
    r
}

/// After the core has asked every panel for its surfaces: a [`focus`] whose panel has none
/// left stops (`closed(name)`).
pub fn focus_settle(closed: impl Fn(&str) -> bool) {
    focus_state().settle(closed);
}

fn focus_try(id: &'static str, generation: u64, elapsed: Duration) -> Task<()> {
    if !focus_state().live(generation) {
        return Task::none();
    }
    let attempt: Task<bool> = Task::batch([
        iced::widget::operation::focus(Id::new(id)),
        iced::widget::operation::move_cursor_to_end(Id::new(id)),
    ])
    .chain(
        iced::widget::operation::is_focused(Id::new(id))
            .collect()
            .map(|found: Vec<bool>| found.contains(&true)),
    );
    attempt.then(move |focused| {
        if focused || elapsed >= FOCUS_FOR {
            return Task::none();
        }
        let step = focus_step(elapsed);
        Task::perform(sleep(step), |_| ()).then(move |_| focus_try(id, generation, elapsed + step))
    })
}

/// A key that reached the panel past its text field (the field was not focused yet, or another
/// control of the panel was): the text it types, for the field to take with the focus, as the
/// launcher does. `None` for a key that types nothing, or one with Ctrl, Alt or the logo key.
pub fn stray_text(key: &iced::keyboard::Key, mods: iced::keyboard::Modifiers) -> Option<String> {
    use iced::keyboard::{Key, key::Named};
    if mods.control() || mods.alt() || mods.logo() {
        return None;
    }
    match key.as_ref() {
        Key::Character(c) => Some(c.to_owned()),
        Key::Named(Named::Space) => Some(" ".into()),
        _ => None,
    }
}

/// Waits on the services' runtime, so it works whatever executor polls it (and only starts
/// when polled).
pub async fn sleep(delay: Duration) {
    let _ = crate::services::hub::runtime()
        .spawn(tokio::time::sleep(delay))
        .await;
}

/// Set a dotted config key in the shell's file, as Config.qml's `setNestedValue` (both shells
/// see the change through their watch).
pub fn set_config(key: &str, value: Value) {
    let path = crate::config::path();
    match crate::config::Store::load(&path) {
        Ok(mut store) => {
            if let Err(e) = store.set(key, value) {
                tracing::warn!("config: {key}: {e}");
            }
        }
        Err(e) => tracing::warn!("config: {e}"),
    }
}

/// Put text on the Wayland clipboard (`Quickshell.clipboardText = ...`).
pub fn copy_text(text: &str) {
    give(std::process::Command::new("wl-copy"), text.to_owned());
}

/// Runs `cmd` with `text` on its stdin: what is copied may be a secret, and every user can read a
/// command line. It may be long, or `cmd` slow, so a thread writes it and sees the end.
fn give(mut cmd: std::process::Command, text: String) {
    use std::process::Stdio;
    std::thread::spawn(move || {
        use std::io::Write;
        let child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match child {
            Ok(mut child) => {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                let _ = child.wait();
            }
            Err(e) => tracing::warn!("clipboard: {}: {e}", cmd.get_program().display()),
        }
    });
}

/// The login name.
pub fn user() -> String {
    std::env::var("USER").unwrap_or_else(|_| {
        // SAFETY: getuid never fails.
        let uid = unsafe { libc::getuid() };
        format!("{uid}")
    })
}

/// Whether to cut instead of pixelating.
pub fn reduced_motion(ctx: &crate::core::panel::Ctx) -> bool {
    ctx.config.motion.reduced || GAME_MODE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Game Mode is on: every transition is a cut, as with reduced motion (the QML
/// `Appearance.animation.cut`). The quick panel, which owns the toggle, sets it.
pub static GAME_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
mod tests {
    use super::*;

    /// What is copied never shows in the process list.
    #[test]
    fn copied_text_goes_on_stdin_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let (part, out) = (tmp.path().join("part"), tmp.path().join("out"));
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", "cat > \"$1\" && mv \"$1\" \"$2\"", "sh"])
            .arg(&part)
            .arg(&out);
        // longer than a command line may be
        let text = format!("-n hunter2 \\ {}\n", "x".repeat(3_000_000));
        give(cmd, text.clone());
        for _ in 0..500 {
            if out.exists() {
                assert!(std::fs::read_to_string(&out).unwrap() == text);
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("nothing came");
    }

    #[test]
    fn scrolls_only_as_far_as_needed() {
        let at = |y: f32, height: f32| Rectangle {
            x: 0.,
            y,
            width: 10.,
            height,
        };
        let window = at(100., 200.);
        assert_eq!(offset(window, at(120., 50.), 0.), None);
        assert_eq!(offset(window, at(280., 50.), 0.), Some(30.));
        assert_eq!(offset(window, at(100., 50.), 30.), Some(0.));
        // taller than the page: its top
        assert_eq!(offset(window, at(150., 500.), 0.), Some(50.));
        assert_eq!(offset(window, at(150., 500.), 50.), None);
    }

    /// R5 #6: a focus stops when another starts, or when its panel has no surface left.
    #[test]
    fn a_focus_stops_when_superseded_or_its_panel_closes() {
        let mut f = Focusing::default();
        let ask = f.begin(Some("claudeAsk"));
        assert!(f.live(ask));
        // still open: it keeps trying
        f.settle(|name| name == "launcher");
        assert!(f.live(ask));
        // the ask closed (Esc within the first second)
        f.settle(|name| name == "claudeAsk");
        assert!(!f.live(ask));

        let settings = f.begin(Some("settings"));
        let cards = f.begin(Some("appleCards"));
        assert!(!f.live(settings), "the cards took the focus");
        assert!(f.live(cards));
        // a focus asked outside any panel stops only when another starts
        let loose = f.begin(None);
        f.settle(|_| true);
        assert!(f.live(loose));
    }

    #[test]
    fn as_panel_names_the_caller_and_restores_it() {
        assert_eq!(PANEL.with(Cell::get), None);
        let inner = as_panel("launcher", || {
            as_panel("polkit", || PANEL.with(Cell::get)) == Some("polkit")
                && PANEL.with(Cell::get) == Some("launcher")
        });
        assert!(inner);
        assert_eq!(PANEL.with(Cell::get), None);
    }

    /// The next question takes the last one's place in the window, not its scroll: its end
    /// would be on screen at once, and its start never shown.
    #[test]
    fn a_new_question_starts_at_its_top() {
        use iced::advanced::renderer::Headless;
        use iced::advanced::widget::operation::scrollable::scroll_by;

        /// How far down the body is.
        struct Read(f32);
        impl Operation for Read {
            fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
                operate(self);
            }
            fn scrollable(
                &mut self,
                _: Option<&Id>,
                _: Rectangle,
                _: Rectangle,
                translation: Vector,
                _: &mut dyn Scrollable,
            ) {
                self.0 = translation.y;
            }
        }
        let renderer = futures::executor::block_on(<Renderer as Headless>::new(
            iced::Font::MONOSPACE,
            16.into(),
            Some("tiny-skia"),
        ))
        .unwrap();
        fn question<'a>(key: u64) -> Element<'a, ()> {
            let lines = (0..40).map(|i| iced::widget::text(format!("line {i}")).into());
            let body = iced::widget::Column::with_children(lines);
            asking(body, Space::new(), Vec::new(), "body", key, false, |_| ())
        }
        let limits = layout::Limits::new(Size::ZERO, Size::new(600., 300.));
        // shows `key` in the same tree, as the next frame would, and says where its body is
        let show = |tree: &mut Tree, key, down: f32| {
            let mut shown = question(key);
            tree.diff(&shown);
            let node = shown.as_widget_mut().layout(tree, &renderer, &limits);
            let layout = Layout::new(&node);
            let mut scroll = scroll_by::<()>(Id::new("body"), AbsoluteOffset { x: 0., y: down });
            shown
                .as_widget_mut()
                .operate(tree, layout, &renderer, &mut scroll);
            let mut read = Read(f32::NAN);
            shown.as_widget_mut().operate(tree, layout, &renderer, &mut read);
            read.0
        };
        let mut tree = Tree::new(question(1));
        assert_eq!(show(&mut tree, 1, 96.), 96.);
        assert_eq!(show(&mut tree, 1, 0.), 96., "the same question stays put");
        assert_eq!(show(&mut tree, 2, 0.), 0.);
    }
}
