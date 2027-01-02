//! A window's worth of widgets without a window, for tests here and in the apps (the `testing`
//! feature): lay an element out, run operations on it, and hand it events in batches the way the
//! runtime does.

use iced::advanced::renderer::{Headless as _, Renderer as _};
use iced::advanced::widget::operation::{Operation, Outcome};
use iced::advanced::widget::{self, Tree};
use iced::advanced::{Layout, Shell, clipboard, input_method, layout};
use iced::keyboard::key::{Code, NativeCode, Physical};
use iced::keyboard::{self, Key, Location, Modifiers};
use iced::{Color, Element, Event, Pixels, Point, Rectangle, Size, mouse, touch, window};

use crate::draw::Renderer;

/// A clipboard holding a text.
struct Holds(Option<String>);

impl clipboard::Clipboard for Holds {
    fn read(&self, _: clipboard::Kind) -> Option<String> {
        self.0.clone()
    }

    fn write(&mut self, _: clipboard::Kind, contents: String) {
        self.0 = Some(contents);
    }
}

/// Puts the mouse's button or a finger down on `before` and lets go on `after`, all over a window of
/// `size`. For each part that says something, at up to [`SPOTS`] spots spread over it: what a press says
/// on `before` alone, and what is said when `after` comes up between the press and the release.
pub fn held<'a, M: std::fmt::Debug + 'a>(
    size: Size,
    before: impl Fn() -> Element<'a, M>,
    after: impl Fn() -> Element<'a, M>,
) -> Vec<(Vec<M>, Vec<M>)> {
    let left = mouse::Button::Left;
    let events = |finger_: bool, p: Point| {
        if finger_ {
            (finger(0, 'd', p), finger(0, 'u', p))
        } else {
            (
                Event::Mouse(mouse::Event::ButtonPressed(left)),
                Event::Mouse(mouse::Event::ButtonReleased(left)),
            )
        }
    };
    // fine enough for the smallest buttons, and not tens of thousands of spots on a large dialog
    let step = |length: f32, least: f32| (length / 60.).max(least) as usize;
    let mut alone = Ui::sized(before(), size);
    // the spots of each part: a part is what it says when it is pressed and when it is let go
    let mut parts = std::collections::BTreeMap::<_, Vec<Point>>::new();
    for y in (0..size.height as u16).step_by(step(size.height, 6.)) {
        for x in (0..size.width as u16).step_by(step(size.width, 8.)) {
            let p = Point::new(f32::from(x), f32::from(y));
            let cursor = mouse::Cursor::Available(p);
            for by_finger in [false, true] {
                let (down, up) = events(by_finger, p);
                let said = (alone.send_at(cursor, &[down]), alone.send_at(cursor, &[up]));
                if !(said.0.is_empty() && said.1.is_empty()) {
                    parts.entry((by_finger, format!("{said:?}"))).or_default().push(p);
                }
            }
        }
    }
    let mut said = Vec::new();
    for ((by_finger, _), spots) in parts {
        for p in spots.iter().step_by(spots.len().div_ceil(SPOTS)) {
            let cursor = mouse::Cursor::Available(*p);
            let (down, up) = events(by_finger, *p);
            let was = Ui::sized(before(), size).send_at(cursor, &[down.clone(), up.clone()]);
            let mut ui = Ui::sized(before(), size);
            ui.send_at(cursor, &[down]);
            ui.view(after());
            said.push((was, ui.send_at(cursor, &[up])));
        }
    }
    said
}

/// How many spots of one part [`held`] presses.
const SPOTS: usize = 8;

/// [`held`], for lists that change by themselves: what `counts` says matters is never said for another
/// part than the one that was pressed. See [`crate::by_id`].
pub fn press_stays<'a, M: std::fmt::Debug + 'a>(
    before: impl Fn() -> Element<'a, M>,
    after: impl Fn() -> Element<'a, M>,
    counts: impl Fn(&M) -> bool,
) {
    let said =
        |m: Vec<M>| -> Vec<String> { m.iter().filter(|m| counts(m)).map(|m| format!("{m:?}")).collect() };
    let mut pressed = 0;
    for (was, got) in held(SIZE, before, after) {
        let (was, got) = (said(was), said(got));
        if was.is_empty() {
            continue;
        }
        pressed += 1;
        assert!(got.is_empty() || got == was, "pressed {was:?}, answered {got:?}");
    }
    assert!(pressed > 0, "there was nothing to press");
}

/// How large the window is, unless it is [`Ui::sized`].
pub const SIZE: Size = Size::new(400., 200.);

pub struct Ui<'a, M> {
    root: Element<'a, M>,
    pub tree: Tree,
    node: layout::Node,
    size: Size,
    renderer: Renderer,
    clipboard: Holds,
    /// Where the input method was last asked to put its window.
    pub ime: Option<Rectangle>,
    /// Whether a widget kept the last event to itself.
    pub captured: bool,
}

impl<'a, M: 'a> Ui<'a, M> {
    pub fn new(root: impl Into<Element<'a, M>>) -> Self {
        Self::sized(root, SIZE)
    }

    pub fn sized(root: impl Into<Element<'a, M>>, size: Size) -> Self {
        let mut root = root.into();
        let renderer =
            iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(crate::fonts::MONO, Pixels(16.)));
        let mut tree = Tree::new(&root);
        let node = root
            .as_widget_mut()
            .layout(&mut tree, &renderer, &layout::Limits::new(Size::ZERO, size));
        Self {
            root,
            tree,
            node,
            size,
            renderer,
            clipboard: Holds(None),
            ime: None,
            captured: false,
        }
    }

    /// The room the element took.
    pub fn taken(&self) -> Size {
        self.node.size()
    }

    pub fn copied(&mut self, text: &str) {
        self.clipboard = Holds(Some(text.into()));
    }

    /// The app's next `view`: the new element takes over the state of the old one.
    pub fn view(&mut self, root: impl Into<Element<'a, M>>) {
        self.root = root.into();
        self.tree.diff(&self.root);
        self.node = self.root.as_widget_mut().layout(
            &mut self.tree,
            &self.renderer,
            &layout::Limits::new(Size::ZERO, self.size),
        );
    }

    pub fn operate(&mut self, operation: impl Operation + 'static) {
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

    pub fn focus(&mut self, id: &'static str) {
        self.operate(widget::operation::focusable::focus(widget::Id::new(id)));
    }

    /// Events of one batch, with no `view` in between: what they published.
    pub fn send(&mut self, events: &[Event]) -> Vec<M> {
        self.send_at(mouse::Cursor::Unavailable, events)
    }

    /// [`Ui::send`] with the pointer (or the last finger) somewhere.
    pub fn send_at(&mut self, cursor: mouse::Cursor, events: &[Event]) -> Vec<M> {
        let mut messages = vec![];
        for event in events {
            let mut shell = Shell::new(&mut messages);
            self.root.as_widget_mut().update(
                &mut self.tree,
                event,
                Layout::new(&self.node),
                cursor,
                &self.renderer,
                &mut self.clipboard,
                &mut shell,
                &Rectangle::with_size(self.size),
            );
            if let input_method::InputMethod::Enabled { cursor, .. } = shell.input_method() {
                self.ime = Some(*cursor);
            }
            self.captured = shell.is_event_captured();
        }
        messages
    }

    /// What the finger `id` does, one step after the other: `d`own, `m`ove, `u`p or `l`ost, and where.
    pub fn touches(&mut self, id: u64, steps: &[(char, f32, f32)]) -> Vec<M> {
        let mut out = vec![];
        for (kind, x, y) in steps {
            let p = Point::new(*x, *y);
            out.extend(self.send_at(mouse::Cursor::Available(p), &[finger(id, *kind, p)]));
        }
        out
    }

    /// The window as it is drawn, on black: four bytes a pixel, row after row.
    pub fn draw(&mut self) -> Vec<u8> {
        let window = Rectangle::with_size(self.size);
        self.renderer.reset(window);
        self.root.as_widget().draw(
            &self.tree,
            &mut self.renderer,
            &iced::Theme::Dark,
            &crate::draw::style(),
            Layout::new(&self.node),
            mouse::Cursor::Unavailable,
            &window,
        );
        let size = Size::new(self.size.width as u32, self.size.height as u32);
        self.renderer.screenshot(size, 1., Color::BLACK)
    }

    /// Events for what the widgets show over the others (an open list).
    pub fn send_overlay(&mut self, events: &[Event]) -> Vec<M> {
        self.send_overlay_at(mouse::Cursor::Unavailable, events)
    }

    pub fn send_overlay_at(&mut self, cursor: mouse::Cursor, events: &[Event]) -> Vec<M> {
        let mut messages = vec![];
        let mut overlay = self
            .root
            .as_widget_mut()
            .overlay(
                &mut self.tree,
                Layout::new(&self.node),
                &self.renderer,
                &Rectangle::with_size(self.size),
                iced::Vector::ZERO,
            )
            .expect("nothing is open");
        let node = overlay.as_overlay_mut().layout(&self.renderer, self.size);
        for event in events {
            overlay.as_overlay_mut().update(
                event,
                Layout::new(&node),
                cursor,
                &self.renderer,
                &mut self.clipboard,
                &mut Shell::new(&mut messages),
            );
        }
        messages
    }
}

/// The finger `id` goes `d`own, `m`oves, comes `u`p or is `l`ost.
pub fn finger(id: u64, kind: char, position: Point) -> Event {
    let id = touch::Finger(id);
    Event::Touch(match kind {
        'd' => touch::Event::FingerPressed { id, position },
        'm' => touch::Event::FingerMoved { id, position },
        'u' => touch::Event::FingerLifted { id, position },
        'l' => touch::Event::FingerLost { id, position },
        _ => panic!("a finger can't {kind}"),
    })
}

pub fn press(key: Key, text: Option<&str>) -> Event {
    Event::Keyboard(keyboard::Event::KeyPressed {
        physical_key: physical(&key),
        modified_key: key.clone(),
        key,
        location: Location::Standard,
        modifiers: Modifiers::empty(),
        text: text.map(Into::into),
        repeat: false,
    })
}

pub fn release(key: keyboard::key::Named) -> Event {
    Event::Keyboard(up(Key::Named(key)))
}

pub fn up(key: Key) -> keyboard::Event {
    keyboard::Event::KeyReleased {
        physical_key: physical(&key),
        modified_key: key.clone(),
        key,
        location: Location::Standard,
        modifiers: Modifiers::empty(),
    }
}

/// Where `key` would be on a keyboard: one place for each.
fn physical(key: &Key) -> Physical {
    use std::hash::{DefaultHasher, Hash, Hasher};
    if let Key::Named(keyboard::key::Named::Enter) = key {
        return Physical::Code(Code::Enter);
    }
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    Physical::Unidentified(NativeCode::Xkb(h.finish() as u32))
}

pub fn named(key: keyboard::key::Named) -> Event {
    press(Key::Named(key), None)
}

/// A key that types `c`.
pub fn typed(c: char) -> Event {
    let c = c.to_string();
    press(Key::Character(c.as_str().into()), Some(&c))
}

pub fn redraw() -> Event {
    Event::Window(window::Event::RedrawRequested(iced::time::Instant::now()))
}

#[cfg(test)]
pub(crate) use freed::freed_with;

#[cfg(test)]
mod freed {
    use std::alloc::{GlobalAlloc, System};
    use std::cell::Cell;

    /// What the kit's tests allocate with: it sees every buffer as it is freed.
    struct Watch;

    thread_local! {
        static LOOKING_FOR: Cell<Option<&'static str>> = const { Cell::new(None) };
        static FOUND: Cell<usize> = const { Cell::new(0) };
    }

    #[global_allocator]
    static WATCH: Watch = Watch;

    // SAFETY: the system's allocator does the work; `realloc` is the default one, which copies to a
    // new buffer and frees the old one here.
    unsafe impl GlobalAlloc for Watch {
        unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
            // Zeroed, so that `dealloc` never reads memory nobody wrote.
            unsafe { System.alloc_zeroed(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
            if let Some(text) = LOOKING_FOR.get() {
                let freed = unsafe { std::slice::from_raw_parts(ptr, layout.size()) };
                if freed.windows(text.len()).any(|w| w == text.as_bytes()) {
                    FOUND.set(FOUND.get() + 1);
                }
            }
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    /// How many buffers `f` freed with `text` still in them, and what it returned.
    pub(crate) fn freed_with<T>(text: &'static str, f: impl FnOnce() -> T) -> (usize, T) {
        FOUND.set(0);
        LOOKING_FOR.set(Some(text));
        let out = f();
        LOOKING_FOR.set(None);
        (FOUND.get(), out)
    }
}

/// A letter as it is drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct Glyph {
    /// The family it comes from, or `box` for a letter that no font has.
    pub family: String,
    /// Where it starts.
    pub x: f32,
    pub width: f32,
}

/// One line of text, laid out the way every widget and [`crate::draw::line`] do it.
pub fn glyphs(content: &str, font: iced::Font, size: f32) -> Vec<Glyph> {
    use iced::advanced::graphics::text::{Paragraph, font_system};
    use iced::advanced::text::{Alignment, LineHeight, Paragraph as _, Shaping, Text, Wrapping};
    let paragraph = Paragraph::with_text(Text {
        content,
        bounds: Size::INFINITE,
        size: Pixels(size),
        line_height: LineHeight::default(),
        font,
        align_x: Alignment::Left,
        align_y: iced::alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::None,
    });
    let mut system = font_system().write().unwrap();
    let db = system.raw().db();
    paragraph
        .buffer()
        .layout_runs()
        .flat_map(|run| run.glyphs.iter())
        .map(|g| Glyph {
            family: match g.glyph_id {
                0 => "box".into(),
                _ => db.face(g.font_id).unwrap().families[0].0.clone(),
            },
            x: g.x,
            width: g.w,
        })
        .collect()
}

/// The haiiro fonts beside the ones of a full desktop, which have Greek, Cyrillic and Japanese too
/// and which the text engine likes better: a bare test machine gets Unifont under their names.
/// False without the haiiro fonts.
pub fn with_wider_fonts() -> bool {
    use iced::advanced::graphics::text::cosmic_text::fontdb::{Language, Source, Style, Weight};
    use iced::advanced::graphics::text::font_system;
    static ONCE: std::sync::Once = std::sync::Once::new();
    let found = crate::fonts::files();
    let Some(unifont) = found.files.iter().find(|f| f.ends_with("Unifont.otf")) else {
        return false;
    };
    ONCE.call_once(|| {
        let mut system = font_system().write().unwrap();
        let db = system.raw().db_mut();
        let ids = db.load_font_source(Source::File(unifont.clone()));
        let face = db.face(ids[0]).unwrap().clone();
        db.remove_face(ids[0]);
        for name in [
            "Noto Sans",
            "DejaVu Sans",
            "Noto Sans CJK JP",
            "Noto Sans Arabic",
            "Noto Sans Devanagari",
        ] {
            for weight in [Weight::NORMAL, Weight::BOLD] {
                for style in [Style::Normal, Style::Italic] {
                    let mut face = face.clone();
                    face.families = vec![(name.into(), Language::English_UnitedStates)];
                    face.weight = weight;
                    face.style = style;
                    db.push_face_info(face);
                }
            }
        }
    });
    crate::fonts::load();
    true
}
