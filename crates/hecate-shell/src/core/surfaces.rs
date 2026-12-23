//! Surfaces as a function of state: each panel says which surfaces it wants right now
//! ([`Surface`]), the core expands "every output" over the outputs there are and opens, changes
//! or closes layer surfaces until the screen matches ([`plan`]).
//!
//! A panel never opens or closes a surface by hand. Toggling a panel is changing its state so
//! that `surfaces()` returns one more or one less; plugging a monitor in is one more output
//! for every `Each` surface.

use std::collections::{BTreeMap, BTreeSet};

pub use iced_exwlshell::reexport::{Anchor, Extent, KeyboardInteractivity, Layer, LayerSize, Margin};

/// Which output(s) a surface goes on.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum On {
    /// One surface per output, following hotplug (the bar, the OSD...).
    Each,
    /// The output with this name, while it is plugged in.
    Named(String),
    /// The output hecate says has focus when the surface opens (the launcher). It stays there
    /// until it closes.
    Focused,
}

/// What kind of surface.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// A wlr-layer-shell surface.
    Layer(LayerSpec),
    /// An xdg_popup on another surface of the same panel, on the same output (menus,
    /// tooltips). `parent` is that surface's key.
    Popup(PopupSpec),
}

#[derive(Debug, Clone, PartialEq)]
pub struct LayerSpec {
    pub layer: Layer,
    pub anchor: Anchor,
    pub size: LayerSize,
    pub exclusive_zone: Option<i32>,
    pub margin: Option<Margin>,
    pub keyboard: KeyboardInteractivity,
    /// Clicks pass through (desktop widgets in edit mode stay clickable).
    pub events_transparent: bool,
}

impl Default for LayerSpec {
    fn default() -> Self {
        LayerSpec {
            layer: Layer::Top,
            anchor: Anchor::empty(),
            size: LayerSize::px(1, 1),
            exclusive_zone: None,
            margin: None,
            keyboard: KeyboardInteractivity::None,
            events_transparent: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopupSpec {
    pub parent: String,
    pub width: u32,
    pub height: u32,
    /// Anchor rectangle in the parent's coordinates: x, y, width, height.
    pub anchor_rect: (i32, i32, u32, u32),
}

/// One surface a panel wants.
#[derive(Debug, Clone, PartialEq)]
pub struct Surface {
    /// Names the surface within its panel ("main", "menu", ...). With `On::Each` there is one
    /// per output under the same key.
    pub key: String,
    pub on: On,
    pub kind: Kind,
    /// The part after `hecate-shell:` in the layer namespace (hecate's layer rules match it).
    /// `None`: the panel's name.
    pub namespace: Option<String>,
}

impl Surface {
    pub fn layer(key: &str, on: On, spec: LayerSpec) -> Surface {
        Surface {
            key: key.into(),
            on,
            kind: Kind::Layer(spec),
            namespace: None,
        }
    }

    pub fn popup(key: &str, parent: &str, size: (u32, u32), anchor_rect: (i32, i32, u32, u32)) -> Surface {
        Surface {
            key: key.into(),
            on: On::Each,
            kind: Kind::Popup(PopupSpec {
                parent: parent.into(),
                width: size.0,
                height: size.1,
                anchor_rect,
            }),
            namespace: None,
        }
    }

    pub fn namespace(mut self, ns: &str) -> Surface {
        self.namespace = Some(ns.into());
        self
    }
}

/// Where a surface is: panel, key and output (`None` when the compositor picked).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SurfaceKey {
    pub panel: &'static str,
    pub key: String,
    pub output: Option<String>,
}

impl std::fmt::Display for SurfaceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.panel, self.key)?;
        if let Some(o) = &self.output {
            write!(f, "@{o}")?;
        }
        Ok(())
    }
}

/// A surface placed on its output.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub kind: Kind,
    pub namespace: String,
}

/// What the compositor is asked for when the program is drawn `scale` times as large (larger
/// text). Panels say sizes, margins and anchor rectangles in their own units; the compositor
/// counts in its own, `scale` of which make one of a panel's. Sizes round up, so nothing
/// drawn is cut.
pub fn scaled(placed: &mut BTreeMap<SurfaceKey, Placed>, scale: f32) {
    if scale == 1. {
        return;
    }
    let size = |n: u32| (n as f32 * scale).ceil() as u32;
    let at = |n: i32| (n as f32 * scale).round() as i32;
    let extent = |e: Extent| match e {
        Extent::Exact(n) => Extent::px(size(n.get())),
        Extent::Fill => Extent::Fill,
    };
    for p in placed.values_mut() {
        match &mut p.kind {
            Kind::Layer(spec) => {
                spec.size = LayerSize {
                    width: extent(spec.size.width),
                    height: extent(spec.size.height),
                };
                // below zero is not a length (-1: go under other surfaces' zones)
                spec.exclusive_zone = spec.exclusive_zone.map(|z| if z > 0 { at(z) } else { z });
                spec.margin = spec.margin.map(|m| Margin {
                    top: at(m.top),
                    right: at(m.right),
                    bottom: at(m.bottom),
                    left: at(m.left),
                });
            }
            Kind::Popup(pop) => {
                pop.width = size(pop.width);
                pop.height = size(pop.height);
                let (x, y, w, h) = pop.anchor_rect;
                pop.anchor_rect = (at(x), at(y), size(w), size(h));
            }
        }
    }
}

/// Expand what the panels want over the outputs there are.
///
/// `outputs` is every output's name; `focused` is hecate's focused output; `pinned` holds
/// where each open `On::Focused` surface went, so it doesn't follow focus around.
///
/// Until Wayland has named an output nothing is placed: a surface opened then would land where
/// the compositor picks, and a second one opens on the output once it is known (R3 #1). Every
/// compositor announces its outputs at once (unnamed ones are called `wl-output-<id>`).
pub fn expand(
    wanted: &[(&'static str, Vec<Surface>)],
    outputs: &BTreeSet<String>,
    focused: Option<&str>,
    pinned: &BTreeMap<(&'static str, String), Option<String>>,
) -> BTreeMap<SurfaceKey, Placed> {
    let mut out = BTreeMap::new();
    if outputs.is_empty() {
        return out;
    }
    for (panel, surfaces) in wanted {
        for s in surfaces {
            let namespace = format!("hecate-shell:{}", s.namespace.as_deref().unwrap_or(panel));
            let targets: Vec<Option<String>> = match &s.on {
                On::Each => outputs.iter().cloned().map(Some).collect(),
                On::Named(name) => {
                    if outputs.contains(name) {
                        vec![Some(name.clone())]
                    } else {
                        vec![]
                    }
                }
                On::Focused => {
                    let at = match pinned.get(&(*panel, s.key.clone())) {
                        Some(at) => at.clone(),
                        None => focused.filter(|f| outputs.contains(*f)).map(str::to_owned),
                    };
                    vec![at]
                }
            };
            for output in targets {
                out.insert(
                    SurfaceKey {
                        panel,
                        key: s.key.clone(),
                        output,
                    },
                    Placed {
                        kind: s.kind.clone(),
                        namespace: namespace.clone(),
                    },
                );
            }
        }
    }
    // A popup goes only where its parent is.
    let parents: BTreeSet<(&'static str, String, Option<String>)> = out
        .iter()
        .filter(|(_, p)| matches!(p.kind, Kind::Layer(_)))
        .map(|(k, _)| (k.panel, k.key.clone(), k.output.clone()))
        .collect();
    out.retain(|k, p| match &p.kind {
        Kind::Popup(pop) => parents.contains(&(k.panel, pop.parent.clone(), k.output.clone())),
        Kind::Layer(_) => true,
    });
    out
}

/// One step towards what is wanted.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Open(SurfaceKey, Placed),
    Close(SurfaceKey),
    /// Same surface, new size, anchor, margin, zone or keyboard mode.
    Change(SurfaceKey, LayerSpec, LayerSpec),
}

/// The steps from what is open to what is wanted: closes first (popups before their parents),
/// then changes, then opens (parents before their popups). A change the protocol can't make on
/// a live surface (layer kind, namespace, transparency, a popup's geometry) is a close and an
/// open.
pub fn plan(open: &BTreeMap<SurfaceKey, Placed>, wanted: &BTreeMap<SurfaceKey, Placed>) -> Vec<Step> {
    let mut closes = Vec::new();
    let mut changes = Vec::new();
    let mut opens = Vec::new();
    for (key, placed) in open {
        match wanted.get(key) {
            None => closes.push(key.clone()),
            Some(w) if w == placed => {}
            Some(w) => match (&placed.kind, &w.kind) {
                (Kind::Layer(a), Kind::Layer(b))
                    if placed.namespace == w.namespace && a.events_transparent == b.events_transparent =>
                {
                    changes.push(Step::Change(key.clone(), a.clone(), b.clone()))
                }
                _ => {
                    closes.push(key.clone());
                    opens.push(Step::Open(key.clone(), w.clone()));
                }
            },
        }
    }
    for (key, placed) in wanted {
        if !open.contains_key(key) {
            opens.push(Step::Open(key.clone(), placed.clone()));
        }
    }
    // A popup's parent closing takes the popup with it; close popups first anyway.
    closes.sort_by_key(|k| !matches!(open.get(k).map(|p| &p.kind), Some(Kind::Popup(_))));
    opens.sort_by_key(|s| matches!(s, Step::Open(_, p) if matches!(p.kind, Kind::Popup(_))));
    closes
        .into_iter()
        .map(Step::Close)
        .chain(changes)
        .chain(opens)
        .collect()
}

/// Drops the popup opens of `steps` while one of our popups is closing (`going`: asked to close,
/// its `Closed` not seen yet) or `steps` closes one. iced_exwlshell creates a popup at once but
/// destroys a closed one only at the end of its loop turn, so a hover window swapped in one
/// step asked for the new grabbing popup while the old one still had the grab, and smithay
/// killed the shell with `not_the_topmost_popup` ("Protocol error 2 on object wl_surface").
/// The open comes back on the reconcile after the old popup's `Closed`.
pub fn hold_popup_opens(steps: Vec<Step>, open: &BTreeMap<SurfaceKey, Placed>, going: bool) -> Vec<Step> {
    let closing = steps
        .iter()
        .any(|s| matches!(s, Step::Close(k) if matches!(open.get(k).map(|p| &p.kind), Some(Kind::Popup(_)))));
    if !going && !closing {
        return steps;
    }
    steps
        .into_iter()
        .filter(|s| !matches!(s, Step::Open(_, p) if matches!(p.kind, Kind::Popup(_))))
        .collect()
}

#[cfg(test)]
mod tests;
