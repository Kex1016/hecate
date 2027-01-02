//! The pad's on-screen keyboard (portal plan part 10c): CakeTV's twin-stick keyboard, in haiiro.
//!
//! A QWERTY keyboard cut down the middle into two halves of 4 rows × 5 columns. Each stick
//! points **absolutely** at a key of its half ([`index_for_stick`]): no cursor walks across the
//! keys. At rest a stick sits on the home row's middle key, `d` on the left and `k` on the right.
//!
//! - [`Model`] is CakeTV's `SplitKeyboardModel`, ported: the layers, the stick → key map,
//!   one-shot capitals. Pure, no pad and no iced.
//! - [`Keyboard`] is what a panel keeps: the model, whether it is open, and the [`Map`] from pad
//!   buttons to what they do. Raw pad [`Input`] in, [`Key`]s out.
//! - [`apply`] edits a field's value and caret with a [`Key`]; [`view`] draws the keyboard (D0's
//!   PadKeyboard board).
//!
//! **By touch** the same keyboard is drawn with every key a tap ([`touch_view`]): larger keys, and
//! space, delete, enter and close in the middle. Its [`Tap`]s go to [`Keyboard::tap`], which gives
//! the same [`Key`]s.
//!
//! The default map is CakeTV's: LT or LB types the left half's key, RT, RB or A the right half's
//! (triggers on the press edge, so a held trigger types once), B backspace, X space, Y cycles
//! `abc → ABC → #+=`, Menu is Enter (submit and close), View closes without submitting, the D-pad
//! moves the caret. No key repeat, no prediction.
//!
//! **In a terminal** ([`Keyboard::for_terminal`]) there is no field: the keys go to the program. A
//! fourth layer, `ctl`, has esc, tab, ctrl and a letter, and the arrows; Menu sends Enter and leaves
//! the keyboard open.
//!
//! **When it opens.** In pad mode, when one of the panel's text fields takes the focus (A on its
//! row, or a prompt that opens with its field focused): call [`Keyboard::open`]. Close it when the
//! field loses the focus ([`Keyboard::close`]); [`Keyboard::follow`] does both from "is a text
//! field focused now". While it is open, give it **every** pad input instead of the panel's
//! [`super::Pad`]: it uses the sticks, the D-pad and the face buttons.
//!
//! ```ignore
//! use haiiro_iced::pad::{self, keyboard};
//!
//! // Message::Pad(input) while the keyboard is open
//! for key in self.keyboard.input(input) {
//!     match keyboard::apply(&key, &mut self.password, &mut self.caret) {
//!         keyboard::Applied::Edited => {}
//!         keyboard::Applied::Submit => return self.connect(),
//!         keyboard::Applied::Close => self.keyboard.close(),
//!         keyboard::Applied::Nothing => {}
//!     }
//! }
//! // keep the field's drawn caret where the keyboard put it
//! return keyboard::caret_task(PASSWORD_ID, self.caret);
//!
//! // view: the keyboard under the panel, when open
//! column![panel, keyboard::view(&self.keyboard, self.pad.kind())]
//! ```

use iced::widget::{Column, Row, Space, column, container, responsive, row};
use iced::{Alignment, Element, Length, Padding, Point, Rectangle, Size, Task};

use super::glyph::{Glyph, Scale, glyph_ink};
use super::input::{Axis, Button, Dir, Input, Kind};
use super::tap::{Face, tap_key};
use crate::deco::deco;
use crate::draw;
use crate::press::Message;
use crate::text::{Line, body, caption, text};
use crate::tokens::{Ink, Role};

/// Rows of each half.
pub const ROWS: usize = 4;
/// Columns of each half.
pub const COLS: usize = 5;
/// Keys in each half.
pub const KEYS: usize = ROWS * COLS;
/// Stick dead zone: a resting stick stays on its home key instead of flickering across a row.
pub const DEAD_ZONE: f32 = 0.12;
/// A trigger types when it crosses this on the way in...
pub const TRIGGER_ON: f32 = 0.55;
/// ...and can type again once it has come back under this.
pub const TRIGGER_OFF: f32 = 0.3;

/// The layers, 4 rows × 10 columns each (left half = columns 0-4). The digits are the bottom row
/// of every layer. The first three are CakeTV's, the last is the SeancePadKeys board's.
const LAYOUT: [[[&str; COLS * 2]; ROWS]; 4] = [
    [
        ["q", "w", "e", "r", "t", "y", "u", "i", "o", "p"],
        ["a", "s", "d", "f", "g", "h", "j", "k", "l", "'"],
        ["z", "x", "c", "v", "b", "n", "m", ",", ".", "?"],
        ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
    ],
    [
        ["Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P"],
        ["A", "S", "D", "F", "G", "H", "J", "K", "L", "\""],
        ["Z", "X", "C", "V", "B", "N", "M", ";", ":", "!"],
        ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
    ],
    [
        ["!", "@", "#", "$", "%", "^", "&", "*", "(", ")"],
        ["-", "_", "=", "+", "/", "\\", ":", ";", "\"", "`"],
        ["[", "]", "{", "}", "~", "<", ">", "|", "€", "£"],
        ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
    ],
    [
        ["esc", "tab", "^C", "^D", "^Z", "home", "↑", "end", "pgup", "del"],
        ["^R", "^L", "^A", "^E", "^W", "←", "↓", "→", "pgdn", "ins"],
        ["|", "~", "/", "-", ".", ">", "&", ";", "$", "*"],
        ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"],
    ],
];

/// A layer of keys. [`Model::cycle_layer`] goes `abc → ABC → #+= → abc`, with `ctl` after `#+=` in a
/// terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Layer {
    /// `abc`.
    #[default]
    Lower,
    /// `ABC`: one capital, then back to `abc`.
    Upper,
    /// `#+=`.
    Symbols,
    /// `ctl`: what a terminal needs and a text field doesn't ([`Keyboard::for_terminal`]).
    Control,
}

impl Layer {
    /// A text field's layers, in cycle order.
    pub const ALL: [Layer; 3] = [Layer::Lower, Layer::Upper, Layer::Symbols];
    /// A terminal's layers, in cycle order.
    pub const TERMINAL: [Layer; 4] = [Layer::Lower, Layer::Upper, Layer::Symbols, Layer::Control];

    /// The layer's name on the keyboard.
    pub fn name(self) -> &'static str {
        match self {
            Layer::Lower => "abc",
            Layer::Upper => "ABC",
            Layer::Symbols => "#+=",
            Layer::Control => "ctl",
        }
    }

    fn table(self) -> usize {
        self as usize
    }
}

/// A half of the keyboard, and the stick that points into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Half {
    Left,
    Right,
}

/// What the keyboard asks the field to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// Insert this text at the caret (a key, or a space).
    Text(String),
    /// Delete the character before the caret.
    Backspace,
    /// Enter: submit the field and close the keyboard.
    Enter,
    /// Close the keyboard without submitting.
    Close,
    /// Move the caret (left/right one character; up/down to the start/end of a one-line field). In
    /// a terminal, the arrow keys.
    Caret(Dir),
    /// Ctrl and this letter, lowercase. Only in a terminal.
    Control(char),
    /// A key that has a name and no character. Only in a terminal.
    Named(Named),
}

/// The keys of [`Key::Named`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Named {
    Escape,
    Tab,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
}

/// What the key with this label types on `layer`.
fn key_for(layer: Layer, label: &str) -> Key {
    if layer == Layer::Control {
        match label {
            "esc" => return Key::Named(Named::Escape),
            "tab" => return Key::Named(Named::Tab),
            "home" => return Key::Named(Named::Home),
            "end" => return Key::Named(Named::End),
            "pgup" => return Key::Named(Named::PageUp),
            "pgdn" => return Key::Named(Named::PageDown),
            "ins" => return Key::Named(Named::Insert),
            "del" => return Key::Named(Named::Delete),
            "↑" => return Key::Caret(Dir::Up),
            "↓" => return Key::Caret(Dir::Down),
            "←" => return Key::Caret(Dir::Left),
            "→" => return Key::Caret(Dir::Right),
            _ => {}
        }
        if let Some(letter) = label.strip_prefix('^').and_then(|l| l.chars().next()) {
            return Key::Control(letter.to_ascii_lowercase());
        }
    }
    Key::Text(label.to_string())
}

/// The key a stick points at, as `row * COLS + col` of its half. Per axis the key is
/// `round(centre + v × (centre + 0.49))`, clamped, after a [`DEAD_ZONE`]; full deflection reaches
/// the corners. Rows round **down** at the half (4 rows have no middle row): a stick at rest is
/// on row 1, the home row (CakeTV rounds up, to row 2; David chose the home row, 2026-12-12).
pub fn index_for_stick(x: f32, y: f32) -> usize {
    fn dead(v: f32) -> f32 {
        if !v.is_finite() || v.abs() < DEAD_ZONE {
            0.
        } else {
            v.clamp(-1., 1.)
        }
    }
    fn map(v: f32, cells: usize, down: bool) -> usize {
        let centre = (cells - 1) as f32 / 2.;
        let at = centre + v * (centre + 0.49);
        // round half away from zero, like std::lround, or half down for the rows
        let idx = if down && (at - at.floor() - 0.5).abs() < 1e-6 {
            at.floor()
        } else {
            at.round()
        };
        (idx.max(0.) as usize).min(cells - 1)
    }
    map(dead(y), ROWS, true) * COLS + map(dead(x), COLS, false)
}

/// CakeTV's keyboard model: the layer, and the key each stick points at.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    layers: &'static [Layer],
    layer: Layer,
    left: usize,
    right: usize,
}

impl Default for Model {
    fn default() -> Self {
        Model::new()
    }
}

impl Model {
    /// `abc`, both sticks at rest.
    pub fn new() -> Self {
        let rest = index_for_stick(0., 0.);
        Model {
            layers: &Layer::ALL,
            layer: Layer::Lower,
            left: rest,
            right: rest,
        }
    }

    /// The same with the `ctl` layer.
    pub fn for_terminal() -> Self {
        Model {
            layers: &Layer::TERMINAL,
            ..Model::new()
        }
    }

    /// The layers it has, in cycle order.
    pub fn layers(&self) -> &'static [Layer] {
        self.layers
    }

    /// The layer shown.
    pub fn layer(&self) -> Layer {
        self.layer
    }

    /// The key index each stick points at.
    pub fn index(&self, half: Half) -> usize {
        match half {
            Half::Left => self.left,
            Half::Right => self.right,
        }
    }

    /// Both sticks' deflections, -1..1 with y down. Returns whether a lit key changed.
    pub fn set_sticks(&mut self, lx: f32, ly: f32, rx: f32, ry: f32) -> bool {
        let left = index_for_stick(lx, ly);
        let right = index_for_stick(rx, ry);
        let changed = left != self.left || right != self.right;
        self.left = left;
        self.right = right;
        changed
    }

    /// The label of key `index` of `half` on the current layer ("" past the end).
    pub fn key_at(&self, half: Half, index: usize) -> &'static str {
        if index >= KEYS {
            return "";
        }
        let col = index % COLS + if half == Half::Left { 0 } else { COLS };
        LAYOUT[self.layer.table()][index / COLS][col]
    }

    /// The 20 labels of `half`, row by row.
    pub fn keys(&self, half: Half) -> [&'static str; KEYS] {
        std::array::from_fn(|i| self.key_at(half, i))
    }

    /// Types the key `half`'s stick points at. A capital drops back to `abc` after it.
    pub fn commit(&mut self, half: Half) -> Key {
        let key = key_for(self.layer, self.key_at(half, self.index(half)));
        if self.layer == Layer::Upper {
            self.layer = Layer::Lower;
        }
        key
    }

    /// The next of its [`Model::layers`], and from the last to `abc`.
    pub fn cycle_layer(&mut self) {
        let mut after = self.layers.iter().skip_while(|l| **l != self.layer).skip(1);
        self.layer = after.next().copied().unwrap_or_default();
    }

    /// Back to `abc` (the keyboard closed).
    pub fn reset_layer(&mut self) {
        self.layer = Layer::Lower;
    }
}

/// What a pad button does on the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Does {
    /// Type the left half's key.
    TypeLeft,
    /// Type the right half's key.
    TypeRight,
    Backspace,
    Space,
    /// Cycle the layer.
    Layer,
    /// Enter: submit and close.
    Enter,
    /// Close without submitting.
    Close,
}

/// One part of the keyboard under a finger ([`touch_view`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tap {
    /// A key of a half, by its index (row by row).
    Key(Half, usize),
    /// A layer's tab.
    Layer(Layer),
    Space,
    Backspace,
    /// Enter: submit and close (a terminal's stays open).
    Enter,
    /// Close without submitting.
    Close,
}

/// Which pad buttons do what. The default is CakeTV's; a controller whose labels differ (G12's
/// per-controller maps) gets its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Map {
    pub type_left: Vec<Button>,
    pub type_right: Vec<Button>,
    pub backspace: Vec<Button>,
    pub space: Vec<Button>,
    pub layer: Vec<Button>,
    pub enter: Vec<Button>,
    pub close: Vec<Button>,
}

impl Default for Map {
    fn default() -> Self {
        Map {
            type_left: vec![Button::LT, Button::LB],
            type_right: vec![Button::RT, Button::RB, Button::A],
            backspace: vec![Button::B],
            space: vec![Button::X],
            layer: vec![Button::Y],
            enter: vec![Button::Menu],
            close: vec![Button::View],
        }
    }
}

impl Map {
    /// What `b` does, if anything (the first role that lists it).
    pub fn role(&self, b: Button) -> Option<Does> {
        [
            (&self.type_left, Does::TypeLeft),
            (&self.type_right, Does::TypeRight),
            (&self.backspace, Does::Backspace),
            (&self.space, Does::Space),
            (&self.layer, Does::Layer),
            (&self.enter, Does::Enter),
            (&self.close, Does::Close),
        ]
        .into_iter()
        .find(|(bs, _)| bs.contains(&b))
        .map(|(_, r)| r)
    }

    /// The buttons that do `role`.
    pub fn buttons(&self, role: Does) -> &[Button] {
        match role {
            Does::TypeLeft => &self.type_left,
            Does::TypeRight => &self.type_right,
            Does::Backspace => &self.backspace,
            Does::Space => &self.space,
            Does::Layer => &self.layer,
            Does::Enter => &self.enter,
            Does::Close => &self.close,
        }
    }
}

/// The keyboard a panel keeps. See the module docs.
#[derive(Clone, Debug, Default)]
pub struct Keyboard {
    model: Model,
    /// It types into a terminal: no field, and Enter doesn't close it.
    terminal: bool,
    map: Map,
    open: bool,
    sticks: [f32; 4],
    /// LT, RT held (by the button or past [`TRIGGER_ON`] on the axis).
    triggers: [bool; 2],
    view_down: bool,
    /// Menu went down: whether View was pressed while it was held (the shell button).
    menu: Option<bool>,
    /// View went down: whether Menu was pressed while it was held.
    view: Option<bool>,
}

impl Keyboard {
    /// A closed keyboard with CakeTV's map.
    pub fn new() -> Self {
        Self::default()
    }

    /// A closed keyboard with this map.
    pub fn with_map(map: Map) -> Self {
        Keyboard {
            map,
            ..Self::default()
        }
    }

    /// A closed keyboard for a terminal, with CakeTV's map ([`Keyboard::set_map`] changes it): it has
    /// the `ctl` layer, Enter doesn't close it, and there is no field, so its [`Key`]s go to the
    /// program and not to [`apply`].
    pub fn for_terminal() -> Self {
        Keyboard {
            model: Model::for_terminal(),
            terminal: true,
            ..Self::default()
        }
    }

    /// The model: the layer and the lit keys.
    pub fn model(&self) -> &Model {
        &self.model
    }

    /// The button map.
    pub fn map(&self) -> &Map {
        &self.map
    }

    /// Changes the button map.
    pub fn set_map(&mut self, map: Map) {
        self.map = map;
    }

    /// Whether it is shown and takes the pad.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens it (a text field took the focus): `abc`, sticks at rest. Opening an open keyboard
    /// keeps its layer.
    pub fn open(&mut self) {
        if !self.open {
            self.release_all();
            self.model.reset_layer();
            self.open = true;
        }
    }

    /// Closes it (the field lost the focus, Enter, View).
    pub fn close(&mut self) {
        self.open = false;
        self.release_all();
        self.model.reset_layer();
    }

    /// Opens or closes it from whether a text field has the focus now. Returns whether that
    /// changed anything.
    pub fn follow(&mut self, text_focused: bool) -> bool {
        if text_focused == self.open {
            return false;
        }
        if text_focused {
            self.open()
        } else {
            self.close()
        }
        true
    }

    /// Forgets held buttons and puts the sticks at rest.
    pub fn release_all(&mut self) {
        self.sticks = [0.; 4];
        self.triggers = [false; 2];
        self.view_down = false;
        self.menu = None;
        self.view = None;
        self.model.set_sticks(0., 0., 0., 0.);
    }

    /// One raw pad event. Returns the keys it typed (none while closed).
    pub fn input(&mut self, input: Input) -> Vec<Key> {
        let mut out = Vec::new();
        if !self.open {
            return out;
        }
        match input {
            Input::Axis(axis, v) => {
                let v = if v.is_finite() { v } else { 0. };
                match axis {
                    Axis::LeftX => self.sticks[0] = v,
                    Axis::LeftY => self.sticks[1] = v,
                    Axis::RightX => self.sticks[2] = v,
                    Axis::RightY => self.sticks[3] = v,
                    Axis::LT => self.trigger(0, v, &mut out),
                    Axis::RT => self.trigger(1, v, &mut out),
                }
                let [lx, ly, rx, ry] = self.sticks;
                self.model.set_sticks(lx, ly, rx, ry);
            }
            Input::Pressed(b) => self.press(b, &mut out),
            Input::Released(b) => self.release(b, &mut out),
        }
        if out.iter().any(|k| self.closes(k)) {
            self.close();
        }
        out
    }

    fn closes(&self, key: &Key) -> bool {
        match key {
            Key::Enter => !self.terminal,
            Key::Close => true,
            _ => false,
        }
    }

    /// A finger on one part of it. Returns the key it typed, if any (none while closed).
    pub fn tap(&mut self, tap: Tap) -> Option<Key> {
        if !self.open {
            return None;
        }
        match tap {
            Tap::Key(half, index) => {
                let label = self.model.key_at(half, index);
                let key = key_for(self.model.layer, label);
                if self.model.layer == Layer::Upper {
                    self.model.layer = Layer::Lower;
                }
                (!label.is_empty()).then_some(key)
            }
            Tap::Layer(layer) => {
                if self.model.layers.contains(&layer) {
                    self.model.layer = layer;
                }
                None
            }
            Tap::Space => Some(Key::Text(" ".into())),
            Tap::Backspace => Some(Key::Backspace),
            Tap::Enter => {
                if self.closes(&Key::Enter) {
                    self.close();
                }
                Some(Key::Enter)
            }
            Tap::Close => {
                self.close();
                Some(Key::Close)
            }
        }
    }

    fn trigger(&mut self, i: usize, v: f32, out: &mut Vec<Key>) {
        if !self.triggers[i] && v >= TRIGGER_ON {
            self.triggers[i] = true;
            let b = if i == 0 { Button::LT } else { Button::RT };
            self.act(b, out);
        } else if self.triggers[i] && v < TRIGGER_OFF {
            self.triggers[i] = false;
        }
    }

    fn press(&mut self, b: Button, out: &mut Vec<Key>) {
        match b {
            Button::Up => out.push(Key::Caret(Dir::Up)),
            Button::Down => out.push(Key::Caret(Dir::Down)),
            Button::Left => out.push(Key::Caret(Dir::Left)),
            Button::Right => out.push(Key::Caret(Dir::Right)),
            Button::LT | Button::RT => {
                let i = usize::from(b == Button::RT);
                if !self.triggers[i] {
                    self.triggers[i] = true;
                    self.act(b, out);
                }
            }
            Button::View => {
                self.view_down = true;
                if let Some(spoiled) = &mut self.menu {
                    *spoiled = true;
                }
                // View and Menu pressed together are the shell button, never Enter or close
                self.view = Some(self.menu.is_some());
            }
            Button::Menu => {
                if let Some(spoiled) = &mut self.view {
                    *spoiled = true;
                }
                self.menu = Some(self.view_down);
            }
            b => self.act(b, out),
        }
    }

    fn release(&mut self, b: Button, out: &mut Vec<Key>) {
        match b {
            Button::LT => self.triggers[0] = false,
            Button::RT => self.triggers[1] = false,
            Button::View => {
                self.view_down = false;
                if self.view.take() == Some(false) {
                    self.act(Button::View, out);
                }
            }
            Button::Menu if self.menu.take() == Some(false) && !self.view_down => {
                self.act(Button::Menu, out);
            }
            _ => {}
        }
    }

    fn act(&mut self, b: Button, out: &mut Vec<Key>) {
        match self.map.role(b) {
            Some(Does::TypeLeft) => out.push(self.model.commit(Half::Left)),
            Some(Does::TypeRight) => out.push(self.model.commit(Half::Right)),
            Some(Does::Backspace) => out.push(Key::Backspace),
            Some(Does::Space) => out.push(Key::Text(" ".into())),
            Some(Does::Layer) => self.model.cycle_layer(),
            Some(Does::Enter) => out.push(Key::Enter),
            Some(Does::Close) => out.push(Key::Close),
            None => {}
        }
    }

    /// The raw left and right stick positions, for the stick dots.
    pub fn sticks(&self) -> [f32; 4] {
        self.sticks
    }
}

/// What [`apply`] did to the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    /// The value or the caret changed.
    Edited,
    /// Enter: submit the field (the keyboard has closed).
    Submit,
    /// View: the keyboard closed without submitting.
    Close,
    /// Nothing changed (backspace at the start, the caret at an end).
    Nothing,
}

/// Applies `key` to a one-line field: `value`, with the caret at byte offset `caret` (kept on a
/// character boundary). Up and Down move the caret to the start and the end.
pub fn apply(key: &Key, value: &mut String, caret: &mut usize) -> Applied {
    let mut at = (*caret).min(value.len());
    while !value.is_char_boundary(at) {
        at -= 1;
    }
    let before = (value.len(), at);
    match key {
        Key::Text(t) => {
            value.insert_str(at, t);
            at += t.len();
        }
        Key::Backspace => {
            if let Some((i, _)) = value[..at].char_indices().next_back() {
                value.replace_range(i..at, "");
                at = i;
            }
        }
        Key::Caret(Dir::Left) => {
            if let Some((i, _)) = value[..at].char_indices().next_back() {
                at = i;
            }
        }
        Key::Caret(Dir::Right) => {
            if let Some(c) = value[at..].chars().next() {
                at += c.len_utf8();
            }
        }
        Key::Caret(Dir::Up) => at = 0,
        Key::Caret(Dir::Down) => at = value.len(),
        // a terminal's
        Key::Control(_) | Key::Named(_) => {}
        Key::Enter => {
            *caret = at;
            return Applied::Submit;
        }
        Key::Close => {
            *caret = at;
            return Applied::Close;
        }
    }
    let moved = *caret != at;
    *caret = at;
    if matches!(key, Key::Text(_)) || (value.len(), at) != before || moved {
        Applied::Edited
    } else {
        Applied::Nothing
    }
}

/// A task that puts the drawn caret of the kit's [`crate::TextInput`] with `id` at byte offset
/// `caret`, after [`apply`] moved it.
pub fn caret_task<M: Send + 'static>(id: impl Into<iced::widget::Id>, caret: usize) -> Task<M> {
    iced::widget::operation::move_cursor_to(id.into(), caret)
}

/// A key's side (logical px).
pub const KEY_W: f32 = 64.;
/// A key's height.
pub const KEY_H: f32 = 44.;
/// Between two keys.
pub const KEY_GAP: f32 = 8.;
/// The keyboard strip's height, padding included.
pub const HEIGHT: f32 = ROWS as f32 * KEY_H + (ROWS - 1) as f32 * KEY_GAP + 2. * PAD;
const PAD: f32 = 16.;
/// A stick column's width.
const SIDE_W: f32 = 88.;
/// The layers and hints in the middle.
const CENTRE_W: f32 = 180.;
/// The narrowest key that still leaves the hints in.
const NARROW_KEY_W: f32 = 32.;
/// The lit key grows this much on each side.
const LIT_GROW: f32 = 3.;
/// What the lit key's inner line takes of a key's width, both sides together.
const FRAME: f32 = 4.;
/// The narrowest key a word of four letters fits, at the small size.
const WORD_KEY_W: f32 = 4. * 8. + FRAME;

fn half_ink(half: Half) -> Ink {
    match half {
        Half::Left => Ink::Iris,
        Half::Right => Ink::Foam,
    }
}

/// How the strip fits a width: at [`KEY_W`] with room between its parts where it can, closer
/// and with narrower keys where it can't, and without the middle column when even that is too
/// wide (larger text on a small screen).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fit {
    key_w: f32,
    spacing: f32,
    hints: bool,
    /// The sticks' squares, left out last: only a terminal's words need their room.
    sides: bool,
}

impl Fit {
    /// `words`: the keys have words on them, which need more room than letters.
    fn within(width: f32, words: bool) -> Self {
        let narrow = if words { WORD_KEY_W } else { NARROW_KEY_W };
        // the ten keys get what the rest leaves
        let key_w = |spacing: f32, hints: bool, sides: bool| {
            let middle = if hints { CENTRE_W + 2. * spacing } else { spacing };
            let sides = if sides { 2. * (SIDE_W + spacing) } else { 0. };
            let rest = sides + 2. * (COLS - 1) as f32 * KEY_GAP + middle;
            ((width - rest) / (2 * COLS) as f32).floor().clamp(0., KEY_W)
        };
        let (spacing, hints) = if key_w(36., true, true) >= KEY_W {
            (36., true)
        } else {
            (12., key_w(12., true, true) >= narrow)
        };
        let sides = !words || key_w(spacing, hints, true) >= narrow;
        Self {
            key_w: key_w(spacing, hints, sides),
            spacing,
            hints,
            sides,
        }
    }
}

/// The size of a key's label: a word on a narrow key is smaller, so it stays on one line. The mono
/// font's letters are half as wide as they are tall.
fn label_size(label: &str, width: f32) -> f32 {
    if label.chars().count() as f32 * 12. <= width - FRAME {
        24.
    } else {
        16.
    }
}

/// A key's label; the lit key's is bold, in its half's ink.
fn face(label: &str, width: f32, lit: Option<Half>) -> Line {
    let face = text(Role::Body, label)
        .size(label_size(label, width))
        .center()
        .width(Length::Fill);
    match lit {
        Some(h) => face.bold().ink(half_ink(h)),
        None => face.ink(Ink::Text),
    }
}

fn key<'a, M: 'a>(label: &'static str, width: f32, lit: Option<Half>) -> Element<'a, M> {
    let face = face(label, width, lit);
    deco(container(face).center(Length::Fill))
        .width(width)
        .height(KEY_H)
        .under(move |r, b| match lit {
            Some(h) => {
                let big = draw::expand(b, LIT_GROW);
                draw::rect(r, big, Ink::Overlay);
                draw::outline(r, big, 2., half_ink(h));
                draw::outline(r, draw::inset(big, 4.), 1., half_ink(h));
            }
            None => draw::outline(r, b, 1., Ink::HighlightMed),
        })
        .into()
}

fn half<'a, M: 'a>(model: &Model, h: Half, key_w: f32) -> Element<'a, M> {
    let keys = model.keys(h);
    let lit = model.index(h);
    let rows = (0..ROWS).map(|r| {
        Row::with_children((0..COLS).map(|c| {
            let i = r * COLS + c;
            key(keys[i], key_w, (i == lit).then_some(h))
        }))
        .spacing(KEY_GAP)
        .into()
    });
    Column::with_children(rows).spacing(KEY_GAP).into()
}

/// The little square that shows where a stick is: the dashed home in the middle, a dot at the
/// stick.
fn stick<'a, M: 'a>(x: f32, y: f32, h: Half) -> Element<'a, M> {
    const SIDE: f32 = 40.;
    const DOT: f32 = 10.;
    deco(Space::new().width(SIDE).height(SIDE))
        .width(SIDE)
        .height(SIDE)
        .under(move |r, b| {
            draw::outline(r, b, 1., Ink::HighlightMed);
            let c = Point::new(b.x + b.width / 2., b.y + b.height / 2.);
            let home = Rectangle::new(Point::new(c.x - DOT / 2., c.y - DOT / 2.), Size::new(DOT, DOT));
            draw::dashed(r, home, 1., 2., Ink::Muted.color());
            let reach = (SIDE - DOT) / 2. - 3.;
            let dot = Rectangle::new(
                Point::new(
                    (c.x + x.clamp(-1., 1.) * reach - DOT / 2.).round(),
                    (c.y + y.clamp(-1., 1.) * reach - DOT / 2.).round(),
                ),
                Size::new(DOT, DOT),
            );
            draw::rect(r, dot, half_ink(h));
        })
        .into()
}

fn glyphs_for<'a, M: 'a>(buttons: &[Button], kind: Kind) -> Element<'a, M> {
    let ink = Ink::Subtle.color();
    Row::with_children(
        buttons
            .iter()
            .filter_map(|b| button_glyph(*b, kind))
            .map(|g| glyph_ink(g, Scale::X1, ink)),
    )
    .spacing(4)
    .align_y(Alignment::Center)
    .into()
}

/// The glyph of a button, for the keyboard's hints.
pub fn button_glyph(b: Button, kind: Kind) -> Option<Glyph> {
    Some(match b {
        Button::A => Glyph::A,
        Button::B => Glyph::B,
        Button::X => Glyph::X,
        Button::Y => Glyph::Y,
        Button::LB => Glyph::Lb,
        Button::RB => Glyph::Rb,
        Button::LT => Glyph::Lt,
        Button::RT => Glyph::Rt,
        Button::View => Glyph::view(kind),
        Button::Menu => Glyph::menu(kind),
        Button::Up => Glyph::DpadUp,
        Button::Down => Glyph::DpadDown,
        Button::Left => Glyph::DpadLeft,
        Button::Right => Glyph::DpadRight,
        Button::LStick => Glyph::StickL,
        Button::RStick => Glyph::StickR,
        Button::Guide => Glyph::Guide,
    })
}

fn side<'a, M: 'a>(kb: &Keyboard, h: Half, kind: Kind) -> Element<'a, M> {
    let [lx, ly, rx, ry] = kb.sticks;
    let (x, y, role) = match h {
        Half::Left => (lx, ly, Does::TypeLeft),
        Half::Right => (rx, ry, Does::TypeRight),
    };
    column![
        stick(x, y, h),
        glyphs_for(kb.map.buttons(role), kind),
        caption("types"),
    ]
    .spacing(8)
    .align_x(Alignment::Center)
    .width(SIDE_W)
    .into()
}

fn layers<'a, M: 'a>(model: &Model) -> Element<'a, M> {
    Row::with_children(model.layers.iter().map(|l| {
        if *l == model.layer {
            deco(body(l.name()).ink(Ink::Base))
                .padding(Padding::from([1., 6.]))
                .under(|r, b| draw::rect(r, b, Ink::Gold))
                .into()
        } else {
            container(body(l.name()).ink(Ink::Muted))
                .padding(Padding::from([1., 6.]))
                .into()
        }
    }))
    .spacing(4)
    .into()
}

fn centre<'a, M: 'a>(kb: &Keyboard, kind: Kind) -> Element<'a, M> {
    let ink = Ink::Subtle.color();
    let hint = |glyph: Element<'a, M>, does: &'static str| -> Element<'a, M> {
        row![
            container(glyph).width(52).align_x(Alignment::Center),
            caption(does)
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into()
    };
    let map = &kb.map;
    let (caret, enter) = if kb.terminal {
        ("arrows", "enter")
    } else {
        ("move the caret", "enter, and close")
    };
    column![
        layers(&kb.model),
        Space::new().height(4),
        hint(glyphs_for(map.buttons(Does::Layer), kind), "next layer"),
        hint(glyphs_for(map.buttons(Does::Space), kind), "space"),
        hint(glyphs_for(map.buttons(Does::Backspace), kind), "backspace"),
        hint(glyph_ink(Glyph::Dpad, Scale::X1, ink), caret),
        hint(glyphs_for(map.buttons(Does::Enter), kind), enter),
        hint(glyphs_for(map.buttons(Does::Close), kind), "close"),
    ]
    .spacing(4)
    .width(CENTRE_W)
    .into()
}

/// The keyboard strip (D0's PadKeyboard): the left stick's square and buttons, the left half, the
/// layers and hints, the right half, the right stick's. Full width, [`HEIGHT`] tall, on surface
/// with a hairline over it. Nothing when closed.
pub fn view<'a, M: 'a>(kb: &Keyboard, kind: Kind) -> Element<'a, M> {
    if !kb.open {
        return Space::new().height(0).into();
    }
    let kb = kb.clone();
    let strip = responsive(move |size| {
        let fit = Fit::within(size.width, kb.terminal);
        let strip = row![]
            .push(fit.sides.then(|| side(&kb, Half::Left, kind)))
            .push(half(&kb.model, Half::Left, fit.key_w))
            .push(fit.hints.then(|| centre(&kb, kind)))
            .push(half(&kb.model, Half::Right, fit.key_w))
            .push(fit.sides.then(|| side(&kb, Half::Right, kind)))
            .spacing(fit.spacing)
            .align_y(Alignment::Center);
        container(strip).center(Length::Fill).into()
    });
    deco(container(strip).padding(PAD))
        .width(Length::Fill)
        .height(HEIGHT)
        .under(|r, b| {
            draw::rect(r, b, Ink::Surface);
            draw::hline(r, b.x, b.y, b.width, Ink::HighlightMed);
        })
        .into()
}

/// A key's width under a finger.
pub const TOUCH_W: f32 = 88.;
/// A key's height under a finger.
pub const TOUCH_H: f32 = 60.;
/// Between two of them.
const TOUCH_GAP: f32 = 10.;
/// The middle of the touch keyboard.
const TOUCH_CENTRE: f32 = 260.;
/// The touch strip's height, padding included.
pub const TOUCH_HEIGHT: f32 = ROWS as f32 * TOUCH_H + (ROWS - 1) as f32 * TOUCH_GAP + 2. * PAD;

/// The touch keys' width and the space beside the middle, for a strip this wide.
fn touch_fit(width: f32) -> (f32, f32) {
    let gaps = 2. * (COLS - 1) as f32 * TOUCH_GAP;
    let key_w = |beside: f32| ((width - TOUCH_CENTRE - gaps - 2. * beside) / (2 * COLS) as f32).floor();
    if key_w(40.) >= TOUCH_W {
        (TOUCH_W, 40.)
    } else {
        (key_w(TOUCH_GAP).clamp(0., TOUCH_W), TOUCH_GAP)
    }
}

/// The keyboard by touch: the same halves and layers, every key a tap that lights while the finger
/// is on it, and no sticks. Full width, [`TOUCH_HEIGHT`] tall. Nothing when closed.
pub fn touch_view<'a, M: Message + 'a>(
    kb: &Keyboard,
    on_tap: impl Fn(Tap) -> M + Clone + 'a,
) -> Element<'a, M> {
    if !kb.open {
        return Space::new().height(0).into();
    }
    let model = kb.model.clone();
    let strip = responsive(move |size| {
        let (key_w, beside) = touch_fit(size.width);
        let half = |h: Half| -> Element<'a, M> {
            Column::with_children((0..ROWS).map(|r| {
                Row::with_children((0..COLS).map(|c| {
                    let i = r * COLS + c;
                    let label = model.key_at(h, i);
                    let face = text(Role::Body, label).size(label_size(label, key_w));
                    tap_key(face, Face::Outline, key_w, TOUCH_H, on_tap(Tap::Key(h, i))).into()
                }))
                .spacing(TOUCH_GAP)
                .into()
            }))
            .spacing(TOUCH_GAP)
            .into()
        };
        let word = |w: &'static str, face, width: Length, tap| {
            tap_key(text(Role::Body, w), face, width, TOUCH_CENTRE_KEY, on_tap(tap))
        };
        let layers = Row::with_children(model.layers.iter().copied().map(|l| {
            let face = if l == model.layer {
                Face::Filled(Ink::Gold)
            } else {
                Face::Plain
            };
            word(l.name(), face, Length::Fill, Tap::Layer(l)).into()
        }))
        .spacing(4);
        let centre = column![
            layers,
            word("space", Face::Outline, Length::Fill, Tap::Space),
            row![
                word("← delete", Face::Outline, Length::Fill, Tap::Backspace),
                word("enter", Face::Filled(Ink::Pine), Length::Fill, Tap::Enter),
            ]
            .spacing(TOUCH_GAP),
            word("close", Face::Outline, Length::Fill, Tap::Close),
        ]
        .spacing(TOUCH_GAP)
        .width(TOUCH_CENTRE);
        let strip = row![half(Half::Left), centre, half(Half::Right)]
            .spacing(beside)
            .align_y(Alignment::Center);
        container(strip).center(Length::Fill).into()
    });
    deco(container(strip).padding(PAD))
        .width(Length::Fill)
        .height(TOUCH_HEIGHT)
        .under(|r, b| {
            draw::rect(r, b, Ink::Surface);
            draw::hline(r, b.x, b.y, b.width, Ink::HighlightMed);
        })
        .into()
}

/// The middle's keys: as tall as they can be with four of them beside the letters.
const TOUCH_CENTRE_KEY: f32 = 52.;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fonts;

    /// Taps give the same keys the pad does, a capital is one letter long, and enter and close
    /// close it.
    #[test]
    fn a_finger_types_what_the_pad_would() {
        let mut k = Keyboard::new();
        assert_eq!(k.tap(Tap::Space), None, "closed");
        k.open();
        // q is the first key of the left half, y of the right
        assert_eq!(k.tap(Tap::Key(Half::Left, 0)), Some(Key::Text("q".into())));
        assert_eq!(k.tap(Tap::Layer(Layer::Upper)), None);
        assert_eq!(k.tap(Tap::Key(Half::Right, 0)), Some(Key::Text("Y".into())));
        assert_eq!(k.model().layer(), Layer::Lower);
        assert_eq!(k.tap(Tap::Layer(Layer::Symbols)), None);
        assert_eq!(k.tap(Tap::Key(Half::Left, 1)), Some(Key::Text("@".into())));
        assert_eq!(k.model().layer(), Layer::Symbols, "symbols stay");
        assert_eq!(k.tap(Tap::Key(Half::Left, KEYS)), None);
        assert_eq!(k.tap(Tap::Space), Some(Key::Text(" ".into())));
        assert_eq!(k.tap(Tap::Backspace), Some(Key::Backspace));
        assert_eq!(k.tap(Tap::Enter), Some(Key::Enter));
        assert!(!k.is_open());
        k.open();
        assert_eq!(k.model().layer(), Layer::Lower, "opens on abc");
        assert_eq!(k.tap(Tap::Close), Some(Key::Close));
        assert!(!k.is_open());
    }

    #[test]
    fn the_touch_keys_fit_the_width_they_have() {
        assert_eq!(touch_fit(1888.), (TOUCH_W, 40.));
        for width in [1248., 992., 768.] {
            let (key_w, beside) = touch_fit(width);
            assert!((40. ..=TOUCH_W).contains(&key_w), "{width}: {key_w}");
            let used = 10. * key_w + 8. * TOUCH_GAP + TOUCH_CENTRE + 2. * beside;
            assert!(used <= width, "{width}: {used}");
        }
    }

    fn kb() -> Keyboard {
        let mut k = Keyboard::new();
        k.open();
        k
    }

    fn text(keys: &[Key]) -> String {
        keys.iter()
            .map(|k| match k {
                Key::Text(t) => t.as_str(),
                _ => "",
            })
            .collect()
    }

    // CakeTV's tests, ported.

    #[test]
    fn the_strip_fits_the_width_it_has() {
        // normal text on a full-width screen: the board's sizes
        let full = Fit {
            key_w: KEY_W,
            spacing: 36.,
            hints: true,
            sides: true,
        };
        for words in [false, true] {
            assert_eq!(Fit::within(1888., words), full);
            assert_eq!(Fit::within(1204., words), full);
        }
        // larger text on 1920 wide, then on 1280 wide
        for (width, hints) in [(928., true), (608., false)] {
            let fit = Fit::within(width, false);
            assert_eq!(fit.hints, hints, "{width}");
            let parts = if fit.hints { 5. } else { 4. };
            let used = 2. * SIDE_W
                + if fit.hints { CENTRE_W } else { 0. }
                + 2. * (5. * fit.key_w + 4. * KEY_GAP)
                + (parts - 1.) * fit.spacing;
            assert!(used <= width && fit.key_w >= 24., "{width}: {fit:?} {used}");
        }
    }

    #[test]
    fn resting_stick_selects_the_home_row() {
        // Column centre of 5 is 2; the 4-row centre (1.5) rounds DOWN to row 1 (CakeTV: row 2).
        assert_eq!(index_for_stick(0., 0.), COLS + 2);
        let m = Model::new();
        assert_eq!(m.key_at(Half::Left, m.index(Half::Left)), "d");
        assert_eq!(m.key_at(Half::Right, m.index(Half::Right)), "k");
    }

    #[test]
    fn resting_stick_is_stable_against_noise() {
        assert_eq!(index_for_stick(0.05, -0.08), index_for_stick(0., 0.));
        assert_eq!(index_for_stick(-0.11, 0.11), index_for_stick(0., 0.));
    }

    #[test]
    fn full_deflection_reaches_corners() {
        assert_eq!(index_for_stick(-1., -1.), 0);
        assert_eq!(index_for_stick(1., 1.), KEYS - 1);
        assert_eq!(index_for_stick(1., -1.), COLS - 1);
        assert_eq!(index_for_stick(-1., 1.), (ROWS - 1) * COLS);
        // beyond full travel (a pad that overshoots) clamps
        assert_eq!(index_for_stick(3., 3.), KEYS - 1);
        assert_eq!(index_for_stick(f32::NAN, f32::NAN), index_for_stick(0., 0.));
    }

    #[test]
    fn up_past_half_is_the_top_row_a_light_push_down_the_third() {
        // up and right all the way is t
        let m = |x, y| LAYOUT[0][index_for_stick(x, y) / COLS][index_for_stick(x, y) % COLS];
        assert_eq!(m(1., -1.), "t");
        assert_eq!(m(0., -0.6), "e");
        assert_eq!(m(0., -0.4), "d");
        assert_eq!(m(0., 0.3), "c");
        assert_eq!(m(0., 1.), "3");
    }

    #[test]
    fn commit_types_the_selected_key() {
        let mut m = Model::new();
        m.set_sticks(-1., -1., 0., 0.); // left stick on q
        assert_eq!(m.commit(Half::Left), Key::Text("q".into()));
        m.set_sticks(0., 0., 1., -1.); // right stick on p
        assert_eq!(m.commit(Half::Right), Key::Text("p".into()));
    }

    #[test]
    fn layer_cycle_changes_keys() {
        let mut m = Model::new();
        assert_eq!(m.key_at(Half::Left, 0), "q");
        m.cycle_layer();
        assert_eq!(m.key_at(Half::Left, 0), "Q");
        m.cycle_layer();
        assert_eq!(m.key_at(Half::Left, 0), "!");
        m.cycle_layer();
        assert_eq!(m.key_at(Half::Left, 0), "q");
        assert_eq!(m.key_at(Half::Left, KEYS), "");
    }

    #[test]
    fn upper_layer_is_one_shot() {
        let mut m = Model::new();
        m.cycle_layer();
        assert_eq!(m.layer(), Layer::Upper);
        m.set_sticks(-1., -1., 0., 0.);
        assert_eq!(m.commit(Half::Left), Key::Text("Q".into()));
        assert_eq!(m.layer(), Layer::Lower);
        // symbols stay
        m.cycle_layer();
        m.cycle_layer();
        m.commit(Half::Left);
        assert_eq!(m.layer(), Layer::Symbols);
    }

    #[test]
    fn digits_are_the_bottom_row_of_every_layer() {
        let mut m = Model::new();
        for _ in 0..3 {
            let l: Vec<_> = m.keys(Half::Left)[15..].to_vec();
            let r: Vec<_> = m.keys(Half::Right)[15..].to_vec();
            assert_eq!(l, ["1", "2", "3", "4", "5"]);
            assert_eq!(r, ["6", "7", "8", "9", "0"]);
            m.cycle_layer();
        }
    }

    // The pad map.

    #[test]
    fn buttons_type_and_edit() {
        let mut k = kb();
        let mut out = Vec::new();
        out.extend(k.input(Input::Pressed(Button::LB))); // d
        out.extend(k.input(Input::Pressed(Button::A))); // k
        out.extend(k.input(Input::Pressed(Button::RB))); // k
        out.extend(k.input(Input::Pressed(Button::X))); // space
        out.extend(k.input(Input::Pressed(Button::B)));
        assert_eq!(text(&out), "dkk ");
        assert_eq!(out.last(), Some(&Key::Backspace));
    }

    #[test]
    fn a_held_trigger_types_once() {
        let mut k = kb();
        let mut out = Vec::new();
        for v in [0.2, 0.56, 0.8, 1.0, 0.7, 0.4] {
            out.extend(k.input(Input::Axis(Axis::LT, v)));
        }
        // the button event a pad sends with the axis doesn't type a second time
        out.extend(k.input(Input::Pressed(Button::LT)));
        assert_eq!(text(&out), "d");
        out.extend(k.input(Input::Axis(Axis::LT, 0.1)));
        out.extend(k.input(Input::Released(Button::LT)));
        out.extend(k.input(Input::Axis(Axis::LT, 0.9)));
        assert_eq!(text(&out), "dd");
        // RT through the button only
        out.extend(k.input(Input::Pressed(Button::RT)));
        out.extend(k.input(Input::Pressed(Button::RT)));
        assert_eq!(text(&out), "ddk");
    }

    #[test]
    fn sticks_pick_keys() {
        let mut k = kb();
        k.input(Input::Axis(Axis::LeftX, -1.));
        k.input(Input::Axis(Axis::LeftY, -1.));
        k.input(Input::Axis(Axis::RightX, 1.));
        k.input(Input::Axis(Axis::RightY, 1.));
        let mut out = k.input(Input::Pressed(Button::LB));
        out.extend(k.input(Input::Pressed(Button::RB)));
        assert_eq!(text(&out), "q0");
    }

    #[test]
    fn y_cycles_and_capitals_are_one_shot() {
        let mut k = kb();
        k.input(Input::Pressed(Button::Y));
        assert_eq!(k.model().layer(), Layer::Upper);
        let out = k.input(Input::Pressed(Button::LB));
        assert_eq!(text(&out), "D");
        assert_eq!(k.model().layer(), Layer::Lower);
    }

    #[test]
    fn menu_enters_and_view_closes() {
        let mut k = kb();
        assert!(k.input(Input::Pressed(Button::Menu)).is_empty());
        assert_eq!(k.input(Input::Released(Button::Menu)), vec![Key::Enter]);
        assert!(!k.is_open());

        let mut k = kb();
        k.input(Input::Pressed(Button::Y));
        k.input(Input::Pressed(Button::View));
        assert_eq!(k.input(Input::Released(Button::View)), vec![Key::Close]);
        assert!(!k.is_open());
        k.open();
        assert_eq!(k.model().layer(), Layer::Lower);
    }

    #[test]
    fn view_and_menu_together_is_the_shell_button() {
        for order in [[Button::View, Button::Menu], [Button::Menu, Button::View]] {
            let mut k = kb();
            let mut out = Vec::new();
            out.extend(k.input(Input::Pressed(order[0])));
            out.extend(k.input(Input::Pressed(order[1])));
            out.extend(k.input(Input::Released(order[1])));
            out.extend(k.input(Input::Released(order[0])));
            assert!(out.is_empty(), "{order:?}: {out:?}");
            assert!(k.is_open());
        }
    }

    #[test]
    fn dpad_moves_the_caret_and_closed_types_nothing() {
        let mut k = kb();
        assert_eq!(k.input(Input::Pressed(Button::Left)), vec![Key::Caret(Dir::Left)]);
        k.close();
        assert!(k.input(Input::Pressed(Button::A)).is_empty());
    }

    #[test]
    fn follow_opens_and_closes() {
        let mut k = Keyboard::new();
        assert!(k.follow(true));
        assert!(k.is_open());
        assert!(!k.follow(true));
        assert!(k.follow(false));
        assert!(!k.is_open());
    }

    #[test]
    fn a_map_of_its_own() {
        let map = Map {
            type_right: vec![Button::RB],
            enter: vec![Button::A],
            ..Map::default()
        };
        let mut k = Keyboard::with_map(map);
        k.open();
        assert_eq!(k.input(Input::Pressed(Button::A)), vec![Key::Enter]);
    }

    // A terminal.

    fn terminal() -> Keyboard {
        let mut k = Keyboard::for_terminal();
        k.open();
        k
    }

    /// SeancePadKeys, key by key.
    #[test]
    fn the_control_layer_is_the_boards() {
        use Key::{Caret, Control, Named as N};
        let t = |s: &str| Key::Text(s.into());
        let left = [
            N(Named::Escape),
            N(Named::Tab),
            Control('c'),
            Control('d'),
            Control('z'),
            Control('r'),
            Control('l'),
            Control('a'),
            Control('e'),
            Control('w'),
            t("|"),
            t("~"),
            t("/"),
            t("-"),
            t("."),
            t("1"),
            t("2"),
            t("3"),
            t("4"),
            t("5"),
        ];
        let right = [
            N(Named::Home),
            Caret(Dir::Up),
            N(Named::End),
            N(Named::PageUp),
            N(Named::Delete),
            Caret(Dir::Left),
            Caret(Dir::Down),
            Caret(Dir::Right),
            N(Named::PageDown),
            N(Named::Insert),
            t(">"),
            t("&"),
            t(";"),
            t("$"),
            t("*"),
            t("6"),
            t("7"),
            t("8"),
            t("9"),
            t("0"),
        ];
        let mut k = terminal();
        k.tap(Tap::Layer(Layer::Control));
        for (half, want) in [(Half::Left, left), (Half::Right, right)] {
            for (i, want) in want.into_iter().enumerate() {
                assert_eq!(k.tap(Tap::Key(half, i)), Some(want), "{half:?} {i}");
            }
        }
        assert_eq!(k.model().layer(), Layer::Control, "it stays");
    }

    #[test]
    fn only_a_terminal_has_the_control_layer() {
        let layers = |mut k: Keyboard| {
            [(); 5].map(|()| {
                k.input(Input::Pressed(Button::Y));
                k.input(Input::Released(Button::Y));
                k.model().layer()
            })
        };
        use Layer::*;
        assert_eq!(layers(terminal()), [Upper, Symbols, Control, Lower, Upper]);
        assert_eq!(layers(kb()), [Upper, Symbols, Lower, Upper, Symbols]);
        let mut k = kb();
        k.tap(Tap::Layer(Control));
        assert_eq!(k.model().layer(), Lower);
        // the signs of the other layers stay signs
        let mut k = terminal();
        k.tap(Tap::Layer(Symbols));
        assert_eq!(k.tap(Tap::Key(Half::Right, 0)), Some(Key::Text("^".into())));
    }

    /// The stick and trigger give what a finger does.
    #[test]
    fn a_stick_types_control_c() {
        let mut k = terminal();
        for _ in 0..3 {
            k.input(Input::Pressed(Button::Y));
        }
        k.input(Input::Axis(Axis::LeftY, -0.8));
        assert_eq!(k.input(Input::Pressed(Button::LB)), [Key::Control('c')]);
        k.input(Input::Axis(Axis::RightY, -0.8));
        k.input(Input::Axis(Axis::RightX, -0.4));
        assert_eq!(k.input(Input::Pressed(Button::A)), [Key::Caret(Dir::Up)]);
    }

    #[test]
    fn enter_keeps_a_terminals_keyboard_open() {
        let mut k = terminal();
        k.tap(Tap::Layer(Layer::Control));
        k.input(Input::Pressed(Button::Menu));
        assert_eq!(k.input(Input::Released(Button::Menu)), [Key::Enter]);
        assert_eq!(k.tap(Tap::Enter), Some(Key::Enter));
        assert!(k.is_open());
        assert_eq!(k.model().layer(), Layer::Control);
        k.input(Input::Pressed(Button::View));
        assert_eq!(k.input(Input::Released(Button::View)), [Key::Close]);
        assert!(!k.is_open());
        // and it is still a terminal's when it opens again
        k.open();
        k.tap(Tap::Layer(Layer::Control));
        assert_eq!(k.model().layer(), Layer::Control);
    }

    /// Every width a terminal's strip has: the lit key's label stays inside its frame, and the
    /// strip inside the window.
    #[test]
    fn a_terminals_words_stay_in_their_frames() {
        for width in 440..1300 {
            let width = width as f32;
            let fit = Fit::within(width, true);
            for label in LAYOUT.iter().flatten().flatten() {
                let letter = label_size(label, fit.key_w) / 2.;
                let long = label.chars().count() as f32 * letter;
                assert!(long <= fit.key_w - FRAME, "{label} at {width}: {fit:?}");
            }
            let used = 2. * (5. * fit.key_w + 4. * KEY_GAP)
                + fit.spacing
                + if fit.hints { CENTRE_W + fit.spacing } else { 0. }
                + if fit.sides {
                    2. * (SIDE_W + fit.spacing)
                } else {
                    0.
                };
            assert!(used <= width, "{width}: {fit:?} {used}");
        }
        // the sticks' squares go last, and a text field's keyboard keeps them
        assert!(Fit::within(640., true).sides && !Fit::within(600., true).sides);
        assert!(Fit::within(560., false).sides);
        // as large as it can be
        assert_eq!(label_size("home", KEY_W), 24.);
    }

    #[test]
    fn the_lit_key_is_bold_whatever_its_word() {
        for label in ["e", "^C", "home", "pgup"] {
            for width in [WORD_KEY_W, KEY_W] {
                assert_eq!(face(label, width, Some(Half::Left)).font(), fonts::MONO_BOLD);
                assert_eq!(face(label, width, None).font(), fonts::MONO);
            }
        }
    }

    // apply

    #[test]
    fn a_field_has_no_use_for_a_terminals_keys() {
        let (mut v, mut c) = (String::from("moon"), 2);
        for key in [Key::Control('c'), Key::Named(Named::Delete)] {
            assert_eq!(apply(&key, &mut v, &mut c), Applied::Nothing);
        }
        assert_eq!((v.as_str(), c), ("moon", 2));
    }

    #[test]
    fn apply_edits_at_the_caret() {
        let mut v = String::from("moonlake");
        let mut c = 4;
        assert_eq!(apply(&Key::Text("-".into()), &mut v, &mut c), Applied::Edited);
        assert_eq!((v.as_str(), c), ("moon-lake", 5));
        assert_eq!(apply(&Key::Backspace, &mut v, &mut c), Applied::Edited);
        assert_eq!((v.as_str(), c), ("moonlake", 4));
        apply(&Key::Caret(Dir::Down), &mut v, &mut c);
        assert_eq!(c, 8);
        assert_eq!(apply(&Key::Caret(Dir::Right), &mut v, &mut c), Applied::Nothing);
        apply(&Key::Caret(Dir::Up), &mut v, &mut c);
        assert_eq!(apply(&Key::Backspace, &mut v, &mut c), Applied::Nothing);
        assert_eq!(apply(&Key::Enter, &mut v, &mut c), Applied::Submit);
        assert_eq!(apply(&Key::Close, &mut v, &mut c), Applied::Close);
    }

    #[test]
    fn apply_keeps_to_character_boundaries() {
        let mut v = String::from("a€b");
        let mut c = 3; // inside €
        apply(&Key::Backspace, &mut v, &mut c);
        assert_eq!((v.as_str(), c), ("€b", 0));
        let mut c = v.len();
        apply(&Key::Caret(Dir::Left), &mut v, &mut c);
        apply(&Key::Caret(Dir::Left), &mut v, &mut c);
        assert_eq!(c, 0);
        apply(&Key::Text("£".into()), &mut v, &mut c);
        assert_eq!((v.as_str(), c), ("£€b", 2));
    }
}
