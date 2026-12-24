//! The pads themselves (plan part 1): one thread runs `gilrs` (SDL's mapping database, 360 and
//! One pads wired, over Bluetooth or a wireless adapter) and hands its events to the service.
//!
//! For each pad the service keeps its kind, connection, player number, battery and device
//! nodes ([`Pad`]). Battery comes from the pad's `power_supply` in sysfs through gilrs, which
//! is what `xpadneo` and `xpad` feed and UPower reads. The 360's ring LED is set to the player
//! number through the `xpad` LED class, and [`rumble`] plays a short rumble.
//!
//! Nothing here polls: with no pad, or one lying still, the threads sleep. So gilrs runs without
//! its force feedback, whose thread ticks every 50 ms whether an effect plays or not.
//!
//! Events are published raw (no dead zone, no repeat): the kit's pad layer does that. Sticks
//! are -1..1 with y growing down (gilrs reports up as positive), triggers 0..1.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use super::filter::menu_button;
use super::hotplug::Bell;
use super::nodes::{self, PadNode, Roots, VALVE};
use crate::panels::gamepad::menu::mapping::{Hw, Sdl};

/// A pad's buttons, by the kit's names (`haiiro_iced::pad::Button`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Button {
    A,
    B,
    X,
    Y,
    LB,
    RB,
    LT,
    RT,
    /// Back on a 360.
    View,
    /// Start on a 360.
    Menu,
    Guide,
    LStick,
    RStick,
    Up,
    Down,
    Left,
    Right,
}

/// A pad's axes. Sticks -1..1 with y growing down, triggers 0..1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Axis {
    LeftX,
    LeftY,
    RightX,
    RightY,
    LT,
    RT,
}

/// One input from a pad.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    Pressed(Button),
    Released(Button),
    Axis(Axis, f32),
}

/// One input as the gilrs thread reads it, before the pad's map
/// ([`crate::panels::gamepad::menu::mapping`]) says which button it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RawInput {
    Button {
        /// The key code, when a key sent it: gilrs also makes button events of a hat and of
        /// analog triggers.
        code: Option<u16>,
        /// What gilrs calls it.
        name: Option<Button>,
        pressed: bool,
    },
    Axis(Axis, f32),
}

/// One [`RawInput`] from one pad, when it happened.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RawEvent {
    pub pad: PadId,
    pub input: RawInput,
    pub at: Instant,
}

/// One input from one pad, when it happened.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PadEvent {
    pub pad: PadId,
    pub input: Input,
    pub at: Instant,
}

/// A pad, for as long as it is connected (gilrs's id).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PadId(pub usize);

/// Which glyphs to draw: a 360 has Back/Start where a One has View/Menu.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    #[default]
    X360,
    One,
}

impl Kind {
    /// From the USB ids: Microsoft's One and Series pads are `One`; everything else (360 pads,
    /// the many third-party pads `xpad` drives as a 360, Steam's virtual pad) is `X360`.
    pub fn from_ids(vendor: u16, product: u16) -> Kind {
        const ONE: &[u16] = &[
            0x02d1, 0x02dd, 0x02e0, 0x02e3, 0x02ea, 0x02fd, 0x0b00, 0x0b05, 0x0b12, 0x0b13, 0x0b20, 0x0b22,
        ];
        if vendor == 0x045e && ONE.contains(&product) {
            Kind::One
        } else {
            Kind::X360
        }
    }
}

/// How it is connected.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Connection {
    #[default]
    Wired,
    Bluetooth,
    /// A 360 wireless receiver or a One wireless adapter.
    Adapter,
    /// Steam's virtual pad.
    Virtual,
}

impl Connection {
    pub fn of(node: &PadNode) -> Connection {
        // 360 wireless receiver (xpad names its pads "Xbox 360 Wireless Receiver"); One adapters.
        const ADAPTERS: &[u16] = &[0x0291, 0x0719, 0x02e6, 0x02fe, 0x091e];
        if node.is_steam_virtual() {
            Connection::Virtual
        } else if node.is_bluetooth() {
            Connection::Bluetooth
        } else if (node.vendor == 0x045e && ADAPTERS.contains(&node.product))
            || node.name.contains("Wireless Receiver")
        {
            Connection::Adapter
        } else {
            Connection::Wired
        }
    }
}

/// Battery, as the kernel reports it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Battery {
    #[default]
    Unknown,
    /// No battery: a wired pad.
    Wired,
    Discharging(u8),
    Charging(u8),
    Full,
}

/// One connected pad.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pad {
    pub id: PadId,
    pub name: String,
    pub kind: Kind,
    pub connection: Connection,
    /// 1, 2, ...: the lowest number free when it connected.
    pub player: u8,
    pub battery: Battery,
    pub vendor: u16,
    pub product: u16,
    /// Its `eventN` node first, then `jsN` and `hidrawN`. Empty when sysfs had no match.
    pub nodes: Vec<PathBuf>,
    /// Steam's virtual pad: it mirrors a real pad while a Proton game or Big Picture runs.
    pub steam_virtual: bool,
    pub rumble: bool,
}

impl Pad {
    /// Its `eventN` node, for `EVIOCGRAB`.
    pub fn event_node(&self) -> Option<&Path> {
        self.nodes.first().map(PathBuf::as_path)
    }
}

/// What the gilrs thread tells the service.
#[derive(Debug)]
pub enum FromPads {
    /// gilrs couldn't start (no udev, ...).
    Failed(String),
    /// The pads now (after a hotplug or a battery change).
    Pads(Vec<RawPad>),
    Input(RawEvent),
}

/// A pad as gilrs sees it; the service adds nodes and the player number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawPad {
    pub id: PadId,
    pub name: String,
    pub os_name: String,
    pub vendor: u16,
    pub product: u16,
    pub battery: Battery,
    pub rumble: bool,
    /// Its line in SDL's database and its hat, for the map both readers share.
    pub hw: Hw,
}

/// Map gilrs's button.
pub fn button(b: gilrs::Button) -> Option<Button> {
    use gilrs::Button as G;
    Some(match b {
        G::South => Button::A,
        G::East => Button::B,
        G::West => Button::X,
        G::North => Button::Y,
        G::LeftTrigger => Button::LB,
        G::RightTrigger => Button::RB,
        G::LeftTrigger2 => Button::LT,
        G::RightTrigger2 => Button::RT,
        G::Select => Button::View,
        G::Start => Button::Menu,
        G::Mode => Button::Guide,
        G::LeftThumb => Button::LStick,
        G::RightThumb => Button::RStick,
        G::DPadUp => Button::Up,
        G::DPadDown => Button::Down,
        G::DPadLeft => Button::Left,
        G::DPadRight => Button::Right,
        _ => return None,
    })
}

/// `EV_KEY`: gilrs packs an event's type above its code.
const EV_KEY: u32 = 0x01;

/// The key code in one of gilrs's packed codes, `None` for an axis or a hat.
pub fn key_code(packed: u32) -> Option<u16> {
    (packed >> 16 == EV_KEY).then_some((packed & 0xffff) as u16)
}

const BUTTONS: [gilrs::Button; 17] = [
    gilrs::Button::South,
    gilrs::Button::East,
    gilrs::Button::West,
    gilrs::Button::North,
    gilrs::Button::LeftTrigger,
    gilrs::Button::RightTrigger,
    gilrs::Button::LeftTrigger2,
    gilrs::Button::RightTrigger2,
    gilrs::Button::Select,
    gilrs::Button::Start,
    gilrs::Button::Mode,
    gilrs::Button::LeftThumb,
    gilrs::Button::RightThumb,
    gilrs::Button::DPadUp,
    gilrs::Button::DPadDown,
    gilrs::Button::DPadLeft,
    gilrs::Button::DPadRight,
];

/// What the shared map needs from gilrs: `code_of` is each button's packed code, `sdl` whether
/// they come from SDL's database (else gilrs's own defaults, which know no more than the
/// shell's), `dpad_axis` whether the pad has a hat nobody mapped.
pub fn hardware(code_of: impl Fn(gilrs::Button) -> Option<u32>, sdl: bool, dpad_axis: bool) -> Hw {
    let mut line = Sdl::default();
    let mut hat = dpad_axis;
    for g in BUTTONS {
        let (Some(packed), Some(b)) = (code_of(g), button(g)) else {
            continue;
        };
        let b = menu_button(b);
        line.named.insert(b);
        match key_code(packed) {
            Some(code) => {
                line.keys.insert(code, b);
            }
            None => hat |= b.is_direction(),
        }
    }
    Hw {
        sdl: sdl.then_some(line),
        hat,
    }
}

/// A hat gilrs could not turn into D-pad buttons (it does that only when the mapping names all
/// four hat directions or none) comes as `DPadX`/`DPadY` axes, -1, 0 or 1 with up positive.
/// Turns a change of one into the D-pad presses and releases it means. `held` is the arm of
/// that axis held now.
pub fn hat(held: &mut Option<Button>, a: gilrs::Axis, value: f32) -> Vec<Input> {
    use gilrs::Axis as G;
    let now = match a {
        G::DPadX if value >= 0.5 => Some(Button::Right),
        G::DPadX if value <= -0.5 => Some(Button::Left),
        G::DPadY if value >= 0.5 => Some(Button::Up),
        G::DPadY if value <= -0.5 => Some(Button::Down),
        G::DPadX | G::DPadY => None,
        _ => return Vec::new(),
    };
    if now == *held {
        return Vec::new();
    }
    let mut out: Vec<Input> = held.take().map(Input::Released).into_iter().collect();
    out.extend(now.map(Input::Pressed));
    *held = now;
    out
}

/// Map gilrs's axis, flipping y so it grows down.
pub fn axis(a: gilrs::Axis, value: f32) -> Option<(Axis, f32)> {
    use gilrs::Axis as G;
    Some(match a {
        G::LeftStickX => (Axis::LeftX, value),
        G::LeftStickY => (Axis::LeftY, -value),
        G::RightStickX => (Axis::RightX, value),
        G::RightStickY => (Axis::RightY, -value),
        G::LeftZ => (Axis::LT, value.max(0.0)),
        G::RightZ => (Axis::RT, value.max(0.0)),
        _ => return None,
    })
}

fn battery(p: gilrs::PowerInfo) -> Battery {
    match p {
        gilrs::PowerInfo::Unknown => Battery::Unknown,
        gilrs::PowerInfo::Wired => Battery::Wired,
        gilrs::PowerInfo::Discharging(n) => Battery::Discharging(n),
        gilrs::PowerInfo::Charging(n) => Battery::Charging(n),
        gilrs::PowerInfo::Charged => Battery::Full,
    }
}

/// Give each pad its nodes and player number. `before` keeps players stable across updates.
pub fn assemble(raw: &[RawPad], nodes: &[PadNode], before: &[Pad]) -> Vec<Pad> {
    let mut taken: BTreeSet<usize> = BTreeSet::new();
    let players: BTreeMap<PadId, u8> = before.iter().map(|p| (p.id, p.player)).collect();
    let mut used: BTreeSet<u8> = raw.iter().filter_map(|r| players.get(&r.id).copied()).collect();
    let mut out = Vec::new();
    for r in raw {
        let node = nodes.iter().enumerate().find(|(i, n)| {
            !taken.contains(i)
                && n.vendor == r.vendor
                && n.product == r.product
                && (n.name == r.os_name || n.name == r.name)
        });
        let node = node.or_else(|| {
            nodes
                .iter()
                .enumerate()
                .find(|(i, n)| !taken.contains(i) && n.vendor == r.vendor && n.product == r.product)
        });
        let (nodes_of, connection, steam_virtual) = match node {
            Some((i, n)) => {
                taken.insert(i);
                (
                    n.all().map(Path::to_owned).collect(),
                    Connection::of(n),
                    n.is_steam_virtual(),
                )
            }
            None => (Vec::new(), Connection::Wired, r.vendor == VALVE),
        };
        let player = match players.get(&r.id) {
            Some(p) => *p,
            None => {
                let p = (1..=u8::MAX).find(|p| !used.contains(p)).unwrap_or(u8::MAX);
                used.insert(p);
                p
            }
        };
        out.push(Pad {
            id: r.id,
            name: r.name.clone(),
            kind: Kind::from_ids(r.vendor, r.product),
            connection,
            player,
            battery: r.battery,
            vendor: r.vendor,
            product: r.product,
            nodes: nodes_of,
            steam_virtual,
            rumble: r.rumble,
        });
    }
    out
}

/// Light the 360 ring LED for `player` (1-4): `xpad`'s LED class takes 6-9 for "player N on".
/// Needs write access to the LED, which a plain user usually lacks: best effort.
pub fn set_led(roots: &Roots, node: &Path, player: u8) {
    if !(1..=4).contains(&player) {
        return;
    }
    let Some(event) = node.file_name() else {
        return;
    };
    let Ok(input) = std::fs::canonicalize(roots.sys.join("class/input").join(event).join("device")) else {
        return;
    };
    // inputM's parent is the USB interface; xpad's LED hangs off it as leds/xpadN.
    let Some(iface) = input.parent() else {
        return;
    };
    let Ok(leds) = std::fs::read_dir(iface.join("leds")) else {
        return;
    };
    for led in leds.flatten() {
        if led.file_name().to_string_lossy().starts_with("xpad") {
            let value = (player + 5).to_string();
            if let Err(e) = std::fs::write(led.path().join("brightness"), value) {
                tracing::debug!("gamepad: ring LED {}: {e}", led.path().display());
            }
        }
    }
}

/// How often to look at the batteries. A battery sends no event through gilrs.
pub const BATTERY: Duration = Duration::from_secs(30);

/// How long to wait for the pads, `since` the last look at the batteries. The wait always ends:
/// the thread also has to see that the service stopped.
pub fn wait(since: Duration) -> Duration {
    BATTERY.saturating_sub(since).max(Duration::from_secs(1))
}

/// Runs gilrs until nobody reads `out` any more (seen at the next event, or within [`BATTERY`]).
pub fn spawn(out: mpsc::UnboundedSender<FromPads>) {
    let spawned = std::thread::Builder::new()
        .name("hecate-pads".into())
        .spawn(move || run(out));
    if let Err(e) = spawned {
        tracing::warn!("gamepad: can't start the pad thread: {e}");
    }
}

fn snapshot(gilrs: &gilrs::Gilrs) -> Vec<RawPad> {
    gilrs
        .gamepads()
        .map(|(id, g)| RawPad {
            id: PadId(id.into()),
            name: g.name().to_owned(),
            os_name: g.os_name().to_owned(),
            vendor: g.vendor_id().unwrap_or(0),
            product: g.product_id().unwrap_or(0),
            battery: battery(g.power_info()),
            rumble: g.is_ff_supported(),
            hw: hardware(
                |b| g.button_code(b).map(|c| c.into_u32()),
                g.mapping_source() == gilrs::MappingSource::SdlMappings,
                g.axis_code(gilrs::Axis::DPadX).is_some(),
            ),
        })
        .collect()
}

/// The next event worth passing on, `None` after `limit` or when a filter drops it. Left to do its
/// default filters itself, gilrs waits on after each event they drop, the whole limit again, and a
/// stick that never quite lies still then keeps the thread from everything else.
fn next_event(gilrs: &mut gilrs::Gilrs, limit: Duration) -> Option<gilrs::Event> {
    use gilrs::ev::filter::{Filter, Jitter, axis_dpad_to_button, deadzone};
    let ev = gilrs
        .next_event_blocking(Some(limit))
        .filter_ev(&axis_dpad_to_button, gilrs)
        .filter_ev(&Jitter::new(), gilrs)
        .filter_ev(&deadzone, gilrs)
        .filter(|ev| !ev.is_dropped())?;
    // The state must stay up to date: the hat filter turns a hat back at the centre into the D-pad
    // release only for an arm the state has as pressed. Without it a D-pad that is a hat (xpad,
    // every XInput dongle) never comes up, and the kit repeats the direction for ever.
    gilrs.update(&ev);
    Some(ev)
}

fn run(out: mpsc::UnboundedSender<FromPads>) {
    // [`next_event`] does the filters and the state.
    let built = gilrs::GilrsBuilder::new()
        .with_force_feedback(false)
        .with_default_filters(false)
        .set_update_state(false)
        .build();
    let mut gilrs = match built {
        Ok(g) => g,
        Err(gilrs::Error::NotImplemented(g)) => {
            let _ = out.send(FromPads::Failed("gilrs: no pad support on this platform".into()));
            g
        }
        Err(e) => {
            let _ = out.send(FromPads::Failed(format!("gilrs: {e}")));
            return;
        }
    };
    let bell = Bell::find();
    if bell.is_empty() {
        tracing::warn!(
            "gamepad: can't reach gilrs's hotplug queue, one of two pads plugged in together may be missed"
        );
    }
    let mut pads = snapshot(&gilrs);
    let _ = out.send(FromPads::Pads(pads.clone()));
    let mut last_battery = Instant::now();
    let mut hats: BTreeMap<(PadId, bool), Option<Button>> = BTreeMap::new();
    while !out.is_closed() {
        if last_battery.elapsed() >= BATTERY {
            last_battery = Instant::now();
            let now = snapshot(&gilrs);
            if now != pads {
                pads = now;
                let _ = out.send(FromPads::Pads(pads.clone()));
            }
        }
        // A pad plugged in or pulled out ends the wait too: gilrs watches udev.
        let Some(ev) = next_event(&mut gilrs, wait(last_battery.elapsed())) else {
            continue;
        };
        let at = Instant::now();
        let pad = PadId(ev.id.into());
        use gilrs::EventType as E;
        let hat_pad = |code: gilrs::ev::Code, b: gilrs::Button| {
            // gilrs's hat filter gives its D-pad presses a key code the pad has no key for
            let hat = b.is_dpad() && pads.iter().any(|p| p.id == pad && p.hw.hat);
            key_code(code.into_u32()).filter(|_| !hat)
        };
        let inputs: Vec<RawInput> = match ev.event {
            E::ButtonPressed(b, c) | E::ButtonReleased(b, c) => vec![RawInput::Button {
                code: hat_pad(c, b),
                name: button(b),
                pressed: matches!(ev.event, E::ButtonPressed(..)),
            }],
            E::ButtonChanged(gilrs::Button::LeftTrigger2, v, _) => vec![RawInput::Axis(Axis::LT, v)],
            E::ButtonChanged(gilrs::Button::RightTrigger2, v, _) => vec![RawInput::Axis(Axis::RT, v)],
            E::AxisChanged(a @ (gilrs::Axis::DPadX | gilrs::Axis::DPadY), v, _) => {
                hat(hats.entry((pad, a == gilrs::Axis::DPadY)).or_default(), a, v)
                    .into_iter()
                    .filter_map(|i| match i {
                        Input::Pressed(b) => Some((b, true)),
                        Input::Released(b) => Some((b, false)),
                        Input::Axis(..) => None,
                    })
                    .map(|(b, pressed)| RawInput::Button {
                        code: None,
                        name: Some(b),
                        pressed,
                    })
                    .collect()
            }
            E::AxisChanged(a, v, _) => axis(a, v)
                .map(|(a, v)| RawInput::Axis(a, v))
                .into_iter()
                .collect(),
            E::Connected | E::Disconnected => {
                // Another may have come or gone at the same moment.
                bell.ring();
                hats.retain(|(p, _), _| *p != pad);
                pads = snapshot(&gilrs);
                let _ = out.send(FromPads::Pads(pads.clone()));
                Vec::new()
            }
            _ => Vec::new(),
        };
        for input in inputs {
            if out.send(FromPads::Input(RawEvent { pad, input, at })).is_err() {
                return;
            }
        }
    }
}

/// The event nodes to rumble: `pad`'s, or every pad's that can.
pub fn rumble_nodes(pads: &[Pad], pad: Option<PadId>) -> impl Iterator<Item = &Path> {
    pads.iter()
        .filter(move |p| p.rumble && pad.is_none_or(|id| p.id == id))
        .filter_map(Pad::event_node)
}

/// Rumble the pad behind `node` for `ms`. Blocks until it is over: the kernel stops an effect
/// when the descriptor that made it closes.
pub fn rumble(node: &Path, ms: u16) -> std::io::Result<()> {
    use evdev::{FFEffectData, FFEffectKind, FFReplay, FFTrigger};
    let mut dev = evdev::Device::open(node)?;
    let mut effect = dev.upload_ff_effect(FFEffectData {
        direction: 0,
        trigger: FFTrigger::default(),
        replay: FFReplay { length: ms, delay: 0 },
        kind: FFEffectKind::Rumble {
            strong_magnitude: 40_000,
            weak_magnitude: 0,
        },
    })?;
    effect.play(1)?;
    std::thread::sleep(Duration::from_millis(u64::from(ms) + 100));
    Ok(())
}

/// [`rumble`] without waiting for it, on a thread that ends with it.
pub fn start_rumble(node: PathBuf, ms: u16) {
    let spawned = std::thread::Builder::new()
        .name("hecate-rumble".into())
        .spawn(move || {
            if let Err(e) = rumble(&node, ms) {
                tracing::debug!("gamepad: rumble {}: {e}", node.display());
            }
        });
    if let Err(e) = spawned {
        tracing::debug!("gamepad: can't start a rumble: {e}");
    }
}

/// Every pad node sysfs knows, for the owner check and for [`assemble`].
pub fn nodes(roots: &Roots) -> Vec<PadNode> {
    nodes::scan(roots)
}
