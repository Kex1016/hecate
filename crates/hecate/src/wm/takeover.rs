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
use crate::config::{WorkspaceKind, WorkspaceScope};
use crate::state::{Hecate, State};
use crate::virtual_output::{Home, Takeover, is_virtual};

/// Its rect comes from the output (maximized, fullscreen, snapped), not from the user.
fn is_fitted(d: &WindowData) -> bool {
    d.fullscreen || d.maximized != Maximized::No || d.snapped.is_some()
}

/// Where the top-left `p` of a `size` rect goes when it moves from `from` to `to`: the same
/// relative spot, kept inside `to` as far as it fits. With no `from`, it is only kept inside.
fn place(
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

fn move_rect(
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

    /// Whether a window is on `virt` and nowhere else it should stay.
    fn is_on(&self, w: &Window, virt: &Output) -> bool {
        match self.scope {
            WorkspaceScope::PerOutput => {
                self.workspace_of(w).and_then(|ws| ws.output.as_deref()) == Some(virt.name().as_str())
            }
            WorkspaceScope::Global => Self::most_of(self.outputs.iter(), self.window_rect(w)) == Some(virt),
        }
    }

    /// The workspace at 1-based `index` of an output's group, created in `auto` kind; the
    /// last one when there are fewer.
    fn workspace_at_index(&mut self, output: &Output, index: usize) -> Option<u64> {
        self.nth_workspace(output, index.max(1) as u32).or_else(|| {
            let group = self.group_of_output(output);
            self.group_ids(group.as_deref()).last().copied()
        })
    }

    /// `auto` kind: one empty workspace at the end of every group, after windows moved
    /// without `insert_window`.
    fn fixup_all_groups(&mut self) {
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

    fn all_workspace_windows(&self) -> Vec<Window> {
        self.workspaces
            .iter()
            .flat_map(|ws| ws.windows.iter().chain(ws.minimized.iter()))
            .cloned()
            .collect()
    }
}

/// A window put somewhere without an animation from where it was.
fn settle(d: &mut WindowData) {
    d.anims.last_target = None;
    d.anims.moving = None;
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
        if self.hecate.virtual_outputs.iter().any(|v| v.takeover.is_some()) {
            return false;
        }
        self.hecate
            .wm
            .outputs()
            .filter(|o| *o != virt && !is_virtual(o))
            .all(|o| self.hecate.output_state.get(o).is_some_and(|s| s.powered_off))
    }

    /// Move every window of the physical outputs onto `virt`, remembering where each was.
    pub(crate) fn virtual_output_take_over(&mut self, virt: &Output) {
        let wm = &mut self.hecate.wm;
        let per_output = wm.scope == WorkspaceScope::PerOutput;
        let physical: Vec<Output> = wm.outputs().filter(|o| !is_virtual(o)).cloned().collect();
        let focused = wm
            .focused_output
            .clone()
            .filter(|o| !is_virtual(o))
            .or_else(|| physical.first().cloned());
        let mut active_index = HashMap::new();
        if per_output {
            for o in &physical {
                if let Some(i) = wm.workspace_index(wm.active_workspace_id(o)) {
                    active_index.insert(o.name(), i);
                }
            }
        }

        let vgeo = Wm::output_geometry(virt);
        let mut homes = Vec::new();
        for w in wm.all_workspace_windows() {
            let Some(from) = wm.takeover_source(&w, virt) else {
                continue;
            };
            let ws_index = if per_output {
                wm.workspace_index(w.data().workspace)
            } else {
                None
            };
            let home = {
                let d = w.data();
                Home {
                    output: from.as_ref().map(|o| o.name()),
                    loc: d.loc,
                    restore: d.restore,
                    fitted: is_fitted(&d),
                    ws_index,
                }
            };
            if per_output && let Some(id) = wm.workspace_at_index(virt, ws_index.unwrap_or(1)) {
                wm.move_window_to_workspace_raw(&w, id);
            }
            let fgeo = from.as_ref().map(Wm::output_geometry);
            let size = w.geometry().size;
            {
                let mut d = w.data();
                d.loc = place(d.loc, size, fgeo, vgeo);
                d.restore = d.restore.map(|r| move_rect(r, fgeo, vgeo));
                settle(&mut d);
            }
            homes.push((w, home));
        }
        if per_output {
            let index = focused
                .as_ref()
                .and_then(|o| active_index.get(&o.name()))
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
        let pointer = self.hecate.pointer_location;
        if let Some(vo) = self.hecate.virtual_outputs.get_mut(virt) {
            vo.takeover = Some(Takeover {
                homes,
                pointer,
                focused_output: focused.map(|o| o.name()),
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
    /// `virt` still exists, before the unplug path.
    pub(crate) fn virtual_output_restore(&mut self, virt: &Output) {
        let Some(t) = self
            .hecate
            .virtual_outputs
            .get_mut(virt)
            .and_then(|v| v.takeover.take())
        else {
            return;
        };
        let wm = &mut self.hecate.wm;
        let per_output = wm.scope == WorkspaceScope::PerOutput;
        let vgeo = Wm::output_geometry(virt);
        let other = |wm: &Wm, name: &str| wm.output_by_name(name).filter(|o| *o != virt).cloned();
        let fallback = t
            .focused_output
            .as_deref()
            .and_then(|n| other(wm, n))
            .or_else(|| wm.outputs().find(|o| *o != virt && !is_virtual(o)).cloned())
            .or_else(|| wm.outputs().find(|o| *o != virt).cloned());

        // Lower workspace indices first, so `auto` kind creates them in order.
        let mut homes = t.homes;
        homes.sort_by_key(|(_, h)| h.ws_index.unwrap_or(0));
        let mut placed: Vec<(Window, Option<Output>)> = Vec::new();
        for (w, home) in homes {
            if !w.alive() || wm.workspace_of(&w).is_none() {
                continue;
            }
            // Home unplugged meanwhile, or per_output and on no output: goes with the new ones.
            let out = match home.output.as_deref() {
                Some(n) => match other(wm, n) {
                    Some(o) => Some(o),
                    None => continue,
                },
                None if per_output => continue,
                None => None,
            };
            if let (Some(o), Some(i)) = (&out, home.ws_index)
                && let Some(id) = wm.workspace_at_index(o, i)
            {
                wm.move_window_to_workspace_raw(&w, id);
            }
            let ogeo = out.as_ref().map(Wm::output_geometry);
            {
                let mut d = w.data();
                let fitted = is_fitted(&d);
                if fitted && !home.fitted {
                    // Maximized while streamed: its restore rect is on the virtual output.
                    d.loc = home.loc;
                    if let Some(to) = ogeo {
                        d.restore = d.restore.map(|r| move_rect(r, Some(vgeo), to));
                    }
                } else if !fitted && home.fitted {
                    // Unmaximized while streamed: back to where it would have gone at home.
                    d.loc = home.restore.map_or(home.loc, |r| r.loc);
                    d.restore = None;
                } else {
                    d.loc = home.loc;
                    d.restore = home.restore;
                }
                settle(&mut d);
            }
            placed.push((w, out));
        }

        // Windows opened while streamed, or whose monitor is gone.
        if let Some(fb) = &fallback {
            let fgeo = Wm::output_geometry(fb);
            let rest: Vec<Window> = wm
                .all_workspace_windows()
                .into_iter()
                .filter(|w| !placed.iter().any(|(p, _)| p == w) && wm.is_on(w, virt))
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
                    d.loc = place(d.loc, size, Some(vgeo), fgeo);
                    d.restore = d.restore.map(|r| move_rect(r, Some(vgeo), fgeo));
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
        self.hecate.update_pointer_bars();
        let wm = &self.hecate.wm;
        let pointer = match wm.output_at(t.pointer) {
            Some(o) if o != virt => Some(t.pointer),
            _ => fallback
                .as_ref()
                .map(|o| geometry::center(Wm::output_geometry(o)).to_f64()),
        };
        if let Some(p) = pointer {
            self.warp_pointer(p);
        }
        self.focus_topmost();
        self.hecate.queue_redraw_all();
        tracing::info!(
            "virtual output {}: put {} windows back",
            virt.name(),
            placed.len()
        );
    }
}
