//! xdg-toplevel-icon-v1: the picture a window sets for itself, shown in Alt+Tab.
//!
//! Only pixels are used. An icon given by name alone is for whoever has an icon theme, and the
//! compositor has none.
//!
//! The protocol is written here rather than taken from Smithay, which disconnects a client that
//! destroys a buffer before the icon it is in, or whose icon isn't square. Both are errors by the
//! letter, but gamescope makes the first with every icon it sets, and took Steam down with it. The
//! pixels are copied in `set_icon`, so neither does any harm.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use smithay::reexports::wayland_protocols::xdg::toplevel_icon::v1::server::xdg_toplevel_icon_manager_v1::{
    self, XdgToplevelIconManagerV1,
};
use smithay::reexports::wayland_protocols::xdg::toplevel_icon::v1::server::xdg_toplevel_icon_v1::{
    self, XdgToplevelIconV1,
};
use smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer;
use smithay::reexports::wayland_server::protocol::wl_shm::Format;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, DataInit, DisplayHandle, New, Resource};
use smithay::wayland::compositor::{Cacheable, with_states};
use smithay::wayland::shm::with_buffer_contents;
use smithay::wayland::{Dispatch2, GlobalDispatch2};

use crate::protocols::EmptyData;
use crate::state::State;

/// The sizes asked of clients: Alt+Tab's 16 px at scale 1, 2 and 3.
pub const SIZES: [i32; 3] = [16, 32, 48];
/// Bigger pictures are kept at this size.
const KEPT: i32 = 48;
/// Of a picture with a longer edge only every second, third, ... pixel is read, so an icon costs
/// the same however big it is: clients choose the size, and the compositor waits for this.
const READ: i32 = 4 * KEPT;

/// A square picture, premultiplied ARGB in memory order (B, G, R, A).
#[derive(Debug, PartialEq)]
pub struct Icon {
    /// New for every icon, for caches of what was drawn from it.
    pub id: u64,
    edge: i32,
    pixels: Vec<u8>,
}

/// The icon set on a toplevel, applied with its surface's commit like the rest of its state.
#[derive(Debug, Clone, Default)]
struct IconState(Option<Arc<Icon>>);

impl Cacheable for IconState {
    fn commit(&mut self, _dh: &DisplayHandle) -> Self {
        self.clone()
    }

    fn merge_into(self, into: &mut Self, _dh: &DisplayHandle) {
        *into = self;
    }
}

/// The icon of a toplevel's surface, if it has set one with a picture.
pub fn icon_of(surface: &WlSurface) -> Option<Arc<Icon>> {
    with_states(surface, |states| {
        states.cached_state.get::<IconState>().current().0.clone()
    })
}

/// Advertise the protocol.
pub fn create_global(display: &DisplayHandle) {
    display.create_global::<State, XdgToplevelIconManagerV1, _>(1, EmptyData);
}

/// An icon object, while the client puts it together.
#[derive(Default)]
pub struct IconBuilder(Mutex<Parts>);

#[derive(Default)]
struct Parts {
    /// The square buffers with their scale. They may be destroyed by now: their memory stays
    /// readable as long as they are in here.
    buffers: Vec<(WlBuffer, i32)>,
    /// It was given to a window, so it can't be changed any more.
    used: bool,
}

impl GlobalDispatch2<XdgToplevelIconManagerV1, State> for EmptyData {
    fn bind(
        &self,
        _state: &mut State,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<XdgToplevelIconManagerV1>,
        data_init: &mut DataInit<'_, State>,
    ) {
        let manager = data_init.init(resource, EmptyData);
        for size in SIZES {
            manager.icon_size(size);
        }
        manager.done();
    }
}

impl Dispatch2<XdgToplevelIconManagerV1, State> for EmptyData {
    fn request(
        &self,
        state: &mut State,
        _client: &Client,
        _resource: &XdgToplevelIconManagerV1,
        request: xdg_toplevel_icon_manager_v1::Request,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        use xdg_toplevel_icon_manager_v1::Request;
        match request {
            Request::CreateIcon { id } => {
                data_init.init(id, IconBuilder::default());
            }
            // The pixels are copied now: the client may take its buffers back after this.
            Request::SetIcon { toplevel, icon } => {
                let icon = icon.and_then(|icon| {
                    let mut parts = icon.data::<IconBuilder>()?.0.lock().unwrap();
                    parts.used = true;
                    best_buffer(&parts.buffers).and_then(Icon::read)
                });
                let Some(toplevel) = state.hecate.xdg_shell_state.get_toplevel(&toplevel) else {
                    return;
                };
                with_states(toplevel.wl_surface(), |states| {
                    states.cached_state.get::<IconState>().pending().0 = icon.map(Arc::new);
                });
            }
            Request::Destroy => {}
            _ => unreachable!(),
        }
    }
}

impl Dispatch2<XdgToplevelIconV1, State> for IconBuilder {
    fn request(
        &self,
        _state: &mut State,
        _client: &Client,
        resource: &XdgToplevelIconV1,
        request: xdg_toplevel_icon_v1::Request,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        use xdg_toplevel_icon_v1::{Error, Request};
        let mut parts = self.0.lock().unwrap();
        if parts.used && !matches!(request, Request::Destroy) {
            resource.post_error(Error::Immutable, "the icon was already given to a window");
            return;
        }
        match request {
            Request::AddBuffer { buffer, scale } => {
                let Ok((width, height)) = with_buffer_contents(&buffer, |_, _, d| (d.width, d.height)) else {
                    resource.post_error(Error::InvalidBuffer, "the buffer isn't from wl_shm");
                    return;
                };
                if width != height {
                    return;
                }
                // The last one of a size and scale counts.
                parts.buffers.retain(|(b, s)| *s != scale || edge_of(b) != width);
                parts.buffers.push((buffer, scale));
            }
            Request::SetName { .. } | Request::Destroy => {}
            _ => unreachable!(),
        }
    }
}

fn edge_of(buffer: &WlBuffer) -> i32 {
    with_buffer_contents(buffer, |_, _, data| data.width).unwrap_or(0)
}

/// The smallest buffer that is big enough, or else the biggest.
fn best_buffer(buffers: &[(WlBuffer, i32)]) -> Option<&WlBuffer> {
    let mut sized: Vec<_> = buffers.iter().map(|(b, _)| (edge_of(b), b)).collect();
    sized.retain(|(edge, _)| *edge > 0);
    sized.sort_by_key(|(edge, _)| *edge);
    sized
        .iter()
        .find(|(edge, _)| *edge >= KEPT)
        .or(sized.last())
        .map(|(_, b)| *b)
}

impl Icon {
    fn read(buffer: &WlBuffer) -> Option<Icon> {
        let (edge, pixels) = with_buffer_contents(buffer, |ptr, len, data| {
            let edge = usize::try_from(data.width).ok()?;
            let offset = usize::try_from(data.offset).ok()?;
            let stride = usize::try_from(data.stride).ok()?;
            let row = edge * 4;
            // Every row has to lie in the pool, which the client may have sized wrong.
            let end = offset.checked_add(stride.checked_mul(edge.checked_sub(1)?)?)?;
            if data.height != data.width || stride < row || end.checked_add(row)? > len {
                return None;
            }
            let (swap, opaque) = match data.format {
                Format::Argb8888 => (false, false),
                Format::Xrgb8888 => (false, true),
                Format::Abgr8888 => (true, false),
                Format::Xbgr8888 => (true, true),
                _ => return None,
            };
            let step = edge.div_ceil(READ as usize);
            let read = edge / step;
            let mut pixels = vec![0u8; read * read * 4];
            for (i, px) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (x, y) = (i % read * step, i / read * step);
                // SAFETY: `x` and `y` are below `edge`, and every row was checked above to lie
                // within the pool's `len` bytes. The client's memory is only copied from, never
                // borrowed.
                unsafe {
                    std::ptr::copy_nonoverlapping(ptr.add(offset + y * stride + x * 4), px.as_mut_ptr(), 4)
                };
                if swap {
                    px.swap(0, 2);
                }
                if opaque {
                    px[3] = 255;
                }
            }
            Some((read as i32, pixels))
        })
        .ok()??;
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let kept = edge.min(KEPT);
        Some(Icon {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            edge: kept,
            pixels: scale(&pixels, edge, kept),
        })
    }

    /// The picture at `edge` by `edge` pixels.
    pub fn scaled(&self, edge: i32) -> Vec<u8> {
        scale(&self.pixels, self.edge, edge)
    }
}

/// Every pixel of the result is the average of the area it covers. Scaling up by whole
/// numbers therefore repeats pixels.
fn scale(pixels: &[u8], from: i32, to: i32) -> Vec<u8> {
    if from == to {
        return pixels.to_vec();
    }
    // Along one axis: which source pixels a result pixel covers, and how much of each.
    let step = from as f32 / to as f32;
    let cover: Vec<Vec<(usize, f32)>> = (0..to)
        .map(|i| {
            let (start, end) = (i as f32 * step, (i + 1) as f32 * step);
            (start as i32..(end.ceil() as i32).min(from))
                .map(|s| (s as usize, (end.min((s + 1) as f32) - start.max(s as f32)) / step))
                .filter(|(_, share)| *share > 0.)
                .collect()
        })
        .collect();
    let mut out = Vec::with_capacity((to * to * 4) as usize);
    for ys in &cover {
        for xs in &cover {
            let mut sum = [0f32; 4];
            for (y, wy) in ys {
                for (x, wx) in xs {
                    let at = (y * from as usize + x) * 4;
                    for (s, c) in sum.iter_mut().zip(&pixels[at..at + 4]) {
                        *s += f32::from(*c) * wx * wy;
                    }
                }
            }
            out.extend(sum.map(|s| s.round() as u8));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::scale;

    #[test]
    fn scaling_averages_down_and_repeats_up() {
        let two = [
            [0, 0, 0, 0],
            [40, 80, 120, 200],
            [40, 80, 120, 200],
            [80, 160, 240, 200],
        ]
        .concat();
        assert_eq!(scale(&two, 2, 1), [40, 80, 120, 150]);
        let four = scale(&two, 2, 4);
        assert_eq!(four.len(), 4 * 4 * 4);
        assert_eq!(four[2 * 4..3 * 4], [40, 80, 120, 200]);
        assert_eq!(four[(3 * 4 + 3) * 4..], [80, 160, 240, 200]);
        // Not a whole number of pixels each: a flat colour stays flat.
        let flat = [10, 20, 30, 255].repeat(48 * 48);
        assert_eq!(scale(&flat, 48, 32), [10, 20, 30, 255].repeat(32 * 32));
    }
}
