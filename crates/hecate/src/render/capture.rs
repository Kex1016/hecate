//! Rendering into client buffers (screencopy).
//!
//! Adapted from niri (src/render_helpers/mod.rs), GPL-3.0-or-later.

use std::ptr;

use anyhow::{Context, bail, ensure};
use smithay::backend::allocator::Fourcc;
use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::element::{RenderElement, RenderElementStates};
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexture};
use smithay::backend::renderer::sync::SyncPoint;
use smithay::backend::renderer::{Bind, Color32F, ExportMem, Offscreen};
use smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer;
use smithay::reexports::wayland_server::protocol::wl_shm;
use smithay::utils::{Buffer, Rectangle, Size};
use smithay::wayland::shm;

pub fn render_to_dmabuf(
    renderer: &mut GlesRenderer,
    damage_tracker: &mut OutputDamageTracker,
    mut dmabuf: Dmabuf,
    elements: &[impl RenderElement<GlesRenderer>],
    states: RenderElementStates,
) -> anyhow::Result<SyncPoint> {
    use smithay::backend::allocator::Buffer as _;
    let (size, _scale, _transform) = damage_tracker.mode().try_into().unwrap();
    ensure!(
        dmabuf.width() == size.w as u32 && dmabuf.height() == size.h as u32,
        "invalid buffer size"
    );
    let mut target = renderer.bind(&mut dmabuf).context("error binding dmabuf")?;
    let res = damage_tracker
        .render_output_with_states(renderer, &mut target, 0, elements, Color32F::TRANSPARENT, states)
        .context("error rendering to dmabuf")?;
    Ok(res.sync)
}

/// Render elements into RGBA bytes (`size` pixels, rows top to bottom).
pub fn render_to_rgba(
    renderer: &mut GlesRenderer,
    size: Size<i32, smithay::utils::Physical>,
    scale: smithay::utils::Scale<f64>,
    elements: &[impl RenderElement<GlesRenderer>],
) -> anyhow::Result<Vec<u8>> {
    let buffer_size: Size<i32, Buffer> = (size.w, size.h).into();
    let mut texture: GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, buffer_size)
        .context("error creating texture")?;
    let mapping = {
        let mut target = renderer.bind(&mut texture).context("error binding texture")?;
        let mut tracker = OutputDamageTracker::new(size, scale, smithay::utils::Transform::Normal);
        tracker
            .render_output(renderer, &mut target, 0, elements, Color32F::TRANSPARENT)
            .context("error rendering")?;
        renderer
            .copy_framebuffer(&target, Rectangle::from_size(buffer_size), Fourcc::Abgr8888)
            .context("error copying framebuffer")?
    };
    Ok(renderer
        .map_texture(&mapping)
        .context("error mapping texture")?
        .to_vec())
}

pub fn render_to_shm(
    renderer: &mut GlesRenderer,
    damage_tracker: &mut OutputDamageTracker,
    buffer: &WlBuffer,
    format: wl_shm::Format,
    elements: &[impl RenderElement<GlesRenderer>],
    states: RenderElementStates,
) -> anyhow::Result<()> {
    shm::with_buffer_contents_mut(buffer, |pool, pool_len, buffer_data| {
        let (size, _scale, _transform) = damage_tracker.mode().try_into().unwrap();
        let fourcc = match format {
            wl_shm::Format::Xrgb8888 => Fourcc::Xrgb8888,
            wl_shm::Format::Argb8888 => Fourcc::Argb8888,
            _ => bail!("unsupported shm format: {format:?}"),
        };
        ensure!(
            buffer_data.format == format && buffer_data.width == size.w && buffer_data.height == size.h,
            "invalid buffer format or size"
        );

        // The client picks the stride and may pad rows; only row_len bytes per row are ours.
        let row_len = size.w as usize * 4;
        let height = size.h as usize;
        let offset = usize::try_from(buffer_data.offset).context("negative buffer offset")?;
        let stride = usize::try_from(buffer_data.stride).context("negative buffer stride")?;
        let end = stride
            .checked_mul(height.saturating_sub(1))
            .and_then(|len| len.checked_add(row_len))
            .and_then(|len| len.checked_add(offset));
        ensure!(
            stride >= row_len && end.is_some_and(|end| end <= pool_len),
            "buffer does not fit in its shm pool"
        );

        let buffer_size: Size<i32, Buffer> = (size.w, size.h).into();
        let mut texture: GlesTexture = renderer
            .create_buffer(fourcc, buffer_size)
            .context("error creating texture")?;
        let target = {
            let mut target = renderer.bind(&mut texture).context("error binding texture")?;
            damage_tracker
                .render_output_with_states(renderer, &mut target, 0, elements, Color32F::TRANSPARENT, states)
                .context("error rendering")?;
            renderer
                .copy_framebuffer(&target, Rectangle::from_size(buffer_size), fourcc)
                .context("error copying framebuffer")?
        };
        let bytes = renderer.map_texture(&target).context("error mapping texture")?;
        ensure!(bytes.len() >= row_len * height, "short texture mapping");

        // SAFETY: bounds checked above against the pool length.
        unsafe {
            let dst = pool.add(offset);
            if stride == row_len {
                ptr::copy_nonoverlapping(bytes.as_ptr(), dst, row_len * height);
            } else {
                for y in 0..height {
                    ptr::copy_nonoverlapping(bytes.as_ptr().add(y * row_len), dst.add(y * stride), row_len);
                }
            }
        }
        Ok(())
    })
    .context("expected an shm buffer")?
}

/// A capture session's own texture for shm buffers. The last frame stays in it, so each
/// capture draws only what changed since the previous one and reads back only what the
/// client's buffer is missing (P1a; X0 finding 5).
#[derive(Debug, Default)]
pub struct ShmTarget {
    texture: Option<(GlesTexture, Fourcc, Size<i32, Buffer>)>,
}

impl ShmTarget {
    /// Forget the texture: the next capture draws and copies everything.
    pub fn reset(&mut self) {
        self.texture = None;
    }
}

/// Render into `target`'s texture with `damage_tracker` (which only ever draws there), then
/// copy `copy` (buffer coordinates, `None` for all of it) into the shm `buffer`. A new or
/// resized texture is drawn and copied whole.
pub fn render_to_shm_target(
    renderer: &mut GlesRenderer,
    damage_tracker: &mut OutputDamageTracker,
    target: &mut ShmTarget,
    buffer: &WlBuffer,
    format: wl_shm::Format,
    elements: &[impl RenderElement<GlesRenderer>],
    copy: Option<Rectangle<i32, Buffer>>,
) -> anyhow::Result<()> {
    let res = render_to_shm_target_inner(renderer, damage_tracker, target, buffer, format, elements, copy);
    if res.is_err() {
        // The texture may hold half a frame now.
        target.reset();
    }
    res
}

fn render_to_shm_target_inner(
    renderer: &mut GlesRenderer,
    damage_tracker: &mut OutputDamageTracker,
    target: &mut ShmTarget,
    buffer: &WlBuffer,
    format: wl_shm::Format,
    elements: &[impl RenderElement<GlesRenderer>],
    copy: Option<Rectangle<i32, Buffer>>,
) -> anyhow::Result<()> {
    let (size, _scale, _transform) = damage_tracker.mode().try_into().unwrap();
    let fourcc = match format {
        wl_shm::Format::Xrgb8888 => Fourcc::Xrgb8888,
        wl_shm::Format::Argb8888 => Fourcc::Argb8888,
        _ => bail!("unsupported shm format: {format:?}"),
    };
    let buffer_size: Size<i32, Buffer> = (size.w, size.h).into();
    let full = Rectangle::from_size(buffer_size);

    // The texture holds what the tracker drew last (age 1), unless it is new.
    let mut age = 1;
    if !matches!(&target.texture, Some((_, f, s)) if *f == fourcc && *s == buffer_size) {
        let texture: GlesTexture = renderer
            .create_buffer(fourcc, buffer_size)
            .context("error creating texture")?;
        target.texture = Some((texture, fourcc, buffer_size));
        age = 0;
    }
    let copy = if age == 0 {
        full
    } else {
        copy.and_then(|c| c.intersection(full)).unwrap_or(full)
    };
    if copy.is_empty() {
        return Ok(());
    }

    let (texture, _, _) = target.texture.as_mut().unwrap();
    let mapping = {
        let mut fb = renderer.bind(texture).context("error binding texture")?;
        damage_tracker
            .render_output(renderer, &mut fb, age, elements, Color32F::TRANSPARENT)
            .context("error rendering")?;
        renderer
            .copy_framebuffer(&fb, copy, fourcc)
            .context("error copying framebuffer")?
    };
    let bytes = renderer.map_texture(&mapping).context("error mapping texture")?;

    shm::with_buffer_contents_mut(buffer, |pool, pool_len, data| {
        ensure!(
            data.format == format && data.width == size.w && data.height == size.h,
            "invalid buffer format or size"
        );
        // The client picks the stride and may pad rows; only width * 4 bytes per row are ours.
        let row_len = size.w as usize * 4;
        let height = size.h as usize;
        let offset = usize::try_from(data.offset).context("negative buffer offset")?;
        let stride = usize::try_from(data.stride).context("negative buffer stride")?;
        let end = stride
            .checked_mul(height.saturating_sub(1))
            .and_then(|len| len.checked_add(row_len))
            .and_then(|len| len.checked_add(offset));
        ensure!(
            stride >= row_len && end.is_some_and(|end| end <= pool_len),
            "buffer does not fit in its shm pool"
        );
        let (x, y) = (copy.loc.x as usize, copy.loc.y as usize);
        let (w, h) = (copy.size.w as usize, copy.size.h as usize);
        let copy_row = w * 4;
        ensure!(bytes.len() >= copy_row * h, "short texture mapping");
        // SAFETY: `copy` lies inside the buffer (intersected above) and the buffer inside the
        // pool (checked above).
        unsafe {
            let dst = pool.add(offset);
            if x == 0 && w == size.w as usize && stride == row_len {
                ptr::copy_nonoverlapping(bytes.as_ptr(), dst.add(y * stride), copy_row * h);
            } else {
                for row in 0..h {
                    ptr::copy_nonoverlapping(
                        bytes.as_ptr().add(row * copy_row),
                        dst.add((y + row) * stride + x * 4),
                        copy_row,
                    );
                }
            }
        }
        Ok(())
    })
    .context("expected an shm buffer")?
}

/// Render into a client's dmabuf that holds what the tracker drew `age` renders ago (0: unknown).
pub fn render_to_dmabuf_aged(
    renderer: &mut GlesRenderer,
    damage_tracker: &mut OutputDamageTracker,
    mut dmabuf: Dmabuf,
    age: usize,
    elements: &[impl RenderElement<GlesRenderer>],
) -> anyhow::Result<SyncPoint> {
    use smithay::backend::allocator::Buffer as _;
    let (size, _scale, _transform) = damage_tracker.mode().try_into().unwrap();
    ensure!(
        dmabuf.width() == size.w as u32 && dmabuf.height() == size.h as u32,
        "invalid buffer size"
    );
    let mut target = renderer.bind(&mut dmabuf).context("error binding dmabuf")?;
    let res = damage_tracker
        .render_output(renderer, &mut target, age, elements, Color32F::TRANSPARENT)
        .context("error rendering to dmabuf")?;
    Ok(res.sync)
}
