//! Screen brightness, replacing `services/Brightness.qml`: the laptop panel's backlight
//! (read from sysfs, set through logind's `SetBrightness`, so no udev rule or root) and
//! external monitors over DDC/CI (`ddcutil`, debounced: monitors are slow and get confused by
//! bursts).
//!
//! Monitors are matched to outputs by DRM connector name (`DP-1`, `eDP-1`). A backlight whose
//! sysfs device isn't a connector (`acpi_video0`) is taken as the internal panel's (`eDP-*`,
//! `LVDS-*`, `DSI-*`).
//!
//! Not ported: the anti-flashbang (needs screenshots of every output; belongs with N6a's image
//! helpers) and dimming below 0 through the night light's gamma (the night light isn't N4's).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use tokio::process::Command as Process;

use super::hub::{Backoff, Io, Service, Status};

/// `$HECATE_SHELL_BACKLIGHT_DIR` (tests), else `/sys/class/backlight`.
fn backlight_dir() -> PathBuf {
    std::env::var_os("HECATE_SHELL_BACKLIGHT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/sys/class/backlight"))
}

/// `$HECATE_SHELL_DDCUTIL` (tests), else `ddcutil` from `$PATH`.
fn ddcutil() -> Process {
    let program = std::env::var_os("HECATE_SHELL_DDCUTIL").unwrap_or_else(|| "ddcutil".into());
    let mut p = Process::new(program);
    p.kill_on_drop(true).stdin(std::process::Stdio::null());
    p
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// `/sys/class/backlight/<device>`.
    Backlight { device: String },
    /// `/dev/i2c-<bus>`.
    Ddc { bus: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    /// The connector (`eDP-1`, `DP-2`), or empty for a backlight we couldn't place.
    pub output: String,
    pub kind: Kind,
    /// 0..1.
    pub brightness: f64,
    pub max_raw: u32,
}

impl Monitor {
    fn is_internal_name(name: &str) -> bool {
        ["eDP", "LVDS", "DSI"].iter().any(|p| name.starts_with(p))
    }

    /// Whether this monitor is `output`.
    pub fn is(&self, output: &str) -> bool {
        if self.output.is_empty() {
            matches!(self.kind, Kind::Backlight { .. }) && Monitor::is_internal_name(output)
        } else {
            self.output == output
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub status: Status,
    pub monitors: Vec<Monitor>,
}

impl State {
    pub fn monitor(&self, output: &str) -> Option<&Monitor> {
        self.monitors.iter().find(|m| m.is(output))
    }
}

#[derive(Debug, Clone)]
pub enum Command {
    /// 0..1 on one output.
    Set { output: String, value: f64 },
    /// ±5 % on one output (the focused one, for the keys). `None`: the first monitor.
    Step { output: Option<String>, up: bool },
    /// Detect monitors again (outputs came or went).
    Rescan,
    /// Read the values again (something else changed them).
    Refresh,
}

pub struct Brightness;

impl Service for Brightness {
    const NAME: &'static str = "brightness";
    type State = State;
    type Command = Command;

    async fn run(mut io: Io<Self>) {
        let mut backoff = Backoff::default();
        loop {
            backoff.started();
            if let Err(e) = serve(&mut io).await {
                tracing::warn!("brightness: {e}");
                io.state.modify(|s| s.status = Status::Unavailable(e));
            }
            backoff.wait().await;
        }
    }
}

/// The backlights in sysfs.
async fn backlights() -> Vec<Monitor> {
    let dir = backlight_dir();
    let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
        return vec![];
    };
    let mut out = Vec::new();
    while let Ok(Some(e)) = entries.next_entry().await {
        let device = e.file_name().to_string_lossy().into_owned();
        let read = |f: &str| {
            let p = e.path().join(f);
            async move {
                tokio::fs::read_to_string(p)
                    .await
                    .ok()
                    .and_then(|s| s.trim().parse::<u32>().ok())
            }
        };
        let (Some(cur), Some(max)) = (read("brightness").await, read("max_brightness").await) else {
            continue;
        };
        // `device` links to the DRM connector (`card1-eDP-1`) for native backlights.
        let output = tokio::fs::read_link(e.path().join("device"))
            .await
            .ok()
            .and_then(|l| l.file_name().map(|n| n.to_string_lossy().into_owned()))
            .and_then(|n| connector(&n))
            .unwrap_or_default();
        out.push(Monitor {
            output,
            kind: Kind::Backlight { device },
            brightness: if max > 0 { cur as f64 / max as f64 } else { 0.0 },
            max_raw: max,
        });
    }
    out.sort_by(|a, b| a.output.cmp(&b.output));
    out
}

/// `card1-DP-1` -> `DP-1`.
pub fn connector(drm: &str) -> Option<String> {
    let (card, rest) = drm.split_once('-')?;
    (card.starts_with("card") && !rest.is_empty()).then(|| rest.to_owned())
}

/// `ddcutil detect --brief`: (connector, bus) per display.
pub fn parse_detect(out: &str) -> Vec<(String, String)> {
    out.split("\n\n")
        .filter(|b| b.trim_start().starts_with("Display "))
        .filter_map(|b| {
            let field = |k: &str| {
                b.lines()
                    .map(str::trim)
                    .find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_owned()))
            };
            let bus = field("I2C bus:")?.rsplit("/dev/i2c-").next()?.to_owned();
            let output = field("DRM connector:")
                .and_then(|c| connector(&c))
                .unwrap_or_default();
            Some((output, bus))
        })
        .collect()
}

/// `ddcutil getvcp 10 --brief`: `VCP 10 C <current> <max>`.
pub fn parse_vcp(out: &str) -> Option<(u32, u32)> {
    let f: Vec<&str> = out.split_whitespace().collect();
    if f.len() >= 5 && f[0] == "VCP" {
        Some((f[3].parse().ok()?, f[4].parse().ok()?))
    } else {
        None
    }
}

async fn ddc_monitors() -> Vec<Monitor> {
    let Ok(out) = ddcutil().args(["detect", "--brief"]).output().await else {
        return vec![];
    };
    let mut monitors = Vec::new();
    for (output, bus) in parse_detect(&String::from_utf8_lossy(&out.stdout)) {
        let Ok(v) = ddcutil()
            .args(["-b", &bus, "getvcp", "10", "--brief"])
            .output()
            .await
        else {
            continue;
        };
        let Some((cur, max)) = parse_vcp(&String::from_utf8_lossy(&v.stdout)) else {
            continue;
        };
        monitors.push(Monitor {
            output,
            kind: Kind::Ddc { bus },
            brightness: if max > 0 { cur as f64 / max as f64 } else { 0.0 },
            max_raw: max,
        });
    }
    monitors
}

/// The raw value for `v`, never fully black (the QML shell's floor).
fn raw(v: f64, max: u32) -> u32 {
    ((v.clamp(0.0, 1.0) * max as f64).floor() as u32).max(1)
}

/// Whether something else changed it since the shell did. A backlight with few levels is never
/// quite where it was put, and steps from there would get nowhere.
fn moved(known: &Monitor, now: &Monitor) -> bool {
    raw(known.brightness, now.max_raw) != (now.brightness * now.max_raw as f64).round() as u32
}

async fn write(m: &Monitor, v: f64) -> Result<(), String> {
    let value = raw(v, m.max_raw);
    match &m.kind {
        Kind::Backlight { device } => super::login::set_brightness("backlight", device, value)
            .await
            .map_err(|e| e.to_string()),
        Kind::Ddc { bus } => {
            let out = ddcutil()
                .args(["-b", bus, "setvcp", "10", &value.to_string()])
                .output()
                .await
                .map_err(|e| e.to_string())?;
            if out.status.success() {
                Ok(())
            } else {
                Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
            }
        }
    }
}

/// Read every monitor again: the backlights now, the DDC ones from the last detection.
async fn scan(io: &Io<Brightness>, ddc: &[Monitor]) {
    let mut all = backlights().await;
    all.extend(ddc.iter().cloned());
    io.state.modify(|s| {
        s.status = Status::Ready;
        s.monitors = all;
    });
}

async fn serve(io: &mut Io<Brightness>) -> Result<(), String> {
    let mut ddc: Vec<Monitor> = vec![];
    scan(io, &ddc).await;
    // DDC detection takes seconds; the backlight is there at once.
    let mut detect = Some(tokio::spawn(ddc_monitors()));
    // Debounced DDC writes: output -> (value, when).
    let mut pending: BTreeMap<String, f64> = BTreeMap::new();
    let mut flush_at: Option<tokio::time::Instant> = None;

    loop {
        tokio::select! {
            found = async { detect.as_mut().expect("guarded").await }, if detect.is_some() => {
                detect = None;
                ddc = found.unwrap_or_default();
                scan(io, &ddc).await;
            }
            () = async {
                match flush_at {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            } => {
                flush_at = None;
                let state = io.state.get();
                for (output, v) in std::mem::take(&mut pending) {
                    if let Some(m) = state.monitor(&output)
                        && let Err(e) = write(m, v).await
                    {
                        tracing::debug!("brightness: {output}: {e}");
                    }
                }
            }
            command = io.commands.recv() => {
                let Some(command) = command else { return Ok(()) };
                let mut state = io.state.get().as_ref().clone();
                if matches!(command, Command::Step { .. }) {
                    // from where it is now: something else may have changed it
                    for m in backlights().await {
                        if let Some(x) = state.monitors.iter_mut().find(|x| x.kind == m.kind && moved(x, &m)) {
                            *x = m;
                        }
                    }
                }
                let (output, value) = match command {
                    Command::Rescan => {
                        detect = Some(tokio::spawn(ddc_monitors()));
                        continue;
                    }
                    Command::Refresh => {
                        scan(io, &ddc).await;
                        continue;
                    }
                    Command::Set { output, value } => (output, value),
                    Command::Step { output, up } => {
                        let m = output
                            .as_deref()
                            .and_then(|o| state.monitor(o))
                            .or_else(|| state.monitors.first());
                        let Some(m) = m else { continue };
                        let v = m.brightness + if up { 0.05 } else { -0.05 };
                        let out = if m.output.is_empty() { output.unwrap_or_default() } else { m.output.clone() };
                        (out, v)
                    }
                };
                let value = (value.clamp(0.0, 1.0) * 1000.0).round() / 1000.0;
                let Some(m) = state.monitor(&output).cloned().or_else(|| {
                    // An unnamed backlight answers to any internal name, or an empty one.
                    output.is_empty().then(|| state.monitors.first().cloned()).flatten()
                }) else { continue };
                io.state.modify(|s| {
                    if let Some(x) = s.monitors.iter_mut().find(|x| x.kind == m.kind) {
                        x.brightness = value;
                    }
                });
                match m.kind {
                    Kind::Backlight { .. } => {
                        if let Err(e) = write(&m, value).await {
                            tracing::debug!("brightness: {}: {e}", m.output);
                        }
                    }
                    Kind::Ddc { .. } => {
                        pending.insert(m.output.clone(), value);
                        flush_at.get_or_insert(tokio::time::Instant::now() + Duration::from_millis(300));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
