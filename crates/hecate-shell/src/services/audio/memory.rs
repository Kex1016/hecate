//! What the shell remembers about devices and apps, in `audio.json` in its state directory:
//! which output (or input) an app was put on, and the names of devices that may be away.
//!
//! WirePlumber keeps an app's volume and output too, but only applies the output when the app
//! starts to play, never moves it back when a device returns, and forgets a choice that is the
//! default at that moment. [`Routes::moves`] does those.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::State;
use super::model::{Bus, Node, Shape};

/// A stream to put on a device, or on the default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub playing: bool,
    pub stream: u32,
    pub to: Option<String>,
}

/// A device's name and looks, for when it isn't there to ask.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    pub description: String,
    #[serde(default)]
    pub bus: Bus,
    #[serde(default)]
    pub shape: Shape,
}

impl Known {
    pub fn of(n: &Node) -> Known {
        Known {
            description: n.description.clone(),
            bus: n.bus,
            shape: n.shape,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    /// App ([`Stream::key`]) to device name.
    pub routes: BTreeMap<String, String>,
    /// Device name to what it was.
    pub known: BTreeMap<String, Known>,
}

pub fn path() -> PathBuf {
    crate::panels::quick::support::state_dir().join("audio.json")
}

impl Memory {
    pub fn load(path: &Path) -> Memory {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| {
                serde_json::from_str(&t)
                    .map_err(|e| tracing::warn!("audio: {}: {e}", path.display()))
                    .ok()
            })
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.new");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, path)
    }

    /// Keep the names of the devices something still points at: the picked defaults and the
    /// apps' own. A device nobody chose is forgotten when it goes.
    pub fn learn(&mut self, state: &State) {
        let wanted = |name: &str| {
            state.configured_sink == name
                || state.configured_source == name
                || self.routes.values().any(|d| d == name)
        };
        let mut known: BTreeMap<String, Known> = self
            .known
            .iter()
            .filter(|(name, _)| wanted(name))
            .map(|(n, k)| (n.clone(), k.clone()))
            .collect();
        for n in state
            .sinks
            .iter()
            .chain(&state.sources)
            .filter(|n| wanted(&n.name))
        {
            known.insert(n.name.clone(), Known::of(n));
        }
        self.known = known;
    }

    /// What to do about the apps' devices after the audio server changed from `old` to `new`:
    /// the streams to move. Also takes in what another
    /// program did.
    pub fn moves(&mut self, old: &State, new: &State) -> Vec<Move> {
        let mut out = Vec::new();
        for (playing, olds, news, was, now, was_default, default) in [
            (
                true,
                &old.sink_inputs,
                &new.sink_inputs,
                &old.sinks,
                &new.sinks,
                &old.default_sink,
                &new.default_sink,
            ),
            (
                false,
                &old.source_outputs,
                &new.source_outputs,
                &old.sources,
                &new.sources,
                &old.default_source,
                &new.default_source,
            ),
        ] {
            let same = names(was) == names(now) && was_default == default;
            for s in news.iter().filter(|s| !s.key.is_empty()) {
                let here = now.iter().find(|n| n.index == s.device);
                let before = olds.iter().find(|o| o.index == s.index && o.key == s.key);
                let want = self.routes.get(&s.key);
                if want.is_some() && here.map(|n| &n.name) == want {
                    continue;
                }
                // No device came or went and the default is the same: a person moved it, in
                // another program.
                if same && before.is_some_and(|b| b.device != s.device) {
                    match here {
                        // software devices come and go with their program, which does its own
                        // moving
                        Some(n) if n.name != *default && n.bus != Bus::Virtual => {
                            self.routes.insert(s.key.clone(), n.name.clone());
                        }
                        // the server put it here because its own device isn't there
                        Some(_) if want.is_some_and(|w| !now.iter().any(|n| n.name == *w)) => {}
                        Some(_) => {
                            self.routes.remove(&s.key);
                        }
                        // a monitor
                        None => {}
                    }
                    continue;
                }
                if let Some(want) = want
                    && now.iter().any(|n| n.name == *want)
                    && (before.is_none() || !same)
                {
                    out.push(Move {
                        playing,
                        stream: s.index,
                        to: Some(want.clone()),
                    });
                }
            }
        }
        out
    }
}

/// Which of `moves` the server didn't do, or undid: WirePlumber loses a move that comes while
/// it links the stream or sets the device up, and does it when asked again. One the user has
/// changed their mind about since is done with.
pub fn unmet(state: &State, moves: &[Move]) -> Vec<Move> {
    let undone = |m: &&Move| {
        let (streams, nodes, default) = if m.playing {
            (&state.sink_inputs, &state.sinks, &state.default_sink)
        } else {
            (&state.source_outputs, &state.sources, &state.default_source)
        };
        let Some(s) = streams.iter().find(|s| s.index == m.stream) else {
            return false;
        };
        let here = nodes.iter().find(|n| n.index == s.device).map(|n| &n.name);
        state.memory.routes.get(&s.key) == m.to.as_ref()
            && match &m.to {
                Some(to) => here != Some(to) && nodes.iter().any(|n| n.name == *to),
                None => here != Some(default),
            }
    };
    moves.iter().filter(undone).cloned().collect()
}

fn names(nodes: &[Node]) -> Vec<&str> {
    let mut v: Vec<&str> = nodes.iter().map(|n| n.name.as_str()).collect();
    v.sort_unstable();
    v
}
