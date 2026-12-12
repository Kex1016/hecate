//! Pixel formats: what the compositor offers (wl_shm codes, DRM fourccs) and what PipeWire calls
//! them. Only the 8-bit RGB formats every consumer reads are used; anything else the compositor
//! offers is ignored.

use pipewire::spa::param::video::VideoFormat;

/// One 32-bit RGB layout, named by its DRM fourcc.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pixel {
    /// `XR24`: B, G, R, X in memory (Wayland's default opaque format).
    Xrgb8888,
    /// `AR24`: B, G, R, A in memory.
    Argb8888,
    /// `XB24`: R, G, B, X in memory.
    Xbgr8888,
    /// `AB24`: R, G, B, A in memory.
    Abgr8888,
}

/// The order formats are offered in: opaque first (outputs have no alpha and consumers
/// convert BGRx for free), then the same layouts with alpha.
pub const PREFERENCE: [Pixel; 4] = [Pixel::Xrgb8888, Pixel::Argb8888, Pixel::Xbgr8888, Pixel::Abgr8888];

const fn fourcc(code: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*code)
}

impl Pixel {
    /// The DRM fourcc (`zwp_linux_dmabuf_v1`, gbm, the capture constraints' dmabuf formats).
    pub fn drm(self) -> u32 {
        match self {
            Pixel::Xrgb8888 => fourcc(b"XR24"),
            Pixel::Argb8888 => fourcc(b"AR24"),
            Pixel::Xbgr8888 => fourcc(b"XB24"),
            Pixel::Abgr8888 => fourcc(b"AB24"),
        }
    }

    /// The `wl_shm` format code: 0 and 1 are special-cased by the protocol, the rest are
    /// fourccs.
    pub fn shm(self) -> u32 {
        match self {
            Pixel::Argb8888 => 0,
            Pixel::Xrgb8888 => 1,
            other => other.drm(),
        }
    }

    pub fn from_drm(code: u32) -> Option<Pixel> {
        PREFERENCE.into_iter().find(|p| p.drm() == code)
    }

    pub fn from_shm(code: u32) -> Option<Pixel> {
        PREFERENCE.into_iter().find(|p| p.shm() == code)
    }

    /// PipeWire's name for the same bytes in memory.
    pub fn spa(self) -> VideoFormat {
        match self {
            Pixel::Xrgb8888 => VideoFormat::BGRx,
            Pixel::Argb8888 => VideoFormat::BGRA,
            Pixel::Xbgr8888 => VideoFormat::RGBx,
            Pixel::Abgr8888 => VideoFormat::RGBA,
        }
    }

    pub fn from_spa(f: VideoFormat) -> Option<Pixel> {
        PREFERENCE.into_iter().find(|p| p.spa() == f)
    }

    pub fn has_alpha(self) -> bool {
        matches!(self, Pixel::Argb8888 | Pixel::Abgr8888)
    }

    /// Byte offsets of red, green and blue in one pixel.
    fn rgb_offsets(self) -> [usize; 3] {
        match self {
            Pixel::Xrgb8888 | Pixel::Argb8888 => [2, 1, 0],
            Pixel::Xbgr8888 | Pixel::Abgr8888 => [0, 1, 2],
        }
    }

    /// Copy one row of this format into RGBA8 (opaque formats get alpha 255).
    pub fn row_to_rgba(self, src: &[u8], dst: &mut [u8]) {
        let [r, g, b] = self.rgb_offsets();
        let alpha = self.has_alpha();
        for (s, d) in src.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<4>().0) {
            d[0] = s[r];
            d[1] = s[g];
            d[2] = s[b];
            d[3] = if alpha { s[3] } else { 0xff };
        }
    }
}

/// Bytes per pixel of every format above.
pub const BPP: u32 = 4;

/// The DRM modifier meaning "implicit, the driver knows".
pub const MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;
/// The linear (untiled) modifier.
pub const MOD_LINEAR: u64 = 0;

/// Readable form of a fourcc, for logs (`XR24`).
pub fn fourcc_name(code: u32) -> String {
    code.to_le_bytes()
        .iter()
        .map(|c| if c.is_ascii_graphic() { *c as char } else { '?' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip() {
        for p in PREFERENCE {
            assert_eq!(Pixel::from_drm(p.drm()), Some(p));
            assert_eq!(Pixel::from_shm(p.shm()), Some(p));
            assert_eq!(Pixel::from_spa(p.spa()), Some(p));
        }
        assert_eq!(Pixel::Xrgb8888.shm(), 1);
        assert_eq!(Pixel::Argb8888.shm(), 0);
        assert_eq!(fourcc_name(Pixel::Xrgb8888.drm()), "XR24");
        // NV12 and 10-bit formats are not ours.
        assert_eq!(Pixel::from_drm(fourcc(b"NV12")), None);
        assert_eq!(Pixel::from_drm(fourcc(b"XR30")), None);
    }

    #[test]
    fn rows_become_rgba() {
        // One XRGB pixel: B=1, G=2, R=3, X=garbage.
        let mut out = [0u8; 4];
        Pixel::Xrgb8888.row_to_rgba(&[1, 2, 3, 77], &mut out);
        assert_eq!(out, [3, 2, 1, 255]);
        Pixel::Argb8888.row_to_rgba(&[1, 2, 3, 77], &mut out);
        assert_eq!(out, [3, 2, 1, 77]);
        Pixel::Xbgr8888.row_to_rgba(&[1, 2, 3, 77], &mut out);
        assert_eq!(out, [1, 2, 3, 255]);
        Pixel::Abgr8888.row_to_rgba(&[1, 2, 3, 77], &mut out);
        assert_eq!(out, [1, 2, 3, 77]);
    }
}
