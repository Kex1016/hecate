//! A `wlr-output-management-unstable-v1` client: Orrery reads every head from it (the disabled
//! ones too, which hecate's `outputs` request leaves out) and applies a layout through it in
//! one configuration, tested first. hecate turns an applied configuration into runtime
//! overrides under `outputs.<name>`, which `unset` takes back.
//!
//! Each call opens its own connection, reads the heads and closes it: the page reads the
//! screens when it opens and after a change, so a long-lived client would buy nothing. The
//! calls block; run them on the services' runtime with `spawn_blocking`.

use std::time::{Duration, Instant};

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, event_created_child};
use wayland_protocols_wlr::output_management::v1::client::{
    zwlr_output_configuration_head_v1 as config_head, zwlr_output_configuration_v1 as configuration,
    zwlr_output_head_v1 as head, zwlr_output_manager_v1 as manager, zwlr_output_mode_v1 as mode,
};

use super::layout::{Mode, Transform};

/// A head as the compositor describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Head {
    pub name: String,
    pub description: String,
    pub make: String,
    pub model: String,
    pub serial: String,
    pub physical: (i32, i32),
    pub modes: Vec<Mode>,
    pub enabled: bool,
    pub current: Option<usize>,
    pub x: i32,
    pub y: i32,
    pub transform: Transform,
    pub scale: f64,
    /// None when the compositor's protocol version has no adaptive sync.
    pub vrr: Option<bool>,
}

/// What to change on one head. `None` leaves a property as it is.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Change {
    pub name: String,
    pub enabled: bool,
    pub mode: Option<Mode>,
    pub position: Option<(i32, i32)>,
    pub transform: Option<Transform>,
    pub scale: Option<f64>,
    pub vrr: Option<bool>,
}

struct HeadState {
    proxy: head::ZwlrOutputHeadV1,
    head: Head,
    modes: Vec<mode::ZwlrOutputModeV1>,
    current: Option<wayland_client::backend::ObjectId>,
    gone: bool,
}

#[derive(Default)]
struct Wl {
    heads: Vec<HeadState>,
    /// Modes as they are described: by their object.
    modes: Vec<(mode::ZwlrOutputModeV1, Mode)>,
    serial: Option<u32>,
    finished: bool,
    result: Option<Outcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Succeeded,
    Failed,
    Cancelled,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Wl {
    fn event(
        _: &mut Wl,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Wl>,
    ) {
    }
}

impl Dispatch<manager::ZwlrOutputManagerV1, ()> for Wl {
    fn event(
        wl: &mut Wl,
        _: &manager::ZwlrOutputManagerV1,
        event: manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Wl>,
    ) {
        match event {
            manager::Event::Head { head } => wl.heads.push(HeadState {
                proxy: head,
                head: Head {
                    name: String::new(),
                    description: String::new(),
                    make: String::new(),
                    model: String::new(),
                    serial: String::new(),
                    physical: (0, 0),
                    modes: Vec::new(),
                    enabled: false,
                    current: None,
                    x: 0,
                    y: 0,
                    transform: Transform::NORMAL,
                    scale: 1.0,
                    vrr: None,
                },
                modes: Vec::new(),
                current: None,
                gone: false,
            }),
            manager::Event::Done { serial } => wl.serial = Some(serial),
            manager::Event::Finished => wl.finished = true,
            _ => {}
        }
    }

    event_created_child!(Wl, manager::ZwlrOutputManagerV1, [
        manager::EVT_HEAD_OPCODE => (head::ZwlrOutputHeadV1, ()),
    ]);
}

impl Dispatch<head::ZwlrOutputHeadV1, ()> for Wl {
    fn event(
        wl: &mut Wl,
        proxy: &head::ZwlrOutputHeadV1,
        event: head::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Wl>,
    ) {
        let Some(h) = wl.heads.iter_mut().find(|h| h.proxy == *proxy) else {
            return;
        };
        match event {
            head::Event::Name { name } => h.head.name = name,
            head::Event::Description { description } => h.head.description = description,
            head::Event::PhysicalSize { width, height } => h.head.physical = (width, height),
            head::Event::Mode { mode } => h.modes.push(mode),
            head::Event::Enabled { enabled } => h.head.enabled = enabled != 0,
            head::Event::CurrentMode { mode } => h.current = Some(mode.id()),
            head::Event::Position { x, y } => {
                h.head.x = x;
                h.head.y = y;
            }
            head::Event::Transform { transform } => {
                h.head.transform = Transform(match transform {
                    WEnum::Value(t) => t as i32,
                    WEnum::Unknown(n) => n as i32,
                });
            }
            head::Event::Scale { scale } => h.head.scale = scale,
            head::Event::Make { make } => h.head.make = make,
            head::Event::Model { model } => h.head.model = model,
            head::Event::SerialNumber { serial_number } => h.head.serial = serial_number,
            head::Event::AdaptiveSync { state } => {
                h.head.vrr = Some(matches!(state, WEnum::Value(head::AdaptiveSyncState::Enabled)));
            }
            head::Event::Finished => h.gone = true,
            _ => {}
        }
    }

    event_created_child!(Wl, head::ZwlrOutputHeadV1, [
        head::EVT_MODE_OPCODE => (mode::ZwlrOutputModeV1, ()),
    ]);
}

impl Dispatch<mode::ZwlrOutputModeV1, ()> for Wl {
    fn event(
        wl: &mut Wl,
        proxy: &mode::ZwlrOutputModeV1,
        event: mode::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Wl>,
    ) {
        let at = match wl.modes.iter().position(|(m, _)| m == proxy) {
            Some(i) => i,
            None => {
                wl.modes.push((
                    proxy.clone(),
                    Mode {
                        w: 0,
                        h: 0,
                        refresh: 0,
                        preferred: false,
                    },
                ));
                wl.modes.len() - 1
            }
        };
        let m = &mut wl.modes[at].1;
        match event {
            mode::Event::Size { width, height } => {
                m.w = width;
                m.h = height;
            }
            mode::Event::Refresh { refresh } => m.refresh = refresh,
            mode::Event::Preferred => m.preferred = true,
            _ => {}
        }
    }
}

impl Dispatch<configuration::ZwlrOutputConfigurationV1, ()> for Wl {
    fn event(
        wl: &mut Wl,
        _: &configuration::ZwlrOutputConfigurationV1,
        event: configuration::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Wl>,
    ) {
        wl.result = Some(match event {
            configuration::Event::Succeeded => Outcome::Succeeded,
            configuration::Event::Failed => Outcome::Failed,
            _ => Outcome::Cancelled,
        });
    }
}

impl Dispatch<config_head::ZwlrOutputConfigurationHeadV1, ()> for Wl {
    fn event(
        _: &mut Wl,
        _: &config_head::ZwlrOutputConfigurationHeadV1,
        _: config_head::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Wl>,
    ) {
    }
}

struct Client {
    queue: EventQueue<Wl>,
    wl: Wl,
    manager: manager::ZwlrOutputManagerV1,
    version: u32,
}

impl Client {
    fn connect() -> Result<Client, String> {
        let conn = Connection::connect_to_env().map_err(|e| format!("no Wayland display: {e}"))?;
        let (globals, mut queue) =
            registry_queue_init::<Wl>(&conn).map_err(|e| format!("Wayland registry: {e}"))?;
        let qh = queue.handle();
        let manager: manager::ZwlrOutputManagerV1 = globals
            .bind(&qh, 1..=4, ())
            .map_err(|_| "hecate doesn't offer wlr-output-management".to_owned())?;
        let version = manager.version();
        let mut wl = Wl::default();
        // heads, then their modes, then `done`
        let deadline = Instant::now() + Duration::from_secs(3);
        while wl.serial.is_none() {
            queue
                .roundtrip(&mut wl)
                .map_err(|e| format!("wlr-output-management: {e}"))?;
            if wl.finished {
                return Err("wlr-output-management went away".into());
            }
            if Instant::now() > deadline {
                return Err("wlr-output-management sent no heads".into());
            }
        }
        Ok(Client {
            queue,
            wl,
            manager,
            version,
        })
    }

    fn heads(&self) -> Vec<Head> {
        self.wl
            .heads
            .iter()
            .filter(|h| !h.gone)
            .map(|h| {
                let mut head = h.head.clone();
                head.modes = h
                    .modes
                    .iter()
                    .filter_map(|p| self.wl.modes.iter().find(|(m, _)| m == p).map(|(_, m)| *m))
                    .collect();
                head.current = h
                    .current
                    .as_ref()
                    .and_then(|id| h.modes.iter().position(|p| p.id() == *id));
                head
            })
            .collect()
    }

    /// One configuration with `changes`, tested or applied. Heads not named stay as they are.
    fn configure(&mut self, changes: &[Change], test_only: bool) -> Result<Outcome, String> {
        let qh = self.queue.handle();
        let serial = self.wl.serial.unwrap_or(0);
        let cfg = self.manager.create_configuration(serial, &qh, ());
        for c in changes {
            let Some(h) = self.wl.heads.iter().find(|h| !h.gone && h.head.name == c.name) else {
                cfg.destroy();
                return Err(format!("{} isn't plugged in any more", c.name));
            };
            if !c.enabled {
                cfg.disable_head(&h.proxy);
                continue;
            }
            let ch = cfg.enable_head(&h.proxy, &qh, ());
            if let Some(m) = c.mode {
                let found = h.modes.iter().find(|p| {
                    self.wl
                        .modes
                        .iter()
                        .any(|(q, d)| q == *p && d.w == m.w && d.h == m.h && d.refresh == m.refresh)
                });
                match found {
                    Some(p) => ch.set_mode(p),
                    None => ch.set_custom_mode(m.w, m.h, m.refresh),
                }
            }
            if let Some((x, y)) = c.position {
                ch.set_position(x, y);
            }
            if let Some(t) = c.transform
                && let Ok(t) = wayland_client::protocol::wl_output::Transform::try_from(t.0 as u32)
            {
                ch.set_transform(t);
            }
            if let Some(s) = c.scale {
                ch.set_scale(s);
            }
            if let Some(v) = c.vrr
                && self.version >= 4
            {
                ch.set_adaptive_sync(if v {
                    head::AdaptiveSyncState::Enabled
                } else {
                    head::AdaptiveSyncState::Disabled
                });
            }
        }
        if test_only {
            cfg.test();
        } else {
            cfg.apply();
        }
        self.wl.result = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.wl.result.is_none() {
            self.queue
                .roundtrip(&mut self.wl)
                .map_err(|e| format!("wlr-output-management: {e}"))?;
            if Instant::now() > deadline {
                cfg.destroy();
                return Err("hecate didn't answer the configuration".into());
            }
        }
        cfg.destroy();
        let _ = self.queue.roundtrip(&mut self.wl);
        Ok(self.wl.result.unwrap_or(Outcome::Failed))
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.manager.stop();
        let _ = self.queue.flush();
    }
}

/// Every head, enabled or not.
pub fn read() -> Result<Vec<Head>, String> {
    Ok(Client::connect()?.heads())
}

/// Tests `changes`, then applies them. A configuration cancelled because the heads changed
/// under it is tried again on fresh heads (twice at most).
pub fn apply(changes: &[Change]) -> Result<(), String> {
    if changes.is_empty() {
        return Ok(());
    }
    for _ in 0..3 {
        let mut c = Client::connect()?;
        match c.configure(changes, true)? {
            Outcome::Succeeded => {}
            Outcome::Cancelled => continue,
            Outcome::Failed => return Err(refused(changes)),
        }
        match c.configure(changes, false)? {
            Outcome::Succeeded => return Ok(()),
            Outcome::Cancelled => continue,
            Outcome::Failed => return Err(refused(changes)),
        }
    }
    Err("the screens kept changing while this was applied".into())
}

fn refused(changes: &[Change]) -> String {
    let names: Vec<&str> = changes.iter().map(|c| c.name.as_str()).collect();
    format!("hecate refused this setup for {}", names.join(", "))
}
