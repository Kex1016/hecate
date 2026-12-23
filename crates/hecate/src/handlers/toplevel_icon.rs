//! xdg-toplevel-icon-v1: the picture a window sets for itself, shown in Alt+Tab.
//!
//! Only pixels are used. An icon given by name alone is for whoever has an icon theme, and the
//! compositor has none.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::XdgToplevel;
use smithay::reexports::wayland_server::DisplayHandle;
use smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer;
use smithay::reexports::wayland_server::protocol::wl_shm::Format;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::wayland::compositor::{Cacheable, with_states};
use smithay::wayland::shm::with_buffer_contents;
use smithay::wayland::xdg_toplevel_icon::{ToplevelIconCachedState, XdgToplevelIconHandler};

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

impl XdgToplevelIconHandler for State {
    /// The pixels are copied now: the client may not change the buffers after this, and
    /// may destroy them once it has destroyed the icon.
    fn set_icon(&mut self, _toplevel: XdgToplevel, surface: WlSurface) {
        with_states(&surface, |states| {
            let icon = {
                let mut state = states.cached_state.get::<ToplevelIconCachedState>();
                best_buffer(state.pending().buffers()).and_then(Icon::read)
            };
            states.cached_state.get::<IconState>().pending().0 = icon.map(Arc::new);
        });
    }
}

/// The smallest buffer that is big enough, or else the biggest.
fn best_buffer(buffers: &[(WlBuffer, i32)]) -> Option<&WlBuffer> {
    let edge = |b: &WlBuffer| with_buffer_contents(b, |_, _, data| data.width).unwrap_or(0);
    let mut sized: Vec<_> = buffers.iter().map(|(b, _)| (edge(b), b)).collect();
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
