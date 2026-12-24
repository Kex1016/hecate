//! [`by_id`]: a column that keeps each part's state with the part.
//!
//! iced gives a part its state back by its place, and so does its keyed column when a list changes
//! its order or loses one part and gains another between two frames. A button that is held down
//! then belongs to another part when it is let go. Here the states are looked up by id.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;

use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Layout, Shell, layout, overlay, renderer};
use iced::widget::Column;
use iced::{Element, Event, Length, Padding, Pixels, Rectangle, Size, Vector, mouse};

use crate::draw::Renderer;
use crate::press::hash;

/// A column whose parts keep their state by id. See the module docs.
pub struct ById<'a, M> {
    ids: Vec<u64>,
    column: Column<'a, M>,
}

/// A column that keeps each part's state with the part, by its id: a button that is held down stays
/// that button wherever the part goes, and is let go when the part goes away. For lists that change
/// by themselves. Parts with the same id keep their state in order.
pub fn by_id<'a, M>(parts: impl IntoIterator<Item = (impl Hash, Element<'a, M>)>) -> ById<'a, M> {
    let (mut ids, mut column) = (Vec::new(), Column::new());
    for (id, part) in parts {
        // a column leaves these out
        if !part.as_widget().size_hint().is_void() {
            ids.push(hash(id));
            column = column.push(part);
        }
    }
    ById { ids, column }
}

impl<M> ById<'_, M> {
    /// The room between two parts.
    pub fn spacing(mut self, amount: impl Into<Pixels>) -> Self {
        self.column = self.column.spacing(amount);
        self
    }

    /// The room around them all.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.column = self.column.padding(padding);
        self
    }

    /// How wide the column is.
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.column = self.column.width(width);
        self
    }
}

/// The id of each child of the tree, in order.
struct Ids(Vec<u64>);

/// The tag of a state nothing has yet, so that the part makes its own.
struct New;

impl<M> Widget<M, iced::Theme, Renderer> for ById<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Ids>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Ids(self.ids.clone()))
    }

    fn children(&self) -> Vec<Tree> {
        self.column.children()
    }

    fn diff(&self, tree: &mut Tree) {
        let ids = &mut tree.state.downcast_mut::<Ids>().0;
        if *ids != self.ids {
            let mut had: HashMap<u64, VecDeque<Tree>> = HashMap::new();
            for (id, state) in ids.drain(..).zip(tree.children.drain(..)) {
                had.entry(id).or_default().push_back(state);
            }
            ids.clone_from(&self.ids);
            tree.children = self
                .ids
                .iter()
                .map(|id| {
                    had.get_mut(id)
                        .and_then(VecDeque::pop_front)
                        .unwrap_or_else(|| Tree {
                            tag: tree::Tag::of::<New>(),
                            ..Tree::empty()
                        })
                })
                .collect();
        }
        // each part is at the place of its own state now
        self.column.diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.column.size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.column.size_hint()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.column.layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.column.operate(tree, layout, renderer, operation);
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
        self.column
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
        self.column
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
        self.column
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
        self.column.overlay(tree, layout, renderer, viewport, translation)
    }
}

impl<'a, M: 'a> From<ById<'a, M>> for Element<'a, M> {
    fn from(parts: ById<'a, M>) -> Self {
        Element::new(parts)
    }
}
