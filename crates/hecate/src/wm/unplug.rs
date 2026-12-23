//! Windows whose output goes away, with `global` workspaces.
//!
//! Such workspaces belong to no output, so nothing else moves their windows: they would stay
//! where no output shows them. They go to an output that is left, and home again when theirs comes
//! back (a monitor that sleeps can look unplugged). With none left they wait for the next one.
//! `per_output` workspaces have an owner and are handled in `Wm::remove_output`.

use smithay::desktop::Window;
use smithay::output::Output;
use smithay::utils::{IsAlive, Logical, Rectangle};

use super::takeover::{is_fitted, move_rect, place, put_home, settle};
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
    /// Whether a window waiting for its monitor is still where it was put. One that fills its
    /// output, or a part of it, follows that around: the bar may have come or gone.
    pub(super) fn is_where_put(&self, a: &Away) -> bool {
        let (loc, fitted) = {
            let d = a.window.data();
            (d.loc, is_fitted(&d))
        };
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
        if self.wm.scope != WorkspaceScope::Global || parked.is_some_and(|p| p.name == name) {
            return;
        }
        for window in self.wm.all_workspace_windows() {
            if !self.wm.is_on_area(&window, &name, area, &[]) {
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
                    origin: area.loc,
                    loc: d.loc,
                    restore: d.restore,
                    fitted: is_fitted(&d),
                    ws_index: None,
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
        let to = Wm::usable_area(&refuge, &self.hecate.config);
        let to = self.frame_extents().inside(to);
        for s in std::mem::take(&mut self.hecate.virtual_outputs.stranded) {
            let Stranded { window, home, area } = s;
            let wm = &mut self.hecate.wm;
            if !window.alive() || wm.workspace_of(&window).is_none() {
                continue;
            }
            let own = home.as_ref().and_then(|h| h.output.as_deref());
            if let (Some(home), Some(own)) = (&home, own.and_then(|n| wm.output_by_name(n)).cloned()) {
                // Back before anything was moved.
                put_home(wm, &window, home, Some(&own), area);
                self.refit_window(&window, &own);
                continue;
            }
            let size = window.geometry().size;
            {
                let mut d = window.data();
                d.loc = place(d.loc, size, Some(area), to);
                d.restore = d.restore.map(|r| move_rect(r, Some(area), to));
                settle(&mut d);
            }
            self.refit_window(&window, &refuge);
            if let Some(home) = home {
                let put = window.data().loc;
                let away = &mut self.hecate.virtual_outputs.away;
                away.push(Away { window, home, put });
            }
        }
        self.hecate.queue_redraw_all();
    }
}
