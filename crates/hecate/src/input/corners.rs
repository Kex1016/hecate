//! Hot corners: the pointer going into a corner of the screen runs the action `hot_corners` has
//! for it. All are off by default.

use smithay::output::Output;
use smithay::utils::{Logical, Point};

use crate::state::State;
use crate::wm::Wm;

/// How far the pointer has to leave a corner before going in counts again, in logical pixels: a
/// hand that trembles in the corner is one visit.
const LEAVE: f64 = 40.;

/// The corner the pointer is in, so that one visit counts once.
#[derive(Debug, Default)]
pub struct Corners {
    visiting: Option<Point<f64, Logical>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Corner {
    right: bool,
    bottom: bool,
}

impl State {
    /// The pointer moved to `at`. `free`: it is the user's to use, so not while the session is
    /// locked, a button is held or something is dragged, or a game holds the pointer. A visit
    /// that began then doesn't count later either: a window dropped in a corner opens nothing.
    pub(super) fn corner_motion(&mut self, at: Point<f64, Logical>, free: bool) {
        if let Some(corner) = self.hecate.corners.visiting {
            let away = at - corner;
            if away.x.abs().max(away.y.abs()) < LEAVE {
                return;
            }
            self.hecate.corners.visiting = None;
        }
        let Some(output) = self.hecate.wm.output_at(at).cloned() else {
            return;
        };
        let Some((corner, spot)) = self.corner_at(&output, at) else {
            return;
        };
        self.hecate.corners.visiting = Some(spot);
        let c = &self.hecate.config.hot_corners;
        let action = match (corner.right, corner.bottom) {
            (false, false) => &c.top_left,
            (true, false) => &c.top_right,
            (false, true) => &c.bottom_left,
            (true, true) => &c.bottom_right,
        };
        // Not over a game or a film that fills the screen.
        if let Some(action) = action.0.clone().filter(|_| free)
            && self.fullscreen_window_on(&output).is_none()
        {
            self.do_action(action, None);
        }
    }

    /// The corner of `output` the pointer is in, and that corner's last pixel. None where another
    /// screen goes on: the pointer comes by there on its way.
    fn corner_at(&self, output: &Output, at: Point<f64, Logical>) -> Option<(Corner, Point<f64, Logical>)> {
        let g = Wm::output_geometry(output).to_f64();
        let (last_x, last_y) = (g.loc.x + g.size.w - 1., g.loc.y + g.size.h - 1.);
        let end = |p: f64, first: f64, last: f64| match () {
            _ if p < first + 1. => Some(false),
            _ if p >= last => Some(true),
            _ => None,
        };
        let corner = Corner {
            right: end(at.x, g.loc.x, last_x)?,
            bottom: end(at.y, g.loc.y, last_y)?,
        };
        let spot = Point::<f64, Logical>::from((
            if corner.right { last_x } else { g.loc.x },
            if corner.bottom { last_y } else { g.loc.y },
        ));
        let next_x = spot.x + if corner.right { 1. } else { -1. };
        let next_y = spot.y + if corner.bottom { 1. } else { -1. };
        let open = [(next_x, spot.y), (spot.x, next_y)]
            .into_iter()
            .any(|next| self.hecate.wm.output_at(next.into()).is_some());
        (!open).then_some((corner, spot))
    }
}
