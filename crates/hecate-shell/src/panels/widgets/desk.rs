//! The desktop's widget layer (`WidgetsLoader.qml`): widgets at free positions, drawn in z
//! order, dragged by a handle and dropped on the 8px grid; right-clicks for the menus; the
//! clearings of every free widget drawn first, on one shared layer, so one widget's clearing
//! never covers a neighbour.
//!
//! The children keep their catalog order whatever their z, so a widget's tree state (a text
//! field's cursor, a transition) stays with it when another one is raised.

use haiiro_iced::draw::Renderer;
use haiiro_iced::iced;
use haiiro_iced::pointer::{self, Act, By};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell, overlay};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, mouse};

use super::state::{GRID, Place, resolve, snap};

/// Where a widget is picked up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Grab {
    /// Not at all (a widget that isn't there).
    No,
    /// By a strip this tall along its top: a window's label edge, a free widget's prompt line.
    Top(f32),
    /// By all of it: a widget with no label (the display clock).
    All,
}

/// One widget on the desk.
pub struct Item<'a, M> {
    pub content: Element<'a, M>,
    pub place: Place,
    pub z: i64,
    pub grab: Grab,
    /// Its clearing goes on the shared layer (a free widget that is sharp; while it pixelates
    /// the widget draws its own, so the clearing pixelates with it).
    pub clearing: bool,
}

/// The menus: a right-click on the desk (`None`) or on a widget's handle (`Some(index)`).
pub type OnMenu<'a, M> = Box<dyn Fn(Option<usize>, Point) -> M + 'a>;

pub struct Desk<'a, M> {
    items: Vec<Item<'a, M>>,
    menu: Option<(Point, Element<'a, M>)>,
    on_drop: Box<dyn Fn(usize, f32, f32) -> M + 'a>,
    on_raise: Box<dyn Fn(usize) -> M + 'a>,
    on_menu: Option<OnMenu<'a, M>>,
    on_dismiss: Option<M>,
    tight: bool,
}

impl<'a, M: Clone + 'a> Desk<'a, M> {
    pub fn new(
        items: Vec<Item<'a, M>>,
        on_drop: impl Fn(usize, f32, f32) -> M + 'a,
        on_raise: impl Fn(usize) -> M + 'a,
    ) -> Self {
        Desk {
            items,
            menu: None,
            on_drop: Box::new(on_drop),
            on_raise: Box::new(on_raise),
            on_menu: None,
            on_dismiss: None,
            tight: false,
        }
    }

    /// The desk is smaller than the places were drawn for (larger text): widgets are kept
    /// off one another ([`arrange`]).
    pub fn tight(mut self, tight: bool) -> Self {
        self.tight = tight;
        self
    }

    /// Right-clicks open menus (off while locked).
    pub fn on_menu(mut self, f: impl Fn(Option<usize>, Point) -> M + 'a) -> Self {
        self.on_menu = Some(Box::new(f));
        self
    }

    /// An open menu at `at`. While it is open a press anywhere else sends `dismiss` and goes no
    /// further.
    pub fn menu(mut self, at: Point, menu: impl Into<Element<'a, M>>, dismiss: M) -> Self {
        self.menu = Some((at, menu.into()));
        self.on_dismiss = Some(dismiss);
        self
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct State {
    drag: Option<Drag>,
}

#[derive(Debug, Clone, Copy)]
struct Drag {
    index: usize,
    by: By,
    /// From the widget's top left to the pointer.
    grab: Vector,
    /// The widget's top left now.
    at: Point,
}

/// The order presses go in: the top widget first (higher z, then later in the catalog).
fn top_first(zs: &[(i64, bool)]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..zs.len()).filter(|i| zs[*i].1).collect();
    order.sort_by(|a, b| zs[*b].0.cmp(&zs[*a].0).then(b.cmp(a)));
    order
}

/// Where a widget being dragged can go: anywhere on the desk, whole pixels.
pub fn drag_to(pointer: Point, grab: Vector, size: Size, desk: Size) -> Point {
    let x = (pointer.x - grab.x)
        .round()
        .min((desk.width - size.width).max(0.))
        .max(0.);
    let y = (pointer.y - grab.y)
        .round()
        .min((desk.height - size.height).max(0.))
        .max(0.);
    Point::new(x, y)
}

/// Between two widgets on a tight desk.
const APART: f32 = 8.;

/// Positions that keep the `wanted` rectangles off one another, first come first served:
/// whatever is clear where it is stays there, the rest go to the nearest free spot, and
/// `None` when there is no room.
pub fn arrange(wanted: &[Rectangle], desk: Size) -> Vec<Option<Point>> {
    let mut taken: Vec<Rectangle> = Vec::new();
    let free = |taken: &[Rectangle], at: Point, size: Size| {
        taken.iter().all(|t| {
            at.x >= t.x + t.width + APART
                || t.x >= at.x + size.width + APART
                || at.y >= t.y + t.height + APART
                || t.y >= at.y + size.height + APART
        })
    };
    let mut at: Vec<Option<Point>> = wanted
        .iter()
        .map(|w| {
            free(&taken, w.position(), w.size()).then(|| {
                taken.push(*w);
                w.position()
            })
        })
        .collect();
    for (w, at) in wanted.iter().zip(&mut at).filter(|(_, at)| at.is_none()) {
        let columns = ((desk.width - w.width) / GRID).floor() as i32;
        let rows = ((desk.height - w.height) / GRID).floor() as i32;
        *at = (0..=rows.max(-1))
            .flat_map(|r| (0..=columns.max(-1)).map(move |c| (c, r)))
            .map(|(c, r)| Point::new(c as f32 * GRID, r as f32 * GRID))
            .filter(|p| free(&taken, *p, w.size()))
            .min_by(|a, b| a.distance(w.position()).total_cmp(&b.distance(w.position())));
        if let Some(p) = *at {
            taken.push(Rectangle::new(p, w.size()));
        }
    }
    at
}

/// The grab strip of a widget at `bounds`.
fn handle(grab: Grab, bounds: Rectangle) -> Option<Rectangle> {
    match grab {
        Grab::No => None,
        Grab::All => Some(bounds),
        Grab::Top(h) => Some(Rectangle {
            height: h.min(bounds.height),
            ..bounds
        }),
    }
}

impl<'a, M: Clone + 'a> Desk<'a, M> {
    fn children_iter(&self) -> impl Iterator<Item = &Element<'a, M>> {
        self.items
            .iter()
            .map(|i| &i.content)
            .chain(self.menu.as_ref().map(|(_, m)| m))
    }

    fn order(&self) -> Vec<usize> {
        let zs: Vec<(i64, bool)> = self.items.iter().map(|i| (i.z, i.grab != Grab::No)).collect();
        top_first(&zs)
    }

    fn hit(&self, layout: Layout<'_>, p: Point) -> Option<usize> {
        let bounds: Vec<Rectangle> = layout.children().map(|c| c.bounds()).collect();
        self.order().into_iter().find(|i| bounds[*i].contains(p))
    }
}

impl<'a, M: Clone + 'a> Widget<M, iced::Theme, Renderer> for Desk<'a, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.children_iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        let children: Vec<&Element<'a, M>> = self.children_iter().collect();
        tree.diff_children(&children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let desk = limits.max();
        let drag = tree.state.downcast_ref::<State>().drag;
        let loose = layout::Limits::new(Size::ZERO, desk);
        let mut nodes = Vec::with_capacity(tree.children.len());
        for (i, item) in self.items.iter_mut().enumerate() {
            let node = item
                .content
                .as_widget_mut()
                .layout(&mut tree.children[i], renderer, &loose);
            let size = node.size();
            let at = match drag {
                Some(d) if d.index == i => d.at,
                _ => {
                    let (x, y) = resolve(item.place, desk.width, desk.height, size.width, size.height);
                    Point::new(x, y)
                }
            };
            nodes.push(node.move_to(at));
        }
        if self.tight {
            // the raised ones first, then as the catalog has them; the dragged one is free
            let mut order: Vec<usize> = (0..nodes.len())
                .filter(|i| nodes[*i].size().width > 0. && drag.is_none_or(|d| d.index != *i))
                .collect();
            order.sort_by(|a, b| self.items[*b].z.cmp(&self.items[*a].z).then(a.cmp(b)));
            let wanted: Vec<Rectangle> = order.iter().map(|i| nodes[*i].bounds()).collect();
            for (i, at) in order.into_iter().zip(arrange(&wanted, desk)) {
                // no room: off the desk, where nothing draws or hits it
                let at = at.unwrap_or(Point::new(desk.width * 2., 0.));
                nodes[i].move_to_mut(at);
            }
        }
        if let Some((at, menu)) = &mut self.menu {
            let i = self.items.len();
            let node = menu
                .as_widget_mut()
                .layout(&mut tree.children[i], renderer, &loose);
            let size = node.size();
            let x = at.x.min(desk.width - size.width).max(0.);
            let y = at.y.min(desk.height - size.height).max(0.);
            nodes.push(node.move_to(Point::new(x, y)));
        }
        layout::Node::with_children(desk, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            let menu = self.menu.as_mut().map(|(_, m)| m);
            for ((child, state), l) in self
                .items
                .iter_mut()
                .map(|i| &mut i.content)
                .chain(menu)
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                child.as_widget_mut().operate(state, l, renderer, operation);
            }
        });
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
        let desk = layout.bounds();
        let bounds: Vec<Rectangle> = layout.children().map(|c| c.bounds()).collect();

        let act = pointer::act(event);
        // A drag in progress takes the pointer.
        let drag = tree.state.downcast_ref::<State>().drag;
        if let Some(d) = drag {
            let state = tree.state.downcast_mut::<State>();
            match (event, act) {
                (_, Some(Act::Moved(by, position))) if by == d.by => {
                    let at = drag_to(position, d.grab, bounds[d.index].size(), desk.size());
                    if at != d.at {
                        state.drag = Some(Drag { at, ..d });
                        shell.invalidate_layout();
                        shell.request_redraw();
                    }
                }
                (_, Some(Act::Up(by))) if by == d.by => {
                    state.drag = None;
                    shell.publish((self.on_drop)(d.index, snap(d.at.x), snap(d.at.y)));
                    shell.invalidate_layout();
                }
                (Event::Mouse(mouse::Event::CursorLeft), _) if d.by == By::Mouse => {
                    state.drag = None;
                    shell.publish((self.on_drop)(d.index, snap(d.at.x), snap(d.at.y)));
                    shell.invalidate_layout();
                }
                // the finger was taken away: the widget goes back
                (_, Some(Act::Lost(by))) if by == d.by => {
                    state.drag = None;
                    shell.invalidate_layout();
                }
                // and so it does when the lift never came
                (Event::Touch(_), Some(Act::Down(by))) if by == d.by => {
                    state.drag = None;
                    shell.invalidate_layout();
                }
                _ => {}
            }
            let again = matches!((event, act), (Event::Touch(_), Some(Act::Down(by))) if by == d.by);
            if matches!(event, Event::Mouse(_) | Event::Touch(_)) && !again {
                shell.capture_event();
                return;
            }
        }

        // A finger does what the left button does.
        let pressed = match (event, act) {
            (_, Some(Act::Down(by))) => Some((mouse::Button::Left, by)),
            (Event::Mouse(mouse::Event::ButtonPressed(b)), _) => Some((*b, By::Mouse)),
            _ => None,
        };
        let pointer = cursor.position();

        // An open menu: presses outside it close it. One on a widget's handle goes on to it (a
        // drag, or that widget's menu, as in the QML desk); any other goes nowhere else.
        let mut dismissed = false;
        if let (Some(_), Some(p)) = (pressed, pointer)
            && self.menu.is_some()
            && !bounds.get(self.items.len()).is_some_and(|b| b.contains(p))
        {
            if let Some(m) = self.on_dismiss.clone() {
                shell.publish(m);
            }
            let on_handle = self
                .hit(layout, p)
                .is_some_and(|i| handle(self.items[i].grab, bounds[i]).is_some_and(|h| h.contains(p)));
            if !on_handle {
                shell.capture_event();
                return;
            }
            dismissed = true;
        }

        // Presses on a handle pick the widget up (left) or open its menu (right).
        if let (Some((button, by)), Some(p)) = (pressed, pointer)
            && (self.menu.is_none() || dismissed)
            && let Some(i) = self.hit(layout, p)
            && handle(self.items[i].grab, bounds[i]).is_some_and(|h| h.contains(p))
        {
            match button {
                mouse::Button::Left => {
                    let origin = bounds[i].position();
                    tree.state.downcast_mut::<State>().drag = Some(Drag {
                        index: i,
                        by,
                        grab: p - origin,
                        at: origin,
                    });
                    shell.publish((self.on_raise)(i));
                    shell.capture_event();
                    return;
                }
                mouse::Button::Right => {
                    if let Some(f) = &self.on_menu {
                        shell.publish(f(Some(i), p));
                        shell.capture_event();
                        return;
                    }
                }
                _ => {}
            }
        }

        // Everything else: the menu, then the widgets from the top down. Only the top widget
        // under the pointer sees where the pointer is.
        let top = pointer.and_then(|p| {
            if bounds.get(self.items.len()).is_some_and(|b| b.contains(p)) {
                Some(self.items.len())
            } else {
                self.hit(layout, p)
            }
        });
        let mut order: Vec<usize> = Vec::new();
        if self.menu.is_some() {
            order.push(self.items.len());
        }
        // every widget hears the event, the ones on their way out too (their transition runs
        // on redraw events); only widgets that can be picked up are hit by the pointer
        let zs: Vec<(i64, bool)> = self.items.iter().map(|i| (i.z, true)).collect();
        order.extend(top_first(&zs));
        let children: Vec<Layout<'_>> = layout.children().collect();
        for i in order {
            let child_cursor = if Some(i) == top {
                cursor
            } else {
                mouse::Cursor::Unavailable
            };
            let content = if i == self.items.len() {
                match &mut self.menu {
                    Some((_, m)) => m,
                    None => continue,
                }
            } else {
                &mut self.items[i].content
            };
            content.as_widget_mut().update(
                &mut tree.children[i],
                event,
                children[i],
                child_cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            if shell.is_event_captured() {
                return;
            }
        }

        // A press on the bare desk.
        if let (Some((mouse::Button::Right, _)), Some(p), None) = (pressed, pointer, top)
            && let Some(f) = &self.on_menu
        {
            shell.publish(f(None, p));
            shell.capture_event();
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
        if tree.state.downcast_ref::<State>().drag.is_some() {
            return mouse::Interaction::Grabbing;
        }
        let Some(p) = cursor.position() else {
            return mouse::Interaction::None;
        };
        let children: Vec<Layout<'_>> = layout.children().collect();
        if let Some((_, menu)) = &self.menu {
            let i = self.items.len();
            if children[i].bounds().contains(p) {
                return menu.as_widget().mouse_interaction(
                    &tree.children[i],
                    children[i],
                    cursor,
                    viewport,
                    renderer,
                );
            }
        }
        let Some(i) = self.hit(layout, p) else {
            return mouse::Interaction::None;
        };
        if self.menu.is_none()
            && handle(self.items[i].grab, children[i].bounds()).is_some_and(|h| h.contains(p))
        {
            return mouse::Interaction::Grab;
        }
        self.items[i].content.as_widget().mouse_interaction(
            &tree.children[i],
            children[i],
            cursor,
            viewport,
            renderer,
        )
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
        let children: Vec<Layout<'_>> = layout.children().collect();
        let mut order: Vec<usize> = (0..self.items.len()).collect();
        order.sort_by_key(|i| (self.items[*i].z, *i));
        // the shared clearings, under every widget
        for i in &order {
            if self.items[*i].clearing {
                haiiro_iced::free::paint_clearing(renderer, children[*i].bounds());
            }
        }
        for i in order {
            let item = &self.items[i];
            if item.grab == Grab::No && !item.clearing && children[i].bounds().size() == Size::ZERO {
                continue;
            }
            // each widget on a layer of its own, so its images draw over the widget below it
            renderer.with_layer(*viewport, |r| {
                item.content.as_widget().draw(
                    &tree.children[i],
                    r,
                    theme,
                    style,
                    children[i],
                    cursor,
                    viewport,
                )
            });
        }
        if let Some((_, menu)) = &self.menu {
            let i = self.items.len();
            renderer.with_layer(*viewport, |r| {
                menu.as_widget()
                    .draw(&tree.children[i], r, theme, style, children[i], cursor, viewport)
            });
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
        let menu = self.menu.as_mut().map(|(_, m)| m);
        let children = self
            .items
            .iter_mut()
            .map(|i| &mut i.content)
            .chain(menu)
            .zip(&mut tree.children)
            .zip(layout.children())
            .filter_map(|((child, state), l)| {
                child
                    .as_widget_mut()
                    .overlay(state, l, renderer, viewport, translation)
            })
            .collect::<Vec<_>>();
        (!children.is_empty()).then(|| overlay::Group::with_children(children).overlay())
    }
}

impl<'a, M: Clone + 'a> From<Desk<'a, M>> for Element<'a, M> {
    fn from(d: Desk<'a, M>) -> Self {
        Element::new(d)
    }
}

/// Sends `message` when the left button goes down over `content`, before `content` sees the
/// press (a text field takes the press for itself, so a mouse area around it never hears it).
/// The press still goes on to `content`.
pub struct Tap<'a, M> {
    content: Element<'a, M>,
    message: M,
}

pub fn tap<'a, M: Clone + 'a>(content: impl Into<Element<'a, M>>, message: M) -> Tap<'a, M> {
    Tap {
        content: content.into(),
        message,
    }
}

impl<'a, M: Clone + 'a> Widget<M, iced::Theme, Renderer> for Tap<'a, M> {
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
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
        if let Some(Act::Down(_)) = pointer::act(event)
            && cursor.is_over(layout.bounds())
        {
            shell.publish(self.message.clone());
        }
        self.content
            .as_widget_mut()
            .update(tree, event, layout, cursor, renderer, clipboard, shell, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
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
        self.content
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }
}

impl<'a, M: Clone + 'a> From<Tap<'a, M>> for Element<'a, M> {
    fn from(t: Tap<'a, M>) -> Self {
        Element::new(t)
    }
}

/// Whole grid steps, for tests and the drop.
pub fn on_grid(v: f32) -> bool {
    (v / GRID).fract() == 0.
}

#[cfg(test)]
mod tests {
    use haiiro_iced::testing::Ui;

    use super::*;

    #[test]
    fn a_tight_desk_keeps_widgets_off_one_another() {
        let desk = Size::new(960., 540.);
        let at = |x, y, w, h| Rectangle::new(Point::new(x, y), Size::new(w, h));
        let wanted = [
            at(48., 70., 400., 300.),
            at(48., 180., 400., 200.),
            at(600., 70., 300., 200.),
            at(0., 0., 900., 500.),
        ];
        let got = arrange(&wanted, desk);
        // the first and the one in clear space stay
        assert_eq!(got[0], Some(Point::new(48., 70.)));
        assert_eq!(got[2], Some(Point::new(600., 70.)));
        // the second moves clear of both, inside the desk
        let moved = Rectangle::new(got[1].unwrap(), wanted[1].size());
        for other in [wanted[0], wanted[2]] {
            assert!(moved.intersection(&other).is_none(), "{moved:?} {other:?}");
        }
        assert!(moved.x + moved.width <= 960. && moved.y + moved.height <= 540.);
        // no room left for the large one
        assert_eq!(got[3], None);
    }

    #[test]
    fn presses_go_to_the_top_widget_first() {
        // (z, there)
        let zs = [(0, true), (3, true), (0, true), (5, false), (3, true)];
        assert_eq!(top_first(&zs), vec![4, 1, 2, 0]);
    }

    #[test]
    fn drags_stay_on_the_desk() {
        let desk = Size::new(1000., 800.);
        let size = Size::new(200., 100.);
        let grab = Vector::new(10., 5.);
        assert_eq!(drag_to(Point::new(5., 2.), grab, size, desk), Point::new(0., 0.));
        assert_eq!(
            drag_to(Point::new(999., 799.), grab, size, desk),
            Point::new(800., 700.)
        );
        assert_eq!(
            drag_to(Point::new(310.4, 205.), grab, size, desk),
            Point::new(300., 200.)
        );
        assert!(on_grid(snap(301.)) && on_grid(snap(-3.)));
    }

    #[test]
    fn handles() {
        let b = Rectangle::new(Point::new(10., 10.), Size::new(100., 50.));
        assert_eq!(handle(Grab::No, b), None);
        assert_eq!(handle(Grab::All, b), Some(b));
        assert_eq!(handle(Grab::Top(22.), b).unwrap().height, 22.);
        assert_eq!(handle(Grab::Top(80.), b).unwrap().height, 50.);
    }
    #[derive(Debug, Clone, PartialEq)]
    enum Msg {
        Drop(usize, f32, f32),
        Raise(usize),
        Dismiss,
        In,
    }

    fn a_desk<'a>() -> Desk<'a, Msg> {
        let content = haiiro_iced::press(iced::widget::Space::new().width(100).height(80)).on_press(Msg::In);
        let item = Item {
            content: content.into(),
            place: Place::At(40., 40.),
            z: 0,
            grab: Grab::Top(20.),
            clearing: false,
        };
        Desk::new(vec![item], Msg::Drop, Msg::Raise)
    }

    #[test]
    fn a_finger_moves_a_widget_by_its_handle() {
        let mut ui = Ui::new(a_desk());
        let moved = [
            ('d', 50., 50.),
            ('m', 90., 70.),
            ('m', 130., 90.),
            ('u', 130., 90.),
        ];
        assert_eq!(
            ui.touches(0, &moved),
            vec![Msg::Raise(0), Msg::Drop(0, snap(120.), snap(80.))]
        );
        // below the handle it is the widget's
        let mut ui = Ui::new(a_desk());
        assert_eq!(ui.touches(0, &[('d', 50., 80.), ('u', 50., 80.)]), vec![Msg::In]);
        // taken away: it goes back
        let lost = [
            ('d', 50., 50.),
            ('m', 90., 70.),
            ('l', 90., 70.),
            ('m', 130., 90.),
            ('u', 130., 90.),
        ];
        assert_eq!(ui.touches(0, &lost), vec![Msg::Raise(0)]);
        // the lift went missing
        assert_eq!(
            ui.touches(0, &[('d', 50., 50.), ('m', 90., 70.)]),
            vec![Msg::Raise(0)]
        );
        assert_eq!(
            ui.touches(0, &[('d', 300., 180.), ('m', 310., 180.), ('u', 310., 180.)]),
            vec![]
        );
        // another finger neither moves nor drops it
        assert_eq!(ui.touches(0, &[('d', 50., 50.)]), vec![Msg::Raise(0)]);
        assert_eq!(
            ui.touches(1, &[('d', 50., 80.), ('m', 90., 70.), ('u', 90., 70.)]),
            vec![]
        );
        assert_eq!(
            ui.touches(0, &[('u', 50., 50.)]),
            vec![Msg::Drop(0, snap(40.), snap(40.))]
        );
    }

    #[test]
    fn a_tap_beside_the_menu_closes_it() {
        let menu = iced::widget::Space::new().width(60).height(60);
        let mut ui = Ui::new(a_desk().menu(Point::new(200., 100.), menu, Msg::Dismiss));
        assert_eq!(ui.touches(0, &[('d', 210., 110.), ('u', 210., 110.)]), vec![]);
        assert_eq!(
            ui.touches(0, &[('d', 350., 20.), ('u', 350., 20.)]),
            vec![Msg::Dismiss]
        );
    }
}
