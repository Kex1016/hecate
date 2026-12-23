//! Keyboard focus: Tab and Shift+Tab walk the parts in the order they are laid out, and
//! [`inert`] keeps the parts under a modal out of that walk.
//!
//! ```ignore
//! fn view(&self) -> Element<'_, Message> {
//!     haiiro_iced::focus::walk(self.window())
//! }
//! ```
//!
//! [`walk`] moves the focus while the key is handled, so a key typed right after Tab goes to the
//! next field. [`listen`] with [`apply`] moves it once the app has handled the whole batch of
//! events, and on a slow frame the keys behind Tab still land in the field before it: they are
//! for an app whose Tab does something else first.

use iced::advanced::layout;
use iced::advanced::renderer;
use iced::advanced::widget::operation::{Outcome, focusable};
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

impl Step {
    /// The step a key press asks for, if it is Tab.
    fn of(event: &Event) -> Option<Self> {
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
    }
}

/// Content whose Tab and Shift+Tab, when no part inside takes them, move the focus at once: the
/// next event of the same batch already goes to the newly focused part.
pub fn walk<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    Element::new(Inert {
        content: content.into(),
        on: false,
        keys: None,
        walk: true,
    })
}

/// Tab and Shift+Tab presses that no part took for itself. Prefer [`walk`].
pub fn listen() -> Subscription<Step> {
    event::listen_with(|event, status, _| {
        if status == event::Status::Captured {
            return None;
        }
        Step::of(&event)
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
        walk: false,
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
        walk: false,
    })
}

type Keys<'a, M> = Box<dyn Fn(&Key, keyboard::Modifiers) -> Option<M> + 'a>;

struct Inert<'a, M> {
    content: Element<'a, M>,
    on: bool,
    keys: Option<Keys<'a, M>>,
    walk: bool,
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
        crate::held::watch(event);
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
        if self.walk
            && !shell.is_event_captured()
            && let Some(step) = Step::of(event)
        {
            let mut next: Option<Box<dyn Operation>> = Some(match step {
                Step::Next => Box::new(focusable::focus_next()),
                Step::Previous => Box::new(focusable::focus_previous()),
            });
            while let Some(mut operation) = next {
                self.content.as_widget_mut().operate(
                    &mut tree.children[0],
                    layout,
                    renderer,
                    operation.as_mut(),
                );
                next = match operation.finish() {
                    Outcome::Chain(then) => Some(then),
                    _ => None,
                };
            }
            shell.capture_event();
            shell.request_redraw();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TextInput;
    use crate::testing::{Ui, named, typed};
    use iced::widget::column;

    #[derive(Debug, Clone, PartialEq)]
    enum Msg {
        Host(String),
        User(String),
    }

    fn fields<'a>() -> Element<'a, Msg> {
        column![
            TextInput::new("").id("host").on_input(Msg::Host),
            TextInput::new("").id("user").on_input(Msg::User),
        ]
        .into()
    }

    /// `a Tab b` in one slow frame typed "ab" into the first field.
    #[test]
    fn a_key_right_after_tab_goes_to_the_next_field() {
        let mut ui = Ui::new(walk(fields()));
        ui.focus("host");
        let sent = ui.send(&[typed('a'), named(Named::Tab), typed('b')]);
        assert_eq!(sent, [Msg::Host("a".into()), Msg::User("b".into())]);
    }

    #[test]
    fn a_modal_keeps_tab_out_of_what_is_under_it() {
        let mut ui = Ui::new(walk(column![
            inert(TextInput::new("").on_input(Msg::Host), true),
            TextInput::new("").on_input(Msg::User),
        ]));
        let sent = ui.send(&[named(Named::Tab), typed('b')]);
        assert_eq!(sent, [Msg::User("b".into())]);
    }
}
