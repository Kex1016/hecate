//! The output state file: per-monitor-set profiles laid over the config's `[outputs]`.
//!
//! `config.toml` is written by Home Manager and read-only, so what is set at runtime (Orrery,
//! the settings app's displays page) is kept in `$XDG_STATE_HOME/hecate/outputs.toml`. It holds
//! one **profile** per set of connected monitors, each monitor named `make model serial` (not
//! by connector, which can change between boots and docks). When a set is connected, its
//! profile goes over the config's `[outputs]`, which are only the defaults, and runtime
//! overrides (`msg set`, wlr-output-management) go over both:
//!
//! ```text
//! config [outputs."DP-1"]  <  profile of the monitors connected now  <  runtime overrides
//! ```
//!
//! `output_profiles save` keeps the outputs as they are as the profile of the monitors
//! connected now (and drops their runtime overrides, which it now holds); `output_profiles
//! reset` forgets it. The profile in use is remembered (`last`) with the connectors it was on,
//! so at startup it is laid over the config before the first monitor is lit and the first
//! modeset is already the right one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use hecate_ipc::{self as ipc, Payload, Reply};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Config, MirrorOf, OutputConfig, Transform};
use crate::state::State;

/// `[output_state]` in the config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct OutputStateFile {
    /// Keep per-monitor-set profiles in the state file and lay them over `[outputs]`.
    pub enable: bool,
    /// Where (default `$XDG_STATE_HOME/hecate/outputs.toml`). `~/` is expanded.
    pub path: Option<String>,
}

impl Default for OutputStateFile {
    fn default() -> Self {
        OutputStateFile {
            enable: true,
            path: None,
        }
    }
}

const VERSION: u32 = 1;
const HEADER: &str = "# hecate's output profiles: one per set of connected monitors, laid over the
# config's [outputs]. Written by `hecate msg output-profiles save` (the settings app's
# displays page); `reset` forgets one.
";

/// The file.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StateFile {
    pub version: u32,
    /// The monitors of the profile last in use: laid over the config at startup.
    pub last: Vec<String>,
    #[serde(rename = "profile")]
    pub profiles: Vec<Profile>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    /// The monitor set, sorted.
    pub monitors: Vec<String>,
    /// The connector each monitor was last seen on.
    pub connectors: BTreeMap<String, String>,
    /// Per monitor, what `[outputs."<connector>"]` would say.
    pub outputs: BTreeMap<String, OutputConfig>,
}

impl StateFile {
    /// The file, and what in it was skipped as invalid. A missing file is an empty one.
    pub fn load(path: &Path) -> Result<(StateFile, Vec<String>), String> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok((StateFile::default(), Vec::new()));
            }
            Err(e) => return Err(format!("reading {}: {e}", path.display())),
        };
        let mut file: StateFile =
            toml::from_str(&text).map_err(|e| format!("parsing {}: {e}", path.display()))?;
        let mut bad = Vec::new();
        for p in &mut file.profiles {
            p.monitors.sort();
            p.monitors.dedup();
            p.outputs.retain(|id, o| match check_output(o) {
                Ok(()) => true,
                Err(e) => {
                    bad.push(format!("{id}: {e}"));
                    false
                }
            });
        }
        file.profiles.retain(|p| !p.monitors.is_empty());
        Ok((file, bad))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let body = toml::to_string(self).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
        }
        let tmp = path.with_extension(format!("toml.{}.tmp", std::process::id()));
        std::fs::write(&tmp, format!("{HEADER}\n{body}"))
            .map_err(|e| format!("writing {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("replacing {}: {e}", path.display())
        })
    }

    pub fn profile(&self, monitors: &[String]) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.monitors == monitors)
    }
}

fn check_output(o: &OutputConfig) -> Result<(), String> {
    if let Some(mode) = &o.mode
        && super::load::parse_mode(mode).is_none()
    {
        return Err(format!("invalid mode {mode:?}"));
    }
    if let Some(scale) = o.scale
        && !(0.25..=10.0).contains(&scale)
    {
        return Err(format!("scale {scale} out of range"));
    }
    Ok(())
}

/// A monitor's name in profiles. Two that would read the same (no serial in their EDID) get
/// their connector added, so each still has its own settings.
pub fn monitor_ids(heads: &[(String, String, String, String)]) -> Vec<(String, String)> {
    let base =
        |(_, make, model, serial): &(String, String, String, String)| format!("{make} {model} {serial}");
    let mut out: Vec<(String, String)> = heads
        .iter()
        .map(|h| {
            let id = base(h);
            let twins = heads.iter().filter(|o| base(o) == id).count();
            let id = if twins > 1 { format!("{id} @{}", h.0) } else { id };
            (id, h.0.clone())
        })
        .collect();
    out.sort();
    out
}

/// Lay `over` on `base`: what `over` sets wins.
pub fn merge_output(base: &mut OutputConfig, over: &OutputConfig) {
    if over.enable.is_some() {
        base.enable = over.enable;
    }
    if over.mode.is_some() {
        base.mode = over.mode.clone();
    }
    if over.position.is_some() {
        base.position = over.position;
    }
    if over.scale.is_some() {
        base.scale = over.scale;
    }
    if over.transform.is_some() {
        base.transform = over.transform;
    }
    if over.adaptive_sync.is_some() {
        base.adaptive_sync = over.adaptive_sync;
    }
    base.focus_at_startup = over.focus_at_startup;
    if over.mirror.is_some() {
        base.mirror = over.mirror.clone();
    }
    if over.mirror_scaling.is_some() {
        base.mirror_scaling = over.mirror_scaling;
    }
}

/// Lay a profile over a config's `[outputs]`, by the connectors its monitors are on.
pub fn lay_over(config: &mut Config, profile: &Profile, connectors: &BTreeMap<String, String>) {
    for (id, out) in &profile.outputs {
        if let Some(name) = connectors.get(id) {
            let mut out = out.clone();
            // A profile names the source by monitor; the config by connector.
            if let Some(MirrorOf::Output(source)) = &mut out.mirror
                && let Some(connector) = connectors.get(source.as_str())
            {
                *source = connector.clone();
            }
            merge_output(config.outputs.entry(name.clone()).or_default(), &out);
        }
    }
}

fn config_transform(t: smithay::utils::Transform) -> Transform {
    use smithay::utils::Transform as T;
    match t {
        T::Normal => Transform::Normal,
        T::_90 => Transform::_90,
        T::_180 => Transform::_180,
        T::_270 => Transform::_270,
        T::Flipped => Transform::Flipped,
        T::Flipped90 => Transform::Flipped90,
        T::Flipped180 => Transform::Flipped180,
        T::Flipped270 => Transform::Flipped270,
    }
}

/// An output as it is now, for a profile: what is on screen, plus what only the config says
/// (VRR, focus at startup).
pub fn snapshot(head: &crate::backend::HeadInfo, config: Option<&OutputConfig>) -> OutputConfig {
    let mut out = config.cloned().unwrap_or_default();
    out.enable = Some(head.current.is_some());
    if let Some(cur) = &head.current {
        if let Some(m) = cur.mode.and_then(|i| head.modes.get(i)) {
            out.mode = Some(crate::backend::mode_string(m.width, m.height, m.refresh));
        }
        out.position = Some([cur.position.0, cur.position.1]);
        out.scale = Some(cur.scale);
        out.transform = Some(config_transform(cur.transform));
    }
    out
}

/// Where the file is, or None when it is turned off. Tests never touch a real one: they set
/// `output_state.path`.
pub fn resolve_path(cfg: &OutputStateFile) -> Option<PathBuf> {
    if !cfg.enable {
        return None;
    }
    if let Some(p) = &cfg.path {
        if let Some(rest) = p.strip_prefix("~/")
            && let Some(home) = std::env::var_os("HOME")
        {
            return Some(PathBuf::from(home).join(rest));
        }
        return Some(PathBuf::from(p));
    }
    if cfg!(test) {
        return None;
    }
    let dirs = directories::BaseDirs::new()?;
    let state = dirs
        .state_dir()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| dirs.home_dir().join(".local/state"));
    Some(state.join("hecate").join("outputs.toml"))
}

/// The profiles as hecate holds them.
#[derive(Debug, Default)]
pub struct OutputProfiles {
    pub path: Option<PathBuf>,
    pub file: StateFile,
    /// Why the file couldn't be read or written, if it couldn't.
    pub error: Option<String>,
    /// The monitors connected now with their connectors, sorted; None until outputs are
    /// known (then the `last` profile stands in).
    pub current: Option<Vec<(String, String)>>,
    /// output-management's serial when `current` was taken.
    heads_serial: Option<u32>,
}

impl OutputProfiles {
    fn current_ids(&self) -> Option<Vec<String>> {
        self.current
            .as_ref()
            .map(|c| c.iter().map(|(id, _)| id.clone()).collect())
    }

    /// The profile in use and the connectors of its monitors.
    pub fn active(&self) -> Option<(&Profile, BTreeMap<String, String>)> {
        match &self.current {
            Some(cur) => {
                let ids: Vec<String> = cur.iter().map(|(id, _)| id.clone()).collect();
                let p = self.file.profile(&ids)?;
                Some((p, cur.iter().cloned().collect()))
            }
            None => {
                let p = self.file.profile(&self.file.last)?;
                Some((p, p.connectors.clone()))
            }
        }
    }

    fn write(&mut self) {
        let Some(path) = &self.path else {
            return;
        };
        self.file.version = VERSION;
        match self.file.save(path) {
            Ok(()) => self.error = None,
            Err(e) => {
                tracing::warn!("output state file: {e}");
                self.error = Some(e);
            }
        }
    }
}

impl State {
    /// Read the state file named by the config (at startup and when the config or `reload`
    /// asks).
    pub fn load_output_state(&mut self) {
        let path = resolve_path(&self.hecate.file_config.output_state);
        let p = &mut self.hecate.output_profiles;
        p.path = path.clone();
        p.error = None;
        p.file = match path.as_deref().map(StateFile::load) {
            None => StateFile::default(),
            Some(Ok((file, skipped))) => {
                if !skipped.is_empty() {
                    // What is valid still applies; the rest is reported.
                    let e = format!("skipped {}", skipped.join("; "));
                    tracing::warn!("output state file: {e}");
                    p.error = Some(e);
                }
                file
            }
            Some(Err(e)) => {
                tracing::warn!("output state file: {e}");
                p.error = Some(e);
                StateFile::default()
            }
        };
    }

    /// `config` with the profile of the monitors connected now laid over its `[outputs]`.
    pub fn with_output_profile(&self, config: &Config) -> Config {
        let mut config = config.clone();
        if let Some((profile, connectors)) = self.hecate.output_profiles.active() {
            lay_over(&mut config, profile, &connectors);
        }
        config
    }

    /// Recompute the effective config (file, profile, overrides) and apply it.
    fn reapply_config(&mut self) {
        let file = self.hecate.file_config.clone();
        let config = self.effective_config(&file);
        self.apply_config(config);
    }

    /// After output-management looked at the heads: when the set of connected monitors
    /// changed, put its profile in force (or none: the config's values).
    pub fn refresh_output_profile(&mut self) {
        let ps = &self.hecate.output_management_state;
        let serial = ps.serial();
        if self.hecate.output_profiles.heads_serial == Some(serial) {
            return;
        }
        // Monitors only: a virtual output (a stream) is no monitor, and counting it would
        // put another profile in force under the physical monitors while it streams.
        let virtuals = &self.hecate.virtual_outputs;
        let heads: Vec<_> = ps
            .heads()
            .iter()
            .filter(|h| !virtuals.has_name(&h.name))
            .map(|h| (h.name.clone(), h.make.clone(), h.model.clone(), h.serial.clone()))
            .collect();
        self.hecate.output_profiles.heads_serial = Some(serial);
        if heads.is_empty() {
            // Nothing connected (yet, or a moment between two docks): keep what is in force.
            return;
        }
        let now = monitor_ids(&heads);
        if self.hecate.output_profiles.current.as_ref() == Some(&now) {
            return;
        }
        let before = self.hecate.output_profiles.active().map(|(p, _)| p.clone());
        self.hecate.output_profiles.current = Some(now.clone());
        let after = self.hecate.output_profiles.active().map(|(p, _)| p.clone());
        if let Some(p) = &after {
            tracing::info!("output profile for {} in force", p.monitors.join(", "));
        }
        // Remember the set and where its monitors are, for the next start.
        let ids: Vec<String> = now.iter().map(|(id, _)| id.clone()).collect();
        let profiles = &mut self.hecate.output_profiles;
        let mut changed = false;
        if let Some(p) = profiles.file.profiles.iter_mut().find(|p| p.monitors == ids) {
            let connectors: BTreeMap<_, _> = now.iter().cloned().collect();
            changed |= p.connectors != connectors;
            p.connectors = connectors;
            changed |= profiles.file.last != ids;
            profiles.file.last = ids;
        }
        if changed {
            profiles.write();
        }
        if before.is_some() || after.is_some() {
            self.reapply_config();
        }
    }

    /// Drop the runtime `outputs.<connector>` overrides of these connectors.
    fn drop_output_overrides(&mut self, connectors: &[String]) {
        self.hecate.overrides.retain(|(path, _)| {
            !connectors.iter().any(|c| {
                let base = format!("outputs.{c}");
                path == &base || path.starts_with(&format!("{base}."))
            })
        });
    }

    pub fn ipc_output_profiles(&mut self, request: ipc::OutputProfiles) -> Reply {
        match request {
            ipc::OutputProfiles::Status => {}
            ipc::OutputProfiles::Reload => {
                self.load_output_state();
                self.reapply_config();
            }
            ipc::OutputProfiles::Save => {
                if self.hecate.output_profiles.path.is_none() {
                    return Reply::error("the output state file is off (output_state.enable)");
                }
                let mut heads = self.backend.heads(&self.hecate);
                heads.retain(|h| !self.hecate.virtual_outputs.has_name(&h.name));
                if heads.is_empty() {
                    return Reply::error("no monitors connected");
                }
                let names: Vec<_> = heads
                    .iter()
                    .map(|h| (h.name.clone(), h.make.clone(), h.model.clone(), h.serial.clone()))
                    .collect();
                let now = monitor_ids(&names);
                let mut profile = Profile {
                    monitors: now.iter().map(|(id, _)| id.clone()).collect(),
                    connectors: now.iter().cloned().collect(),
                    outputs: BTreeMap::new(),
                };
                for (id, name) in &now {
                    let head = heads.iter().find(|h| &h.name == name).unwrap();
                    let mut out = snapshot(head, self.hecate.config.outputs.get(name));
                    // The source by monitor, so the mirror survives a change of ports.
                    if let Some(MirrorOf::Output(source)) = &mut out.mirror
                        && let Some((source_id, _)) = now.iter().find(|(_, c)| c == source)
                    {
                        *source = source_id.clone();
                    }
                    profile.outputs.insert(id.clone(), out);
                }
                let p = &mut self.hecate.output_profiles;
                p.file.profiles.retain(|q| q.monitors != profile.monitors);
                p.file.last = profile.monitors.clone();
                p.file.profiles.push(profile);
                p.current = Some(now.clone());
                p.write();
                if let Some(e) = &p.error {
                    return Reply::error(e.clone());
                }
                let connectors: Vec<String> = now.into_iter().map(|(_, c)| c).collect();
                self.drop_output_overrides(&connectors);
                self.reapply_config();
            }
            ipc::OutputProfiles::Reset { monitors } => {
                let p = &mut self.hecate.output_profiles;
                let current = p.current_ids();
                let mut target = match monitors.or(current.clone()) {
                    Some(m) => m,
                    None => return Reply::error("no monitors connected"),
                };
                target.sort();
                let before = p.file.profiles.len();
                p.file.profiles.retain(|q| q.monitors != target);
                let forgot = p.file.profiles.len() != before;
                if forgot && p.path.is_some() {
                    p.write();
                    if let Some(e) = &p.error {
                        return Reply::error(e.clone());
                    }
                }
                if current.as_ref() == Some(&target) {
                    let connectors: Vec<String> =
                        p.current.iter().flatten().map(|(_, c)| c.clone()).collect();
                    self.drop_output_overrides(&connectors);
                    self.reapply_config();
                } else if !forgot {
                    return Reply::error(format!("no profile for {}", target.join(", ")));
                }
            }
        }
        Reply::ok(Payload::OutputProfiles(self.output_profiles_status()))
    }

    pub fn output_profiles_status(&self) -> ipc::OutputProfilesStatus {
        let p = &self.hecate.output_profiles;
        let monitors = p.current_ids().unwrap_or_default();
        ipc::OutputProfilesStatus {
            path: p.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            active: p.current.is_some() && p.file.profile(&monitors).is_some(),
            connectors: p.current.iter().flatten().cloned().collect(),
            monitors,
            profiles: p
                .file
                .profiles
                .iter()
                .map(|q| ipc::OutputProfile {
                    monitors: q.monitors.clone(),
                    outputs: q
                        .outputs
                        .iter()
                        .map(|(id, o)| (id.clone(), serde_json::to_value(o).unwrap_or_default()))
                        .collect(),
                })
                .collect(),
            error: p.error.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(name: &str, make: &str, model: &str, serial: &str) -> (String, String, String, String) {
        (name.into(), make.into(), model.into(), serial.into())
    }

    #[test]
    fn monitors_are_named_by_edid_not_connector() {
        let ids = monitor_ids(&[
            head("DP-2", "Dell Inc.", "U2720Q", "ABC"),
            head("HDMI-A-1", "LG", "27GL850", "X1"),
        ]);
        assert_eq!(
            ids,
            [
                ("Dell Inc. U2720Q ABC".to_string(), "DP-2".to_string()),
                ("LG 27GL850 X1".to_string(), "HDMI-A-1".to_string())
            ]
        );
        // Twins without serials keep apart by connector.
        let ids = monitor_ids(&[
            head("DP-1", "Unknown", "Unknown", "Unknown"),
            head("DP-2", "Unknown", "Unknown", "Unknown"),
        ]);
        assert_eq!(ids[0].0, "Unknown Unknown Unknown @DP-1");
        assert_eq!(ids[1].0, "Unknown Unknown Unknown @DP-2");
    }

    #[test]
    fn profile_wins_over_the_config_field_by_field() {
        let mut config = Config::default();
        config.outputs.insert(
            "DP-1".into(),
            OutputConfig {
                mode: Some("1920x1080@60".into()),
                adaptive_sync: Some(super::super::Vrr::On),
                focus_at_startup: true,
                ..Default::default()
            },
        );
        let mut profile = Profile {
            monitors: vec!["A B C".into()],
            ..Default::default()
        };
        profile.outputs.insert(
            "A B C".into(),
            OutputConfig {
                mode: Some("2560x1440@144".into()),
                scale: Some(1.25),
                focus_at_startup: true,
                ..Default::default()
            },
        );
        let connectors = BTreeMap::from([("A B C".to_string(), "DP-1".to_string())]);
        lay_over(&mut config, &profile, &connectors);
        let o = &config.outputs["DP-1"];
        assert_eq!(o.mode.as_deref(), Some("2560x1440@144"));
        assert_eq!(o.scale, Some(1.25));
        assert_eq!(
            o.adaptive_sync,
            Some(super::super::Vrr::On),
            "the config's default stays"
        );
        // A monitor the profile has no connector for changes nothing.
        let mut other = Config::default();
        lay_over(&mut other, &profile, &BTreeMap::new());
        assert!(other.outputs.is_empty());
    }

    #[test]
    fn the_file_round_trips_and_skips_what_is_invalid() {
        let dir = std::env::temp_dir().join(format!("hecate-outputs-{}", std::process::id()));
        let path = dir.join("outputs.toml");
        let mut file = StateFile {
            version: VERSION,
            last: vec!["A B C".into()],
            profiles: vec![Profile {
                monitors: vec!["A B C".into()],
                connectors: BTreeMap::from([("A B C".into(), "DP-1".into())]),
                outputs: BTreeMap::from([(
                    "A B C".into(),
                    OutputConfig {
                        enable: Some(true),
                        mode: Some("2560x1440@143.998".into()),
                        position: Some([0, 0]),
                        scale: Some(1.0),
                        transform: Some(Transform::_90),
                        ..Default::default()
                    },
                )]),
            }],
        };
        file.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# hecate's output profiles"), "{text}");
        assert_eq!(StateFile::load(&path).unwrap(), (file.clone(), vec![]));

        file.profiles[0].outputs.get_mut("A B C").unwrap().mode = Some("huge".into());
        file.save(&path).unwrap();
        let (back, skipped) = StateFile::load(&path).unwrap();
        assert!(back.profiles[0].outputs.is_empty(), "a bad entry is dropped");
        assert_eq!(skipped, ["A B C: invalid mode \"huge\""]);
        std::fs::write(&path, "profile = 3").unwrap();
        assert!(StateFile::load(&path).is_err());
        assert_eq!(
            StateFile::load(&dir.join("missing.toml")).unwrap().0,
            StateFile::default()
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
