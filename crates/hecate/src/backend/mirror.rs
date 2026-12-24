//! Output mirroring: an output that shows another output's picture.
//!
//! A mirror is a connected, lit output that is not part of the layout. It holds no workspaces,
//! windows or layer surfaces, it is not a wl_output to clients (so the shell puts no bar on
//! it, and a lock client no lock screen: it shows the source's), and the pointer never enters
//! it. It is set with `[outputs."<name>"] mirror = "<source>"` (the config, a profile of the
//! output state file, or a runtime override through the `mirror` request).
//!
//! The mirror is a copy of the source's frame, not a second layout: each time a frame of the
//! source is drawn, the mirror gets a redraw, which draws the source's scene again into a
//! texture the size of the source (with its own damage tracking, so only what changed is
//! drawn) and puts that texture on the mirror, scaled to fit with black bars or stretched.
//! It all happens in the element list (`Hecate::render_elements_for`), on the renderer the
//! backend draws with, so tty, winit and headless need nothing of their own; tty composites
//! the mirror's frame (a texture is never a scanout candidate) and flips it at the mirror's
//! own refresh.
//!
//! The mirror follows its source's power (DPMS) and gamma (night light): both are set on the
//! source by clients and copied to its mirrors, the ramp resampled to the mirror's length.

use std::cell::RefCell;
use std::collections::HashMap;

use anyhow::Context as _;
use hecate_ipc::{self as ipc, Payload, Reply};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::element::{Element, Id, Kind, RenderElement, UnderlyingStorage};
use smithay::backend::renderer::gles::{GlesError, GlesFrame, GlesRenderer, GlesTexture};
use smithay::backend::renderer::utils::{CommitCounter, DamageBag, DamageSet, DamageSnapshot, OpaqueRegions};
use smithay::backend::renderer::{Bind, ContextId, Offscreen, Renderer};
use smithay::output::Output;
use smithay::utils::user_data::UserDataMap;
use smithay::utils::{Buffer, Physical, Rectangle, Scale, Size, Transform};

use crate::config::{MirrorOf, MirrorScaling};
use crate::render::HecateElement;
use crate::state::{Hecate, State};

/// The mirrors, and what they need to follow their sources.
#[derive(Default)]
pub struct Mirrors {
    /// Every output that mirrors another, with what it shows.
    pub targets: HashMap<Output, Target>,
    /// Outputs or their config changed: `State::refresh_mirrors` looks again.
    pub dirty: bool,
    /// The gamma ramp a client set on an output, by output name, so a mirror that starts
    /// later gets it too.
    pub gamma: HashMap<String, Vec<u16>>,
}

/// What a mirror shows.
pub struct Target {
    pub source: Output,
    pub scaling: MirrorScaling,
    /// The source's picture as last drawn for this mirror.
    frame: RefCell<Option<SourceFrame>>,
}

impl Target {
    fn new(source: Output, scaling: MirrorScaling) -> Self {
        Target {
            source,
            scaling,
            frame: RefCell::new(None),
        }
    }
}

/// A screen's scene drawn into a texture of the screen's size, with its own damage tracking, so
/// only what changed is drawn again. A mirror shows it, and so does a zoomed screen.
pub(crate) struct SourceFrame {
    /// The id for the element that shows it, stable while the texture is (damage tracking): a new
    /// texture is a new element, drawn whole.
    pub(crate) id: Id,
    pub(crate) texture: GlesTexture,
    /// The texture holds the last frame (buffer age 1), so only what changed is drawn.
    drawn: bool,
    tracker: OutputDamageTracker,
    /// The source's size (its transform applied: the picture as it looks on the monitor).
    pub(crate) size: Size<i32, Physical>,
    scale: f64,
    context: ContextId<GlesTexture>,
    /// What changed in the texture, in its own pixels, frame by frame.
    pub(crate) damage: DamageBag<i32, Physical>,
}

/// Where a source of `src` pixels goes on a mirror of `dst` pixels.
pub fn place(
    src: Size<i32, Physical>,
    dst: Size<i32, Physical>,
    scaling: MirrorScaling,
) -> Rectangle<i32, Physical> {
    if src.w <= 0 || src.h <= 0 || dst.w <= 0 || dst.h <= 0 {
        return Rectangle::from_size(dst);
    }
    match scaling {
        MirrorScaling::Stretch => Rectangle::from_size(dst),
        MirrorScaling::Fit => {
            let k = (dst.w as f64 / src.w as f64).min(dst.h as f64 / src.h as f64);
            let w = ((src.w as f64 * k).round() as i32).clamp(1, dst.w);
            let h = ((src.h as f64 * k).round() as i32).clamp(1, dst.h);
            Rectangle::new(((dst.w - w) / 2, (dst.h - h) / 2).into(), (w, h).into())
        }
    }
}

/// A gamma ramp (red, green, blue concatenated, `len / 3` entries each) resampled to `size`
/// entries per channel.
pub fn resample_gamma(ramp: &[u16], size: usize) -> Vec<u16> {
    let from = ramp.len() / 3;
    if from == size || from == 0 || size == 0 {
        return ramp.to_vec();
    }
    let mut out = Vec::with_capacity(size * 3);
    for channel in ramp.chunks_exact(from).take(3) {
        for i in 0..size {
            let x = if size == 1 {
                0.
            } else {
                i as f64 * (from - 1) as f64 / (size - 1) as f64
            };
            let lo = x.floor() as usize;
            let hi = (lo + 1).min(from - 1);
            let t = x - lo as f64;
            let v = channel[lo] as f64 * (1. - t) + channel[hi] as f64 * t;
            out.push(v.round().clamp(0., u16::MAX as f64) as u16);
        }
    }
    out
}

/// The output's size as it looks (its transform applied), in pixels.
fn transformed_size(output: &Output) -> Option<Size<i32, Physical>> {
    let mode = output.current_mode()?;
    Some(output.current_transform().transform_size(mode.size))
}

impl Hecate {
    /// What `output` should mirror per the config: the source at the end of a chain of
    /// mirrors, when that source is lit and the chain is no loop.
    pub fn mirror_plan(&self, output: &Output) -> Option<(Output, MirrorScaling)> {
        let wants = |o: &Output| -> Option<Output> {
            let name = self
                .config
                .outputs
                .get(&o.name())?
                .mirror
                .as_ref()?
                .source()?
                .to_string();
            self.output_state
                .keys()
                .find(|x| x.name() == name && *x != o)
                .cloned()
        };
        let mut source = wants(output)?;
        let mut seen = vec![output.clone()];
        while let Some(next) = wants(&source) {
            if seen.contains(&source) {
                // A loop: no one in it mirrors.
                return None;
            }
            seen.push(source);
            source = next;
        }
        if seen.contains(&source) {
            return None;
        }
        let scaling = self
            .config
            .outputs
            .get(&output.name())
            .and_then(|o| o.mirror_scaling)
            .unwrap_or_default();
        Some((source, scaling))
    }

    /// The outputs that mirror `source`.
    pub fn mirrors_of(&self, source: &Output) -> Vec<Output> {
        self.mirrors
            .targets
            .iter()
            .filter(|(_, t)| &t.source == source)
            .map(|(o, _)| o.clone())
            .collect()
    }

    pub fn is_mirror(&self, output: &Output) -> bool {
        self.mirrors.targets.contains_key(output)
    }

    /// A lit output by name, in the layout or a mirror.
    pub fn output_named(&self, name: &str) -> Option<Output> {
        self.output_state.keys().find(|o| o.name() == name).cloned()
    }

    /// Make a registered output that isn't in the layout a mirror.
    pub(super) fn start_mirror(&mut self, output: &Output, source: Output, scaling: MirrorScaling) {
        tracing::info!("output {} mirrors {}", output.name(), source.name());
        self.mirrors
            .targets
            .insert(output.clone(), Target::new(source, scaling));
        self.output_heads_dirty = true;
        self.queue_redraw(output);
    }

    /// Elements of a mirror: the source's picture, scaled. None for an output that isn't one.
    pub fn mirror_elements(
        &self,
        renderer: &mut GlesRenderer,
        output: &Output,
    ) -> Option<Vec<HecateElement>> {
        let target = self.mirrors.targets.get(output)?;
        let Some(src_size) = transformed_size(&target.source).filter(|s| s.w > 0 && s.h > 0) else {
            // The source is going away: black until the mirror is a desktop again.
            return Some(Vec::new());
        };
        let Some(dst_size) = transformed_size(output) else {
            return Some(Vec::new());
        };
        let scale = target.source.current_scale().fractional_scale();
        let elements = self.render_elements_for(renderer, &target.source, true, false);
        let mut frame = target.frame.borrow_mut();
        let Some(f) = SourceFrame::draw(&mut frame, renderer, src_size, scale, &elements, &output.name())
        else {
            return Some(Vec::new());
        };
        let geometry = place(src_size, dst_size, target.scaling);
        let damage = f.damage.snapshot();
        Some(vec![HecateElement::Mirror(MirrorElement {
            id: f.id.clone(),
            commit: damage.current_commit(),
            texture: f.texture.clone(),
            src: Rectangle::from_size((src_size.w as f64, src_size.h as f64).into()),
            source_size: src_size,
            geometry,
            damage,
        })])
    }
}

impl SourceFrame {
    /// Bring the frame in `slot` up to date with `elements`, making it anew when the size, the
    /// scale or the renderer changed. None, and an empty slot, when that fails.
    pub(crate) fn draw<'a>(
        slot: &'a mut Option<SourceFrame>,
        renderer: &mut GlesRenderer,
        size: Size<i32, Physical>,
        scale: f64,
        elements: &[HecateElement],
        output: &str,
    ) -> Option<&'a mut SourceFrame> {
        let context = renderer.context_id();
        let stale = |f: &SourceFrame| f.size != size || f.scale != scale || f.context != context;
        let drawn = (|| -> anyhow::Result<SourceFrame> {
            let mut frame = match slot.take().filter(|f| !stale(f)) {
                Some(frame) => frame,
                None => new_frame(renderer, size, scale)?,
            };
            let mut target = renderer
                .bind(&mut frame.texture)
                .context("binding the screen's texture")?;
            let age = usize::from(frame.drawn);
            let res = frame
                .tracker
                .render_output(renderer, &mut target, age, elements, [0., 0., 0., 1.])
                .context("drawing the screen")?;
            if let Some(damage) = res.damage {
                frame.damage.add(damage.iter().copied());
            }
            drop(target);
            frame.drawn = true;
            Ok(frame)
        })();
        match drawn {
            Ok(frame) => Some(slot.insert(frame)),
            Err(err) => {
                tracing::warn!("copy of the screen for {output}: {err:#}");
                None
            }
        }
    }
}

fn new_frame(
    renderer: &mut GlesRenderer,
    size: Size<i32, Physical>,
    scale: f64,
) -> anyhow::Result<SourceFrame> {
    let texture: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, (size.w, size.h).into())
        .context("creating the texture")?;
    let mut damage = DamageBag::default();
    damage.add([Rectangle::from_size(size)]);
    Ok(SourceFrame {
        id: Id::new(),
        texture,
        drawn: false,
        // The scene is drawn upright: the source's transform is already in `size`.
        tracker: OutputDamageTracker::new(size, scale, Transform::Normal),
        size,
        scale,
        context: renderer.context_id(),
        damage,
    })
}

/// The source's picture on a mirror.
pub struct MirrorElement {
    id: Id,
    commit: CommitCounter,
    texture: GlesTexture,
    src: Rectangle<f64, Buffer>,
    source_size: Size<i32, Physical>,
    geometry: Rectangle<i32, Physical>,
    damage: DamageSnapshot<i32, Physical>,
}

impl Element for MirrorElement {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        self.commit
    }

    fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.geometry
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        self.src
    }

    fn transform(&self) -> Transform {
        Transform::Normal
    }

    fn damage_since(&self, _scale: Scale<f64>, commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        let full = || DamageSet::from_slice(&[Rectangle::from_size(self.geometry.size)]);
        let Some(damage) = self.damage.damage_since(commit) else {
            return full();
        };
        // From the source's pixels to the mirror's, rounded out, plus a pixel for the filter.
        let sx = self.geometry.size.w as f64 / self.source_size.w.max(1) as f64;
        let sy = self.geometry.size.h as f64 / self.source_size.h.max(1) as f64;
        damage
            .iter()
            .filter_map(|r| {
                let x0 = ((r.loc.x as f64 * sx).floor() as i32 - 1).max(0);
                let y0 = ((r.loc.y as f64 * sy).floor() as i32 - 1).max(0);
                let x1 = (((r.loc.x + r.size.w) as f64 * sx).ceil() as i32 + 1).min(self.geometry.size.w);
                let y1 = (((r.loc.y + r.size.h) as f64 * sy).ceil() as i32 + 1).min(self.geometry.size.h);
                (x1 > x0 && y1 > y0).then(|| Rectangle::new((x0, y0).into(), (x1 - x0, y1 - y0).into()))
            })
            .collect()
    }

    fn opaque_regions(&self, _scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        OpaqueRegions::from_slice(&[Rectangle::from_size(self.geometry.size)])
    }

    fn alpha(&self) -> f32 {
        1.
    }

    fn kind(&self) -> Kind {
        Kind::Unspecified
    }
}

impl RenderElement<GlesRenderer> for MirrorElement {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
        _cache: Option<&UserDataMap>,
    ) -> Result<(), GlesError> {
        frame.render_texture_from_to(
            &self.texture,
            src,
            dst,
            damage,
            opaque_regions,
            Transform::Normal,
            1.,
            None,
            &[],
        )
    }

    fn underlying_storage(&self, _renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        None
    }
}

impl State {
    /// Make outputs mirrors, or desktops again, as the config now says. Runs every loop
    /// iteration, does something only after outputs or their config changed.
    pub fn refresh_mirrors(&mut self) {
        if !std::mem::take(&mut self.hecate.mirrors.dirty) {
            return;
        }
        let mut outputs: Vec<Output> = self.hecate.output_state.keys().cloned().collect();
        outputs.sort_by_key(|o| o.name());
        let plans: Vec<(Output, Option<(Output, MirrorScaling)>)> = outputs
            .iter()
            .map(|o| (o.clone(), self.hecate.mirror_plan(o)))
            .collect();
        // Desktops first, so the layout is never left without an output.
        for (o, plan) in &plans {
            if plan.is_none() && self.hecate.mirrors.targets.remove(o).is_some() {
                tracing::info!("output {} no longer mirrors", o.name());
                self.hecate.attach_output(o);
                if let Some(st) = self.hecate.output_state.get_mut(o) {
                    st.vrr_applied = None;
                }
                // Its own gamma clients set it again.
                let _ = self.backend.set_gamma(o, None);
            }
        }
        let mut changed_sources = false;
        for (o, plan) in plans {
            let Some((source, scaling)) = plan else {
                continue;
            };
            match self.hecate.mirrors.targets.get_mut(&o) {
                Some(t) if t.source == source => {
                    if t.scaling != scaling {
                        t.scaling = scaling;
                        self.hecate.queue_redraw(&o);
                    }
                    continue;
                }
                Some(_) => {
                    self.hecate.mirrors.targets.remove(&o);
                    self.hecate.start_mirror(&o, source.clone(), scaling);
                }
                None => {
                    self.hecate.detach_output(&o);
                    self.hecate.start_mirror(&o, source.clone(), scaling);
                }
            }
            changed_sources = true;
            // Adaptive sync paces one output's frames: not a copy of another's.
            self.backend.set_vrr(&o, false);
            if let Some(st) = self.hecate.output_state.get_mut(&o) {
                st.vrr_applied = Some(false);
            }
            self.copy_gamma(&source, &o);
            // Power follows the source.
            let source_on = self
                .hecate
                .output_state
                .get(&source)
                .is_some_and(|s| !s.powered_off);
            self.backend.set_output_powered(&mut self.hecate, &o, source_on);
        }
        if changed_sources {
            // The pointer was on an output that is a mirror now: onto the layout again.
            let pos = self.hecate.pointer_location;
            let first = self.hecate.wm.outputs().next().cloned();
            if self.hecate.wm.output_at(pos).is_none()
                && let Some(o) = first
            {
                let center = crate::wm::geometry::center(crate::wm::Wm::output_geometry(&o));
                self.warp_pointer(center.to_f64());
            }
        }
        self.hecate.queue_redraw_all();
    }

    /// Put `source`'s gamma ramp on `mirror` (or none, when it has none).
    fn copy_gamma(&mut self, source: &Output, mirror: &Output) {
        let ramp = self.hecate.mirrors.gamma.get(&source.name()).cloned();
        let ramp = match (ramp, self.backend.gamma_size(mirror)) {
            (Some(r), Some(size)) if size > 0 => Some(resample_gamma(&r, size as usize)),
            _ => None,
        };
        if let Err(err) = self.backend.set_gamma(mirror, ramp) {
            tracing::debug!("gamma on mirror {}: {err:?}", mirror.name());
        }
    }

    /// Set (Some) or reset (None) an output's gamma ramp, and its mirrors'.
    pub fn set_output_gamma(&mut self, output: &Output, ramp: Option<Vec<u16>>) -> anyhow::Result<()> {
        self.backend.set_gamma(output, ramp.clone())?;
        match ramp {
            Some(r) => self.hecate.mirrors.gamma.insert(output.name(), r),
            None => self.hecate.mirrors.gamma.remove(&output.name()),
        };
        for mirror in self.hecate.mirrors_of(output) {
            self.copy_gamma(output, &mirror);
        }
        Ok(())
    }

    /// The `mirror` request: a runtime override of `outputs.<output>.mirror`.
    pub fn ipc_mirror(
        &mut self,
        output: String,
        source: Option<String>,
        scaling: Option<ipc::MirrorScaling>,
    ) -> Reply {
        let known = |name: &str| self.hecate.output_state.keys().any(|o| o.name() == name);
        if !known(&output) {
            return Reply::error(format!("no output {output:?}"));
        }
        if let Some(src) = &source {
            if src == &output {
                return Reply::error("an output can't mirror itself");
            }
            if !known(src) {
                return Reply::error(format!("no output {src:?}"));
            }
        }
        let value = match &source {
            Some(src) => serde_json::to_value(MirrorOf::Output(src.clone())),
            // `false`, not unset: it must win over a profile or config that says otherwise.
            None => serde_json::to_value(MirrorOf::Off(false)),
        }
        .unwrap_or_default();
        let mut entries = vec![(format!("outputs.{output}.mirror"), value)];
        if let Some(s) = scaling {
            let s = match s {
                ipc::MirrorScaling::Fit => MirrorScaling::Fit,
                ipc::MirrorScaling::Stretch => MirrorScaling::Stretch,
            };
            entries.push((
                format!("outputs.{output}.mirror_scaling"),
                serde_json::to_value(s).unwrap_or_default(),
            ));
        }
        // Validation turns down a loop of mirrors, through overrides and profiles alike.
        if let Err(e) = self.set_overrides(entries, false) {
            return Reply::error(e);
        }
        self.refresh_mirrors();
        Reply::ok(Payload::Unit(ipc::Ack {}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_keeps_the_shape_and_centres() {
        let r = place((2560, 1440).into(), (1920, 1200).into(), MirrorScaling::Fit);
        assert_eq!(r, Rectangle::new((0, 60).into(), (1920, 1080).into()));
        let r = place((1080, 1920).into(), (1920, 1080).into(), MirrorScaling::Fit);
        assert_eq!(r, Rectangle::new((656, 0).into(), (608, 1080).into()));
        let r = place((2560, 1440).into(), (1920, 1200).into(), MirrorScaling::Stretch);
        assert_eq!(r, Rectangle::from_size((1920, 1200).into()));
        let r = place((1920, 1080).into(), (1920, 1080).into(), MirrorScaling::Fit);
        assert_eq!(r, Rectangle::from_size((1920, 1080).into()));
    }

    #[test]
    fn gamma_is_resampled_per_channel() {
        let ramp: Vec<u16> = [0u16, 100, 200]
            .iter()
            .chain([0u16, 1000, 2000].iter())
            .chain([0u16, 65535, 65535].iter())
            .copied()
            .collect();
        let out = resample_gamma(&ramp, 5);
        assert_eq!(out.len(), 15);
        assert_eq!(&out[..5], &[0, 50, 100, 150, 200]);
        assert_eq!(&out[5..10], &[0, 500, 1000, 1500, 2000]);
        assert_eq!(out[10], 0);
        assert_eq!(out[14], 65535);
        assert_eq!(resample_gamma(&ramp, 3), ramp);
    }
}
