//! Windows whose output goes away.
//!
//! They go to an output that is left, and home again when theirs comes back (a monitor that sleeps
//! can look unplugged). With none left they wait for the next one. `per_output` workspaces go with
//! their output, so `Wm::remove_output` and `Wm::add_output` have found the windows another one by
//! the time they are placed here.

use smithay::desktop::Window;
use smithay::output::Output;
use smithay::utils::{IsAlive, Logical, Rectangle};

use super::takeover::{is_fitted, move_rect, place, put_home, room, settle};
use super::{WindowExt, Wm};
use crate::config::WorkspaceScope;
use crate::state::{Hecate, State};
use crate::virtual_output::{Away, Home, is_virtual};

/// A window whose output is gone and that has not been moved yet.
#[derive(Debug)]
pub struct Stranded {
    pub window: Window,
    /// Where it goes when its monitor is back. None: it was on a virtual output, which is not
    /// expected back.
    pub home: Option<Home>,
    /// The area of the output it was on.
    pub area: Rectangle<i32, Logical>,
}

impl Wm {
    /// A window that waits for its monitor where it is now.
    pub(super) fn away(&self, window: Window, home: Home) -> Away {
        let (put, workspace) = {
            let d = window.data();
            (d.loc, (self.generation, d.workspace))
        };
        Away {
            window,
            home,
            put,
            workspace,
        }
    }

    /// Whether a window waiting for its monitor is still where it was put. One that fills its
    /// output, or a part of it, follows that around: the bar may have come or gone.
    pub(super) fn is_where_put(&self, a: &Away) -> bool {
        let (loc, fitted, workspace) = {
            let d = a.window.data();
            (d.loc, is_fitted(&d), d.workspace)
        };
        // Global workspaces are on every output, so a window goes home in the one it is in.
        if self.scope == WorkspaceScope::PerOutput
            && a.workspace.0 == self.generation
            && a.workspace.1 != workspace
        {
            return false;
        }
        loc == a.put
            || fitted
                && a.home.fitted
                && self
                    .output_for_window(&a.window)
                    .is_some_and(|o| Self::output_geometry(o).contains(a.put))
    }

    /// The output that takes windows whose own is gone: the focused one, rather a lit monitor
    /// than a dark or virtual one.
    fn refuge(&self) -> Option<Output> {
        let lit = |o: &&Output| !self.barred.contains(o);
        self.focused_output
            .iter()
            .chain(&self.outputs)
            .filter(lit)
            .find(|o| !is_virtual(o))
            .or_else(|| self.outputs.iter().find(lit))
            .or_else(|| self.outputs.first())
            .cloned()
    }
}

impl Hecate {
    /// `output` is about to leave the layout: remember which windows are on it and where. They
    /// are moved in `State::on_outputs_gone`.
    pub(crate) fn note_stranded_windows(&mut self, output: &Output) {
        let (name, area) = (output.name(), Wm::output_geometry(output));
        // A parked takeover brings back the windows of its virtual output itself.
        let parked = self.virtual_outputs.parked.as_ref();
        if parked.is_some_and(|p| p.name == name) {
            return;
        }
        let per_output = self.wm.scope == WorkspaceScope::PerOutput;
        for window in self.wm.all_workspace_windows() {
            if !self.wm.is_on_area(&window, &name, area, &[]) {
                continue;
            }
            // Its output came and went before it was moved off the one before.
            let stranded = &mut self.virtual_outputs.stranded;
            if let Some(s) = stranded.iter_mut().find(|s| s.window == window) {
                s.area = area;
                continue;
            }
            // Away from home already: that one stays its home.
            let away = &mut self.virtual_outputs.away;
            let known = away
                .iter()
                .position(|a| a.window == window)
                .map(|i| away.swap_remove(i))
                .filter(|a| self.wm.is_where_put(a))
                .map(|a| a.home);
            let home = known.or_else(|| {
                let d = window.data();
                (!is_virtual(output)).then(|| Home {
                    output: Some(name.clone()),
                    area,
                    loc: d.loc,
                    restore: d.restore,
                    fitted: is_fitted(&d),
                    ws_index: per_output.then(|| self.wm.workspace_index(d.workspace)).flatten(),
                })
            });
            self.virtual_outputs
                .stranded
                .push(Stranded { window, home, area });
        }
    }
}

impl State {
    /// Runs once per loop iteration: moves the windows of outputs that went away onto one that
    /// is there.
    pub fn on_outputs_gone(&mut self) {
        if self.hecate.virtual_outputs.stranded.is_empty() {
            return;
        }
        // None left: they wait where they are.
        let Some(refuge) = self.hecate.wm.refuge() else {
            return;
        };
        let per_output = self.hecate.wm.scope == WorkspaceScope::PerOutput;
        for s in std::mem::take(&mut self.hecate.virtual_outputs.stranded) {
            let Stranded { window, home, area } = s;
            let wm = &mut self.hecate.wm;
            if !window.alive() || wm.workspace_of(&window).is_none() {
                continue;
            }
            let own = home.as_ref().and_then(|h| h.output.as_deref());
            if let (Some(home), Some(own)) = (&home, own.and_then(|n| wm.output_by_name(n)).cloned()) {
                // Back before anything was moved.
                put_home(wm, &self.hecate.config, &window, home, Some(&own), area);
                self.refit_window(&window, &own);
                continue;
            }
            // `per_output`: on the output that has its workspace now.
            let owner = wm.workspace_of(&window).and_then(|ws| ws.output.as_deref());
            let target = owner
                .and_then(|n| wm.output_by_name(n))
                .unwrap_or(&refuge)
                .clone();
            let to = room(&target, &self.hecate.config);
            let size = window.geometry().size;
            {
                let mut d = window.data();
                // An output added while there was none has placed its windows already.
                let placed = per_output && Wm::output_geometry(&target).contains(d.loc);
                let from = (!placed).then_some(area);
                d.loc = place(d.loc, size, from, to);
                d.restore = d.restore.map(|r| move_rect(r, from, to));
                settle(&mut d);
            }
            self.refit_window(&window, &target);
            if let Some(home) = home {
                let away = self.hecate.wm.away(window, home);
                self.hecate.virtual_outputs.away.push(away);
            }
        }
        self.hecate.wm.fixup_all_groups();
        self.hecate.wm.workspaces_dirty = true;
        self.hecate.queue_redraw_all();
    }
}
