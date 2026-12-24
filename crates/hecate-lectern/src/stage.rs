//! The widget that draws a [`Viewer`]'s pages and tells it what the pointer and the fingers do.
//!
//! What lies on a page (matches, the marking, highlights, link letters) goes in a layer of its own:
//! within one layer the toolkit draws pictures over boxes.

use std::collections::HashMap;

use haiiro_iced::draw::{self, Renderer};
use haiiro_iced::iced::advanced::image::{FilterMethod, Image, Renderer as _};
use haiiro_iced::iced::advanced::mouse::{Click, click::Kind};
use haiiro_iced::iced::advanced::widget::{Tree, tree};
use haiiro_iced::iced::advanced::{Clipboard, Layout, Renderer as _, Shell, Widget, layout, renderer};
use haiiro_iced::iced::{
    self, Color, Element, Event, Length, Point, Rectangle, Size, Theme, Vector, keyboard, mouse, touch,
    window,
};
use haiiro_iced::tokens::{Ink, alpha, hex, palette};
use haiiro_iced::{access::px, fonts::MONO};

use crate::engine::Rect;
use crate::viewer::{Colour, Hint, Message, Viewer};

/// The dark around the pages.
const AROUND: u32 = 0x0d0c14;
const PAPER: Color = Color::WHITE;
/// How far a wheel's notch goes.
const NOTCH: f32 = 60.;
/// What ctrl and a notch zoom by.
const ZOOM: f32 = 1.1;
/// A finger that moves less than this taps.
const SLOP: f32 = 8.;

/// What the pointer or the fingers did. Points are from the stage's corner.
#[derive(Debug, Clone, PartialEq)]
pub enum Gesture {
    Resized(Size),
    Scrolled { dx: f32, dy: f32 },
    Zoomed { factor: f32, about: Point },
    Pressed { at: Point, count: u8, extend: bool },
    Dragged(Point),
    Released(Point),
    Tapped { at: Point, count: u8 },
}

#[derive(Default)]
struct State {
    modifiers: keyboard::Modifiers,
    click: Option<Click>,
    pressed: bool,
    /// The middle button moves the page along with the pointer.
    pan: Option<Point>,
    fingers: HashMap<touch::Finger, Point>,
    /// Where the only finger went down, while it may still be a tap.
    tap: Option<Point>,
    tapped: Option<Click>,
}

struct Stage<'a> {
    viewer: &'a Viewer,
}

impl Viewer {
    /// The pages, over all the space there is.
    pub fn view(&self) -> Element<'_, Message> {
        Element::new(Stage { viewer: self })
    }

    /// Where a page is on the stage, on whole pixels, so that its picture stays sharp.
    pub(crate) fn on_stage(&self, page: u32) -> Rectangle {
        let place = self.geometry.place(page);
        let d = self.density();
        let whole = |v: f64| ((v * f64::from(d)).round() / f64::from(d)) as f32;
        Rectangle {
            x: whole(f64::from(self.stage.width / 2. - self.x + place.x)),
            y: whole(place.y - self.y),
            width: whole(f64::from(place.width)).max(1. / d),
            height: whole(f64::from(place.height)).max(1. / d),
        }
    }

    /// Where a part of a page is on the stage.
    pub fn rect_on_stage(&self, page: u32, rect: Rect) -> Rectangle {
        let on = self.geometry.on_page(page, rect);
        let at = self.on_stage(page);
        Rectangle {
            x: at.x + on.left,
            y: at.y + on.top,
            width: on.width(),
            height: on.height(),
        }
    }
}

/// A word's width in the haiiro face at 16px.
fn width(words: &str) -> f32 {
    words.chars().count() as f32 * 8.
}

fn click_count(click: &Click) -> u8 {
    match click.kind() {
        Kind::Single => 1,
        Kind::Double => 2,
        Kind::Triple => 3,
    }
}

impl Stage<'_> {
    fn say(&self, shell: &mut Shell<'_, Message>, gesture: Gesture) {
        shell.publish(self.viewer.message(gesture));
        shell.capture_event();
    }

    fn mouse(
        &self,
        state: &mut State,
        event: &mouse::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        shell: &mut Shell<'_, Message>,
    ) {
        let from = Vector::new(bounds.x, bounds.y);
        let over = cursor.position_over(bounds).map(|p| p - from);
        match event {
            mouse::Event::WheelScrolled { delta } => {
                let Some(about) = over else { return };
                let (x, y, notches) = match *delta {
                    mouse::ScrollDelta::Lines { x, y } => (x * NOTCH, y * NOTCH, y),
                    mouse::ScrollDelta::Pixels { x, y } => (x, y, y / NOTCH),
                };
                if state.modifiers.control() {
                    let factor = ZOOM.powf(notches.clamp(-5., 5.));
                    return self.say(shell, Gesture::Zoomed { factor, about });
                }
                let (dx, dy) = if state.modifiers.shift() && x == 0. {
                    (-y, 0.)
                } else {
                    (-x, -y)
                };
                self.say(shell, Gesture::Scrolled { dx, dy });
            }
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let Some(at) = over else { return };
                let click = Click::new(at, mouse::Button::Left, state.click);
                state.click = Some(click);
                state.pressed = true;
                let count = click_count(&click);
                let extend = state.modifiers.shift();
                self.say(shell, Gesture::Pressed { at, count, extend });
            }
            mouse::Event::ButtonPressed(mouse::Button::Middle) => state.pan = over,
            mouse::Event::ButtonReleased(mouse::Button::Middle) => state.pan = None,
            mouse::Event::ButtonReleased(mouse::Button::Left) if state.pressed => {
                state.pressed = false;
                let at = cursor.position().unwrap_or(bounds.position()) - from;
                self.say(shell, Gesture::Released(at));
            }
            mouse::Event::CursorMoved { position } => {
                let at = *position - from;
                if let Some(old) = &mut state.pan {
                    let by = std::mem::replace(old, at) - at;
                    self.say(shell, Gesture::Scrolled { dx: by.x, dy: by.y });
                } else if state.pressed {
                    self.say(shell, Gesture::Dragged(at));
                }
            }
            _ => {}
        }
    }

    fn touch(
        &self,
        state: &mut State,
        event: &touch::Event,
        bounds: Rectangle,
        shell: &mut Shell<'_, Message>,
    ) {
        let from = Vector::new(bounds.x, bounds.y);
        match *event {
            touch::Event::FingerPressed { id, position } if bounds.contains(position) => {
                let at = position - from;
                state.fingers.insert(id, at);
                state.tap = (state.fingers.len() == 1).then_some(at);
                shell.capture_event();
            }
            touch::Event::FingerMoved { id, position } => {
                let at = position - from;
                let Some(old) = state.fingers.get(&id).copied() else {
                    return;
                };
                if let Some(down) = state.tap {
                    if down.distance(at) < SLOP {
                        return;
                    }
                    state.tap = None;
                }
                state.fingers.insert(id, at);
                let other = state.fingers.iter().find(|(i, _)| **i != id).map(|(_, p)| *p);
                let Some(other) = other else {
                    let by = old - at;
                    return self.say(shell, Gesture::Scrolled { dx: by.x, dy: by.y });
                };
                let middle = |p: Point| Point::new((p.x + other.x) / 2., (p.y + other.y) / 2.);
                let by = middle(old) - middle(at);
                self.say(shell, Gesture::Scrolled { dx: by.x, dy: by.y });
                let factor = at.distance(other).max(20.) / old.distance(other).max(20.);
                self.say(
                    shell,
                    Gesture::Zoomed {
                        factor,
                        about: middle(at),
                    },
                );
            }
            touch::Event::FingerLifted { id, .. } => {
                if state.fingers.remove(&id).is_none() {
                    return;
                }
                if let Some(at) = state.tap.take() {
                    let click = Click::new(at, mouse::Button::Left, state.tapped);
                    state.tapped = Some(click);
                    let count = click_count(&click);
                    self.say(shell, Gesture::Tapped { at, count });
                }
            }
            touch::Event::FingerLost { id, .. } => {
                state.fingers.remove(&id);
                state.tap = None;
            }
            _ => {}
        }
    }

    fn page(&self, renderer: &mut Renderer, page: u32, stage: Rectangle) {
        let v = self.viewer;
        let at = v.on_stage(page) + Vector::new(stage.x, stage.y);
        let Some(clip) = at.intersection(&stage) else {
            return;
        };
        let paper = if v.look().dark {
            hex(palette::SURFACE)
        } else {
            PAPER
        };
        draw::rect(renderer, at + Vector::new(6., 6.), alpha(Color::BLACK, 0.45));
        draw::rect(renderer, at, paper);
        if v.broken(page).is_some() {
            return self.words(renderer, at, clip, "this page can't be drawn", hex(palette::LOVE));
        }
        let mut pictures: Vec<_> = v
            .pictures
            .of(page)
            .filter(|p| p.rotation() == v.look().rotation)
            .collect();
        if matches!(renderer, iced::Renderer::Secondary(_)) {
            // the software renderer draws at once, and an enlarged picture a little off its place
            let whole = pictures.iter().rposition(|p| p.part() == [0., 0., 1., 1.]);
            pictures.drain(..whole.unwrap_or(0));
        }
        let blank = pictures.is_empty();
        for picture in pictures {
            let [x, y, w, h] = picture.part();
            let part = Rectangle {
                x: at.x + x * at.width,
                y: at.y + y * at.height,
                width: w * at.width,
                height: h * at.height,
            };
            let image = Image::new(picture.handle.clone()).filter_method(FilterMethod::Linear);
            renderer.draw_image(image, part, clip);
        }
        if blank {
            let name = v
                .label(page)
                .map_or_else(|| (page + 1).to_string(), str::to_owned);
            self.words(renderer, at, clip, &name, hex(palette::MUTED));
        }
    }

    /// A few words at the head of a page that isn't there.
    fn words(&self, renderer: &mut Renderer, at: Rectangle, clip: Rectangle, words: &str, ink: Color) {
        let size = 16.;
        let x = at.x + (at.width - width(words)) / 2.;
        let top = Point::new(x.max(at.x + 4.), at.y + at.height * 0.08);
        draw::line(renderer, words, top, MONO, size, ink, clip);
    }

    /// What lies on a page.
    fn over(&self, renderer: &mut Renderer, page: u32, stage: Rectangle) {
        let v = self.viewer;
        let from = Vector::new(stage.x, stage.y);
        let on = |r: Rect| v.rect_on_stage(page, r) + from;
        let dark = v.look().dark;
        for mark in v.marks().iter().filter(|m| m.page == page) {
            let ink = match (mark.colour, dark) {
                (Colour::Gold, false) => alpha(hex(palette::GOLD), 0.42),
                (Colour::Foam, false) => alpha(hex(0x56949f), 0.36),
                (Colour::Rose, false) => alpha(hex(0xd7827e), 0.4),
                (Colour::Gold, true) => alpha(hex(palette::GOLD), 0.3),
                (Colour::Foam, true) => alpha(hex(palette::FOAM), 0.3),
                (Colour::Rose, true) => alpha(hex(palette::ROSE), 0.3),
            };
            for r in &mark.rects {
                draw::rect(renderer, on(*r), ink);
            }
            if let Some(last) = mark.rects.last().filter(|_| mark.note) {
                let r = on(*last);
                let side = 9.;
                let corner = Point::new(r.x + r.width + 2., r.y - side / 2.);
                draw::rect(
                    renderer,
                    Rectangle::new(corner, Size::new(side, side)),
                    Ink::Iris.color(),
                );
            }
        }
        if v.is_filling() {
            let current = v.field().filter(|(p, _)| *p == page).map(|(_, f)| f.id);
            for field in v.fields_on(page).iter().filter(|f| f.is_open()) {
                let r = on(field.rect);
                if current == Some(field.id) {
                    draw::outline(renderer, draw::expand(r, px(3.)), 2., hex(0xb4637a));
                } else if !field.is_filled() {
                    draw::rect(renderer, r, alpha(hex(0x56949f), 0.14));
                }
            }
        }
        if let Some(find) = v.find() {
            let gold = hex(palette::GOLD);
            let rest = alpha(gold, if dark { 0.3 } else { 0.34 });
            let current = find.at().filter(|h| h.page == page).map(|h| h.index);
            for (i, rects) in find.rects(page).iter().enumerate() {
                for r in rects.iter().map(|r| on(*r)) {
                    if current == Some(i) {
                        draw::rect(renderer, r, alpha(gold, 0.45));
                        draw::outline(renderer, draw::expand(r, px(2.)), 2., hex(0xb0782a));
                    } else {
                        draw::rect(renderer, r, rest);
                    }
                }
            }
        }
        if let (Some(range), Some(text)) = (v.selected_on(page), v.text(page)) {
            let ink = if dark {
                alpha(hex(palette::IRIS), 0.35)
            } else {
                alpha(hex(0x907aa9), 0.42)
            };
            for r in text.rects(range) {
                draw::rect(renderer, on(r), ink);
            }
        } else if let Some(caret) = v.caret().filter(|c| c.page == page)
            && let Some(text) = v.text(page)
        {
            let before = caret.at.checked_sub(1);
            let r = text.rects(caret.at..caret.at + 1).first().map(|r| (r.left, *r));
            let r = r.or_else(|| {
                let r = *text.rects(before?..caret.at).last()?;
                Some((r.right, r))
            });
            if let Some((x, r)) = r {
                let mut line = on(Rect::new(x, r.top, x, r.bottom));
                line.width = line.width.max(px(2.));
                line.height = line.height.max(px(2.));
                draw::rect(renderer, line, hex(0x907aa9));
            }
        }
    }

    /// The box with a link's letters, kept on the stage.
    fn hint(&self, hint: &Hint, stage: Rectangle) -> Rectangle {
        let r = self.viewer.rect_on_stage(hint.page, hint.rect) + Vector::new(stage.x, stage.y);
        let size = Size::new(width(&hint.label) + 6., 18.);
        let keep = |at: f32, from: f32, room: f32| (at - 2.).min(from + room).max(from);
        let corner = Point::new(
            keep(r.x, stage.x, stage.width - size.width),
            keep(r.y, stage.y, stage.height - size.height),
        );
        Rectangle::new(corner, size)
    }

    fn hints(&self, renderer: &mut Renderer, stage: Rectangle) {
        for hint in self.viewer.hints() {
            let place = self.hint(hint, stage);
            draw::rect(renderer, place, hex(palette::GOLD));
            let at = place.position() + Vector::new(3., 0.);
            draw::line(renderer, &hint.label, at, MONO, 16., hex(palette::SURFACE), stage);
        }
    }
}

impl Widget<Message, Theme, iced::Renderer> for Stage<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &iced::Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Window(window::Event::RedrawRequested(_)) if !self.viewer.is_sized(bounds.size()) => {
                shell.publish(self.viewer.message(Gesture::Resized(bounds.size())));
            }
            Event::Window(window::Event::Unfocused) => {
                // a modifier let go of elsewhere is never seen
                state.modifiers = keyboard::Modifiers::empty();
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => state.modifiers = *modifiers,
            Event::Mouse(event) => self.mouse(state, event, bounds, cursor, shell),
            Event::Touch(event) => self.touch(state, event, bounds, shell),
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &iced::Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<State>();
        if state.pan.is_some() {
            return mouse::Interaction::Grabbing;
        }
        let Some(at) = cursor.position_over(bounds) else {
            return mouse::Interaction::None;
        };
        let at = at - Vector::new(bounds.x, bounds.y);
        let leads = self.viewer.link_under(at).is_some() || self.viewer.field_under(at).is_some();
        if !state.pressed && leads {
            return mouse::Interaction::Pointer;
        }
        let on_text = self.viewer.page_under(at, false).is_some_and(|(page, x, y)| {
            let text = self.viewer.text(page);
            text.is_some_and(|t| t.lines().any(|(_, r)| r.contains(x, y)))
        });
        if on_text {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::Idle
        }
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut iced::Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        renderer.with_layer(clip, |renderer| {
            draw::rect(renderer, bounds, hex(AROUND));
            if self.viewer.document().is_none() {
                return;
            }
            let pages = self.viewer.visible();
            for page in &pages {
                self.page(renderer, *page, bounds);
            }
            renderer.with_layer(clip, |renderer| {
                for page in &pages {
                    self.over(renderer, *page, bounds);
                }
                self.hints(renderer, bounds);
            });
        });
    }
}
