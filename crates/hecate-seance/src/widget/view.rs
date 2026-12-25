//! The part in the window: it draws the last frame and says what was typed and pointed at. What that
//! means is the host's to decide, so everything goes to its `update` first.

use haiiro_iced::draw::{self, Renderer};
use haiiro_iced::iced::advanced::image::{FilterMethod, Image, Renderer as _};
use haiiro_iced::iced::advanced::input_method::{self, InputMethod, Purpose};
use haiiro_iced::iced::advanced::mouse::{Click, click};
use haiiro_iced::iced::advanced::renderer::{self, Renderer as _};
use haiiro_iced::iced::advanced::text::{self, Renderer as _};
use haiiro_iced::iced::advanced::widget::{Tree, Widget, tree};
use haiiro_iced::iced::advanced::{Clipboard, Layout, Shell, layout};
use haiiro_iced::iced::keyboard::Modifiers;
use haiiro_iced::iced::mouse::{self, Button, Interaction};
use haiiro_iced::iced::{
    Element, Event, Length, Pixels, Point, Radians, Rectangle, Size as Area, Theme, alignment, keyboard,
    window,
};
use haiiro_iced::swipe::{Swipe, Swiped};
use haiiro_iced::tokens::{hex, palette};
use haiiro_iced::{access, fonts};

use super::frame::{Cursor, CursorShape, Frame, Grid, Picture, PictureLayer, Size, Zoom};
use super::keys::KeyPress;
use super::marks::CommandState;
use super::painter::Unsent;
use super::pictures;
use super::term::Term;
use crate::vt::mouse::Shape;

/// Rows a notch of the wheel is.
const NOTCH: f32 = 3.;

/// What was done to the terminal, for the host.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// A key went down, repeats or came up. For the program: [`Term::key`].
    Key(KeyPress),
    /// The input method made this. For the program: [`Term::text`].
    Text(String),
    Mouse(Mouse),
}

/// What the pointer or a finger did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mouse {
    pub act: MouseAct,
    pub spot: Spot,
    pub mods: Modifiers,
    /// The button that is held, through a [`MouseAct::Move`].
    pub held: Option<Button>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MouseAct {
    /// `count` is 2 for the second click in a row, then 3.
    Down {
        button: Button,
        count: u8,
    },
    Up {
        button: Button,
    },
    /// It is on another cell. Told while a button is held, while the program asked for it, and always
    /// with [`View::moves`].
    Move,
    /// It left the terminal, for what follows it around.
    Left,
    /// Rows and columns, towards the end when positive: three for a notch of the wheel.
    Wheel {
        rows: i32,
        cols: i32,
    },
}

/// A place on the grid. A drag that leaves the terminal stays on the nearest cell.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spot {
    pub col: u16,
    /// In view.
    pub row: u16,
    /// Pixels from the grid's corner, at the size cells have now.
    pub x: f32,
    pub y: f32,
    /// How many rows above the grid it is (negative) or below it, for a drag that should scroll.
    pub beyond: i32,
}

/// The pointer over the terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Pointer {
    /// As the program asks.
    #[default]
    Asked,
    Fixed(Interaction),
}

/// The widget. Build it with [`view`].
pub struct View<'a, M> {
    term: &'a Term,
    on_input: Box<dyn Fn(Input) -> M + 'a>,
    focused: bool,
    zoom: Zoom,
    scale: f32,
    moves: bool,
    pointer: Pointer,
}

/// The widget over `term`, as large as there is room; `on_input` wraps what it says into the host's
/// message.
pub fn view<'a, M>(term: &'a Term, on_input: impl Fn(Input) -> M + 'a) -> View<'a, M> {
    View {
        term,
        on_input: Box::new(on_input),
        focused: true,
        zoom: Zoom::One,
        scale: 1.,
        moves: false,
        pointer: Pointer::Asked,
    }
}

impl<M> View<'_, M> {
    /// Whether keys go to the terminal. Set it to `false` while a question or a find box has them. When
    /// the window itself loses the keys the widget knows it.
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// The size of the text.
    pub fn zoom(mut self, zoom: Zoom) -> Self {
        self.zoom = zoom;
        self
    }

    /// The scale of the screen (`window::scale_factor` says it), so that the text is sharp on one that is
    /// no whole number. The size of the text from the accessibility settings comes on top by itself.
    pub fn scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    /// Say where the pointer goes even with no button held.
    pub fn moves(mut self, moves: bool) -> Self {
        self.moves = moves;
        self
    }

    pub fn pointer(mut self, pointer: Pointer) -> Self {
        self.pointer = pointer;
        self
    }

    fn grid(&self, bounds: Rectangle) -> Grid {
        Grid::at(bounds.position(), self.zoom)
    }

    fn spot(&self, bounds: Rectangle, point: Point) -> Spot {
        let grid = self.grid(bounds);
        let size = Size::fits(bounds.size(), self.zoom);
        let (col, row) = grid.cell_at(point, size);
        let (x, y) = (point.x - grid.origin.x, point.y - grid.origin.y);
        let (width, height) = (
            f32::from(size.cols) * grid.cell.width,
            f32::from(size.rows) * grid.cell.height,
        );
        let beyond = if y < 0. {
            (y / grid.cell.height).floor() as i32
        } else if y >= height {
            ((y - height) / grid.cell.height).floor() as i32 + 1
        } else {
            0
        };
        Spot {
            col,
            row,
            x: x.clamp(0., width - 1.),
            y: y.clamp(0., height - 1.),
            beyond,
        }
    }

    /// The size a pixel of a cell has on the screen, and how it gets there.
    fn sampling(&self) -> (u16, FilterMethod) {
        let scale = (self.scale * access::scale()).clamp(0.5, 4.);
        if (scale - scale.round()).abs() < 0.01 {
            (1, FilterMethod::Nearest)
        } else {
            (scale.ceil() as u16, FilterMethod::Linear)
        }
    }
}

struct State {
    window: bool,
    mods: Modifiers,
    held: Option<Button>,
    click: Option<Click>,
    at: Option<(u16, u16)>,
    wheel: (f32, f32),
    swipe: Swipe,
    /// What the input method has so far.
    preedit: Option<Unsent>,
}

impl<M> Widget<M, Theme, Renderer> for View<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            window: true,
            mods: Modifiers::empty(),
            held: None,
            click: None,
            at: None,
            wheel: (0., 0.),
            swipe: Swipe::default(),
            preedit: None,
        })
    }

    fn size(&self) -> Area<Length> {
        Area::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let area = limits.max();
        self.term.resize(Size::fits(area, self.zoom));
        layout::Node::new(area)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        _: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        let cell = self.grid(bounds).cell;
        if let Some(finger) = state.swipe.on(event, cursor.is_over(bounds), cell) {
            let mut say = |act, at| {
                shell.publish((self.on_input)(Input::Mouse(Mouse {
                    act,
                    spot: self.spot(bounds, at),
                    mods: state.mods,
                    held: None,
                })));
            };
            match finger {
                Swiped::Tap { at, count } => {
                    let button = Button::Left;
                    say(MouseAct::Down { button, count }, at);
                    say(MouseAct::Up { button }, at);
                }
                Swiped::By { rows, cols } => {
                    let at = cursor.position().unwrap_or(bounds.center());
                    say(MouseAct::Wheel { rows, cols }, at);
                }
                Swiped::Held => {}
            }
            shell.capture_event();
            return;
        }
        match event {
            Event::Window(window::Event::RedrawRequested(_)) => {
                self.term.focus(self.focused && state.window);
                self.term.density(self.sampling().0);
                let frame = self.term.frame();
                self.term.drawn(&frame);
                if !self.focused {
                    state.preedit = None;
                } else if state.window
                    && let Some(cursor) = &frame.cursor
                {
                    let at = self.cursor_cells(bounds, cursor);
                    shell.request_input_method(&InputMethod::<&str>::Enabled {
                        cursor: access::in_window(at),
                        purpose: if frame.secret {
                            Purpose::Secure
                        } else {
                            Purpose::Terminal
                        },
                        // it is drawn on the grid
                        preedit: None,
                    });
                }
            }
            Event::Window(window::Event::Focused) => {
                state.window = true;
                shell.request_redraw();
            }
            Event::Window(window::Event::Unfocused) => {
                state.window = false;
                state.held = None;
                state.preedit = None;
                shell.request_redraw();
            }
            Event::Keyboard(event) => {
                if let keyboard::Event::ModifiersChanged(mods) = event {
                    state.mods = *mods;
                }
                if self.focused
                    && let Some(key) = KeyPress::from_iced(event)
                {
                    shell.publish((self.on_input)(Input::Key(key)));
                    shell.capture_event();
                }
            }
            Event::InputMethod(event) if self.focused => {
                match event {
                    input_method::Event::Preedit(text, part) => {
                        let text = super::plain(text, 200);
                        state.preedit = (!text.is_empty()).then(|| {
                            let factor = self.zoom.times() * self.sampling().0;
                            Unsent::new(&text, part.as_ref(), palette::TEXT, factor)
                        });
                    }
                    input_method::Event::Commit(text) => {
                        state.preedit = None;
                        shell.publish((self.on_input)(Input::Text(text.clone())));
                    }
                    input_method::Event::Opened | input_method::Event::Closed => state.preedit = None,
                }
                shell.request_redraw();
                shell.capture_event();
            }
            Event::Mouse(event) => self.pointed(state, event, bounds, cursor, shell),
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &Renderer,
    ) -> Interaction {
        if !cursor.is_over(layout.bounds()) {
            return Interaction::default();
        }
        match self.pointer {
            Pointer::Fixed(pointer) => pointer,
            Pointer::Asked => pointer(self.term.frame().pointer),
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        // the host can have moved it up behind what is above it
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let frame = self.term.frame();
        renderer.with_layer(clip, |r| self.paint(r, &frame, state, bounds, clip));
    }
}

impl<M> View<'_, M> {
    fn pointed(
        &self,
        state: &mut State,
        event: &mouse::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        shell: &mut Shell<'_, M>,
    ) {
        let mut say = |state: &State, act, at| {
            shell.publish((self.on_input)(Input::Mouse(Mouse {
                act,
                spot: self.spot(bounds, at),
                mods: state.mods,
                held: state.held,
            })));
        };
        match event {
            mouse::Event::ButtonPressed(button) => {
                let Some(at) = cursor.position_over(bounds) else {
                    return;
                };
                let click = Click::new(at, *button, state.click);
                state.click = Some(click);
                let count = match click.kind() {
                    click::Kind::Single => 1,
                    click::Kind::Double => 2,
                    click::Kind::Triple => 3,
                };
                state.held = Some(*button);
                let spot = self.spot(bounds, at);
                state.at = Some((spot.col, spot.row));
                say(
                    state,
                    MouseAct::Down {
                        button: *button,
                        count,
                    },
                    at,
                );
                shell.capture_event();
            }
            mouse::Event::ButtonReleased(button) => {
                // only what went down here comes up here
                if state.held == Some(*button) {
                    state.held = None;
                    let at = cursor.land().position().unwrap_or(bounds.center());
                    say(state, MouseAct::Up { button: *button }, at);
                    shell.capture_event();
                }
            }
            mouse::Event::CursorMoved { position } => {
                let over = cursor.is_over(bounds);
                if state.held.is_none() && !over {
                    if state.at.take().is_some() && self.moves {
                        say(state, MouseAct::Left, *position);
                    }
                    return;
                }
                let spot = self.spot(bounds, *position);
                if state.at.replace((spot.col, spot.row)) == Some((spot.col, spot.row)) && spot.beyond == 0 {
                    return;
                }
                if state.held.is_some() || self.moves || self.term.frame().motion {
                    say(state, MouseAct::Move, *position);
                }
            }
            mouse::Event::CursorLeft => {
                if state.held.is_none() && state.at.take().is_some() && self.moves {
                    say(state, MouseAct::Left, bounds.center());
                }
            }
            mouse::Event::WheelScrolled { delta } => {
                let Some(at) = cursor.position_over(bounds) else {
                    return;
                };
                let cell = self.grid(bounds).cell;
                let (x, y) = match delta {
                    mouse::ScrollDelta::Lines { x, y } => (-x * NOTCH, -y * NOTCH),
                    mouse::ScrollDelta::Pixels { x, y } => (-x / cell.width, -y / cell.height),
                };
                // a touchpad moves by less than a row at a time
                state.wheel = (state.wheel.0 + x, state.wheel.1 + y);
                let (cols, rows) = (state.wheel.0.trunc(), state.wheel.1.trunc());
                state.wheel = (state.wheel.0 - cols, state.wheel.1 - rows);
                if cols != 0. || rows != 0. {
                    let (rows, cols) = (rows as i32, cols as i32);
                    say(state, MouseAct::Wheel { rows, cols }, at);
                }
                shell.capture_event();
            }
            mouse::Event::CursorEntered => {}
        }
    }

    fn cursor_cells(&self, bounds: Rectangle, cursor: &Cursor) -> Rectangle {
        self.grid(bounds)
            .cells(cursor.row, cursor.col..cursor.col + 1 + u16::from(cursor.wide))
    }

    fn paint(&self, r: &mut Renderer, frame: &Frame, state: &State, bounds: Rectangle, clip: Rectangle) {
        let grid = self.grid(bounds);
        let zoom = f32::from(self.zoom.times());
        // A frame of another size is still on its way out while the window is resized. Its cells are
        // drawn where they are now, and what doesn't fit is cut off.
        draw::rect(r, bounds, hex(frame.background));
        let under = |layer| frame.pictures.iter().filter(move |p| p.layer == layer);
        let pictures = |r: &mut Renderer, layer| {
            // Pictures share a layer. A box with words doesn't fit in: a layer has its lines below all of its
            // pictures, and its words above.
            let together = |a: &&Picture, b: &&Picture| a.image.is_some() && b.image.is_some();
            for some in under(layer).collect::<Vec<_>>().chunk_by(together) {
                r.with_layer(clip, |r| {
                    for picture in some {
                        place(r, picture, grid.origin, clip);
                    }
                });
            }
        };
        let backs = |r: &mut Renderer| {
            for (row, line) in (0u16..).zip(&frame.lines) {
                if let Some(back) = line.full {
                    let cells = grid.cells(row, 0..1);
                    let whole = Rectangle {
                        x: bounds.x,
                        width: bounds.width,
                        ..cells
                    };
                    draw::rect(r, whole, hex(back));
                }
                for (from, to, back) in &line.backs {
                    draw::rect(r, grid.cells(row, *from..*to), hex(*back));
                }
            }
        };
        let (_, filter) = self.sampling();
        let inks = |r: &mut Renderer| {
            for (row, line) in (0u16..).zip(&frame.lines) {
                if let Some(ink) = &line.ink {
                    let cells = grid.cells(row, 0..line.looks.len() as u16);
                    picture(r, ink, cells, clip, filter);
                }
            }
        };
        if frame.pictures.is_empty() {
            backs(r);
            inks(r);
        } else {
            pictures(r, PictureLayer::BelowBackground);
            r.with_layer(clip, |r| backs(r));
            pictures(r, PictureLayer::BelowText);
            r.with_layer(clip, |r| inks(r));
            pictures(r, PictureLayer::AboveText);
        }
        r.with_layer(clip, |r| {
            for (row, command) in &frame.marks {
                let cells = grid.cells(*row, 0..1);
                let color = match command {
                    CommandState::Running => palette::GOLD,
                    c if c.failed() => palette::LOVE,
                    CommandState::Ended(_) => palette::FOAM,
                };
                let bar = Rectangle {
                    x: cells.x - 9. * zoom,
                    width: 3. * zoom,
                    ..cells
                };
                draw::rect(r, bar, hex(color));
            }
            let Some(cursor) = &frame.cursor else { return };
            if let Some(unsent) = &state.preedit {
                self.unsent(r, frame, cursor, unsent, bounds, filter);
            } else if !cursor.hidden {
                self.cursor(r, cursor, bounds, filter);
            }
        });
    }

    fn cursor(&self, r: &mut Renderer, cursor: &Cursor, bounds: Rectangle, filter: FilterMethod) {
        let zoom = f32::from(self.zoom.times());
        let at = self.cursor_cells(bounds, cursor);
        let color = hex(cursor.color);
        let thick = 2. * zoom;
        match cursor.shape {
            CursorShape::Block => {
                draw::rect(r, at, color);
                if let Some(letter) = &cursor.letter {
                    picture(r, letter, at, bounds, filter);
                }
            }
            CursorShape::Bar => draw::rect(r, Rectangle { width: thick, ..at }, color),
            CursorShape::Underline => {
                let line = Rectangle {
                    y: at.y + at.height - thick,
                    height: thick,
                    ..at
                };
                draw::rect(r, line, color);
            }
            CursorShape::Hollow => draw::outline(r, at, zoom, color),
        }
    }

    /// What the input method has so far, on the grid where it will go. It isn't the program's yet, so it
    /// is only laid over it.
    fn unsent(
        &self,
        r: &mut Renderer,
        frame: &Frame,
        cursor: &Cursor,
        unsent: &Unsent,
        bounds: Rectangle,
        filter: FilterMethod,
    ) {
        let grid = self.grid(bounds);
        // It moves to the left where the row ends, and where even that is too short the end is seen.
        let room = frame.size.cols;
        let from = cursor.col.min(room.saturating_sub(unsent.cols));
        let mut at = grid.cells(cursor.row, from..from + unsent.cols);
        at.x -= f32::from(unsent.cols.saturating_sub(room)) * grid.cell.width;
        draw::rect(r, at, hex(frame.background));
        if !unsent.part.is_empty() {
            let part = Rectangle {
                x: at.x + f32::from(unsent.part.start) * grid.cell.width,
                width: f32::from(unsent.part.len() as u16) * grid.cell.width,
                ..at
            };
            draw::rect(r, part, hex(palette::HIGHLIGHT_MED));
        }
        if let Some(ink) = &unsent.ink {
            picture(r, ink, at, bounds, filter);
        }
    }
}

fn picture(
    r: &mut Renderer,
    handle: &haiiro_iced::iced::advanced::image::Handle,
    at: Rectangle,
    clip: Rectangle,
    filter_method: FilterMethod,
) {
    let image = Image {
        handle: handle.clone(),
        filter_method,
        rotation: Radians(0.),
        border_radius: 0.0.into(),
        opacity: 1.,
        snap: true,
    };
    r.draw_image(image, at, clip);
}

/// A program's picture, or why there is none.
fn place(r: &mut Renderer, what: &Picture, origin: Point, clip: Rectangle) {
    let moved = |at: Rectangle| Rectangle {
        x: origin.x + at.x,
        y: origin.y + at.y,
        ..at
    };
    let bounds = moved(what.bounds);
    let Some(seen) = bounds.intersection(&clip) else {
        return;
    };
    if let Some(shown) = &what.image {
        picture(r, &shown.handle, moved(shown.whole), seen, FilterMethod::Linear);
        return;
    }
    // How far it reaches is the program's word, and a line is made dash by dash: only what is seen of it, and one
    // dash and gap more, so that the lines outside stay there.
    if let Some(near) = bounds.intersection(&clip.expand(8.)) {
        draw::dashed(r, near, 1., 4., hex(palette::MUTED));
    }
    let (width, height) = what.size;
    let why = format!(
        "not drawn: {} × {} is over the limit of {} a side",
        thousands(width),
        thousands(height),
        thousands(pictures::MOST)
    );
    let inside = Rectangle {
        x: bounds.x + 8.,
        width: (bounds.width - 16.).max(0.),
        ..bounds
    };
    // the words are in the middle, which can be so far away that a renderer can't count to it
    let middle = inside.center();
    let words_at = Rectangle::new(
        Point::new(middle.x - 400., middle.y - 100.),
        Area::new(800., 200.),
    );
    if inside.width >= 60. && words_at.intersects(&clip) {
        words(r, &why, inside, 12., palette::SUBTLE, true);
    }
}

fn thousands(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn words(r: &mut Renderer, content: &str, at: Rectangle, size: f32, ink: u32, centered: bool) {
    let position = if centered { at.center() } else { at.position() };
    r.fill_text(
        text::Text {
            content: content.to_owned(),
            bounds: if centered {
                at.size()
            } else {
                Area::new(f32::INFINITY, at.height)
            },
            size: Pixels(size),
            line_height: text::LineHeight::Absolute(Pixels(size.max(16.))),
            font: fonts::MONO,
            align_x: if centered {
                text::Alignment::Center
            } else {
                text::Alignment::Left
            },
            align_y: if centered {
                alignment::Vertical::Center
            } else {
                alignment::Vertical::Top
            },
            shaping: text::Shaping::Advanced,
            wrapping: if centered {
                text::Wrapping::Word
            } else {
                text::Wrapping::None
            },
        },
        position,
        hex(ink),
        at,
    );
}

fn pointer(shape: Shape) -> Interaction {
    use Interaction as I;
    match shape {
        Shape::Default => I::Idle,
        Shape::ContextMenu => I::ContextMenu,
        Shape::Help => I::Help,
        Shape::Pointer => I::Pointer,
        Shape::Progress => I::Progress,
        Shape::Wait => I::Wait,
        Shape::Cell => I::Cell,
        Shape::Crosshair => I::Crosshair,
        Shape::Alias => I::Alias,
        Shape::Copy => I::Copy,
        Shape::Move => I::Move,
        Shape::NoDrop => I::NoDrop,
        Shape::NotAllowed => I::NotAllowed,
        Shape::Grab => I::Grab,
        Shape::Grabbing => I::Grabbing,
        Shape::AllScroll => I::AllScroll,
        Shape::ColResize => I::ResizingColumn,
        Shape::RowResize => I::ResizingRow,
        Shape::NResize | Shape::SResize | Shape::NsResize => I::ResizingVertically,
        Shape::EResize | Shape::WResize | Shape::EwResize => I::ResizingHorizontally,
        Shape::NeResize | Shape::SwResize | Shape::NeswResize => I::ResizingDiagonallyUp,
        Shape::NwResize | Shape::SeResize | Shape::NwseResize => I::ResizingDiagonallyDown,
        Shape::ZoomIn => I::ZoomIn,
        Shape::ZoomOut => I::ZoomOut,
        _ => I::Text,
    }
}

impl<'a, M: 'a> From<View<'a, M>> for Element<'a, M, Theme, Renderer> {
    fn from(view: View<'a, M>) -> Self {
        Element::new(view)
    }
}
