//! Per-controller button maps (`gamepad.controllers`, G12): which evdev key code is which
//! shell button, and which glyphs a pad wears.
//!
//! The reader decodes the Linux gamepad codes by place (`BTN_SOUTH` is A whatever its label),
//! which is what `hid-nintendo`, `xpad` and SDL do too. A map changes three things on top:
//! - codes the default table doesn't know, or gets wrong for a pad: Capture (`BTN_Z` on a
//!   Nintendo pad), back grips (often `BTN_TRIGGER_HAPPY*`, which `xpad` otherwise uses for a
//!   wireless 360's D-pad), or `none` for a code to ignore;
//! - `labels`: face buttons by label, A/B and X/Y swapped on a Nintendo pad;
//! - `layout`: the glyphs chords are shown with (- and + rather than View and Menu).
//!
//! Built in, before any config: Nintendo pads (vendor 057e, or a Nintendo name, as 8BitDo pads
//! in Switch mode report) get Capture on `BTN_Z`, the Nintendo layout, and their top and left
//! buttons by place: `hid-nintendo` sends the top one as `BTN_NORTH` and the left one as
//! `BTN_WEST` (by the gamepad spec), while the default table follows `xpad`, which sends Xbox X
//! (left) as `BTN_X` (the same code as `BTN_NORTH`). Sony's drivers follow the spec too.
//!
//! Both readers of the pads use the same map: this menu's evdev reader, and the pad service,
//! whose gilrs thread feeds the kit. What only gilrs knows (SDL's mapping database, whether the
//! D-pad is a hat) comes in as [`Hw`], so A is the same button in the menu and in the panels. In
//! order: the config's own codes, SDL's line for the pad, the built-ins, the default table.

use std::collections::{BTreeMap, BTreeSet};

use crate::config::schema::GamepadController;

use super::button::Button;
use super::evdev::Node;

const NINTENDO: u16 = 0x057e;
const SONY: u16 = 0x054c;
const BTN_SOUTH: u16 = 0x130;
const BTN_EAST: u16 = 0x131;
const BTN_Z: u16 = 0x135;
const BTN_NORTH: u16 = 0x133;
const BTN_WEST: u16 = 0x134;
/// `BTN_TRIGGER_HAPPY1` to `4`: a wireless 360's D-pad, or extra buttons on a pad whose D-pad
/// is a hat.
const HAPPY_DPAD: std::ops::RangeInclusive<u16> = 0x2c0..=0x2c3;

/// SDL's mapping line for a pad, as gilrs resolved it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sdl {
    /// Key code to button.
    pub keys: BTreeMap<u16, Button>,
    /// Every button the line names, those on an axis or a hat included. A key code the line
    /// doesn't have is never a second one of these.
    pub named: BTreeSet<Button>,
}

/// What gilrs knows about a pad beyond its node.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hw {
    /// Its line in SDL's database, if it has one.
    pub sdl: Option<Sdl>,
    /// Its D-pad is a hat (`ABS_HAT0X`), not keys.
    pub hat: bool,
}

/// Which glyphs a pad wears.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    /// One and Series: View, Menu.
    #[default]
    Xbox,
    /// Back, Start.
    X360,
    /// -, +, Home, Capture; B at the bottom, A on the right.
    Nintendo,
    /// - and +, Home, Capture, with Xbox letters (A at the bottom): many third-party pads.
    PlusMinus,
}

impl Layout {
    pub fn parse(s: &str) -> Option<Layout> {
        match s.trim().to_ascii_lowercase().as_str() {
            "nintendo" | "switch" => Some(Layout::Nintendo),
            "plusminus" | "plus-minus" | "xbox-plus" => Some(Layout::PlusMinus),
            "360" | "x360" | "xbox360" => Some(Layout::X360),
            "xbox" | "one" | "series" => Some(Layout::Xbox),
            _ => None,
        }
    }
}

/// How chords are written for the pad in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Glyphs {
    pub layout: Layout,
    /// The map swaps face buttons by label, so `Button::A` already is the button labelled A.
    pub labels: bool,
}

impl Glyphs {
    /// A button's name as printed on this pad.
    pub fn label(self, b: Button) -> &'static str {
        match self.layout {
            Layout::Nintendo => match b {
                Button::A if !self.labels => "B",
                Button::B if !self.labels => "A",
                Button::X if !self.labels => "Y",
                Button::Y if !self.labels => "X",
                Button::LB => "L",
                Button::RB => "R",
                Button::LT => "ZL",
                Button::RT => "ZR",
                Button::View => "Minus",
                Button::Menu => "Plus",
                Button::Guide => "Home",
                b => b.name(),
            },
            Layout::PlusMinus => match b {
                Button::View => "Minus",
                Button::Menu => "Plus",
                Button::Guide => "Home",
                b => b.name(),
            },
            Layout::X360 => match b {
                Button::View => "Back",
                Button::Menu => "Start",
                b => b.name(),
            },
            Layout::Xbox => b.name(),
        }
    }
}

/// One pad's map, resolved from the built-ins and `gamepad.controllers`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Map {
    /// The built-ins: key code to button. Codes not here use the default table.
    pub keys: BTreeMap<u16, Option<Button>>,
    /// The config's (`gamepad.controllers` buttons): key code to button, `None` to ignore it.
    /// Taken as written, so not face-swapped by `labels`.
    pub own: BTreeMap<u16, Option<Button>>,
    /// What gilrs knows about the pad.
    pub hw: Hw,
    pub glyphs: Glyphs,
}

impl Map {
    /// What a key code means on this pad.
    pub fn key(&self, code: u16, default: impl Fn(u16) -> Option<Button>) -> Option<Button> {
        if let Some(own) = self.own.get(&code) {
            return *own;
        }
        let fallback = || {
            let extra = self.hw.hat && HAPPY_DPAD.contains(&code);
            default(code).filter(|_| !extra)
        };
        let b = match (&self.hw.sdl, self.keys.get(&code)) {
            (Some(sdl), built_in) => match sdl.keys.get(&code) {
                Some(b) => Some(*b),
                None => built_in
                    .copied()
                    .unwrap_or_else(fallback)
                    .filter(|b| !sdl.named.contains(b)),
            },
            (None, Some(mapped)) => *mapped,
            (None, None) => fallback(),
        }?;
        Some(self.face(b))
    }

    /// What a button event of gilrs's means on this pad: `code` when a key sent it (gilrs also
    /// makes button events of hats and analog triggers), `name` what gilrs calls it.
    pub fn gilrs(&self, code: Option<u16>, name: Option<Button>) -> Option<Button> {
        match code {
            Some(code) => self.key(code, super::evdev::key_button),
            None => name.map(|b| self.face(b)),
        }
    }

    /// The face swap of `labels` on a Nintendo pad.
    pub fn face(&self, b: Button) -> Button {
        if !(self.glyphs.labels && self.glyphs.layout == Layout::Nintendo) {
            return b;
        }
        match b {
            Button::A => Button::B,
            Button::B => Button::A,
            Button::X => Button::Y,
            Button::Y => Button::X,
            b => b,
        }
    }
}

/// Some of SDL's lines for Nintendo pads name the face buttons by label (A on the right). The
/// shell goes by place unless `labels` says otherwise, so those are turned around.
fn by_place(sdl: &mut Sdl) {
    let at = |sdl: &Sdl, code| sdl.keys.get(&code).copied();
    if at(sdl, BTN_EAST) == Some(Button::A) && at(sdl, BTN_SOUTH) == Some(Button::B) {
        sdl.keys.insert(BTN_SOUTH, Button::A);
        sdl.keys.insert(BTN_EAST, Button::B);
    }
    if at(sdl, BTN_NORTH) == Some(Button::X) && at(sdl, BTN_WEST) == Some(Button::Y) {
        sdl.keys.insert(BTN_NORTH, Button::Y);
        sdl.keys.insert(BTN_WEST, Button::X);
    }
}

/// Whether a node is a Nintendo-layout pad by its ids or name.
pub fn is_nintendo(node: &Node) -> bool {
    let name = node.name.to_ascii_lowercase();
    node.vendor == NINTENDO
        || ["nintendo", "pro controller", "joy-con", "switch"]
            .iter()
            .any(|n| name.contains(n))
}

/// Whether a `gamepad.controllers` key names this node: `vendor:product` in hex, or a part of
/// its name (any case).
pub fn matches(key: &str, node: &Node) -> bool {
    let key = key.trim();
    if let Some((v, p)) = key.split_once(':')
        && let (Ok(v), Ok(p)) = (
            u16::from_str_radix(v.trim(), 16),
            u16::from_str_radix(p.trim(), 16),
        )
    {
        return v == node.vendor && p == node.product;
    }
    !key.is_empty() && node.name.to_ascii_lowercase().contains(&key.to_ascii_lowercase())
}

/// The map of `node`: the built-ins, then every matching `gamepad.controllers` entry (an id
/// match after the name matches, so the more exact one wins). Bad entries are left out, with
/// their reasons in the second value.
pub fn resolve(node: &Node, controllers: &BTreeMap<String, GamepadController>) -> (Map, Vec<String>) {
    resolve_with(node, Hw::default(), controllers)
}

/// [`resolve`] with what gilrs knows about the pad.
pub fn resolve_with(
    node: &Node,
    hw: Hw,
    controllers: &BTreeMap<String, GamepadController>,
) -> (Map, Vec<String>) {
    let mut map = Map { hw, ..Map::default() };
    let mut bad = Vec::new();
    if node.vendor == 0x28de || node.is_360() {
        map.glyphs.layout = Layout::X360;
    }
    if is_nintendo(node) {
        map.glyphs.layout = Layout::Nintendo;
        map.keys.insert(BTN_Z, Some(Button::Capture));
        map.keys.insert(BTN_NORTH, Some(Button::Y));
        map.keys.insert(BTN_WEST, Some(Button::X));
        if let Some(sdl) = &mut map.hw.sdl {
            by_place(sdl);
        }
    }
    if node.vendor == SONY {
        map.keys.insert(BTN_NORTH, Some(Button::Y));
        map.keys.insert(BTN_WEST, Some(Button::X));
    }
    let mut hits: Vec<(&String, &GamepadController)> =
        controllers.iter().filter(|(k, _)| matches(k, node)).collect();
    hits.sort_by_key(|(k, _)| k.contains(':'));
    for (key, c) in hits {
        if !c.layout.is_empty() {
            match Layout::parse(&c.layout) {
                Some(l) => map.glyphs.layout = l,
                None => bad.push(format!("{key}: unknown layout \"{}\"", c.layout)),
            }
        }
        map.glyphs.labels = c.labels;
        for (code, button) in &c.buttons {
            let Some(code) = parse_code(code) else {
                bad.push(format!("{key}: unknown key code \"{code}\""));
                continue;
            };
            if button.trim().eq_ignore_ascii_case("none") {
                map.own.insert(code, None);
            } else if let Some(b) = Button::parse(button) {
                map.own.insert(code, Some(b));
            } else {
                bad.push(format!("{key}: unknown button \"{button}\""));
            }
        }
    }
    (map, bad)
}

/// The names of the key codes a pad sends (`linux/input-event-codes.h`).
const NAMES: &[(&str, u16)] = &[
    ("BTN_TRIGGER", 0x120),
    ("BTN_THUMB", 0x121),
    ("BTN_THUMB2", 0x122),
    ("BTN_TOP", 0x123),
    ("BTN_TOP2", 0x124),
    ("BTN_PINKIE", 0x125),
    ("BTN_BASE", 0x126),
    ("BTN_BASE2", 0x127),
    ("BTN_BASE3", 0x128),
    ("BTN_BASE4", 0x129),
    ("BTN_BASE5", 0x12a),
    ("BTN_BASE6", 0x12b),
    ("BTN_DEAD", 0x12f),
    ("BTN_SOUTH", 0x130),
    ("BTN_A", 0x130),
    ("BTN_EAST", 0x131),
    ("BTN_B", 0x131),
    ("BTN_C", 0x132),
    ("BTN_NORTH", 0x133),
    ("BTN_X", 0x133),
    ("BTN_WEST", 0x134),
    ("BTN_Y", 0x134),
    ("BTN_Z", 0x135),
    ("BTN_TL", 0x136),
    ("BTN_TR", 0x137),
    ("BTN_TL2", 0x138),
    ("BTN_TR2", 0x139),
    ("BTN_SELECT", 0x13a),
    ("BTN_START", 0x13b),
    ("BTN_MODE", 0x13c),
    ("BTN_THUMBL", 0x13d),
    ("BTN_THUMBR", 0x13e),
    ("BTN_DPAD_UP", 0x220),
    ("BTN_DPAD_DOWN", 0x221),
    ("BTN_DPAD_LEFT", 0x222),
    ("BTN_DPAD_RIGHT", 0x223),
    ("BTN_GRIPL", 0x224),
    ("BTN_GRIPR", 0x225),
    ("BTN_GRIPL2", 0x226),
    ("BTN_GRIPR2", 0x227),
];

/// A key code's name, as `gamepad.controllers` writes it.
pub fn code_name(code: u16) -> String {
    if (0x2c0..0x2c0 + 40).contains(&code) {
        return format!("BTN_TRIGGER_HAPPY{}", code - 0x2c0 + 1);
    }
    // the gamepad spec's names first (BTN_SOUTH over BTN_A)
    match NAMES.iter().find(|(_, c)| *c == code) {
        Some((n, _)) => (*n).to_owned(),
        None => format!("{code:#x}"),
    }
}

/// The key codes that are `b` on a pad with `map` (codes 0x100 to 0x2ff).
pub fn codes_of(map: &Map, b: Button) -> Vec<u16> {
    (0x100..=0x2ffu16)
        .filter(|c| map.key(*c, super::evdev::key_button) == Some(b))
        .collect()
}

/// A node's `gamepad.controllers` key: its ids.
pub fn key_of(node: &Node) -> String {
    format!("{:04x}:{:04x}", node.vendor, node.product)
}

/// A key code from its name (`BTN_START`, `BTN_TRIGGER_HAPPY3`), `0x13b`, or `315`.
pub fn parse_code(s: &str) -> Option<u16> {
    let s = s.trim();
    let up = s.to_ascii_uppercase();
    if let Some(n) = up.strip_prefix("BTN_TRIGGER_HAPPY") {
        let n: u16 = n.parse().ok()?;
        return (1..=40).contains(&n).then_some(0x2c0 + n - 1);
    }
    if let Some((_, c)) = NAMES.iter().find(|(n, _)| *n == up) {
        return Some(*c);
    }
    if let Some(h) = up.strip_prefix("0X") {
        return u16::from_str_radix(h, 16).ok().filter(|c| *c <= 0x2ff);
    }
    s.parse::<u16>().ok().filter(|c| *c <= 0x2ff)
}
