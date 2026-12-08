//! [`Deco`]: a box that paints under and over its content. Frames, chips, key caps, tracks and
//! fields that need more than one border or a dashed line are a `Deco` with a paint function.

use iced::advanced::Renderer as _;
use iced::advanced::layout;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Layout, Shell};
use iced::{Color, Element, Event, Length, Padding, Rectangle, Size, mouse};

use crate::draw::Renderer;

type Paint<'a> = Box<dyn Fn(&mut Renderer, Rectangle) + 'a>;

/// A box with paint under and over its content. See the module docs.
pub struct Deco<'a, M> {
    content: Element<'a, M>,
    width: Length,
    height: Length,
    max_width: f32,
    padding: Padding,
    under: Option<Paint<'a>>,
    over: Option<Paint<'a>>,
    fg: Option<Color>,
    layered: bool,
}

/// A [`Deco`] around `content`.
pub fn deco<'a, M>(content: impl Into<Element<'a, M>>) -> Deco<'a, M> {
    Deco {
        content: content.into(),
        width: Length::Shrink,
        height: Length::Shrink,
        max_width: f32::INFINITY,
        padding: Padding::ZERO,
        under: None,
        over: None,
        fg: None,
        layered: false,
    }
}

impl<'a, M> Deco<'a, M> {
    /// Draws the content in a layer of its own, above what `under` painted. Needed when `under`
    /// paints an image: inside one layer images are drawn after quads, so they would cover the
    /// content's shapes.
    pub fn layered(mut self) -> Self {
        self.layered = true;
        self
    }

    /// The box's width.
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// The box's height.
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    /// The widest the box may be.
    pub fn max_width(mut self, max: f32) -> Self {
        self.max_width = max;
        self
    }

    /// Space between the box and the content.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Painted before the content.
    pub fn under(mut self, paint: impl Fn(&mut Renderer, Rectangle) + 'a) -> Self {
        self.under = Some(Box::new(paint));
        self
    }

    /// Painted after the content.
    pub fn over(mut self, paint: impl Fn(&mut Renderer, Rectangle) + 'a) -> Self {
        self.over = Some(Box::new(paint));
        self
    }

    /// The colour of content that has none of its own.
    pub fn fg(mut self, color: impl Into<Color>) -> Self {
        self.fg = Some(color.into());
        self
    }
}

impl<'a, M> Widget<M, iced::Theme, Renderer> for Deco<'a, M> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let limits = limits.max_width(self.max_width);
        layout::padded(&limits, self.width, self.height, self.padding, |limits| {
            self.content
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, limits)
        })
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
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout.children().next().unwrap(),
                renderer,
                operation,
            );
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
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout.children().next().unwrap(),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout.children().next().unwrap(),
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
        let bounds = layout.bounds();
        if let Some(under) = &self.under {
            under(renderer, bounds);
        }
        let style = renderer::Style {
            text_color: self.fg.unwrap_or(style.text_color),
        };
        let content = layout.children().next().unwrap();
        if self.layered {
            renderer.with_layer(*viewport, |r| {
                self.content
                    .as_widget()
                    .draw(&tree.children[0], r, theme, &style, content, cursor, viewport)
            });
        } else {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                &style,
                content,
                cursor,
                viewport,
            );
        }
        if let Some(over) = &self.over {
            over(renderer, bounds);
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, M, iced::Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, M: 'a> From<Deco<'a, M>> for Element<'a, M> {
    fn from(d: Deco<'a, M>) -> Self {
        Element::new(d)
    }
}
