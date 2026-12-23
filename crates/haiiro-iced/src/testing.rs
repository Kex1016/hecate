//! A window's worth of widgets without a window, for the kit's tests: lay an element out, run
//! operations on it, and hand it events in batches the way the runtime does.

use iced::advanced::widget::operation::{Operation, Outcome};
use iced::advanced::widget::{self, Tree};
use iced::advanced::{Layout, Shell, clipboard, input_method, layout};
use iced::keyboard::key::{NativeCode, Physical};
use iced::keyboard::{self, Key, Location, Modifiers};
use iced::{Element, Event, Pixels, Rectangle, Size, mouse, window};

use crate::draw::Renderer;

const SIZE: Size = Size::new(400., 200.);

pub(crate) struct Ui<'a, M> {
    root: Element<'a, M>,
    pub(crate) tree: Tree,
    node: layout::Node,
    renderer: Renderer,
    /// Where the input method was last asked to put its window.
    pub(crate) ime: Option<Rectangle>,
}

impl<'a, M: 'a> Ui<'a, M> {
    pub(crate) fn new(root: impl Into<Element<'a, M>>) -> Self {
        let mut root = root.into();
        let renderer =
            iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(crate::fonts::MONO, Pixels(16.)));
        let mut tree = Tree::new(&root);
        let node = root
            .as_widget_mut()
            .layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, SIZE));
        Self {
            root,
            tree,
            node,
            renderer,
            ime: None,
        }
    }

    /// The app's next `view`: the new element takes over the state of the old one.
    pub(crate) fn view(&mut self, root: impl Into<Element<'a, M>>) {
        self.root = root.into();
        self.tree.diff(&self.root);
        self.node = self.root.as_widget_mut().layout(
            &mut self.tree,
            &self.renderer,
            &layout::Limits::new(Size::ZERO, SIZE),
        );
    }

    pub(crate) fn operate(&mut self, operation: impl Operation + 'static) {
        let mut next: Option<Box<dyn Operation>> = Some(Box::new(operation));
        while let Some(mut operation) = next {
            self.root.as_widget_mut().operate(
                &mut self.tree,
                Layout::new(&self.node),
                &self.renderer,
                operation.as_mut(),
            );
            next = match operation.finish() {
                Outcome::Chain(then) => Some(then),
                _ => None,
            };
        }
    }

    pub(crate) fn focus(&mut self, id: &'static str) {
        self.operate(widget::operation::focusable::focus(widget::Id::new(id)));
    }

    /// Events of one batch, with no `view` in between: what they published.
    pub(crate) fn send(&mut self, events: &[Event]) -> Vec<M> {
        let mut messages = vec![];
        for event in events {
            let mut shell = Shell::new(&mut messages);
            self.root.as_widget_mut().update(
                &mut self.tree,
                event,
                Layout::new(&self.node),
                mouse::Cursor::Unavailable,
                &self.renderer,
                &mut clipboard::Null,
                &mut shell,
                &Rectangle::with_size(SIZE),
            );
            if let input_method::InputMethod::Enabled { cursor, .. } = shell.input_method() {
                self.ime = Some(*cursor);
            }
        }
        messages
    }
}

pub(crate) fn press(key: Key, text: Option<&str>) -> Event {
    Event::Keyboard(keyboard::Event::KeyPressed {
        modified_key: key.clone(),
        key,
        physical_key: Physical::Unidentified(NativeCode::Unidentified),
        location: Location::Standard,
        modifiers: Modifiers::empty(),
        text: text.map(Into::into),
        repeat: false,
    })
}

pub(crate) fn named(key: keyboard::key::Named) -> Event {
    press(Key::Named(key), None)
}

/// A key that types `c`.
pub(crate) fn typed(c: char) -> Event {
    let c = c.to_string();
    press(Key::Character(c.as_str().into()), Some(&c))
}

pub(crate) fn redraw() -> Event {
    Event::Window(window::Event::RedrawRequested(iced::time::Instant::now()))
}
