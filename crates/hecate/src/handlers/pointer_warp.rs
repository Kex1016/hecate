//! pointer-warp-v1: a client puts the pointer somewhere on its own surface.

use std::time::{Duration, Instant};

use smithay::backend::renderer::utils::{RendererSurfaceStateUserData, with_renderer_surface_state};
use smithay::desktop::{PopupManager, WindowSurfaceType, find_popup_root_surface, layer_map_for_output};
use smithay::input::pointer::PointerHandle;
use smithay::reexports::wayland_server::Resource;
use smithay::reexports::wayland_server::protocol::wl_pointer::WlPointer;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Point, Serial};
use smithay::wayland::compositor::{TraversalAction, with_surface_tree_downward};
use smithay::wayland::pointer_constraints::{PointerConstraint, with_pointer_constraint};
use smithay::wayland::pointer_warp::PointerWarpHandler;

use crate::state::{Hecate, State};
use crate::utils::root_surface;
use crate::wm::{WindowExt, Wm};

/// How long after a client's warp the pointer still counts as held by it: long enough to let go
/// of the mouse and press the release keys.
const WARP_HOLD: Duration = Duration::from_secs(5);

impl PointerWarpHandler for State {
    fn warp_pointer(
        &mut self,
        surface: WlSurface,
        _pointer: WlPointer,
        pos: Point<f64, Logical>,
        serial: Serial,
    ) {
        if self.hecate.wm.is_locked() || self.hecate.overview.open {
            return;
        }
        let pointer = self.hecate.seat.get_pointer().unwrap();
        if pointer.last_enter() != Some(serial) {
            return;
        }
        let Some(focus) = pointer.current_focus() else {
            return;
        };
        if focus.client().is_none() || focus.client() != surface.client() {
            return;
        }
        // Warping it back on every motion holds the pointer as a lock does. So a window that may
        // not lock it, by its rule or until the next click in it, may not warp it either.
        let base = self.hecate.base_surface(&focus);
        if !self.constraint_allowed(&base) || !self.constraint_allowed(&self.hecate.base_surface(&surface)) {
            return;
        }
        let Some(origin) = self.hecate.surface_origin(&surface) else {
            return;
        };
        let to = origin + pos;
        // Outside of it, or something else is on top there. Compared by the whole window: a
        // subsurface without an input region over the target is no obstacle.
        let on_surface = with_renderer_surface_state(&surface, |s| s.surface_size())
            .flatten()
            .is_some_and(|size| {
                pos.x >= 0. && pos.y >= 0. && pos.x < f64::from(size.w) && pos.y < f64::from(size.h)
            });
        let visible = self
            .contents_under(to)
            .surface
            .is_some_and(|(s, _)| root_surface(&s) == root_surface(&surface));
        if on_surface && visible && !self.constraint_forbids(&pointer, to) {
            self.warp_pointer(to);
            self.hecate.last_warp = Some((base, Instant::now()));
        }
    }
}

impl State {
    /// The window (or layer surface) under the pointer, when its client has been moving the
    /// pointer: there is no lock then, but the pointer may be held all the same.
    pub fn pointer_held_by_warps(&self) -> Option<WlSurface> {
        let (base, at) = self.hecate.last_warp.as_ref()?;
        let focus = self.hecate.seat.get_pointer()?.current_focus()?;
        (at.elapsed() < WARP_HOLD && self.hecate.base_surface(&focus) == *base).then(|| base.clone())
    }

    /// An active pointer lock keeps the pointer where it is, and a confinement in its region.
    fn constraint_forbids(&self, pointer: &PointerHandle<State>, to: Point<f64, Logical>) -> bool {
        let Some(focus) = pointer.current_focus() else {
            return false;
        };
        let origin = self.hecate.surface_origin(&focus);
        let leaves = self.contents_under(to).surface.map(|(s, _)| s).as_ref() != Some(&focus);
        with_pointer_constraint(&focus, pointer, |c| {
            c.filter(|c| c.is_active()).is_some_and(|c| match &*c {
                PointerConstraint::Locked(_) => true,
                PointerConstraint::Confined(c) => {
                    leaves
                        || c.region()
                            .zip(origin)
                            .is_some_and(|(region, origin)| !region.contains((to - origin).to_i32_round()))
                }
            })
        })
    }
}

impl Hecate {
    /// The window's or layer surface's own surface, for a popup or subsurface of one.
    fn base_surface(&self, surface: &WlSurface) -> WlSurface {
        let root = root_surface(surface);
        self.popups
            .find_popup(&root)
            .and_then(|popup| find_popup_root_surface(&popup).ok())
            .unwrap_or(root)
    }

    /// Where a surface's top left corner is among the outputs, for a mapped window, a layer
    /// surface, or a popup or subsurface of one.
    pub(crate) fn surface_origin(&self, surface: &WlSurface) -> Option<Point<f64, Logical>> {
        let root = root_surface(surface);
        let mut offset = None;
        with_surface_tree_downward(
            &root,
            Point::<i32, Logical>::default(),
            |s, states, at| {
                // As Smithay places them when it looks for the surface under a point.
                let view = states
                    .data_map
                    .get::<RendererSurfaceStateUserData>()
                    .and_then(|d| d.lock().unwrap().view());
                let Some(view) = view else {
                    return TraversalAction::SkipChildren;
                };
                let at = *at + view.offset;
                if s == surface {
                    offset = Some(at);
                }
                TraversalAction::DoChildren(at)
            },
            |_, _, _| (),
            |_, _, _| true,
        );
        let offset = offset?;

        let popup = self.popups.find_popup(&root);
        let base = match &popup {
            Some(popup) => find_popup_root_surface(popup).ok()?,
            None => root.clone(),
        };
        // Where the base's window geometry starts, which popups are placed from, and its
        // surface.
        let (geometry, corner) = if let Some(window) = self.window_for_surface(&base) {
            let loc = window.data().loc;
            (loc, Wm::render_location(&window))
        } else {
            let loc = self.wm.outputs().find_map(|o| {
                let map = layer_map_for_output(o);
                let layer = map.layer_for_surface(&base, WindowSurfaceType::TOPLEVEL)?;
                Some(map.layer_geometry(layer)?.loc + Wm::output_geometry(o).loc)
            })?;
            (loc, loc)
        };
        let origin = if popup.is_some() {
            PopupManager::popups_for_surface(&base)
                .find(|(p, _)| *p.wl_surface() == root)
                .map(|(p, at)| geometry + at - p.geometry().loc)?
        } else {
            corner
        };
        Some((origin + offset).to_f64())
    }
}
