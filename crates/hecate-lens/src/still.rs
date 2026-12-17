//! One frame as a picture: screenshots and the share picker's first preview.

use std::io::Write;
use std::os::fd::{AsFd, OwnedFd};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::buffers::{Map, memfd};
use crate::format::{BPP, PREFERENCE, Pixel};
use crate::wl::{Conn, Constraints, FrameFailure, FrameStatus};
use crate::{Error, Rect, Source};

/// An RGBA8 picture, rows packed (stride = width * 4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Image {
    /// From one of our pixel formats with any stride, cropped to `rect` (already clipped).
    pub(crate) fn from_frame(bytes: &[u8], stride: u32, pixel: Pixel, rect: Rect) -> Image {
        let (w, h) = (rect.width, rect.height);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h as usize {
            let row = (rect.y as usize + y) * stride as usize + rect.x as usize * BPP as usize;
            let src = &bytes[row..row + (w * BPP) as usize];
            pixel.row_to_rgba(src, &mut rgba[y * (w * 4) as usize..(y + 1) * (w * 4) as usize]);
        }
        Image {
            width: w,
            height: h,
            rgba,
        }
    }

    /// As [`Image::from_frame`], scaled down (box filter) to fit inside `max_w`×`max_h` in the
    /// same pass, without a full-size copy (previews).
    pub(crate) fn from_frame_fit(
        bytes: &[u8],
        stride: u32,
        pixel: Pixel,
        rect: Rect,
        max_w: u32,
        max_h: u32,
    ) -> Image {
        let (w, h) = (rect.width, rect.height);
        let (nw, nh) = fit(w, h, max_w, max_h);
        if (nw, nh) == (w, h) {
            return Image::from_frame(bytes, stride, pixel, rect);
        }
        let mut out = vec![0u8; (nw * nh * 4) as usize];
        let mut row_rgba = vec![0u8; (w * 4) as usize];
        let mut acc = vec![[0u32; 4]; nw as usize];
        let mut oy = 0;
        let mut rows = 0u32;
        for y in 0..h {
            let off = (rect.y as u32 + y) as usize * stride as usize + rect.x as usize * BPP as usize;
            pixel.row_to_rgba(&bytes[off..off + (w * BPP) as usize], &mut row_rgba);
            for (ox, a) in acc.iter_mut().enumerate() {
                let x0 = ox as u32 * w / nw;
                let x1 = ((ox as u32 + 1) * w / nw).max(x0 + 1);
                for x in x0..x1 {
                    let p = (x * 4) as usize;
                    for (i, v) in a.iter_mut().enumerate() {
                        *v += u32::from(row_rgba[p + i]);
                    }
                }
            }
            rows += 1;
            // The last source row of output row `oy`.
            let end = ((oy + 1) * h / nh).max(oy * h / nh + 1);
            if y + 1 == end {
                for (ox, a) in acc.iter_mut().enumerate() {
                    let x0 = ox as u32 * w / nw;
                    let x1 = ((ox as u32 + 1) * w / nw).max(x0 + 1);
                    let n = rows * (x1 - x0);
                    let o = ((oy * nw + ox as u32) * 4) as usize;
                    for i in 0..4 {
                        out[o + i] = (a[i] / n) as u8;
                    }
                    *a = [0; 4];
                }
                rows = 0;
                oy += 1;
                if oy == nh {
                    break;
                }
            }
        }
        Image {
            width: nw,
            height: nh,
            rgba: out,
        }
    }

    /// Scaled down (box filter) to fit inside `max_w`×`max_h`, keeping the aspect ratio. A
    /// picture that already fits comes back unchanged.
    pub fn scaled_to_fit(&self, max_w: u32, max_h: u32) -> Image {
        if self.width <= max_w && self.height <= max_h || self.width == 0 || self.height == 0 {
            return self.clone();
        }
        let (nw, nh) = fit(self.width, self.height, max_w, max_h);
        let mut out = vec![0u8; (nw * nh * 4) as usize];
        for oy in 0..nh {
            let y0 = oy * self.height / nh;
            let y1 = ((oy + 1) * self.height / nh).max(y0 + 1);
            for ox in 0..nw {
                let x0 = ox * self.width / nw;
                let x1 = ((ox + 1) * self.width / nw).max(x0 + 1);
                let mut acc = [0u32; 4];
                for y in y0..y1 {
                    let row = (y * self.width * 4) as usize;
                    for x in x0..x1 {
                        let p = row + (x * 4) as usize;
                        for (a, v) in acc.iter_mut().zip(&self.rgba[p..p + 4]) {
                            *a += u32::from(*v);
                        }
                    }
                }
                let n = (y1 - y0) * (x1 - x0);
                let o = ((oy * nw + ox) * 4) as usize;
                for (i, a) in acc.iter().enumerate() {
                    out[o + i] = (a / n) as u8;
                }
            }
        }
        Image {
            width: nw,
            height: nh,
            rgba: out,
        }
    }

    /// The picture as PNG bytes.
    pub fn encode_png(&self) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        self.write_png_to(&mut out)?;
        Ok(out)
    }

    /// Write the picture as a PNG file.
    pub fn write_png(&self, path: &Path) -> Result<(), Error> {
        let f = std::fs::File::create(path)?;
        let mut w = std::io::BufWriter::new(f);
        self.write_png_to(&mut w)?;
        w.flush()?;
        Ok(())
    }

    fn write_png_to<W: Write>(&self, w: W) -> Result<(), Error> {
        let mut enc = png::Encoder::new(w, self.width, self.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        // Screenshots are big and wanted at once: fast compression.
        enc.set_compression(png::Compression::Fast);
        let mut wr = enc
            .write_header()
            .map_err(|e| Error::Io(std::io::Error::other(e)))?;
        wr.write_image_data(&self.rgba)
            .map_err(|e| Error::Io(std::io::Error::other(e)))?;
        Ok(())
    }
}

/// The size of `w`×`h` scaled down to fit `max_w`×`max_h` (unchanged when it fits).
fn fit(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w <= max_w && h <= max_h || w == 0 || h == 0 {
        return (w, h);
    }
    let s = (f64::from(max_w) / f64::from(w)).min(f64::from(max_h) / f64::from(h));
    (
        ((f64::from(w) * s).round() as u32).max(1),
        ((f64::from(h) * s).round() as u32).max(1),
    )
}

#[derive(Clone, Debug)]
pub struct StillOptions {
    pub source: Source,
    /// Paint the pointer in.
    pub cursor: bool,
    /// Give up after this long (a window that never draws, a stuck compositor).
    pub timeout: Duration,
}

impl StillOptions {
    pub fn new(source: Source) -> StillOptions {
        StillOptions {
            source,
            cursor: false,
            timeout: Duration::from_secs(2),
        }
    }
}

/// The shm format to read frames in.
pub(crate) fn pick_shm(c: &Constraints) -> Result<Pixel, Error> {
    PREFERENCE
        .into_iter()
        .find(|p| c.shm_formats.contains(&p.shm()))
        .ok_or(Error::NoFormat)
}

/// A memfd-backed `wl_buffer` for one session.
pub(crate) struct ShmTarget {
    pub wl: wayland_client::protocol::wl_buffer::WlBuffer,
    pub fd: OwnedFd,
    pub width: u32,
    pub height: u32,
    pub pixel: Pixel,
    /// The compositor has filled this buffer before (see [`Conn::capture`]).
    pub captured: bool,
}

impl ShmTarget {
    pub fn new(conn: &Conn, c: &Constraints) -> Result<ShmTarget, Error> {
        let pixel = pick_shm(c)?;
        let stride = c.width * BPP;
        let fd = memfd("hecate-lens-still", (stride * c.height) as usize)?;
        let wl = conn.shm_buffer(fd.as_fd(), c.width, c.height, stride, pixel.shm());
        Ok(ShmTarget {
            wl,
            fd,
            width: c.width,
            height: c.height,
            pixel,
            captured: false,
        })
    }

    /// The frame, cropped, and scaled to fit `fit` when given.
    pub fn read(&self, crop: Option<Rect>, fit: Option<(u32, u32)>) -> Result<Image, Error> {
        let stride = self.width * BPP;
        let map = Map::new(&self.fd, (stride * self.height) as usize)?;
        let bytes = map.bytes();
        let full = Rect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        };
        let rect = match crop {
            Some(r) => r.clip(self.width, self.height).ok_or(Error::RegionOutside)?,
            None => full,
        };
        Ok(match fit {
            Some((w, h)) => Image::from_frame_fit(bytes, stride, self.pixel, rect, w, h),
            None => Image::from_frame(bytes, stride, self.pixel, rect),
        })
    }
}

impl Drop for ShmTarget {
    fn drop(&mut self) {
        self.wl.destroy();
    }
}

/// Capture one frame of `opts.source`.
pub fn still(opts: &StillOptions) -> Result<Image, Error> {
    let end = Instant::now() + opts.timeout;
    let mut conn = Conn::connect()?;
    let src = conn.create_source(&opts.source)?;
    let s = conn.create_session(&src, opts.cursor)?;
    let crop = match &opts.source {
        Source::Region { rect, .. } => Some(*rect),
        _ => None,
    };
    // A resize between the constraints and the copy fails the frame: take the new size and
    // try again, a few times.
    for _ in 0..3 {
        let c = conn.wait_constraints(s, end.saturating_duration_since(Instant::now()))?;
        let target = ShmTarget::new(&conn, &c)?;
        conn.capture(s, &target.wl, target.width, target.height, true);
        loop {
            if let Some(f) = conn.take_finished(s) {
                match f.status {
                    FrameStatus::Ready => return target.read(crop, None),
                    FrameStatus::Failed(FrameFailure::BufferConstraints) => break,
                    FrameStatus::Failed(FrameFailure::Stopped) => return Err(Error::Stopped),
                    FrameStatus::Failed(FrameFailure::Unknown) => {
                        return Err(Error::Wayland("the compositor failed the frame".into()));
                    }
                    FrameStatus::Pending => unreachable!(),
                }
            }
            if conn.state.sessions[s].stopped {
                return Err(Error::Stopped);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::Timeout("a frame"));
            }
            conn.wait(left, &[])?;
        }
        // Wait for the constraints that replace the old ones.
        let g = conn.state.sessions[s].generation;
        while conn.state.sessions[s].generation == g {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::Timeout("new buffer constraints"));
            }
            conn.wait(left, &[])?;
        }
    }
    Err(Error::Wayland("the source keeps changing size".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_crop_and_convert() {
        // 4x2 XRGB frame with a stride of 5 pixels; pixel (x, y) has B = x, G = y, R = 9.
        let stride = 5 * 4;
        let mut bytes = vec![0u8; stride * 2];
        for y in 0..2 {
            for x in 0..4 {
                let o = y * stride + x * 4;
                bytes[o..o + 4].copy_from_slice(&[x as u8, y as u8, 9, 0]);
            }
        }
        let img = Image::from_frame(
            &bytes,
            stride as u32,
            Pixel::Xrgb8888,
            Rect {
                x: 1,
                y: 1,
                width: 2,
                height: 1,
            },
        );
        assert_eq!((img.width, img.height), (2, 1));
        assert_eq!(img.rgba, vec![9, 1, 1, 255, 9, 1, 2, 255]);
    }

    #[test]
    fn scaling_keeps_aspect_and_averages() {
        let img = Image {
            width: 4,
            height: 2,
            rgba: [[0, 0, 0, 255], [200, 100, 50, 255]]
                .iter()
                .cycle()
                .take(8)
                .flatten()
                .copied()
                .collect(),
        };
        let s = img.scaled_to_fit(2, 2);
        assert_eq!((s.width, s.height), (2, 1));
        assert_eq!(&s.rgba[0..4], &[100, 50, 25, 255]);
        assert_eq!(img.scaled_to_fit(10, 10), img);
    }

    #[test]
    fn fused_scaling_matches_the_two_step_one() {
        // A 37x23 XRGB frame of varied pixels inside a wider stride, cropped and scaled.
        let (fw, fh, stride) = (40u32, 23u32, 44u32 * 4);
        let mut bytes = vec![0u8; (stride * fh) as usize];
        for y in 0..fh {
            for x in 0..fw {
                let o = (y * stride + x * 4) as usize;
                bytes[o..o + 4].copy_from_slice(&[(x * 7) as u8, (y * 11) as u8, (x * y) as u8, 0]);
            }
        }
        let rect = Rect {
            x: 3,
            y: 0,
            width: 37,
            height: 23,
        };
        for (mw, mh) in [(10, 10), (20, 5), (37, 23), (36, 22), (1, 1)] {
            let a = Image::from_frame(&bytes, stride, Pixel::Xrgb8888, rect).scaled_to_fit(mw, mh);
            let b = Image::from_frame_fit(&bytes, stride, Pixel::Xrgb8888, rect, mw, mh);
            assert_eq!(a, b, "fit {mw}x{mh}");
        }
    }

    #[test]
    fn png_round_trips() {
        let img = Image {
            width: 3,
            height: 2,
            rgba: (0..24).collect(),
        };
        let bytes = img.encode_png().unwrap();
        let dec = png::Decoder::new(std::io::Cursor::new(bytes));
        let mut r = dec.read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size()];
        let info = r.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (3, 2));
        assert_eq!(&buf[..24], &img.rgba[..]);
    }
}
