//! Keyboard focus: Tab and Shift+Tab walk the parts in the order they are laid out, and
//! [`inert`] keeps the parts under a modal out of that walk.
//!
//! ```ignore
//! fn subscription(&self) -> Subscription<Message> {
//!     haiiro_iced::focus::listen().map(Message::Focus)
//! }
//! fn update(&mut self, message: Message) -> Task<Message> {
//!     match message {
//!         Message::Focus(step) => haiiro_iced::focus::apply(step),
//!         ...
//!     }
//! }
//! ```

use iced::advanced::layout;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Layout, Shell};
use iced::keyboard::{self, Key, key::Named};
use iced::{Element, Event, Length, Rectangle, Size, Subscription, Task, event, mouse};

use crate::draw::Renderer;

/// A step of the keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Tab.
    Next,
    /// Shift+Tab.
    Previous,
}

/// Tab and Shift+Tab presses that no part took for itself.
pub fn listen() -> Subscription<Step> {
    event::listen_with(|event, status, _| {
        if status == event::Status::Captured {
            return None;
        }
        match event {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(Named::Tab),
                modifiers,
                ..
            }) => Some(if modifiers.shift() {
                Step::Previous
            } else {
                Step::Next
            }),
            _ => None,
        }
    })
}

/// Moves the focus one step.
pub fn apply<M: Send + 'static>(step: Step) -> Task<M> {
    match step {
        Step::Next => iced::widget::operation::focus_next(),
        Step::Previous => iced::widget::operation::focus_previous(),
    }
}

/// Content that is drawn but takes no input and no focus while `on` (what sits under a modal).
pub fn inert<'a, M: 'a>(content: impl Into<Element<'a, M>>, on: bool) -> Element<'a, M> {
    Element::new(Inert {
        content: content.into(),
        on,
        keys: None,
    })
}

/// Content whose key presses that no part inside took go to `keys` (Esc closing a modal,
/// arrows walking a grid).
pub fn on_keys<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    keys: impl Fn(&Key, keyboard::Modifiers) -> Option<M> + 'a,
) -> Element<'a, M> {
    Element::new(Inert {
        content: content.into(),
        on: false,
        keys: Some(Box::new(keys)),
    })
}

type Keys<'a, M> = Box<dyn Fn(&Key, keyboard::Modifiers) -> Option<M> + 'a>;

struct Inert<'a, M> {
    content: Element<'a, M>,
    on: bool,
    keys: Option<Keys<'a, M>>,
}

impl<'a, M> Widget<M, iced::Theme, Renderer> for Inert<'a, M> {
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
        if !self.on {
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
        let input = matches!(
            event,
            Event::Mouse(_) | Event::Keyboard(_) | Event::Touch(_) | Event::InputMethod(_)
        );
        if self.on && input {
            return;
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if let (Some(keys), Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })) =
            (&self.keys, event)
            && !shell.is_event_captured()
            && let Some(message) = keys(key, *modifiers)
        {
            shell.publish(message);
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
        if self.on {
            return mouse::Interaction::None;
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
        let cursor = if self.on {
            mouse::Cursor::Unavailable
        } else {
            cursor
        };
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, M, iced::Theme, Renderer>> {
        if self.on {
            return None;
        }
        self.content
            .as_widget_mut()
            .overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}
