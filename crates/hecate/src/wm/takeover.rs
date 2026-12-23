//! Takeover and restore (plan §8a.8).
//!
//! A virtual output added while every monitor is powered off is remote mode: it takes over
//! every window of the dark monitors, hidden workspaces and minimized windows included, and
//! the pointer can't leave it. Its removal puts every window back exactly where it was. Added
//! while a monitor is on, a virtual output is only an extra output and nothing moves.

use std::collections::HashMap;

use smithay::desktop::Window;
use smithay::output::Output;
use smithay::utils::{IsAlive, Logical, Point, Rectangle, Size};

use super::geometry;
use super::window::{Maximized, WindowData};
use super::{WindowExt, Wm};
use crate::config::{Config, WorkspaceKind, WorkspaceScope};
use crate::state::{Hecate, State};
use crate::virtual_output::{Away, Home, Parked, Takeover, is_virtual};

/// Its rect comes from the output (maximized, fullscreen, snapped), not from the user.
pub(super) fn is_fitted(d: &WindowData) -> bool {
    d.fullscreen || d.maximized != Maximized::No || d.snapped.is_some()
}

/// Where the top-left `p` of a `size` rect goes when it moves from `from` to `to`: the same
/// relative spot, kept inside `to` as far as it fits. With no `from`, it is only kept inside.
pub(super) fn place(
    p: Point<i32, Logical>,
    size: Size<i32, Logical>,
    from: Option<Rectangle<i32, Logical>>,
    to: Rectangle<i32, Logical>,
) -> Point<i32, Logical> {
    let (x, y) = match from {
        Some(fg) => {
            let rel_x = (p.x - fg.loc.x) as f64 / fg.size.w.max(1) as f64;
            let rel_y = (p.y - fg.loc.y) as f64 / fg.size.h.max(1) as f64;
            (
                to.loc.x + (rel_x * to.size.w as f64) as i32,
                to.loc.y + (rel_y * to.size.h as f64) as i32,
            )
        }
        None => (p.x, p.y),
    };
    let x = x.clamp(to.loc.x, (to.loc.x + to.size.w - size.w).max(to.loc.x));
    let y = y.clamp(to.loc.y, (to.loc.y + to.size.h - size.h).max(to.loc.y));
    (x, y).into()
}

pub(super) fn move_rect(
    r: Rectangle<i32, Logical>,
    from: Option<Rectangle<i32, Logical>>,
    to: Rectangle<i32, Logical>,
) -> Rectangle<i32, Logical> {
    Rectangle::new(place(r.loc, r.size, from, to), r.size)
}

impl Wm {
    /// The output whose area covers most of `rect`, among `outputs`.
    fn most_of<'a>(
        outputs: impl Iterator<Item = &'a Output>,
        rect: Rectangle<i32, Logical>,
    ) -> Option<&'a Output> {
        outputs
            .filter_map(|o| {
                Self::output_geometry(o)
                    .intersection(rect)
                    .map(|r| (o, r.size.w as i64 * r.size.h as i64))
            })
            .max_by_key(|(_, area)| *area)
            .map(|(o, _)| o)
    }

    /// Where a window is for a takeover by `virt`: `Some(Some(o))` on the physical output
    /// `o`, `Some(None)` on no output, `None` on another virtual output (left alone).
    fn takeover_source(&self, w: &Window, virt: &Output) -> Option<Option<Output>> {
        let on = match self.scope {
            WorkspaceScope::PerOutput => self
                .workspace_of(w)
                .and_then(|ws| ws.output.clone())
                .and_then(|n| self.output_by_name(&n)),
            WorkspaceScope::Global => {
                Self::most_of(self.outputs.iter().filter(|o| *o != virt), self.window_rect(w))
            }
        };
        match on {
            Some(o) if is_virtual(o) => None,
            Some(o) => Some(Some(o.clone())),
            None => Some(None),
        }
    }

    /// Whether a window is on the output called `name`, whose area is `area`: in its
    /// workspaces (`per_output`), or mostly inside `area` rather than on another output
    /// (`global`; outputs in `ignore` don't count). The output may be gone already.
    pub(super) fn is_on_area(
        &self,
        w: &Window,
        name: &str,
        area: Rectangle<i32, Logical>,
        ignore: &[Output],
    ) -> bool {
        match self.scope {
            WorkspaceScope::PerOutput => {
                self.workspace_of(w).and_then(|ws| ws.output.as_deref()) == Some(name)
            }
            WorkspaceScope::Global => {
                let rect = self.window_rect(w);
                let overlap = |g: Rectangle<i32, Logical>| {
                    g.intersection(rect)
                        .map_or(0, |r| r.size.w as i64 * r.size.h as i64)
                };
                let here = overlap(area);
                here > 0
                    && self
                        .outputs
                        .iter()
                        .filter(|o| o.name() != name && !ignore.contains(o))
                        .all(|o| overlap(Self::output_geometry(o)) <= here)
            }
        }
    }

    /// The workspace at 1-based `index` of an output's group, created in `auto` kind; the
    /// last one when there are fewer.
    pub(super) fn workspace_at_index(&mut self, output: &Output, index: usize) -> Option<u64> {
        self.nth_workspace(output, index.max(1) as u32).or_else(|| {
            let group = self.group_of_output(output);
            self.group_ids(group.as_deref()).last().copied()
        })
    }

    /// `auto` kind: one empty workspace at the end of every group, after windows moved
    /// without `insert_window`.
    pub(super) fn fixup_all_groups(&mut self) {
        if self.kind != WorkspaceKind::Auto {
            return;
        }
        let mut groups: Vec<Option<String>> = Vec::new();
        for ws in &self.workspaces {
            if !groups.contains(&ws.output) {
                groups.push(ws.output.clone());
            }
        }
        for g in groups {
            self.auto_fixup(g.as_deref());
        }
    }

    pub(super) fn all_workspace_windows(&self) -> Vec<Window> {
        self.workspaces
            .iter()
            .flat_map(|ws| ws.windows.iter().chain(ws.minimized.iter()))
            .cloned()
            .collect()
    }
}

/// A window put somewhere without an animation from where it was.
pub(super) fn settle(d: &mut WindowData) {
    d.anims.last_target = None;
    d.anims.moving = None;
}

/// Move a rect by `delta`.
fn shifted(r: Rectangle<i32, Logical>, delta: Point<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new(r.loc + delta, r.size)
}

/// Put a window back where `home` says, on `out` (its home output, None for a `global`
/// window that was on no output), relative to where that output is now. `from` is the area
/// it sits on now, for a restore rect it got there.
pub(super) fn put_home(
    wm: &mut Wm,
    config: &Config,
    w: &Window,
    home: &Home,
    out: Option<&Output>,
    from: Rectangle<i32, Logical>,
) {
    // No index from `global` workspaces: when the scope changed since, the one it is in now.
    let index = home.ws_index.or_else(|| match wm.scope {
        WorkspaceScope::PerOutput => wm.workspace_index(w.data().workspace),
        WorkspaceScope::Global => None,
    });
    if let (Some(o), Some(i)) = (out, index)
        && let Some(id) = wm.workspace_at_index(o, i)
    {
        wm.move_window_to_workspace_raw(w, id);
    }
    let ogeo = out.map(Wm::output_geometry);
    let delta = ogeo.map_or_else(|| Point::from((0, 0)), |g| g.loc - home.area.loc);
    let size = w.geometry().size;
    let mut d = w.data();
    let fitted = is_fitted(&d);
    if fitted && !home.fitted {
        // Maximized while streamed: its restore rect is on the area it sits on.
        d.loc = home.loc + delta;
        if let Some(to) = ogeo {
            d.restore = d.restore.map(|r| move_rect(r, Some(from), to));
        }
    } else if !fitted && home.fitted {
        // Unmaximized while streamed: back to where it would have gone at home.
        d.loc = home.restore.map_or(home.loc, |r| r.loc) + delta;
        d.restore = None;
    } else {
        d.loc = home.loc + delta;
        d.restore = home.restore.map(|r| shifted(r, delta));
    }
    // Another monitor on the same port, or another mode: what was in view may not be.
    if let Some(o) = out.filter(|o| Wm::output_geometry(o).size != home.area.size) {
        let room = room(o, config);
        d.loc = place(d.loc, size, None, room);
        d.restore = d.restore.map(|r| move_rect(r, None, room));
    }
    settle(&mut d);
}

/// The part of `output` a window can fill without its frame leaving it or the bar covering it.
pub(super) fn room(output: &Output, config: &Config) -> Rectangle<i32, Logical> {
    crate::render::border::default_extents(config).inside(Wm::usable_area(output, config))
}

impl Hecate {
    /// Bar the powered-off monitors from the pointer while a virtual output holds their
    /// windows, and nothing otherwise. Runs on takeover, restore and every power change.
    pub fn update_pointer_bars(&mut self) {
        let taken_over = self.virtual_outputs.iter().any(|v| v.takeover.is_some());
        self.wm.barred = if taken_over {
            self.wm
                .outputs()
                .filter(|o| !is_virtual(o) && self.output_state.get(*o).is_some_and(|s| s.powered_off))
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
    }
}

impl State {
    /// A new virtual output takes over when every physical output is powered off (also when
    /// there is none) and no other virtual output already holds the windows.
    pub(crate) fn virtual_output_can_take_over(&self, virt: &Output) -> bool {
        let added_dark = self
            .hecate
            .virtual_outputs
            .get(virt)
            .is_some_and(|v| v.added_dark);
        added_dark && !self.hecate.virtual_outputs.iter().any(|v| v.takeover.is_some())
    }

    /// Every physical output is powered off; also true when there is none.
    pub(crate) fn all_monitors_dark(&self) -> bool {
        self.hecate
            .wm
            .outputs()
            .filter(|o| !is_virtual(o))
            .all(|o| self.hecate.output_state.get(o).is_some_and(|s| s.powered_off))
    }

    /// Move every window of the physical outputs onto `virt`, remembering where each was.
    /// Windows still waiting for a monitor from an earlier stream (`parked`, `away`) keep
    /// that home.
    pub(crate) fn virtual_output_take_over(&mut self, virt: &Output) {
        let parked = self.hecate.virtual_outputs.parked.take();
        let mut known: Vec<(Window, Home)> = std::mem::take(&mut self.hecate.virtual_outputs.away)
            .into_iter()
            .map(|a| (a.window, a.home))
            .collect();
        if let Some(p) = &parked {
            known.extend(p.takeover.homes.iter().cloned());
        }
        // Windows whose monitor went away with none left to go to.
        let stranded = std::mem::take(&mut self.hecate.virtual_outputs.stranded);
        known.extend(
            stranded
                .iter()
                .filter_map(|s| Some((s.window.clone(), s.home.clone()?))),
        );
        known.retain(|(w, _)| w.alive());

        let wm = &mut self.hecate.wm;
        let per_output = wm.scope == WorkspaceScope::PerOutput;
        let physical: Vec<Output> = wm.outputs().filter(|o| !is_virtual(o)).cloned().collect();
        let focused = wm
            .focused_output
            .clone()
            .filter(|o| !is_virtual(o))
            .map(|o| o.name())
            .or_else(|| physical.first().map(|o| o.name()))
            .or_else(|| parked.as_ref().and_then(|p| p.takeover.focused_output.clone()));
        let mut active_index = HashMap::new();
        if per_output {
            for o in &physical {
                if let Some(i) = wm.workspace_index(wm.active_workspace_id(o)) {
                    active_index.insert(o.name(), i);
                }
            }
        }
        if let Some(p) = &parked {
            for (name, i) in &p.takeover.active_index {
                active_index.entry(name.clone()).or_insert(*i);
            }
        }
        let layout: Vec<(String, Rectangle<i32, Logical>)> = physical
            .iter()
            .map(|o| (o.name(), Wm::output_geometry(o)))
            .chain(
                parked
                    .iter()
                    .flat_map(|p| p.takeover.layout.iter().cloned())
                    .filter(|(n, _)| !physical.iter().any(|o| o.name() == *n)),
            )
            .collect();

        let vgeo = Wm::output_geometry(virt);
        // The area a parked takeover left its windows on (`global`), if they are there.
        let parked_area = |wm: &Wm, w: &Window| {
            parked
                .as_ref()
                .filter(|p| wm.is_on_area(w, &p.name, p.area, std::slice::from_ref(virt)))
                .map(|p| p.area)
        };
        let mut homes = Vec::new();
        for w in wm.all_workspace_windows() {
            let known_home = known.iter().find(|(k, _)| *k == w).map(|(_, h)| h.clone());
            let source = wm.takeover_source(&w, virt);
            // `per_output`: a parked takeover's workspaces went to the first output added,
            // this one, so its windows are on it already.
            let on_virt = per_output && wm.is_on_area(&w, &virt.name(), vgeo, &[]);
            let left_parked = if on_virt { None } else { parked_area(wm, &w) };
            // Moved from: its physical output, else the area a parked takeover left it on.
            let from: Option<Rectangle<i32, Logical>> = match &source {
                Some(Some(o)) => Some(Wm::output_geometry(o)),
                // (`per_output`: those are on this one already.)
                _ if on_virt => None,
                _ => left_parked.or_else(|| stranded.iter().find(|s| s.window == w).map(|s| s.area)),
            };
            let home = match (known_home, &source) {
                (Some(h), _) => Some(h),
                // On another virtual output: left alone.
                (None, None) => continue,
                // Opened during an earlier stream and parked with it: no home of its own.
                (None, Some(None)) if left_parked.is_some() => None,
                (None, Some(from_output)) => {
                    let d = w.data();
                    Some(Home {
                        output: from_output.as_ref().map(|o| o.name()),
                        area: from_output
                            .as_ref()
                            .map_or_else(Rectangle::default, Wm::output_geometry),
                        loc: d.loc,
                        restore: d.restore,
                        fitted: is_fitted(&d),
                        ws_index: if per_output {
                            wm.workspace_index(d.workspace)
                        } else {
                            None
                        },
                    })
                }
            };
            if per_output && !on_virt {
                let index = home
                    .as_ref()
                    .and_then(|h| h.ws_index)
                    .or_else(|| wm.workspace_index(w.data().workspace))
                    .unwrap_or(1);
                if let Some(id) = wm.workspace_at_index(virt, index) {
                    wm.move_window_to_workspace_raw(&w, id);
                }
            }
            let size = w.geometry().size;
            {
                let mut d = w.data();
                d.loc = place(d.loc, size, from, vgeo);
                d.restore = d.restore.map(|r| move_rect(r, from, vgeo));
                settle(&mut d);
            }
            if let Some(h) = home {
                homes.push((w, h));
            }
        }
        if per_output {
            let index = focused
                .as_ref()
                .and_then(|n| active_index.get(n))
                .copied()
                .unwrap_or(1);
            if let Some(id) = wm.workspace_at_index(virt, index) {
                wm.active.insert(virt.name(), id);
            }
        }
        wm.fixup_all_groups();
        wm.workspaces_dirty = true;
        wm.focused_output = Some(virt.clone());

        let moved: Vec<Window> = homes.iter().map(|(w, _)| w.clone()).collect();
        for w in &moved {
            self.refit_window(w, virt);
        }
        let count = homes.len();
        let pointer = match &parked {
            Some(p) if physical.is_empty() => p.takeover.pointer,
            _ => self.hecate.pointer_location,
        };
        if let Some(vo) = self.hecate.virtual_outputs.get_mut(virt) {
            vo.takeover = Some(Takeover {
                homes,
                pointer,
                layout,
                focused_output: focused,
                active_index,
            });
        }
        self.hecate.update_pointer_bars();
        self.warp_pointer(geometry::center(vgeo).to_f64());
        self.focus_topmost();
        self.hecate.queue_redraw_all();
        tracing::info!(
            "virtual output {} took over {count} windows from the powered-off outputs",
            virt.name()
        );
    }

    /// Put back what `virt`'s takeover moved; nothing when it took nothing over. Runs while
    /// `virt` still exists, before the unplug path. With no other output left to put the
    /// windows on, the takeover is parked until a monitor is added.
    pub(crate) fn virtual_output_restore(&mut self, virt: &Output) {
        let Some(t) = self
            .hecate
            .virtual_outputs
            .get_mut(virt)
            .and_then(|v| v.takeover.take())
        else {
            return;
        };
        let area = Wm::output_geometry(virt);
        if !self.hecate.wm.outputs().any(|o| o != virt) {
            tracing::info!(
                "virtual output {}: no output left, its {} windows wait for a monitor",
                virt.name(),
                t.homes.len()
            );
            self.hecate.virtual_outputs.parked = Some(Parked {
                takeover: t,
                name: virt.name(),
                area,
            });
            self.hecate.update_pointer_bars();
            return;
        }
        self.restore_takeover(t, Some(virt), &virt.name(), area);
    }

    /// Put a takeover's windows back. `virt` is the virtual output it moved them onto, or
    /// None when that is gone already (a parked takeover), `name` and `area` what it was.
    /// Needs another output to exist.
    fn restore_takeover(
        &mut self,
        t: Takeover,
        virt: Option<&Output>,
        name: &str,
        area: Rectangle<i32, Logical>,
    ) {
        let wm = &mut self.hecate.wm;
        let per_output = wm.scope == WorkspaceScope::PerOutput;
        let not_virt = |o: &Output| Some(o) != virt;
        let other = |wm: &Wm, name: &str| wm.output_by_name(name).filter(|o| not_virt(o)).cloned();
        let fallback = t
            .focused_output
            .as_deref()
            .and_then(|n| other(wm, n))
            .or_else(|| wm.outputs().find(|o| not_virt(o) && !is_virtual(o)).cloned())
            .or_else(|| wm.outputs().find(|o| not_virt(o)).cloned());

        // Lower workspace indices first, so `auto` kind creates them in order.
        let mut homes = t.homes;
        homes.sort_by_key(|(_, h)| h.ws_index.unwrap_or(0));
        let mut placed: Vec<(Window, Option<Output>)> = Vec::new();
        let mut away: Vec<(Window, Home)> = Vec::new();
        for (w, home) in homes {
            if !w.alive() || wm.workspace_of(&w).is_none() {
                continue;
            }
            let out = match home.output.as_deref() {
                Some(n) => match other(wm, n) {
                    Some(o) => Some(o),
                    // Its monitor is gone: goes with the new ones, and home once it is back.
                    None => {
                        away.push((w, home));
                        continue;
                    }
                },
                // per_output and on no output: goes with the new ones.
                None if per_output => continue,
                None => None,
            };
            put_home(wm, &self.hecate.config, &w, &home, out.as_ref(), area);
            placed.push((w, out));
        }

        // Windows opened while streamed, or whose monitor is gone.
        if let Some(fb) = &fallback {
            let fgeo = Wm::output_geometry(fb);
            let ignore: Vec<Output> = virt.into_iter().cloned().collect();
            let rest: Vec<Window> = wm
                .all_workspace_windows()
                .into_iter()
                .filter(|w| !placed.iter().any(|(p, _)| p == w) && wm.is_on_area(w, name, area, &ignore))
                .collect();
            for w in rest {
                if per_output {
                    let index = wm.workspace_index(w.data().workspace).unwrap_or(1);
                    if let Some(id) = wm.workspace_at_index(fb, index) {
                        wm.move_window_to_workspace_raw(&w, id);
                    }
                }
                let size = w.geometry().size;
                {
                    let mut d = w.data();
                    d.loc = place(d.loc, size, Some(area), fgeo);
                    d.restore = d.restore.map(|r| move_rect(r, Some(area), fgeo));
                    settle(&mut d);
                }
                placed.push((w, Some(fb.clone())));
            }
        }

        if per_output {
            for (name, index) in &t.active_index {
                if let Some(o) = other(wm, name)
                    && let Some(id) = wm.workspace_at_index(&o, *index)
                {
                    wm.active.insert(name.clone(), id);
                }
            }
        }
        wm.fixup_all_groups();
        wm.workspaces_dirty = true;
        wm.focused_output = t
            .focused_output
            .as_deref()
            .and_then(|n| other(wm, n))
            .or_else(|| fallback.clone());

        for (w, out) in &placed {
            if let Some(o) = out {
                self.refit_window(w, o);
            }
        }
        // Where the restore left the windows of a missing monitor (after the refit), so a
        // move by the user since can be told apart.
        let count = placed.len();
        self.hecate
            .virtual_outputs
            .away
            .extend(away.into_iter().map(|(window, home)| {
                let put = window.data().loc;
                Away { window, home, put }
            }));
        self.hecate.update_pointer_bars();
        let wm = &self.hecate.wm;
        // The pointer goes back to the same spot of its output, wherever that is now.
        let pointer = t
            .layout
            .iter()
            .find(|(_, g)| g.to_f64().contains(t.pointer))
            .and_then(|(n, g)| {
                other(wm, n).map(|o| t.pointer - g.loc.to_f64() + Wm::output_geometry(&o).loc.to_f64())
            })
            .or_else(|| {
                fallback
                    .as_ref()
                    .map(|o| geometry::center(Wm::output_geometry(o)).to_f64())
            });
        if let Some(p) = pointer {
            self.warp_pointer(p);
        }
        self.focus_topmost();
        self.hecate.queue_redraw_all();
        tracing::info!("virtual output {name}: put {count} windows back");
    }

    /// Runs once per loop iteration with the monitors added since the last one: moves
    /// virtual outputs out of their way, keeps them dark during a takeover (remote mode),
    /// restores a parked takeover and sends windows waiting for them home.
    pub fn on_monitors_added(&mut self) {
        let added: Vec<Output> = std::mem::take(&mut self.hecate.virtual_outputs.monitors_added)
            .into_iter()
            .filter(|o| self.hecate.wm.outputs().any(|x| x == o))
            .collect();
        if added.is_empty() {
            return;
        }
        for o in &added {
            self.clear_virtual_outputs_from(o, &added);
        }
        if self.hecate.virtual_outputs.iter().any(|v| v.takeover.is_some()) {
            for o in &added {
                self.backend.set_output_powered(&mut self.hecate, o, false);
            }
        }
        if let Some(p) = self.hecate.virtual_outputs.parked.take() {
            self.restore_takeover(p.takeover, None, &p.name, p.area);
        }
        self.bring_away_windows_home();
    }

    /// Virtual outputs overlapping `monitor` move to the right of every output, with their
    /// windows and the pointer. `added`: monitors that just arrived, which don't own the
    /// windows they overlap.
    fn clear_virtual_outputs_from(&mut self, monitor: &Output, added: &[Output]) {
        let mgeo = Wm::output_geometry(monitor);
        let in_the_way: Vec<Output> = self
            .hecate
            .virtual_outputs
            .iter()
            .map(|v| v.output.clone())
            .filter(|v| Wm::output_geometry(v).overlaps(mgeo))
            .collect();
        for v in in_the_way {
            let old = Wm::output_geometry(&v);
            let right = self
                .hecate
                .wm
                .outputs()
                .filter(|o| **o != v)
                .map(|o| {
                    let g = Wm::output_geometry(o);
                    g.loc.x + g.size.w
                })
                .max()
                .unwrap_or(0);
            let delta = Point::from((right - old.loc.x, 0));
            let wm = &self.hecate.wm;
            let windows: Vec<Window> = wm
                .all_workspace_windows()
                .into_iter()
                .filter(|w| wm.is_on_area(w, &v.name(), old, added))
                .collect();
            for w in &windows {
                let mut d = w.data();
                d.loc += delta;
                d.restore = d.restore.map(|r| shifted(r, delta));
                settle(&mut d);
            }
            v.change_current_state(None, None, None, Some(old.loc + delta));
            self.hecate.output_heads_dirty = true;
            self.hecate.update_output_buffers(&v);
            smithay::desktop::layer_map_for_output(&v).arrange();
            tracing::info!(
                "virtual output {} moved to x = {} for {}",
                v.name(),
                old.loc.x + delta.x,
                monitor.name()
            );
            let p = self.hecate.pointer_location;
            if old.to_f64().contains(p) {
                self.warp_pointer(p + delta.to_f64());
            }
        }
        self.hecate.queue_redraw_all();
    }

    /// Windows put elsewhere go back to their monitor once it exists again,
    /// unless they were moved since. Dead windows are forgotten.
    fn bring_away_windows_home(&mut self) {
        let away = std::mem::take(&mut self.hecate.virtual_outputs.away);
        let mut waiting = Vec::new();
        let mut placed = Vec::new();
        for a in away {
            let wm = &mut self.hecate.wm;
            if !a.window.alive() || wm.workspace_of(&a.window).is_none() || !wm.is_where_put(&a) {
                continue;
            }
            let Some(out) = a
                .home
                .output
                .as_deref()
                .and_then(|n| wm.output_by_name(n))
                .cloned()
            else {
                waiting.push(a);
                continue;
            };
            let from = wm
                .output_for_window(&a.window)
                .map(Wm::output_geometry)
                .unwrap_or_else(|| Wm::output_geometry(&out));
            put_home(wm, &self.hecate.config, &a.window, &a.home, Some(&out), from);
            placed.push((a.window, out));
        }
        self.hecate.virtual_outputs.away = waiting;
        if placed.is_empty() {
            return;
        }
        self.hecate.wm.fixup_all_groups();
        self.hecate.wm.workspaces_dirty = true;
        for (w, o) in &placed {
            self.refit_window(w, o);
        }
        tracing::info!("{} windows back on their monitor", placed.len());
        self.hecate.queue_redraw_all();
    }
}
