//! wlr-virtual-pointer-unstable-v1: a client moves the pointer, clicks and scrolls.
//!
//! What it sends takes the same way in as remote input (`eis/server.rs`): it doesn't turn
//! dark outputs on, and it can't press a button on a dialog that asks the person for consent.
//! Sandboxed clients don't get the global, and everything sent while the session is locked is
//! dropped.

use std::collections::HashMap;

use smithay::backend::input::{Axis, AxisSource, ButtonState, InputTime};
use smithay::input::pointer::AxisFrame;
use smithay::output::{Output, WeakOutput};
use smithay::reexports::wayland_protocols_wlr::virtual_pointer::v1::server::zwlr_virtual_pointer_manager_v1::{
    self, ZwlrVirtualPointerManagerV1,
};
use smithay::reexports::wayland_protocols_wlr::virtual_pointer::v1::server::zwlr_virtual_pointer_v1::{
    self, ZwlrVirtualPointerV1,
};
use smithay::reexports::wayland_server::backend::{ClientId, ObjectId};
use smithay::reexports::wayland_server::protocol::wl_pointer;
use smithay::reexports::wayland_server::{Client, DataInit, DisplayHandle, New, Resource, WEnum};
use smithay::utils::{Logical, Point, Rectangle};
use smithay::wayland::{Dispatch2, GlobalDispatch2};

use super::EmptyData;
use crate::state::State;
use crate::wm::Wm;

/// The virtual pointers that exist, by their protocol object.
pub struct VirtualPointers {
    devices: HashMap<ObjectId, Device>,
}

#[derive(Default)]
struct Device {
    /// The output absolute motion is mapped to, instead of all of them.
    output: Option<WeakOutput>,
    /// Buttons it pressed and has to let go of.
    held: Vec<u32>,
    /// The scrolling collected for the next `frame`.
    scroll: Scroll,
}

/// Horizontal first in the pairs.
#[derive(Default, Clone, Copy, PartialEq)]
struct Scroll {
    source: Option<AxisSource>,
    value: (f64, f64),
    v120: Option<(i32, i32)>,
    stop: (bool, bool),
}

/// The client filter of the manager global.
pub struct ManagerFilter(Box<dyn Fn(&Client) -> bool + Send + Sync>);

impl VirtualPointers {
    pub fn new<F>(display: &DisplayHandle, filter: F) -> Self
    where
        F: Fn(&Client) -> bool + Send + Sync + 'static,
    {
        display.create_global::<State, ZwlrVirtualPointerManagerV1, _>(2, ManagerFilter(Box::new(filter)));
        Self {
            devices: HashMap::new(),
        }
    }
}

impl GlobalDispatch2<ZwlrVirtualPointerManagerV1, State> for ManagerFilter {
    fn bind(
        &self,
        _state: &mut State,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrVirtualPointerManagerV1>,
        data_init: &mut DataInit<'_, State>,
    ) {
        data_init.init(resource, EmptyData);
    }

    fn can_view(&self, client: &Client) -> bool {
        (self.0)(client)
    }
}

impl Dispatch2<ZwlrVirtualPointerManagerV1, State> for EmptyData {
    fn request(
        &self,
        state: &mut State,
        _client: &Client,
        _resource: &ZwlrVirtualPointerManagerV1,
        request: zwlr_virtual_pointer_manager_v1::Request,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        use zwlr_virtual_pointer_manager_v1::Request;
        // There is one seat, so the suggested one says nothing.
        let (id, output) = match request {
            Request::CreateVirtualPointer { id, .. } => (id, None),
            Request::CreateVirtualPointerWithOutput { id, output, .. } => {
                (id, output.as_ref().and_then(Output::from_resource))
            }
            Request::Destroy => return,
            _ => unreachable!(),
        };
        let pointer = data_init.init(id, EmptyData);
        state.hecate.virtual_pointers.devices.insert(
            pointer.id(),
            Device {
                output: output.map(|o| o.downgrade()),
                ..Default::default()
            },
        );
    }
}

impl Dispatch2<ZwlrVirtualPointerV1, State> for EmptyData {
    fn request(
        &self,
        state: &mut State,
        _client: &Client,
        resource: &ZwlrVirtualPointerV1,
        request: zwlr_virtual_pointer_v1::Request,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        use zwlr_virtual_pointer_v1::Request;
        let axis_of = |axis: WEnum<wl_pointer::Axis>| {
            let axis = match axis {
                WEnum::Value(wl_pointer::Axis::HorizontalScroll) => Some(Axis::Horizontal),
                WEnum::Value(wl_pointer::Axis::VerticalScroll) => Some(Axis::Vertical),
                _ => None,
            };
            if axis.is_none() {
                resource.post_error(zwlr_virtual_pointer_v1::Error::InvalidAxis, "invalid axis");
            }
            axis
        };
        // Nothing a client sends reaches the lock screen. Letting go of what it held was done
        // when the lock came on.
        let locked = state.hecate.wm.is_locked();
        let id = resource.id();
        let Some(device) = state.hecate.virtual_pointers.devices.get_mut(&id) else {
            return;
        };
        // The clients' times are on clocks of their own, and other input is on ours.
        let time = InputTime::now();
        match request {
            Request::Motion { dx, dy, .. } if !locked => state.remote_motion(dx, dy, time),
            Request::MotionAbsolute {
                x,
                y,
                x_extent,
                y_extent,
                ..
            } if !locked => {
                let output = device.output.as_ref().and_then(|o| o.upgrade());
                state.virtual_pointer_to(output, (x, y), (x_extent, y_extent), time);
            }
            Request::Button {
                button,
                state: WEnum::Value(pressed),
                ..
            } if !locked => {
                state.virtual_pointer_button(&id, button, pressed == wl_pointer::ButtonState::Pressed, time);
            }
            Request::Axis { axis, value, .. } => {
                if let Some(axis) = axis_of(axis).filter(|_| !locked) {
                    device.scroll.add(axis, value, None);
                }
            }
            Request::AxisDiscrete {
                axis,
                value,
                discrete,
                ..
            } => {
                if let Some(axis) = axis_of(axis).filter(|_| !locked) {
                    device.scroll.add(axis, value, Some(discrete));
                }
            }
            Request::AxisStop { axis, .. } => {
                if let Some(axis) = axis_of(axis).filter(|_| !locked) {
                    *pick(&mut device.scroll.stop, axis) = true;
                }
            }
            Request::AxisSource { axis_source } => {
                let source = match axis_source {
                    WEnum::Value(wl_pointer::AxisSource::Wheel) => AxisSource::Wheel,
                    WEnum::Value(wl_pointer::AxisSource::Finger) => AxisSource::Finger,
                    WEnum::Value(wl_pointer::AxisSource::Continuous) => AxisSource::Continuous,
                    WEnum::Value(wl_pointer::AxisSource::WheelTilt) => AxisSource::WheelTilt,
                    _ => {
                        resource.post_error(
                            zwlr_virtual_pointer_v1::Error::InvalidAxisSource,
                            "invalid axis source",
                        );
                        return;
                    }
                };
                if !locked {
                    device.scroll.source = Some(source);
                }
            }
            // Motion and buttons are passed on as they come, each in a frame of its own.
            Request::Frame if !locked => {
                let scroll = std::mem::take(&mut device.scroll);
                state.virtual_pointer_scroll(scroll, time);
            }
            _ => (),
        }
    }

    fn destroyed(&self, state: &mut State, _client: ClientId, resource: &ZwlrVirtualPointerV1) {
        let device = state.hecate.virtual_pointers.devices.remove(&resource.id());
        let held = device.map(|d| d.held).unwrap_or_default();
        if held.is_empty() {
            return;
        }
        // Not from here: the client may be going away, and letting go can move the pointer's
        // focus to another of its surfaces, which are half destroyed by now.
        state.hecate.event_loop.insert_idle(move |state| {
            for button in held {
                state.pointer_button(button, ButtonState::Released, InputTime::now());
            }
        });
    }
}

fn pick<T>(pair: &mut (T, T), axis: Axis) -> &mut T {
    match axis {
        Axis::Horizontal => &mut pair.0,
        Axis::Vertical => &mut pair.1,
    }
}

impl Scroll {
    fn add(&mut self, axis: Axis, value: f64, steps: Option<i32>) {
        *pick(&mut self.value, axis) += value;
        if let Some(steps) = steps {
            let sum = pick(self.v120.get_or_insert_default(), axis);
            *sum = sum.saturating_add(steps.saturating_mul(120));
        }
    }

    fn frame(self, time: InputTime) -> Option<AxisFrame> {
        if self.value == (0., 0.) && self.stop == (false, false) && self.v120.unwrap_or_default() == (0, 0) {
            return None;
        }
        let source = self.source.unwrap_or(if self.v120.is_some() {
            AxisSource::Wheel
        } else {
            AxisSource::Continuous
        });
        let mut frame = AxisFrame::new(time).source(source);
        frame.axis = self.value;
        frame.v120 = self.v120;
        frame.stop = self.stop;
        Some(frame)
    }
}

impl State {
    /// Absolute motion: a place on `output`, or on the area all outputs cover.
    fn virtual_pointer_to(
        &mut self,
        output: Option<Output>,
        (x, y): (u32, u32),
        (x_extent, y_extent): (u32, u32),
        time: InputTime,
    ) {
        if x_extent == 0 || y_extent == 0 {
            return;
        }
        let wm = &self.hecate.wm;
        let area: Option<Rectangle<i32, Logical>> = match output {
            Some(o) if wm.outputs().any(|known| *known == o) => Some(Wm::output_geometry(&o)),
            _ => wm
                .outputs()
                .filter(|o| !wm.barred.contains(o))
                .map(Wm::output_geometry)
                .reduce(|a, b| a.merge(b)),
        };
        let Some(area) = area.map(|a| a.to_f64()) else {
            return;
        };
        let place = |at: u32, extent: u32, start: f64, len: f64| {
            start + (f64::from(at) / f64::from(extent) * len).clamp(0., (len - 1.).max(0.))
        };
        let pos: Point<f64, Logical> = (
            place(x, x_extent, area.loc.x, area.size.w),
            place(y, y_extent, area.loc.y, area.size.h),
        )
            .into();
        let now = self.hecate.seat.get_pointer().unwrap().current_location();
        let pos = self.clamp_to_outputs(now, pos);
        self.remote_move_to(pos, time);
    }

    fn virtual_pointer_button(&mut self, id: &ObjectId, button: u32, pressed: bool, time: InputTime) {
        self.remote_activity();
        let consent = pressed && self.consent_under(self.hecate.pointer_location);
        let Some(device) = self.hecate.virtual_pointers.devices.get_mut(id) else {
            return;
        };
        let held = device.held.iter().position(|b| *b == button);
        let state = match (pressed, held) {
            (true, _) if consent => {
                tracing::info!("virtual pointer: button {button} dropped on a consent dialog");
                return;
            }
            (true, None) => {
                device.held.push(button);
                ButtonState::Pressed
            }
            (false, Some(i)) => {
                device.held.swap_remove(i);
                ButtonState::Released
            }
            _ => return,
        };
        self.pointer_button(button, state, time);
    }

    fn virtual_pointer_scroll(&mut self, scroll: Scroll, time: InputTime) {
        let Some(frame) = scroll.frame(time) else {
            return;
        };
        self.remote_activity();
        let pointer = self.hecate.seat.get_pointer().unwrap();
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    /// The lock came on: every virtual pointer lets go of its buttons, and scrolling that
    /// waited for its `frame` is forgotten.
    pub(crate) fn virtual_pointers_let_go(&mut self) {
        let mut held = Vec::new();
        for device in self.hecate.virtual_pointers.devices.values_mut() {
            held.append(&mut device.held);
            device.scroll = Scroll::default();
        }
        for button in held {
            self.pointer_button(button, ButtonState::Released, InputTime::now());
        }
    }
}
