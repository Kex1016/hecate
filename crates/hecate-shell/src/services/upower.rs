//! UPower on the system bus, replacing Quickshell's `UPower` and `services/Battery.qml`: the
//! display device (the laptop battery, summed), every device (wireless mice, headsets, game
//! pads report their batteries here too) and whether the machine runs on battery.
//!
//! The battery warnings of `Battery.qml` (low, critical, full, automatic suspend) are
//! [`alerts`]: plain rules on two readings. With [`Command::Alerts`] on, the service fires them
//! itself (a notification over D-Bus, suspend behind the lock); it is off by default so the QML
//! shell's `Battery.qml` and this never both warn. Whoever switches the battery UI to native
//! turns it on.
//!
//! It also follows what else the Power page and the lid need from the same daemon family: the
//! lid (`LidIsPresent`, `LidIsClosed`), a battery's charge limit, and power-profiles-daemon,
//! whose object sits under UPower's own path.

use std::collections::BTreeMap;

use futures::StreamExt;
use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, Value};

use super::dbus;
use super::hub::{Backoff, Io, Service, Status, bus};
use super::value::{self, Props, PropsExt};
use crate::config::Config;
use crate::panels::lock::sleep;

const DEST: &str = "org.freedesktop.UPower";
const PATH: &str = "/org/freedesktop/UPower";
const IFACE: &str = "org.freedesktop.UPower";
const DEVICE: &str = "org.freedesktop.UPower.Device";
const PROFILES: &str = "org.freedesktop.UPower.PowerProfiles";
const PROFILES_PATH: &str = "/org/freedesktop/UPower/PowerProfiles";

/// UPower's `Type`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Unknown,
    LinePower,
    Battery,
    Ups,
    Monitor,
    Mouse,
    Keyboard,
    Pda,
    Phone,
    MediaPlayer,
    Tablet,
    Computer,
    GamingInput,
    Pen,
    Touchpad,
    Modem,
    Network,
    Headset,
    Speakers,
    Headphones,
    Video,
    OtherAudio,
    RemoteControl,
    Printer,
    Scanner,
    Camera,
    Wearable,
    Toy,
    BluetoothGeneric,
}

impl Kind {
    pub fn from_u32(n: u32) -> Kind {
        use Kind::*;
        const ALL: [Kind; 29] = [
            Unknown,
            LinePower,
            Battery,
            Ups,
            Monitor,
            Mouse,
            Keyboard,
            Pda,
            Phone,
            MediaPlayer,
            Tablet,
            Computer,
            GamingInput,
            Pen,
            Touchpad,
            Modem,
            Network,
            Headset,
            Speakers,
            Headphones,
            Video,
            OtherAudio,
            RemoteControl,
            Printer,
            Scanner,
            Camera,
            Wearable,
            Toy,
            BluetoothGeneric,
        ];
        ALL.get(n as usize).copied().unwrap_or(Unknown)
    }
}

/// UPower's `State`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Charge {
    #[default]
    Unknown,
    Charging,
    Discharging,
    Empty,
    FullyCharged,
    PendingCharge,
    PendingDischarge,
}

impl Charge {
    pub fn from_u32(n: u32) -> Charge {
        match n {
            1 => Charge::Charging,
            2 => Charge::Discharging,
            3 => Charge::Empty,
            4 => Charge::FullyCharged,
            5 => Charge::PendingCharge,
            6 => Charge::PendingDischarge,
            _ => Charge::Unknown,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Device {
    pub path: String,
    pub native_path: String,
    pub kind: Kind,
    pub model: String,
    pub vendor: String,
    pub serial: String,
    /// Powers the machine (a laptop battery), as opposed to a peripheral's.
    pub power_supply: bool,
    pub is_present: bool,
    /// 0..100.
    pub percentage: f64,
    pub state: Charge,
    /// Seconds, 0 when unknown.
    pub time_to_empty: i64,
    pub time_to_full: i64,
    /// W.
    pub energy_rate: f64,
    /// Health, 0..100 (`Capacity`), 0 when unknown.
    pub capacity: f64,
    /// -1 when unknown.
    pub charge_cycles: i64,
    pub icon_name: String,
    /// The firmware can stop charging before full.
    pub limit_supported: bool,
    pub limit_enabled: bool,
    /// Where charging stops with the limit on, in %; 0 when the firmware doesn't say.
    pub limit_end: i64,
}

impl Device {
    pub fn is_laptop_battery(&self) -> bool {
        self.kind == Kind::Battery && self.power_supply
    }

    pub fn is_charging(&self) -> bool {
        self.state == Charge::Charging
    }

    /// Charging, or plugged in and waiting to charge.
    pub fn is_plugged_in(&self) -> bool {
        matches!(
            self.state,
            Charge::Charging | Charge::PendingCharge | Charge::FullyCharged
        )
    }

    /// Health in % as `Battery.qml` showed it (0.01 for a reported 0, fractions scaled).
    pub fn health(&self) -> f64 {
        match self.capacity {
            0.0 => 0.0,
            c if c < 1.0 => c * 100.0,
            c => c,
        }
    }

    fn merge(&mut self, p: &Props) {
        if let Some(v) = p.str("NativePath") {
            self.native_path = v;
        }
        if let Some(v) = p.i64("Type") {
            self.kind = Kind::from_u32(v as u32);
        }
        if let Some(v) = p.str("Model") {
            self.model = v;
        }
        if let Some(v) = p.str("Vendor") {
            self.vendor = v;
        }
        if let Some(v) = p.str("Serial") {
            self.serial = v;
        }
        if let Some(v) = p.bool("PowerSupply") {
            self.power_supply = v;
        }
        if let Some(v) = p.bool("IsPresent") {
            self.is_present = v;
        }
        if let Some(v) = p.f64("Percentage") {
            self.percentage = v;
        }
        if let Some(v) = p.i64("State") {
            self.state = Charge::from_u32(v as u32);
        }
        if let Some(v) = p.i64("TimeToEmpty") {
            self.time_to_empty = v;
        }
        if let Some(v) = p.i64("TimeToFull") {
            self.time_to_full = v;
        }
        if let Some(v) = p.f64("EnergyRate") {
            self.energy_rate = v;
        }
        if let Some(v) = p.f64("Capacity") {
            self.capacity = v;
        }
        if let Some(v) = p.i64("ChargeCycles") {
            self.charge_cycles = v;
        }
        if let Some(v) = p.str("IconName") {
            self.icon_name = v;
        }
        if let Some(v) = p.bool("ChargeThresholdSupported") {
            self.limit_supported = v;
        }
        if let Some(v) = p.bool("ChargeThresholdEnabled") {
            self.limit_enabled = v;
        }
        if let Some(v) = p.i64("ChargeEndThreshold") {
            // unknown is the largest number the type holds
            self.limit_end = if (1..=100).contains(&v) { v } else { 0 };
        }
    }
}

/// power-profiles-daemon's state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profiles {
    /// `power-saver`, `balanced` or `performance`.
    pub active: String,
    /// The ones this machine offers, slowest first.
    pub offered: Vec<String>,
    /// Why performance runs below its best now (`lap-detected`, `high-operating-temperature`),
    /// empty when it doesn't.
    pub degraded: String,
}

/// An array of dicts (`aa{sv}`).
fn dicts(v: &Value<'_>) -> Vec<Props> {
    match v {
        Value::Value(v) => dicts(v),
        Value::Array(a) => a.iter().map(value::dict).collect(),
        _ => Vec::new(),
    }
}

impl Profiles {
    fn merge(&mut self, p: &Props) {
        if let Some(v) = p.str("ActiveProfile") {
            self.active = v;
        }
        if let Some(v) = p.str("PerformanceDegraded") {
            self.degraded = v;
        }
        if let Some(v) = p.get("Profiles") {
            self.offered = dicts(v).iter().filter_map(|d| d.str("Profile")).collect();
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    pub on_battery: bool,
    pub lid_present: bool,
    pub lid_closed: bool,
    /// `None` without power-profiles-daemon.
    pub profiles: Option<Profiles>,
    /// Why the last [`Command::SetProfile`] or [`Command::ChargeLimit`] didn't work.
    pub problem: Option<Problem>,
    /// The summed laptop battery (UPower's display device).
    pub display: Option<Device>,
    /// Every device but the display device, by path.
    pub devices: Vec<Device>,
    pub alerts: bool,
}

impl State {
    /// The laptop battery, if this machine has one (`Battery.available`).
    pub fn battery(&self) -> Option<&Device> {
        self.display
            .as_ref()
            .filter(|d| d.kind == Kind::Battery && d.is_present)
    }

    /// Peripherals that report a battery (mice, headsets, pads), with a charge.
    pub fn peripherals(&self) -> impl Iterator<Item = &Device> {
        self.devices
            .iter()
            .filter(|d| !d.power_supply && d.kind != Kind::LinePower && d.is_present)
    }

    /// The machine's batteries whose charging can stop early.
    pub fn limitable(&self) -> impl Iterator<Item = &Device> {
        self.devices
            .iter()
            .filter(|d| d.is_laptop_battery() && d.limit_supported)
    }

    /// The machine's own battery health and cycle count (`Battery.health`, `chargeCycles`).
    pub fn laptop_battery(&self) -> Option<&Device> {
        self.devices.iter().find(|d| d.is_laptop_battery())
    }
}

#[derive(Debug, Clone)]
pub enum Command {
    /// Fire the battery warnings from this service (see the module docs).
    Alerts(bool),
    /// A profile of [`Profiles::offered`].
    SetProfile(String),
    /// Stop charging early, on every battery that can.
    ChargeLimit(bool),
}

/// What was refused, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    Profile(String),
    ChargeLimit(String),
}

pub mod alerts {
    //! `Battery.qml`'s warnings as rules on two readings.

    use crate::config::schema::Battery;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Alert {
        Low,
        Critical,
        /// Suspend now (automatic suspend is on and the charge reached `battery.suspend`).
        Suspend,
        Full,
        PluggedIn,
        Unplugged,
    }

    /// One reading of the laptop battery.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct Reading {
        /// 0..100.
        pub percentage: f64,
        pub charging: bool,
        pub plugged_in: bool,
    }

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    struct Levels {
        low: bool,
        critical: bool,
        suspend: bool,
        full: bool,
        plugged: bool,
    }

    fn levels(r: &Reading, c: &Battery) -> Levels {
        let p = r.percentage;
        Levels {
            low: p <= c.low as f64 && !r.charging,
            critical: p <= c.critical as f64 && !r.charging,
            suspend: c.automatic_suspend && p <= c.suspend as f64 && !r.charging,
            full: p >= c.full as f64 && r.charging,
            plugged: r.plugged_in,
        }
    }

    /// What became true between `before` and `now` (each fires once on its way in, like the
    /// QML `on...Changed` handlers). No `before` (first reading): nothing fires.
    pub fn crossed(before: Option<&Reading>, now: &Reading, c: &Battery) -> Vec<Alert> {
        let Some(before) = before else { return vec![] };
        let (a, b) = (levels(before, c), levels(now, c));
        let mut out = Vec::new();
        if b.low && !a.low {
            out.push(Alert::Low);
        }
        if b.critical && !a.critical {
            out.push(Alert::Critical);
        }
        if b.suspend && !a.suspend {
            out.push(Alert::Suspend);
        }
        if b.full && !a.full {
            out.push(Alert::Full);
        }
        if b.plugged != a.plugged {
            out.push(if b.plugged {
                Alert::PluggedIn
            } else {
                Alert::Unplugged
            });
        }
        out
    }
}

pub struct UPower;

impl Service for UPower {
    const NAME: &'static str = "upower";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = Backoff::default();
        loop {
            backoff.started();
            if let Err(e) = watch(&mut io).await {
                tracing::warn!("upower: {e}");
                io.state.modify(|s| s.status = Status::Unavailable(e.to_string()));
            }
            backoff.wait().await;
        }
    }
}

#[derive(Default)]
struct Known {
    display_path: Option<String>,
    devices: BTreeMap<String, Device>,
    on_battery: bool,
    lid_present: bool,
    lid_closed: bool,
}

impl Known {
    /// The daemon's own properties.
    fn merge(&mut self, p: &Props) {
        if let Some(v) = p.bool("OnBattery") {
            self.on_battery = v;
        }
        if let Some(v) = p.bool("LidIsPresent") {
            self.lid_present = v;
        }
        if let Some(v) = p.bool("LidIsClosed") {
            self.lid_closed = v;
        }
    }
}

/// power-profiles-daemon now, `None` when it isn't there.
async fn profiles(conn: &Connection) -> Option<Profiles> {
    let props = dbus::get_all(conn, PROFILES, PROFILES_PATH, PROFILES)
        .await
        .ok()?;
    let mut p = Profiles::default();
    p.merge(&props);
    Some(p)
}

/// What a refused call says, without the D-Bus error's name.
fn reason(e: zbus::Error) -> String {
    match e {
        zbus::Error::MethodError(_, Some(text), _) => text,
        e => e.to_string(),
    }
}

async fn set_limit(conn: &Connection, paths: &[String], on: bool) -> Result<(), String> {
    for path in paths {
        conn.call_method(
            Some(DEST),
            path.as_str(),
            Some(DEVICE),
            "EnableChargeThreshold",
            &(on,),
        )
        .await
        .map_err(reason)?;
    }
    Ok(())
}

async fn device(conn: &Connection, path: &str) -> zbus::Result<Device> {
    let props = dbus::get_all(conn, DEST, path, DEVICE).await?;
    let mut d = Device {
        path: path.to_owned(),
        charge_cycles: -1,
        ..Default::default()
    };
    d.merge(&props);
    Ok(d)
}

async fn load(conn: &Connection) -> zbus::Result<Known> {
    let display: OwnedObjectPath = conn
        .call_method(Some(DEST), PATH, Some(IFACE), "GetDisplayDevice", &())
        .await?
        .body()
        .deserialize()?;
    let paths: Vec<OwnedObjectPath> = conn
        .call_method(Some(DEST), PATH, Some(IFACE), "EnumerateDevices", &())
        .await?
        .body()
        .deserialize()?;
    let mut devices = BTreeMap::new();
    for p in paths.iter().chain([&display]) {
        match device(conn, p.as_str()).await {
            Ok(d) => {
                devices.insert(p.to_string(), d);
            }
            Err(e) => tracing::debug!("upower: {p}: {e}"),
        }
    }
    let mut known = Known {
        display_path: Some(display.to_string()),
        devices,
        ..Known::default()
    };
    if let Ok(p) = dbus::get_all(conn, DEST, PATH, IFACE).await {
        known.merge(&p);
    }
    Ok(known)
}

fn publish(io: &Io<UPower>, k: &Known) {
    io.state.modify(|s| {
        s.status = Status::Ready;
        s.on_battery = k.on_battery;
        s.lid_present = k.lid_present;
        s.lid_closed = k.lid_closed;
        s.display = k.display_path.as_ref().and_then(|p| k.devices.get(p)).cloned();
        s.devices = k
            .devices
            .iter()
            .filter(|(p, _)| Some(*p) != k.display_path.as_ref())
            .map(|(_, d)| d.clone())
            .collect();
    });
}

async fn watch(io: &mut Io<UPower>) -> zbus::Result<()> {
    let conn = bus::system().await?;
    let mut owner = dbus::owner_changes(&conn, DEST).await?;
    // One stream, so a device taken away and given back is not seen the other way round.
    let mut signals = dbus::all_signals(&conn, DEST, PATH).await?;

    // Its own process, under UPower's path.
    let mut profiles_owner = dbus::owner_changes(&conn, PROFILES).await?;
    let mut profile_changes = dbus::properties_changed_from(&conn, PROFILES, PROFILES_PATH, PROFILES).await?;

    let mut known = Known::default();
    let now = profiles(&conn).await;
    io.state.modify(|s| s.profiles = now);
    if dbus::has_owner(&conn, DEST).await {
        known = load(&conn).await?;
        publish(io, &known);
    } else {
        io.state
            .modify(|s| s.status = Status::Unavailable("UPower is not running".into()));
    }
    let mut last: Option<alerts::Reading> = None;
    loop {
        tokio::select! {
            Some(up) = owner.next() => {
                if up {
                    known = load(&conn).await?;
                    publish(io, &known);
                } else {
                    known = Known::default();
                    io.state.modify(|s| {
                        *s = State {
                            status: Status::Unavailable("UPower is not running".into()),
                            alerts: s.alerts,
                            profiles: s.profiles.take(),
                            ..Default::default()
                        };
                    });
                }
            }
            Some(up) = profiles_owner.next() => {
                let now = if up { profiles(&conn).await } else { None };
                io.state.modify(|s| s.profiles = now);
            }
            Some(c) = profile_changes.next() => io.state.modify(|s| {
                if let Some(p) = &mut s.profiles {
                    p.merge(&c.changed);
                }
            }),
            Some(m) = signals.next() => {
                let header = m.header();
                let member = header.member().map(|n| n.as_str()).unwrap_or_default();
                match (header.interface().map(|i| i.as_str()).unwrap_or_default(), member) {
                    ("org.freedesktop.DBus.Properties", "PropertiesChanged") => {
                        let Some(c) = dbus::prop_change(&m) else { continue };
                        if c.iface == DEVICE {
                            if let Some(d) = known.devices.get_mut(c.path.as_str()) {
                                d.merge(&c.changed);
                            }
                        } else if c.iface == IFACE {
                            known.merge(&c.changed);
                        }
                        publish(io, &known);
                    }
                    (IFACE, "DeviceAdded") => {
                        if let Ok(p) = m.body().deserialize::<OwnedObjectPath>()
                            && let Ok(d) = device(&conn, p.as_str()).await
                        {
                            known.devices.insert(p.to_string(), d);
                            publish(io, &known);
                        }
                    }
                    (IFACE, "DeviceRemoved") => {
                        if let Ok(p) = m.body().deserialize::<OwnedObjectPath>() {
                            known.devices.remove(p.as_str());
                            publish(io, &known);
                        }
                    }
                    _ => {}
                }
            }
            command = io.commands.recv() => {
                match command {
                    Some(Command::Alerts(on)) => io.state.modify(|s| s.alerts = on),
                    Some(Command::SetProfile(id)) => {
                        let done = dbus::set(&conn, PROFILES, PROFILES_PATH, PROFILES, "ActiveProfile", id.as_str().into()).await;
                        let now = profiles(&conn).await;
                        io.state.modify(|s| {
                            s.problem = done.err().map(|e| Problem::Profile(reason(e)));
                            s.profiles = now;
                        });
                    }
                    Some(Command::ChargeLimit(on)) => {
                        let paths: Vec<String> = io.state.get().limitable().map(|d| d.path.clone()).collect();
                        let done = set_limit(&conn, &paths, on).await;
                        // read back: not every version says what changed
                        for path in &paths {
                            if let Ok(d) = device(&conn, path).await {
                                known.devices.insert(path.clone(), d);
                            }
                        }
                        publish(io, &known);
                        io.state.modify(|s| s.problem = done.err().map(Problem::ChargeLimit));
                    }
                    None => return Ok(()),
                }
            }
        }
        let state = io.state.get();
        let reading = state.battery().map(|b| alerts::Reading {
            percentage: b.percentage,
            charging: b.is_charging(),
            plugged_in: b.is_plugged_in(),
        });
        if state.alerts
            && let Some(now) = &reading
        {
            let config = io.config.borrow().clone();
            for alert in alerts::crossed(last.as_ref(), now, &config.battery) {
                fire(alert, &config, sleep::suspend).await;
            }
        }
        last = reading;
    }
}

/// Send the warning `Battery.qml` sent. For [`alerts::Alert::Suspend`], `suspend` like the
/// shell's other ways to sleep: behind the lock.
async fn fire(alert: alerts::Alert, c: &Config, suspend: fn(sleep::Verb, bool)) {
    use alerts::Alert::*;
    let (summary, body, critical) = match alert {
        Low => (
            "Low battery".to_owned(),
            "Consider plugging in your device".to_owned(),
            true,
        ),
        Critical => (
            "Critically low battery".to_owned(),
            format!(
                "Please charge!\nAutomatic suspend triggers at {}%",
                c.battery.suspend
            ),
            true,
        ),
        Full => (
            "Battery full".to_owned(),
            "Please unplug the charger".to_owned(),
            false,
        ),
        Suspend => {
            suspend(sleep::Verb::Suspend, sleep::lock_before_sleep(c));
            return;
        }
        PluggedIn | Unplugged => return,
    };
    if let Err(e) = super::notify::send("Shell", &summary, &body, critical, true).await {
        tracing::debug!("upower: notification: {e}");
    }
}

#[cfg(test)]
mod tests;
