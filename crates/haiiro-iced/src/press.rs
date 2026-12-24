//! [`Press`]: the one interactive wrapper every clickable part is built on.
//!
//! It is a tab stop (iced's `focus_next`/`focus_previous` reach it), it takes a click, a tap, Enter or
//! Space, it tracks hover and press for the paint, and it draws the 2px foam outline 2px out
//! when the keyboard put the focus there, as CSS `:focus-visible` does. The outline takes no
//! room. Text inside without a colour of its own takes the colour [`Press::fg`] picks for the
//! state, which is how a flat button turns from subtle to text on hover.

use std::fmt::{Debug, Write as _};
use std::hash::{DefaultHasher, Hash, Hasher};

use iced::advanced::layout;
use iced::advanced::renderer;
use iced::advanced::widget::{self, Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Layout, Shell};
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::{Color, Element, Event, Length, Padding, Rectangle, Size, mouse, window};

use crate::draw::{self, Renderer};
use crate::pointer::{self, Act, By, Taps};
use crate::tokens::{DISABLED, alpha};

/// What a pressable part looks like right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// The pointer is over it.
    pub hovered: bool,
    /// A button or a finger is held down on it.
    pub pressed: bool,
    /// It has the keyboard focus and the keyboard put it there (the outline shows).
    pub focused: bool,
    /// It takes no input.
    pub disabled: bool,
}

/// Where the focus outline goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ring {
    /// 2px wide, 2px outside the bounds (buttons, chips, fields).
    #[default]
    Outside,
    /// 2px wide, inside the bounds (list rows in a listbox, step cells).
    Inside,
    /// None: the part draws its own.
    None,
}

type Paint<'a> = Box<dyn Fn(&mut Renderer, Rectangle, Status) + 'a>;
type Fg<'a> = Box<dyn Fn(Status) -> Color + 'a>;
type Keys<'a, M> = Box<dyn Fn(&Key, Modifiers) -> Option<M> + 'a>;

/// A pressable, focusable box around some content. See the module docs.
pub struct Press<'a, M> {
    content: Element<'a, M>,
    on_press: Option<M>,
    on_double: Option<M>,
    id: Option<widget::Id>,
    width: Length,
    height: Length,
    padding: Padding,
    paint: Option<Paint<'a>>,
    fg: Option<Fg<'a>>,
    keys: Option<Keys<'a, M>>,
    ring: Ring,
    forced_focus: bool,
    disabled: bool,
    focusable: bool,
    /// A card: what it is, and the mouse presses it at once.
    card: Option<u64>,
}

/// A [`Press`] around `content`.
pub fn press<'a, M>(content: impl Into<Element<'a, M>>) -> Press<'a, M> {
    Press {
        content: content.into(),
        on_press: None,
        on_double: None,
        id: None,
        width: Length::Shrink,
        height: Length::Shrink,
        padding: Padding::ZERO,
        paint: None,
        fg: None,
        keys: None,
        ring: Ring::Outside,
        forced_focus: false,
        disabled: false,
        focusable: true,
        card: None,
    }
}

/// A [`Press`] around something that is not a button (a card, a picture in a grid): as large as it
/// asks to be, and Tab goes past it. The mouse presses it at once. A finger does when it is lifted,
/// so a swipe that starts on it only scrolls (the toolkit's `mouse_area` answers when it is put
/// down), and only if the same `id` is still there: lists change while a finger is down.
pub fn card<'a, M: Message>(id: impl Hash, content: impl Into<Element<'a, M>>) -> Press<'a, M> {
    let content = content.into();
    let Size { width, height } = content.as_widget().size();
    let mut card = press(content).width(width).height(height).focusable(false);
    card.card = Some(hash(id));
    card
}

/// What a [`Press`] or a slider can send: any message that can be cloned and printed.
///
/// Printed, because a part that is held down keeps [what it said](said) and answers only if it still
/// says the same. The toolkit gives a part's state to whatever is at its place in the next frame, so
/// in a list that changes by itself a held "allow" would answer for the next line.
/// A `Debug` written by hand must tell apart what two lines of a list send.
pub trait Message: Clone + Debug {}

impl<M: Clone + Debug> Message for M {}

/// What `message` says, to compare. Nothing of its words is kept.
pub(crate) fn said(message: &impl Debug) -> u64 {
    struct Hashed(DefaultHasher);
    impl std::fmt::Write for Hashed {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.0.write(s.as_bytes());
            Ok(())
        }
    }
    let mut h = Hashed(DefaultHasher::new());
    let _ = write!(h, "{message:?}");
    h.0.finish()
}

pub(crate) fn hash(id: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}

impl<'a, M: Message> Press<'a, M> {
    /// The message a click, a tap, Enter or Space sends. Without one the part is inert but still drawn.
    pub fn on_press(mut self, message: M) -> Self {
        self.on_press = Some(message);
        self
    }

    /// [`Press::on_press`] when there is a message.
    pub fn on_press_maybe(mut self, message: Option<M>) -> Self {
        self.on_press = message;
        self
    }

    /// Also sent when the press is the second soon after one in the same place.
    pub fn on_double(mut self, message: M) -> Self {
        self.on_double = Some(message);
        self
    }

    /// An id, so `iced::widget::operation::focus(id)` can put the focus here.
    pub fn id(mut self, id: impl Into<widget::Id>) -> Self {
        self.id = Some(id.into());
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

    /// Space between the box and the content.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Draws the box (background, borders) under the content, for the state.
    pub fn paint(mut self, paint: impl Fn(&mut Renderer, Rectangle, Status) + 'a) -> Self {
        self.paint = Some(Box::new(paint));
        self
    }

    /// The colour for content that has none of its own, for the state.
    pub fn fg(mut self, fg: impl Fn(Status) -> Color + 'a) -> Self {
        self.fg = Some(Box::new(fg));
        self
    }

    /// Other keys while focused (arrows on a segmented choice, a slider, a spinner).
    pub fn keys(mut self, keys: impl Fn(&Key, Modifiers) -> Option<M> + 'a) -> Self {
        self.keys = Some(Box::new(keys));
        self
    }

    /// Where the focus outline goes.
    pub fn ring(mut self, ring: Ring) -> Self {
        self.ring = ring;
        self
    }

    /// Draws the focus outline whatever the focus (galleries and screenshots).
    pub fn show_focus(mut self, show: bool) -> Self {
        self.forced_focus = show;
        self
    }

    /// Takes no input and draws at 55%.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Whether Tab stops here (true by default).
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }
}

impl<M: Message> Press<'_, M> {
    fn double(&self, state: &mut State, by: By, cursor: mouse::Cursor, shell: &mut Shell<'_, M>) {
        if let Some(double) = &self.on_double
            && let Some(at) = cursor.position()
            && state.taps.count(by, at) == 2
        {
            shell.publish(double.clone());
        }
    }
}

/// The focus a [`Press`] keeps between frames.
#[derive(Debug, Default, Clone, Copy)]
pub struct State {
    focused: bool,
    pressed: Option<By>,
    /// What it said when it was pressed.
    said: u64,
    hovered: bool,
    taps: Taps,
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
    }
}

impl<'a, M: Message> Widget<M, iced::Theme, Renderer> for Press<'a, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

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
        layout::padded(limits, self.width, self.height, self.padding, |limits| {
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
        if self.focusable && !self.disabled {
            let state = tree.state.downcast_mut::<State>();
            operation.focusable(self.id.as_ref(), layout.bounds(), state);
        }
        operation.container(self.id.as_ref(), layout.bounds());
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
        crate::held::watch(event);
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
        let state = tree.state.downcast_mut::<State>();
        let act = pointer::act(event);
        if let Some(Act::Lost(by)) = act
            && state.pressed == Some(by)
        {
            state.pressed = None;
            shell.request_redraw();
        }
        if shell.is_event_captured() || self.disabled {
            return;
        }
        let bounds = layout.bounds();
        match act {
            Some(Act::Down(by)) => {
                let over = cursor.is_over(bounds);
                // a click moves the focus without showing the outline; a click elsewhere
                // takes it away
                if state.focused {
                    state.focused = false;
                    shell.request_redraw();
                }
                if state.pressed == Some(by) {
                    // its release never came
                    state.pressed = None;
                }
                if over && let Some(message) = &self.on_press {
                    if self.card.is_some() && by == By::Mouse {
                        shell.publish(message.clone());
                        self.double(state, by, cursor, shell);
                    } else {
                        state.pressed = Some(by);
                        state.said = hash((self.card, said(message)));
                        shell.request_redraw();
                    }
                    shell.capture_event();
                }
                return;
            }
            Some(Act::Up(by)) => {
                if state.pressed == Some(by) {
                    state.pressed = None;
                    shell.request_redraw();
                    if cursor.is_over(bounds)
                        && let Some(message) = &self.on_press
                        && state.said == hash((self.card, said(message)))
                    {
                        shell.publish(message.clone());
                        self.double(state, by, cursor, shell);
                        shell.capture_event();
                    }
                }
                return;
            }
            _ => {}
        }
        match event {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modifiers,
                physical_key,
                repeat,
                ..
            }) if state.focused => match key {
                Key::Named(Named::Enter | Named::Space) if self.on_press.is_some() => {
                    if let Some(message) = &self.on_press
                        && crate::held::fresh(physical_key, *repeat)
                    {
                        shell.publish(message.clone());
                    }
                    shell.capture_event();
                }
                _ => {
                    if let Some(message) = self.keys.as_ref().and_then(|k| k(key, *modifiers)) {
                        shell.publish(message);
                        shell.capture_event();
                    }
                }
            },
            Event::Window(window::Event::RedrawRequested(_)) => {
                state.hovered = pointer::hovers(cursor, bounds, state.pressed.is_some());
            }
            _ => {
                let hovered = pointer::hovers(cursor, bounds, state.pressed.is_some());
                if hovered != state.hovered {
                    shell.request_redraw();
                }
            }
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
        let inside = || {
            self.content.as_widget().mouse_interaction(
                &tree.children[0],
                layout.children().next().unwrap(),
                cursor,
                viewport,
                renderer,
            )
        };
        if self.disabled || self.on_press.is_none() || !cursor.is_over(layout.bounds()) {
            return inside();
        }
        // a card can have a field or a slider in it
        match self.card.map(|_| inside()) {
            None | Some(mouse::Interaction::None | mouse::Interaction::Idle) => mouse::Interaction::Pointer,
            Some(its) => its,
        }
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
        let state = tree.state.downcast_ref::<State>();
        let status = Status {
            hovered: !self.disabled && pointer::hovers(cursor, bounds, state.pressed.is_some()),
            pressed: !self.disabled && state.pressed.is_some(),
            focused: !self.disabled && (state.focused || self.forced_focus),
            disabled: self.disabled,
        };
        if let Some(paint) = &self.paint {
            paint(renderer, bounds, status);
        }
        let mut text_color = self.fg.as_ref().map(|f| f(status)).unwrap_or(style.text_color);
        if self.disabled {
            text_color = alpha(text_color, DISABLED);
        }
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            &renderer::Style { text_color },
            layout.children().next().unwrap(),
            cursor,
            viewport,
        );
        if status.focused {
            match self.ring {
                Ring::Outside => draw::focus_ring(renderer, bounds),
                Ring::Inside => draw::outline(renderer, bounds, 2., crate::tokens::Ink::Foam.color()),
                Ring::None => {}
            }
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

impl<'a, M: Message + 'a> From<Press<'a, M>> for Element<'a, M> {
    fn from(p: Press<'a, M>) -> Self {
        Element::new(p)
    }
}
