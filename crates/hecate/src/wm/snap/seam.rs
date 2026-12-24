//! Snapped neighbours resize together: the edge two snapped windows share is one seam, and
//! dragging it moves the windows on both of its sides. The rest of the screen stays.

use smithay::desktop::Window;
use smithay::output::Output;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::utils::{IsAlive, Logical, Rectangle, Size};

use super::layout::{UNIT, Zone, to_share};
use crate::state::State;
use crate::wm::window::{Maximized, ResizeEdge};
use crate::wm::{WindowExt, Wm, geometry};

/// No window gets narrower or lower than this from a neighbour's resize, whatever its app says.
const SMALLEST: i32 = 64;

/// The seams a resize moves, and the windows beside them.
pub struct Together {
    /// The window whose edge is dragged.
    pub window: Window,
    pub output: Output,
    /// The output's usable area.
    pub area: Rectangle<i32, Logical>,
    /// Every window that changes, the dragged one first.
    members: Vec<Member>,
    pub x: Option<Seam>,
    pub y: Option<Seam>,
}

struct Member {
    window: Window,
    zone: Zone,
    /// Its rect when the resize started, frame left out.
    initial: Rectangle<i32, Logical>,
    x: Side,
    y: Side,
}

/// Where a window is seen from a seam.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    /// Left of it, or above.
    Before,
    /// Right of it, or below.
    After,
    /// Not beside it.
    Off,
}

/// One seam, in pixels along the axis it moves on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seam {
    /// The middle of the gap when the resize started.
    pub start: i32,
    /// How far it has gone.
    pub moved: i32,
    /// From where to where it runs, on the other axis.
    pub span: (i32, i32),
    /// The sizes of a window on each side when the resize started, frames included.
    pub sizes: (i32, i32),
}

/// A zone's ends along one axis, and across it.
type Ends = ((i32, i32), (i32, i32));

fn ends_x(z: Zone) -> Ends {
    ((z.x0, z.x1), (z.y0, z.y1))
}

fn ends_y(z: Zone) -> Ends {
    ((z.y0, z.y1), (z.x0, z.x1))
}

/// Which side of the seam at `at` each zone is on, for the windows the first one's edge takes
/// along: those across from it, those across from them, and so on. `corner`: a corner is
/// dragged, so a zone that only touches with its corner comes along too. None when nothing is
/// on the other side.
fn sides(zones: &[Zone], ends: fn(Zone) -> Ends, at: i32, corner: bool) -> Option<Vec<Side>> {
    let beside = |z: Zone| match ends(z).0 {
        (_, end) if end == at => Side::Before,
        (start, _) if start == at => Side::After,
        _ => Side::Off,
    };
    let touch = |a: Zone, b: Zone| {
        let ((a0, a1), (b0, b1)) = (ends(a).1, ends(b).1);
        if corner {
            a0 <= b1 && b0 <= a1
        } else {
            a0 < b1 && b0 < a1
        }
    };
    let mut found = vec![Side::Off; zones.len()];
    *found.first_mut()? = beside(zones[0]);
    let mut queue = vec![0];
    while let Some(i) = queue.pop() {
        for (j, z) in zones.iter().enumerate() {
            let side = beside(*z);
            if found[j] == Side::Off && side != Side::Off && side != found[i] && touch(zones[i], *z) {
                found[j] = side;
                queue.push(j);
            }
        }
    }
    (found.iter().filter(|s| **s != Side::Off).count() > 1).then_some(found)
}

/// How far a seam may go back and forth: until a window beside it would get smaller or larger
/// than it may. Each window is its side, its size, and its smallest and largest size.
fn room(windows: impl Iterator<Item = (Side, i32, i32, i32)>) -> (i32, i32) {
    let (mut back, mut forth) = (i32::MIN / 4, i32::MAX / 4);
    for (side, size, min, max) in windows {
        // A window that is out of its bounds already doesn't push the seam.
        let shrink = (size - min.max(SMALLEST)).max(0);
        let grow = if max > 0 {
            (max - size).max(0)
        } else {
            i32::MAX / 4
        };
        match side {
            Side::Before => {
                back = back.max(-shrink);
                forth = forth.min(grow);
            }
            Side::After => {
                back = back.max(-grow);
                forth = forth.min(shrink);
            }
            Side::Off => {}
        }
    }
    (back, forth)
}

/// The size of a window beside a seam that moved by `by`.
fn moved_size(side: Side, size: i32, by: i32) -> i32 {
    match side {
        Side::Before => size + by,
        Side::After => size - by,
        Side::Off => size,
    }
}

/// The edge a neighbour is resized by: the one at the seam.
fn edge_of(x: Side, y: Side) -> ResizeEdge {
    use ResizeEdge::*;
    match (x, y) {
        (Side::Before, Side::Before) => BottomRight,
        (Side::Before, Side::After) => TopRight,
        (Side::Before, Side::Off) => Right,
        (Side::After, Side::Before) => BottomLeft,
        (Side::After, Side::After) => TopLeft,
        (Side::After, Side::Off) => Left,
        (Side::Off, Side::Before) => Bottom,
        (Side::Off, Side::After) => Top,
        (Side::Off, Side::Off) => None,
    }
}

impl Seam {
    fn new(
        members: &[Member],
        outer: impl Fn(&Member) -> ((i32, i32), (i32, i32)),
        side: impl Fn(&Member) -> Side,
        gap: i32,
    ) -> Option<Seam> {
        let size = |at: Side| {
            members.iter().find(|m| side(m) == at).map(|m| {
                let ((a, b), _) = outer(m);
                (a, b)
            })
        };
        let (before, after) = (size(Side::Before)?, size(Side::After)?);
        let across = members
            .iter()
            .filter(|m| side(m) != Side::Off)
            .map(|m| outer(m).1);
        let span = across.fold((i32::MAX, i32::MIN), |s, (a, b)| (s.0.min(a), s.1.max(b)));
        Some(Seam {
            start: before.1 + gap / 2,
            moved: 0,
            span,
            sizes: (before.1 - before.0, after.1 - after.0),
        })
    }

    /// The sizes now.
    pub fn now(&self) -> (i32, i32) {
        (self.sizes.0 + self.moved, self.sizes.1 - self.moved)
    }
}

impl State {
    /// A resize of `window` by `edge` starts. It is still marked as snapped here. Finds the
    /// snapped windows on the other side of the edge, which then follow.
    pub(crate) fn snap_resize_start(&mut self, window: &Window, edge: ResizeEdge) {
        self.hecate.snap_layouts.together = None;
        let Some(zone) = window.data().snapped else {
            return;
        };
        let Some(output) = self.hecate.wm.output_for_window(window).cloned() else {
            return;
        };
        if !self.hecate.config.snapping.resize_together {
            return;
        }
        let mut windows = vec![(window.clone(), zone)];
        for w in self.hecate.wm.windows_on_output(&output) {
            let d = w.data();
            if w != *window
                && !d.fullscreen
                && d.maximized == Maximized::No
                && !d.rules.fixed_position
                && let Some(zone) = d.snapped
            {
                drop(d);
                windows.push((w, zone));
            }
        }
        let zones: Vec<Zone> = windows.iter().map(|(_, z)| *z).collect();
        let vertical = edge.top() || edge.bottom();
        let horizontal = edge.left() || edge.right();
        let corner = vertical && horizontal;
        let find = |on: bool, ends: fn(Zone) -> Ends, far: bool| {
            let (start, end) = ends(zone).0;
            let at = if far { end } else { start };
            on.then(|| sides(&zones, ends, at, corner)).flatten()
        };
        let x = find(horizontal, ends_x, edge.right());
        let y = find(vertical, ends_y, edge.bottom());
        if x.is_none() && y.is_none() {
            return;
        }
        let side = |sides: &Option<Vec<Side>>, i: usize| sides.as_ref().map_or(Side::Off, |s| s[i]);
        let members: Vec<Member> = windows
            .into_iter()
            .enumerate()
            .map(|(i, (window, zone))| Member {
                initial: if i == 0 {
                    self.hecate.wm.window_rect(&window)
                } else {
                    self.snapped_rect(&output, zone)
                },
                window,
                zone,
                x: side(&x, i),
                y: side(&y, i),
            })
            .filter(|m| m.x != Side::Off || m.y != Side::Off)
            .collect();

        // The dragged window stops where one of the others has to.
        let bounds = |m: &Member| (m.window.min_size(), m.window.max_size());
        let (left, right) = room(members.iter().map(|m| {
            let (min, max) = bounds(m);
            (m.x, m.initial.size.w, min.w, max.w)
        }));
        let (up, down) = room(members.iter().map(|m| {
            let (min, max) = bounds(m);
            (m.y, m.initial.size.h, min.h, max.h)
        }));
        let me = &members[0];
        let limits = |side: Side, size: i32, (back, forth): (i32, i32)| match side {
            // Not this way: it stays in its zone.
            Side::Off => (size, size),
            side => {
                let (a, b) = (moved_size(side, size, back), moved_size(side, size, forth));
                (a.min(b).max(1), a.max(b))
            }
        };
        let w = limits(me.x, me.initial.size.w, (left, right));
        let h = limits(me.y, me.initial.size.h, (up, down));
        window.data().resize_limits = Some(((w.0, h.0).into(), (w.1, h.1).into()));

        for m in &members[1..] {
            m.hold();
            m.window.data().resizing = true;
            m.window
                .toplevel_surface()
                .with_pending_state(|s| s.states.set(xdg_toplevel::State::Resizing));
        }

        let gap = self.hecate.config.general.gaps;
        let area = Wm::usable_area(&output, &self.hecate.config);
        let outer = |m: &Member| {
            let r = m.zone.rect(area, gap);
            ((r.loc.x, r.loc.x + r.size.w), (r.loc.y, r.loc.y + r.size.h))
        };
        let seam_x = Seam::new(&members, outer, |m| m.x, gap);
        let seam_y = Seam::new(
            &members,
            |m| {
                let (x, y) = outer(m);
                (y, x)
            },
            |m| m.y,
            gap,
        );
        self.hecate.snap_layouts.look = crate::render::look::read();
        self.hecate.snap_layouts.together = Some(Together {
            window: window.clone(),
            output,
            area,
            members,
            x: seam_x,
            y: seam_y,
        });
    }

    /// `window` was asked for its next size: so are its neighbours.
    pub(crate) fn snap_resize_motion(&mut self, window: &Window) {
        let Some(t) = self
            .hecate
            .snap_layouts
            .together
            .as_mut()
            .filter(|t| t.window == *window)
        else {
            return;
        };
        let Some(size) = window.toplevel_surface().with_pending_state(|s| s.size) else {
            return;
        };
        let me = &t.members[0];
        let by = |side: Side, now: i32, then: i32| match side {
            Side::Before => now - then,
            Side::After => then - now,
            Side::Off => 0,
        };
        let dx = by(me.x, size.w, me.initial.size.w);
        let dy = by(me.y, size.h, me.initial.size.h);
        if let Some(s) = &mut t.x {
            s.moved = dx;
        }
        if let Some(s) = &mut t.y {
            s.moved = dy;
        }
        for m in t.members[1..].iter().filter(|m| m.follows()) {
            m.hold();
            m.window.resize_step(m.size(dx, dy));
        }
    }

    /// The screen went away during the resize: its neighbours take no more part in it, and fill
    /// their zones on the screen they are on now.
    pub(super) fn keep_seams_on_a_screen(&mut self) {
        let here = |t: &Together| self.hecate.wm.outputs().any(|o| *o == t.output);
        let together = self.hecate.snap_layouts.together.as_mut();
        let Some(t) = together.filter(|t| !here(t)) else {
            return;
        };
        (t.x, t.y) = (None, None);
        let window = t.window.clone();
        let others: Vec<Window> = t.members[1..].iter().map(|m| m.window.clone()).collect();
        self.snap_resize_end(&window);
        for w in others.iter().filter(|w| w.alive()) {
            if let Some(output) = self.hecate.wm.output_for_window(w).cloned() {
                self.refit_window(w, &output);
            }
        }
    }

    /// The resize is over: the windows beside the seam are snapped to the zones it now cuts.
    /// `window` may be gone by now.
    pub(crate) fn snap_resize_end(&mut self, window: &Window) {
        if window.alive() {
            window.data().resize_limits = None;
        }
        let Some(t) = self.hecate.snap_layouts.together.take() else {
            return;
        };
        let gap = self.hecate.config.general.gaps;
        let area = geometry::shrink(t.area, gap);
        // A seam that never moved keeps its zones to the last share.
        let share = |s: Option<Seam>, start: i32, len: i32| {
            s.filter(|s| s.moved != 0)
                .map(|s| to_share(s.start - gap / 2 + gap + s.moved, start, len, gap))
                .map(|s| s.clamp(1, UNIT - 1))
        };
        let x = share(t.x, area.loc.x, area.size.w);
        let y = share(t.y, area.loc.y, area.size.h);
        for (i, m) in t.members.iter().enumerate() {
            if !m.window.alive() {
                continue;
            }
            let mut zone = m.zone;
            match (m.x, x) {
                (Side::Before, Some(at)) => zone.x1 = at,
                (Side::After, Some(at)) => zone.x0 = at,
                _ => {}
            }
            match (m.y, y) {
                (Side::Before, Some(at)) => zone.y1 = at,
                (Side::After, Some(at)) => zone.y0 = at,
                _ => {}
            }
            if i == 0 {
                // Unless something else placed it since: the resize took its zone.
                let mut d = m.window.data();
                if d.snapped.is_none() && d.maximized == Maximized::No && !d.fullscreen {
                    d.snapped = Some(zone);
                }
                continue;
            }
            let follows = m.follows();
            let toplevel = m.window.toplevel_surface();
            toplevel.with_pending_state(|s| s.states.unset(xdg_toplevel::State::Resizing));
            {
                let mut d = m.window.data();
                d.resizing = false;
                d.resize_inflight = None;
                if follows {
                    d.snapped = Some(zone);
                }
            }
            if toplevel.is_initial_configure_sent() {
                toplevel.send_pending_configure();
            }
            // Nothing to wait for: a later commit must not pull it back to where it was held.
            let size = m.window.geometry().size;
            if !follows || toplevel.with_pending_state(|s| s.size) == Some(size) {
                let mut d = m.window.data();
                d.resize_edge = None;
                d.resize_initial = None;
            }
        }
        self.hecate.queue_redraw_all();
    }
}

impl Member {
    /// Its far edge stays where it is while the one at the seam moves.
    fn hold(&self) {
        let mut d = self.window.data();
        d.resize_edge = Some(edge_of(self.x, self.y));
        d.resize_initial = Some(self.initial);
    }

    /// Still where the resize found it.
    fn follows(&self) -> bool {
        self.window.alive() && {
            let d = self.window.data();
            d.snapped == Some(self.zone) && d.maximized == Maximized::No && !d.fullscreen
        }
    }

    fn size(&self, dx: i32, dy: i32) -> Size<i32, Logical> {
        Size::from((
            moved_size(self.x, self.initial.size.w, dx).max(1),
            moved_size(self.y, self.initial.size.h, dy).max(1),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::action::Edge;

    const HALF: i32 = UNIT / 2;

    fn z(e: Edge) -> Zone {
        e.into()
    }

    #[test]
    fn a_seam_takes_along_what_is_across_from_it() {
        use Side::*;
        // Main and stack: the main window's edge moves both windows of the stack.
        let zones = [z(Edge::Left), z(Edge::TopRight), z(Edge::BottomRight)];
        assert_eq!(
            sides(&zones, ends_x, HALF, false),
            Some(vec![Before, After, After])
        );
        // And the top of the stack takes the main window and so the bottom along.
        let zones = [z(Edge::TopRight), z(Edge::BottomRight), z(Edge::Left)];
        assert_eq!(
            sides(&zones, ends_x, HALF, false),
            Some(vec![After, After, Before])
        );
        // Quarters: only the row the edge is in, all four by the corner.
        let zones = [
            z(Edge::TopLeft),
            z(Edge::TopRight),
            z(Edge::BottomLeft),
            z(Edge::BottomRight),
        ];
        assert_eq!(
            sides(&zones, ends_x, HALF, false),
            Some(vec![Before, After, Off, Off])
        );
        assert_eq!(
            sides(&zones, ends_x, HALF, true),
            Some(vec![Before, After, Before, After])
        );
        // Nobody on the other side, and an edge at the screen's.
        assert_eq!(sides(&zones[..1], ends_x, HALF, false), None);
        assert_eq!(
            sides(&[z(Edge::TopLeft), z(Edge::BottomLeft)], ends_x, 0, false),
            None
        );
    }

    #[test]
    fn a_seam_stops_at_the_first_window_that_must() {
        // 500 wide and may shrink to 300; the other 400 wide, at least 350, at most 600.
        let r = room([(Side::Before, 500, 300, 0), (Side::After, 400, 350, 600)].into_iter());
        assert_eq!(r, (-200, 50));
        // Without hints nothing disappears.
        let r = room([(Side::Before, 500, 0, 0), (Side::After, 400, 0, 0)].into_iter());
        assert_eq!(r, (-436, 336));
        // Too small already: it stays, but doesn't grow by itself.
        let r = room([(Side::Before, 200, 300, 0), (Side::After, 400, 0, 0)].into_iter());
        assert_eq!(r.0, 0);
    }
}
