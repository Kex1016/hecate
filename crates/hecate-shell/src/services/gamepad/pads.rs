//! The pads themselves (plan part 1): one thread runs `gilrs` (SDL's mapping database, 360 and
//! One pads wired, over Bluetooth or a wireless adapter) and hands its events to the service.
//!
//! For each pad the service keeps its kind, connection, player number, battery and device
//! nodes ([`Pad`]). Battery comes from the pad's `power_supply` in sysfs through gilrs, which
//! is what `xpadneo` and `xpad` feed and UPower reads. The 360's ring LED is set to the player
//! number through the `xpad` LED class, and [`Command::Rumble`] plays a short rumble.
//!
//! Events are published raw (no dead zone, no repeat): the kit's pad layer does that. Sticks
//! are -1..1 with y growing down (gilrs reports up as positive), triggers 0..1.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use super::nodes::{self, PadNode, Roots, VALVE};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    Input(PadEvent),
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
}

/// What the service asks the thread.
#[derive(Debug)]
pub enum ToPads {
    Rumble { pad: Option<PadId>, ms: u32 },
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

/// Runs gilrs until `stop`. Started by the service; ends when the service stops.
pub fn spawn(
    out: mpsc::UnboundedSender<FromPads>,
    commands: std::sync::mpsc::Receiver<ToPads>,
    stop: Arc<AtomicBool>,
) {
    let spawned = std::thread::Builder::new()
        .name("hecate-pads".into())
        .spawn(move || run(out, commands, stop));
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
        })
        .collect()
}

fn run(
    out: mpsc::UnboundedSender<FromPads>,
    commands: std::sync::mpsc::Receiver<ToPads>,
    stop: Arc<AtomicBool>,
) {
    // gilrs's state must stay on: its hat filter turns a hat back at the centre into the D-pad
    // release only for an arm its state has as pressed. Without it a D-pad that is a hat (xpad,
    // every XInput dongle) never comes up, and the kit repeats the direction for ever.
    let mut gilrs = match gilrs::GilrsBuilder::new().build() {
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
    let mut pads = snapshot(&gilrs);
    let _ = out.send(FromPads::Pads(pads.clone()));
    let mut effects: Vec<(gilrs::ff::Effect, Instant)> = Vec::new();
    let mut last_battery = Instant::now();
    let mut hats: BTreeMap<(PadId, bool), Option<Button>> = BTreeMap::new();
    while !stop.load(Ordering::Relaxed) {
        while let Ok(cmd) = commands.try_recv() {
            match cmd {
                ToPads::Rumble { pad, ms } => {
                    if let Some(e) = rumble(&mut gilrs, pad, ms) {
                        effects.push((e, Instant::now() + Duration::from_millis(ms as u64 + 100)));
                    }
                }
            }
        }
        effects.retain(|(_, until)| *until > Instant::now());
        let Some(ev) = gilrs.next_event_blocking(Some(Duration::from_millis(50))) else {
            if last_battery.elapsed() > Duration::from_secs(30) {
                last_battery = Instant::now();
                let now = snapshot(&gilrs);
                if now != pads {
                    pads = now;
                    let _ = out.send(FromPads::Pads(pads.clone()));
                }
            }
            continue;
        };
        let at = Instant::now();
        let pad = PadId(ev.id.into());
        use gilrs::EventType as E;
        let inputs: Vec<Input> = match ev.event {
            E::ButtonPressed(b, _) => button(b).map(Input::Pressed).into_iter().collect(),
            E::ButtonReleased(b, _) => button(b).map(Input::Released).into_iter().collect(),
            E::ButtonChanged(gilrs::Button::LeftTrigger2, v, _) => vec![Input::Axis(Axis::LT, v)],
            E::ButtonChanged(gilrs::Button::RightTrigger2, v, _) => vec![Input::Axis(Axis::RT, v)],
            E::AxisChanged(a @ (gilrs::Axis::DPadX | gilrs::Axis::DPadY), v, _) => {
                hat(hats.entry((pad, a == gilrs::Axis::DPadY)).or_default(), a, v)
            }
            E::AxisChanged(a, v, _) => axis(a, v).map(|(a, v)| Input::Axis(a, v)).into_iter().collect(),
            E::Connected | E::Disconnected => {
                hats.retain(|(p, _), _| *p != pad);
                pads = snapshot(&gilrs);
                let _ = out.send(FromPads::Pads(pads.clone()));
                Vec::new()
            }
            _ => Vec::new(),
        };
        for input in inputs {
            if out.send(FromPads::Input(PadEvent { pad, input, at })).is_err() {
                return;
            }
        }
    }
}

fn rumble(gilrs: &mut gilrs::Gilrs, pad: Option<PadId>, ms: u32) -> Option<gilrs::ff::Effect> {
    use gilrs::ff::{BaseEffect, BaseEffectType, EffectBuilder, Replay, Ticks};
    let ids: Vec<gilrs::GamepadId> = gilrs
        .gamepads()
        .filter(|(id, g)| g.is_ff_supported() && pad.is_none_or(|p| p.0 == usize::from(*id)))
        .map(|(id, _)| id)
        .collect();
    if ids.is_empty() {
        return None;
    }
    let effect = EffectBuilder::new()
        .add_effect(BaseEffect {
            kind: BaseEffectType::Strong { magnitude: 40_000 },
            scheduling: Replay {
                play_for: Ticks::from_ms(ms),
                ..Default::default()
            },
            envelope: Default::default(),
        })
        .gamepads(&ids)
        .finish(gilrs)
        .map_err(|e| tracing::debug!("gamepad: rumble: {e}"))
        .ok()?;
    effect
        .play()
        .map_err(|e| tracing::debug!("gamepad: rumble: {e}"))
        .ok()?;
    Some(effect)
}

/// Every pad node sysfs knows, for the owner check and for [`assemble`].
pub fn nodes(roots: &Roots) -> Vec<PadNode> {
    nodes::scan(roots)
}
